pub mod stream;
pub mod installer;
use std::{
    error::Error as _,
    fs,
    io::Write,
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    thread,
    time::Duration,
};

use reqwest::blocking::{Client, ClientBuilder};

use crate::core::paths::AppPaths;

static PARALLEL_DOWNLOADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(8);
static BANDWIDTH_KIB: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static DOWNLOAD_SCHEDULE: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// Keep a protocol header and its payload in the same application write.
/// Header-only first writes are reset on some VPN/filter paths even though
/// the same byte stream sent as one frame succeeds.
pub fn write_lan_frame(stream:&mut impl std::io::Write,header:&[u8],payload:&[u8])->std::io::Result<()>{
    let size=header.len().checked_add(payload.len()).ok_or_else(||std::io::Error::other("Frame size overflow"))?;
    let mut frame=Vec::with_capacity(size);frame.extend_from_slice(header);frame.extend_from_slice(payload);stream.write_all(&frame)?;stream.flush()
}

pub fn local_peer_addresses()->Vec<String>{
    let mut addresses=Vec::new();
    #[cfg(windows)]unsafe{
        use windows_sys::Win32::{NetworkManagement::IpHelper::*,Networking::WinSock::{AF_INET,SOCKADDR_IN}};
        let mut size=16384u32;
        for _ in 0..2{
            if size>1024*1024{break}
            // u64 storage supplies the alignment required by the Windows structs.
            let mut buffer=vec![0u64;(size as usize+7)/8];let first=buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
            let status=GetAdaptersAddresses(AF_INET as u32,GAA_FLAG_SKIP_ANYCAST|GAA_FLAG_SKIP_MULTICAST|GAA_FLAG_SKIP_DNS_SERVER,std::ptr::null(),first,&mut size);
            if status==111{continue}if status!=0{break}
            let mut adapter=first;let mut adapters=0;
            while !adapter.is_null()&&adapters<128{adapters+=1;
                if (*adapter).OperStatus==1{let mut item=(*adapter).FirstUnicastAddress;let mut count=0;
                    while !item.is_null()&&count<128{count+=1;let socket=(*item).Address.lpSockaddr;
                        if !socket.is_null()&&(*socket).sa_family==AF_INET{let socket=&*socket.cast::<SOCKADDR_IN>();let ip=std::net::Ipv4Addr::from(socket.sin_addr.S_un.S_addr.to_ne_bytes());if !ip.is_loopback()&&!ip.is_link_local()&&crate::imlink::is_private_or_local(ip.into()){addresses.push(ip.to_string());}}
                        item=(*item).Next;
                    }
                }adapter=(*adapter).Next;
            }break
        }
    }
    addresses.sort();addresses.dedup();addresses.truncate(8);addresses
}

pub fn set_download_policy(parallel: u8, bandwidth_kib: u32) {
    use std::sync::atomic::Ordering;
    PARALLEL_DOWNLOADS.store(parallel.clamp(1, 32) as usize, Ordering::Relaxed);
    BANDWIDTH_KIB.store(bandwidth_kib, Ordering::Relaxed);
    if let Ok(mut schedule) = DOWNLOAD_SCHEDULE.lock() { *schedule = None; }
}

pub fn parallel_downloads() -> usize { PARALLEL_DOWNLOADS.load(std::sync::atomic::Ordering::Relaxed) }

pub fn bind_lan_listener(preferred: u16) -> std::io::Result<std::net::TcpListener> {
    let mut error = None;
    for offset in 0..=8u16 {
        let Some(port) = preferred.checked_add(offset * 16) else { break; };
        match exclusive_listener(port) {
            Ok(listener) => return Ok(listener), Err(e) => error = Some(e),
        }
    }
    Err(error.unwrap_or_else(|| std::io::Error::other(crate::locale::tr("Нет свободного LAN-порта"))))
}

fn exclusive_listener(port: u16) -> std::io::Result<std::net::TcpListener> {
    let socket=socket2::Socket::new(socket2::Domain::IPV4,socket2::Type::STREAM,Some(socket2::Protocol::TCP))?;
    #[cfg(windows)] {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{setsockopt,SO_EXCLUSIVEADDRUSE,SOL_SOCKET,WSAGetLastError};
        let enabled=1i32;
        let result=unsafe{setsockopt(socket.as_raw_socket() as usize,SOL_SOCKET,SO_EXCLUSIVEADDRUSE,(&enabled as *const i32).cast(),std::mem::size_of::<i32>() as i32)};
        if result!=0 {return Err(std::io::Error::from_raw_os_error(unsafe{WSAGetLastError()}));}
    }
    socket.bind(&std::net::SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED,port)).into())?;
    socket.listen(128)?;Ok(socket.into())
}

pub fn throttle_download(bytes: usize) {
    let kib = BANDWIDTH_KIB.load(std::sync::atomic::Ordering::Relaxed);
    if kib == 0 { return; }
    let now = std::time::Instant::now();
    let wait = {
        let mut schedule = DOWNLOAD_SCHEDULE.lock().unwrap_or_else(|e| e.into_inner());
        let next = schedule.unwrap_or(now).max(now) + Duration::from_secs_f64(bytes as f64 / (kib.max(64) as f64 * 1024.0));
        *schedule = Some(next); next.saturating_duration_since(now)
    };
    let deadline=std::time::Instant::now()+wait;
    while std::time::Instant::now()<deadline {if crate::downloads::cancelled(){break}thread::sleep(deadline.saturating_duration_since(std::time::Instant::now()).min(Duration::from_millis(50)));}
}

pub fn copy_download(reader: &mut impl std::io::Read, writer: &mut impl std::io::Write) -> std::io::Result<u64> {
    let mut buffer = [0u8; 64 * 1024]; let mut total = 0;
    loop { crate::downloads::check().map_err(std::io::Error::other)?;let got = reader.read(&mut buffer)?; if got == 0 { break; } writer.write_all(&buffer[..got])?; total += got as u64; throttle_download(got); }
    Ok(total)
}

/// Build every ImLauncher HTTP client through one compatibility policy.
///
/// Windows uses its native TLS stack by default for compatibility with local
/// network filters. IMLAUNCHER_TLS_BACKEND=rustls selects the alternative stack.
/// We deliberately
/// force HTTP/1.1 and disable the idle connection pool. This mirrors the
/// successful `curl.exe -4 --http1.1` diagnostics on networks where DPI/zapret
/// middleware resets long-lived or ALPN-negotiated HTTPS sessions.
///
/// Nothing here disables IPv6 system-wide. Address-family decisions remain with
/// Windows; the important compatibility change is the HTTP/TLS behavior.
pub fn client_builder() -> ClientBuilder {
    let builder = Client::builder();
    #[cfg(windows)]
    let builder = if std::env::var("IMLAUNCHER_TLS_BACKEND").ok().as_deref()==Some("rustls") {
        builder.use_rustls_tls().http1_only().pool_max_idle_per_host(4)
    } else {
        builder.use_native_tls().http1_only().pool_max_idle_per_host(0)
    };
    #[cfg(not(windows))]
    let builder = builder.use_rustls_tls();
    builder
}

pub fn build_client(
    user_agent: &str,
    connect_timeout: Duration,
    timeout: Duration,
) -> Result<Client, String> {
    client_builder()
        .user_agent(user_agent)
        .connect_timeout(connect_timeout)
        .timeout(timeout)
        .build()
        .map_err(|err| crate::locale::formatted("Не удалось создать HTTP-клиент ({}): {err}", &[format!("{}", transport_label())], &[("err", format!("{}", err))]))
}

pub fn tls_backend_label() -> &'static str {
    #[cfg(windows)]
    {
        if std::env::var("IMLAUNCHER_TLS_BACKEND").ok().as_deref()==Some("rustls"){ "Rustls + Mozilla / Windows roots" }else{ "Windows SChannel (native-tls)" }
    }
    #[cfg(not(windows))]
    {
        "rustls + native roots"
    }
}

pub fn transport_label() -> &'static str {
    #[cfg(windows)]
    {
        if std::env::var("IMLAUNCHER_TLS_BACKEND").ok().as_deref()==Some("rustls"){ "Rustls + Mozilla / Windows roots, HTTP/1.1" }else{ "Windows SChannel (native-tls), HTTP/1.1" }
    }
    #[cfg(not(windows))]
    {
        "rustls + native roots"
    }
}

/// Preserve the complete reqwest source chain. The old UI only surfaced
/// `error sending request for url`, which hides the useful TLS/DNS/connect
/// reason one or two sources deeper.
pub fn describe_reqwest_error(err: &reqwest::Error) -> String {
    let class = if err.is_timeout() {
        crate::locale::tr("тайм-аут")
    } else if err.is_connect() {
        crate::locale::tr("ошибка соединения")
    } else if err.is_redirect() {
        crate::locale::tr("ошибка перенаправления")
    } else if err.is_status() {
        crate::locale::tr("HTTP-ошибка")
    } else if err.is_body() {
        crate::locale::tr("ошибка чтения ответа")
    } else if err.is_decode() {
        crate::locale::tr("ошибка декодирования ответа")
    } else {
        crate::locale::tr("сетевая ошибка")
    };

    let mut chain = Vec::new();
    let mut source = err.source();
    while let Some(cause) = source {
        let text = cause.to_string();
        if !text.trim().is_empty() && !chain.iter().any(|existing| existing == &text) {
            chain.push(text);
        }
        source = cause.source();
        if chain.len() >= 8 {
            break;
        }
    }

    if chain.is_empty() {
        format!("{class}: {err} [Transport: {}]", transport_label())
    } else {
        crate::locale::formatted("{class}: {err}; причина: {} [Transport: {}]", &[format!("{}", chain.join(" -> ")), format!("{}", transport_label())], &[("class", format!("{}", class)), ("err", format!("{}", err))])
    }
}

pub fn append_startup_diagnostic(paths: &AppPaths) {
    let _ = fs::create_dir_all(&paths.logs);
    let path = paths.logs.join("launcher.log");
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "[Network] TLS backend: {}", tls_backend_label());
        let _ = writeln!(file, "[Network] protocol policy: {}", protocol_policy_label());
    }
}

pub const fn protocol_policy_label() -> &'static str {
    #[cfg(windows)]
    {
        "HTTP/1.1 only; idle connection reuse disabled"
    }
    #[cfg(not(windows))]
    {
        "default HTTP negotiation"
    }
}

#[derive(Debug, Clone)]
pub struct NetworkDiagnosticReport {
    pub title: String,
    pub detail: String,
    pub action: String,
    pub all_ok: bool,
}

#[derive(Clone, Copy)]
struct ProbeTarget<'a> {
    label: &'a str,
    host: &'a str,
    url: &'a str,
}

pub fn neoforge_mirror(original:&str)->Option<String> {
    let url=url::Url::parse(original).ok()?;
    if url.scheme()!="https"||url.host_str()!=Some("maven.neoforged.net")||!url.username().is_empty()||url.password().is_some()||url.query().is_some(){return None;}
    let path=url.path().strip_prefix("/releases/")?;
    if !path.starts_with("net/neoforged/"){return None;}
    Some(format!("https://bmclapi2.bangbang93.com/maven/{path}"))
}
pub fn metadata_sources(original:&str)->Vec<String> {
    let mut sources=vec![original.to_string()];
    if original.ends_with("/maven-metadata.xml") {if let Some(mirror)=neoforge_mirror(original){sources.push(mirror);}}
    installer::ordered_sources(sources)
}
pub fn official_installer_sha1(original:&str)->Option<String> {
    let url=url::Url::parse(original).ok()?;
    if url.scheme()!="https"||url.host_str()!=Some("maven.neoforged.net")||!url.path().ends_with("-installer.jar"){return None;}
    for _ in 0..2 {
        if crate::downloads::cancelled(){return None;}
        if let Ok(reply)=stream::bytes(&format!("{original}.sha1"),"ImLauncher",&[],&[],None,4096) {
            if reply.status==404{return None;}
            if reply.status==200 {
                let text=String::from_utf8_lossy(&reply.body);let hash=text.split_whitespace().next().unwrap_or("");
                if hash.len()==40&&hash.bytes().all(|b|b.is_ascii_hexdigit()){return Some(hash.to_ascii_lowercase());}
            }
        }
    }
    None
}

/// Only downloads with an authoritative checksum may use this mirror.
pub fn verified_download_sources(original: &str, verified: bool) -> Vec<String> {
    let mut sources = vec![original.to_string()];
    if !verified { return sources; }
    if let Ok(url) = url::Url::parse(original) {
        let prefix = match url.host_str() {
            Some("resources.download.minecraft.net") => Some("assets"),
            Some("libraries.minecraft.net") => Some("maven"),
            _ => None,
        };
        if url.scheme() == "https" && url.username().is_empty() && url.password().is_none() && url.query().is_none() {
            if let Some(prefix) = prefix {
                sources.push(format!("https://bmclapi2.bangbang93.com/{prefix}{}", url.path()));
            }
        }
    }
    if let Some(mirror)=neoforge_mirror(original){
        sources.push(mirror);
        if let Ok(url)=url::Url::parse(original) {
            if let Some(tail)=url.path().strip_prefix("/releases/net/neoforged/neoforge/") {
                if let Some((version,file))=tail.split_once('/') {
                    if file==format!("neoforge-{version}-installer.jar") {
                        sources.push(format!("https://bmclapi2.bangbang93.com/neoforge/version/{}/download/installer.jar",urlencoding::encode(version)));
                    }
                }
            }
        }
    }
    sources
}

#[cfg(test)]
mod mirror_tests {
    #[test]
    fn network_sources_only_mirror_known_checksum_verified_hosts() {
        let url = "https://resources.download.minecraft.net/ab/abcdef";
        assert_eq!(super::verified_download_sources(url,true),vec![url.to_string(),"https://bmclapi2.bangbang93.com/assets/ab/abcdef".to_string()]);
        assert_eq!(super::verified_download_sources(url,false),vec![url]);
        for url in ["https://resources.download.minecraft.net.evil.org/ab/a", "https://cdn.modrinth.com/data/a.jar", "http://libraries.minecraft.net/test.jar"] {
            assert_eq!(super::verified_download_sources(url,true),vec![url]);
        }
    }
}

#[derive(Debug)]
struct ProbeResult {
    label: String,
    host: String,
    addresses: Vec<SocketAddr>,
    dns_error: Option<String>,
    ipv4_tcp: Option<Result<(), String>>,
    ipv6_tcp: Option<Result<(), String>>,
    https: Result<String, String>,
}

const NETWORK_PROBES: &[ProbeTarget] = &[
    ProbeTarget { label: "Quilt metadata", host: "meta.quiltmc.org", url: "https://meta.quiltmc.org/v3/versions/game" },
    ProbeTarget { label: "NeoForge Maven", host: "maven.neoforged.net", url: "https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml" },
    ProbeTarget { label: "Forge резервный адрес", host: "files.minecraftforge.net", url: "https://files.minecraftforge.net/maven/net/minecraftforge/forge/maven-metadata.xml" },
    ProbeTarget { label: "Fabric библиотеки", host: "maven.fabricmc.net", url: "https://maven.fabricmc.net/net/fabricmc/fabric-loader/maven-metadata.xml" },
    ProbeTarget { label: "Quilt библиотеки", host: "maven.quiltmc.org", url: "https://maven.quiltmc.org/repository/release/org/quiltmc/quilt-loader/maven-metadata.xml" },
    ProbeTarget { label: "Minecraft библиотеки", host: "libraries.minecraft.net", url: "https://libraries.minecraft.net/" },
    ProbeTarget { label: "Minecraft ресурсы", host: "resources.download.minecraft.net", url: "https://resources.download.minecraft.net/" },
    ProbeTarget { label: "Minecraft файлы игры", host: "piston-data.mojang.com", url: "https://piston-data.mojang.com/" },
    ProbeTarget { label: "Скины Laby", host: "laby.net", url: "https://laby.net/api/v3/search/textures/skin?size=1&offset=0&order=most_used&input=" },
    ProbeTarget { label: "Mojang профили", host: "api.mojang.com", url: "https://api.mojang.com/" },
    ProbeTarget { label: "Mojang сессии", host: "sessionserver.mojang.com", url: "https://sessionserver.mojang.com/session/minecraft/profile/00000000000000000000000000000000" },
    ProbeTarget { label: "Minecraft текстуры", host: "textures.minecraft.net", url: "https://textures.minecraft.net/" },
    ProbeTarget { label: "Java Adoptium", host: "api.adoptium.net", url: "https://api.adoptium.net/v3/info/available_releases" },
    ProbeTarget { label: "Java GitHub", host: "github.com", url: "https://github.com/" },
    ProbeTarget { label: "Java CDN", host: "release-assets.githubusercontent.com", url: "https://release-assets.githubusercontent.com/" },
    ProbeTarget { label: "Paper / Folia", host: "fill.papermc.io", url: "https://fill.papermc.io/v3/projects" },
    ProbeTarget { label: "Paper файлы", host: "fill-data.papermc.io", url: "https://fill-data.papermc.io/" },
    ProbeTarget { label: "Purpur", host: "api.purpurmc.org", url: "https://api.purpurmc.org/v2/purpur" },
    ProbeTarget { label: "ImCraft / ImTrust", host: "imcraft.ru", url: "https://imcraft.ru/files/imtrust/manifest-v1.json" },
    ProbeTarget { label: "Карта ImCraft", host: "map.imcraft.ru", url: "https://map.imcraft.ru/" },
    ProbeTarget { label: "BMCLAPI резерв загрузок", host: "bmclapi2.bangbang93.com", url: "https://bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json" },
    ProbeTarget {
        label: "Modrinth CDN",
        host: "cdn.modrinth.com",
        url: "https://cdn.modrinth.com/",
    },
    ProbeTarget {
        label: "Modrinth API",
        host: "api.modrinth.com",
        url: "https://api.modrinth.com/v2/tag/game_version",
    },
    ProbeTarget {
        label: "Fabric metadata",
        host: "meta.fabricmc.net",
        url: "https://meta.fabricmc.net/v2/versions/game",
    },
    ProbeTarget {
        label: "Forge Maven",
        host: "maven.minecraftforge.net",
        url: "https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml",
    },
    ProbeTarget {
        label: "Mojang metadata",
        host: "piston-meta.mojang.com",
        url: "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json",
    },
];

/// Run a focused Minecraft-network health check for Crash Doctor.
///
/// The probes distinguish DNS, TCP/443 and HTTPS. HTTP status 404 is still a
/// successful transport test (the Modrinth CDN root intentionally returns 404).
pub fn diagnose_minecraft_network(paths: &AppPaths) -> NetworkDiagnosticReport {
    let (sender,receiver)=std::sync::mpsc::channel();
    let cancellation=std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut pending=Vec::new();
    for target in NETWORK_PROBES.iter().copied() {
        pending.push((crate::locale::display(target.label),target.host.to_string()));
        let sender=sender.clone();let cancellation=cancellation.clone();
        thread::spawn(move||{
            let _scope=crate::downloads::Scope::inherit(Some(cancellation));
            let _=sender.send(probe_target(target));
        });
    }
    if let Some(config)=fs::read(paths.settings_file()).ok()
        .and_then(|bytes|serde_json::from_slice::<crate::core::config::AppConfig>(&bytes).ok()) {
        let base=config.content.active_api_base().trim_end_matches('/').to_string();
        if base!="https://api.modrinth.com/v2" {
            if let Ok(url)=url::Url::parse(&base) {
                if let Some(host)=url.host_str().map(str::to_string) {
                    pending.push((crate::locale::tr("Настроенный каталог").into(),host.clone()));
                    let url=format!("{base}/tag/game_version");
                    let sender=sender.clone();let cancellation=cancellation.clone();
                    thread::spawn(move||{
                        let _scope=crate::downloads::Scope::inherit(Some(cancellation));
                        let _=sender.send(probe_target(ProbeTarget{label:crate::locale::tr("Настроенный каталог"),host:&host,url:&url}));
                    });
                }
            }
        }
    }
    drop(sender);
    let expected=pending.len();
    let results=collect_probes(receiver,pending,Duration::from_secs(60));
    cancellation.store(true,std::sync::atomic::Ordering::SeqCst);

    let mut detail = String::new();
    let failed = results.iter().filter(|r| r.dns_error.is_some() || r.https.is_err())
        .map(|r| format!("• {} — {}", r.host, r.label)).collect::<Vec<_>>();
    detail.push_str(&crate::locale::formatted("Проверено адресов: {}. Недоступно: {}.\n", &[format!("{}", results.len()), format!("{}", failed.len())], &[]));
    if failed.is_empty() { detail.push_str(crate::locale::tr("Все проверенные адреса доступны.\n\n")); }
    else { detail.push_str(&crate::locale::formatted("Проблемные адреса:\n{}\n\n", &[format!("{}", failed.join("\n"))], &[])); }
    detail.push_str(&format!("Transport: {}\n", transport_label()));
    detail.push_str(&format!("Policy: {}\n\n", protocol_policy_label()));

    let mut dns_failures = 0usize;
    let mut tcp_failures = 0usize;
    let mut https_failures = 0usize;
    let mut reset_detected = false;

    for result in &results {
        detail.push_str(&format!("{} · {}\n", result.label, result.host));
        if let Some(error) = &result.dns_error {
            dns_failures += 1;
            detail.push_str(&format!("  DNS: FAIL · {error}\n\n"));
            continue;
        }

        let ipv4 = result.addresses.iter().filter(|addr| addr.is_ipv4()).map(ToString::to_string).collect::<Vec<_>>();
        let ipv6 = result.addresses.iter().filter(|addr| addr.is_ipv6()).map(ToString::to_string).collect::<Vec<_>>();
        detail.push_str(&format!(
            "  DNS: OK · IPv4 [{}] · IPv6 [{}]\n",
            if ipv4.is_empty() { "нет".into() } else { ipv4.join(", ") },
            if ipv6.is_empty() { "нет".into() } else { ipv6.join(", ") },
        ));

        if let Some(tcp) = &result.ipv4_tcp {
            match tcp {
                Ok(()) => detail.push_str("  TCP/443 IPv4: OK\n"),
                Err(error) => {
                    tcp_failures += 1;
                    detail.push_str(&format!("  TCP/443 IPv4: FAIL · {error}\n"));
                }
            }
        } else {
            detail.push_str(crate::locale::tr("  TCP/443 IPv4: нет IPv4 адреса\n"));
        }

        if let Some(tcp) = &result.ipv6_tcp {
            match tcp {
                Ok(()) => detail.push_str("  TCP/443 IPv6: OK\n"),
                Err(error) => detail.push_str(&crate::locale::formatted("  TCP/443 IPv6: недоступен · {error}\n", &[], &[("error", format!("{}", error))])),
            }
        } else {
            detail.push_str(crate::locale::tr("  TCP/443 IPv6: адрес не выдан (это нормально, если IPv4 работает)\n"));
        }

        match &result.https {
            Ok(status) => detail.push_str(&format!("  HTTPS: OK · HTTP {status}\n\n")),
            Err(error) => {
                https_failures += 1;
                let lower = error.to_ascii_lowercase();
                if lower.contains("10054") || lower.contains("connection reset") || lower.contains("forcibly closed") || lower.contains("принудительно") {
                    reset_detected = true;
                }
                detail.push_str(&format!("  HTTPS: FAIL · {error}\n\n"));
            }
        }
    }

    let all_ok = results.len() == expected && dns_failures == 0 && https_failures == 0;
    let (title, action) = if all_ok {
        (
            crate::locale::tr("Сеть Minecraft работает").to_string(),
            crate::locale::tr("DNS, TCP/443 и HTTPS-проверки прошли. Если конкретная загрузка всё ещё падает, повтори её и открой launcher.log: проблема уже не похожа на общий доступ к Minecraft-сервисам.").to_string(),
        )
    } else if dns_failures > 0 {
        (
            crate::locale::tr("Обнаружена проблема DNS").to_string(),
            crate::locale::tr("Проверь системный DNS Windows и роутер. После изменения DNS выполни ipconfig /flushdns и повтори диагностику. Отсутствие IPv6 само по себе не считается ошибкой.").to_string(),
        )
    } else if tcp_failures > 0 {
        (
            crate::locale::tr("Не проходит TCP/443").to_string(),
            crate::locale::tr("Проверь брандмауэр, антивирус, VPN/прокси и доступ провайдера. Если используется zapret, запусти его снова после обновления списков ImLauncher.").to_string(),
        )
    } else if reset_detected {
        (
            crate::locale::tr("HTTPS-соединение принудительно сбрасывается").to_string(),
            crate::locale::tr("TCP работает, но TLS/HTTPS получает reset. Это типичный признак DPI/маршрутизации. ImLauncher использует HTTP/1.1 с проверкой сертификатов; укажи папку zapret в Настройки → Сеть / zapret, добавь Minecraft-домены и перезапусти zapret.").to_string(),
        )
    } else {
        (
            crate::locale::tr("Часть HTTPS-сервисов недоступна").to_string(),
            crate::locale::tr("Проверь VPN/прокси/антивирус и zapret. В настройках ImLauncher можно безопасно дополнить hostlist Minecraft-доменами без удаления существующих строк.").to_string(),
        )
    };

    let report = NetworkDiagnosticReport { title, detail, action, all_ok };
    let _ = fs::create_dir_all(&paths.logs);
    let mut text = String::new();
    text.push_str(&report.title);
    text.push_str("\n\n");
    text.push_str(&report.detail);
    text.push_str(crate::locale::tr("\nРекомендация:\n"));
    text.push_str(&report.action);
    text.push('\n');
    let _ = fs::write(paths.logs.join("network-diagnostic-last.txt"), text);
    report
}

fn collect_probes(receiver:std::sync::mpsc::Receiver<ProbeResult>,mut pending:Vec<(String,String)>,budget:Duration)->Vec<ProbeResult>{
    let deadline=std::time::Instant::now()+budget;let mut results=Vec::new();
    while !pending.is_empty(){
        let remaining=deadline.saturating_duration_since(std::time::Instant::now());
        match receiver.recv_timeout(remaining){
            Ok(result)=>{pending.retain(|(label,host)|*label!=result.label||*host!=result.host);results.push(result);}
            Err(_)=>break,
        }
    }
    for(label,host)in pending {
        results.push(ProbeResult{label,host,addresses:vec![],dns_error:None,ipv4_tcp:None,ipv6_tcp:None,
            https:Err(crate::locale::tr("Проверка не завершилась за отведённое время; адрес не ответил вовремя").into())});
    }
    results
}

fn probe_target(target: ProbeTarget) -> ProbeResult {
    let addresses = match (target.host, 443).to_socket_addrs() {
        Ok(iter) => {
            let mut out = Vec::new();
            for address in iter {
                if !out.contains(&address) {
                    out.push(address);
                }
                if out.len() >= 8 {
                    break;
                }
            }
            out
        }
        Err(error) => {
            return ProbeResult {
                label: crate::locale::display(target.label).into(),
                host: target.host.into(),
                addresses: Vec::new(),
                dns_error: Some(error.to_string()),
                ipv4_tcp: None,
                ipv6_tcp: None,
                https: Err(crate::locale::tr("HTTPS не запускался из-за DNS").into()),
            };
        }
    };

    let ipv4_tcp = addresses.iter().find(|address| address.is_ipv4()).map(|address| tcp_probe(*address));
    let ipv6_tcp = addresses.iter().find(|address| address.is_ipv6()).map(|address| tcp_probe(*address));
    let mut https=Err(crate::locale::tr("Проверка не выполнена").to_string());
    let mut errors=vec![];
    for route in metadata_sources(target.url) {
        match stream::bytes(&route,"ImLauncher-NetworkDoctor",&[],&[],None,2*1024*1024) {
            Ok(reply) => {
                let status=reply.status;
                if (200..300).contains(&status)||(matches!(status,400|404|405)&&url::Url::parse(&route).is_ok_and(|u|u.path()=="/")) {
                    https=Ok(if route==target.url{status.to_string()}else{crate::locale::formatted("{status} · резерв: {route} (основной адрес не ответил)", &[], &[("status", format!("{}", status)), ("route", format!("{}", route))])});break;
                }
                errors.push(format!("HTTP {status} · {route}"));
            }
            Err(error)=>errors.push(error),
        }
    }
    if https.is_err(){https=Err(errors.join(" | "));}

    ProbeResult {
        label: crate::locale::display(target.label).into(),
        host: target.host.into(),
        addresses,
        dns_error: None,
        ipv4_tcp,
        ipv6_tcp,
        https,
    }
}

fn tcp_probe(address: SocketAddr) -> Result<(), String> {
    TcpStream::connect_timeout(&address, Duration::from_secs(4))
        .map(|stream| {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        })
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goal_network_diagnostic_keeps_results_and_marks_unanswered_hosts(){
        let(sender,receiver)=std::sync::mpsc::channel();
        sender.send(ProbeResult{label:"Доступный".into(),host:"ok.test".into(),addresses:vec![],dns_error:None,ipv4_tcp:None,ipv6_tcp:None,https:Ok("200".into())}).unwrap();
        let start=std::time::Instant::now();
        let rows=collect_probes(receiver,vec![("Доступный".into(),"ok.test".into()),("Ожидающий".into(),"slow.test".into())],Duration::from_millis(20));
        assert!(start.elapsed()<Duration::from_secs(1));assert_eq!(rows.len(),2);
        assert!(rows.iter().find(|row|row.host=="ok.test").unwrap().https.is_ok());
        assert!(rows.iter().find(|row|row.host=="slow.test").unwrap().https.as_ref().unwrap_err().contains("не завершилась"));
    }

    #[test]
    fn backend_label_is_not_empty() {
        assert!(!tls_backend_label().is_empty());
        assert!(!transport_label().is_empty());
    }
}
