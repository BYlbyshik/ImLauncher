pub mod sync;
pub mod world_share;
pub mod social;
pub mod multiserver;
pub mod cosmetics;
pub mod pack_actions;
pub mod exchange;
pub mod inbox;
pub mod outbox;

use std::{
    collections::HashMap,
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

const PROTOCOL_MAGIC: &str = "IMLINK/1";
const MAX_PACKET: usize = 4096;
const PEER_TTL: Duration = Duration::from_secs(45);

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Presence {
    pub social_revision: u32,
    pub social_addresses: Vec<String>,
    pub nickname: String,
    pub minecraft_version: String,
    pub loader: String,
    pub loader_version: String,
    pub pack_id: String,
    pub pack_hash: String,
    pub playing: bool,
    pub joinable: bool,
    pub game_port: Option<u16>,
    pub server_address: Option<String>,
    pub world_name: Option<String>,
    pub mod_count: u32,
    pub sync_port: Option<u16>,
    pub exchange_port: Option<u16>,
    pub pack_duplex: bool,
    pub world_port: Option<u16>,
    pub social_port: Option<u16>,
    pub multiserver_port: Option<u16>,
    pub cosmetics_port: Option<u16>,
    pub profile_id: String,
    pub cosmetics_revision: u64,
    pub cosmetics_hash: String,
    pub multi_servers: Vec<multiserver::MultiServerAdvert>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WirePresence {
    magic: String,
    sent_at: u64,
    presence: Presence,
}

#[derive(Debug, Clone)]
pub struct Peer {
    pub address: SocketAddr,
    pub presence: Presence,
    pub last_seen: Instant,
}

#[derive(Debug, Clone, Default)]
pub struct PeerStore {
    inner: Arc<Mutex<HashMap<IpAddr, Peer>>>,
    local_identity: Arc<Mutex<String>>,
    verified:Arc<Mutex<HashMap<IpAddr,Instant>>>,
}

impl PeerStore {
    pub fn with_identity(id: String) -> Self { Self { local_identity: Arc::new(Mutex::new(id)), ..Default::default() } }
    pub fn snapshot(&self) -> Vec<Peer> {
        self.live_peers(false)
    }

    /// Only TCP responses, never a UDP advertisement, may migrate a saved contact.
    pub fn verified_snapshot(&self) -> Vec<Peer> {
        self.live_peers(true)
    }

    fn live_peers(&self, verified_only: bool) -> Vec<Peer> {
        let mut guard = self.inner.lock().expect("imlink peers lock");
        guard.retain(|_, peer| peer.last_seen.elapsed() <= PEER_TTL);
        let mut verified = self.verified.lock().expect("verified routes");
        verified.retain(|ip, _| guard.contains_key(ip));
        let mut peers: Vec<_> = guard.values()
            .filter(|p| !verified_only || verified.contains_key(&p.address.ip()))
            .cloned().collect();
        peers.sort_by(|a,b| verified.get(&b.address.ip()).cmp(&verified.get(&a.address.ip())).then_with(||b.last_seen.cmp(&a.last_seen)));
        let mut identities = std::collections::HashSet::new();
        peers.retain(|p| p.presence.profile_id.is_empty() || identities.insert(p.presence.profile_id.clone()));
        peers.sort_by(|a, b| a.presence.nickname.to_lowercase().cmp(&b.presence.nickname.to_lowercase()));
        peers
    }

    pub fn upsert_direct(&self, ip: IpAddr, presence: Presence) {
        self.insert(Peer { address: SocketAddr::new(ip, 0), presence, last_seen: Instant::now() }, true);
    }

    pub fn resolve_contact(&self, ip: IpAddr, expected: &str, nickname: &str) -> io::Result<(SocketAddr, Presence)> {
        let preferred = self.inner.lock().ok().and_then(|peers| peers.get(&ip)
            .filter(|p| expected.is_empty() || p.presence.profile_id == expected)
            .and_then(|p| p.presence.social_port)).unwrap_or(social::DEFAULT_SOCIAL_PORT);
        let (endpoint, mut presence) = social::find_peer(self.route_candidates(ip, preferred, expected), expected, nickname)?;
        // The contacted port is authoritative even behind a local port mapping.
        presence.social_port = Some(endpoint.port());
        self.upsert_direct(endpoint.ip(), presence.clone());
        Ok((endpoint, presence))
    }

    pub fn route_candidates(&self, ip: IpAddr, port: u16, expected: &str) -> Vec<SocketAddr> {
        if !is_private_or_local(ip) { return Vec::new(); }
        let mut routes = vec![SocketAddr::new(ip, port)];
        // Without a known identity only the supplied IP can receive a request.
        if !expected.is_empty() {
            if let Ok(peers) = self.inner.lock() {
                let mut aliases = Vec::new();
                for peer in peers.values().filter(|p| p.presence.profile_id == expected && p.last_seen.elapsed() <= PEER_TTL) {
                    let service = peer.presence.social_port.unwrap_or(port);
                    routes.push(SocketAddr::new(peer.address.ip(), service));
                    for alias in &peer.presence.social_addresses {
                        if let Ok(alias) = alias.parse::<IpAddr>() {
                            if is_private_or_local(alias) && !alias.is_loopback() { aliases.push(SocketAddr::new(alias, service)); }
                        }
                    }
                }
                routes.extend(aliases);
            }
            if let Ok(verified) = self.verified.lock() {
                routes.sort_by(|a,b| verified.get(&b.ip()).cmp(&verified.get(&a.ip())));
            }
        }
        for offset in 0..=8 {
            routes.push(SocketAddr::new(ip, social::DEFAULT_SOCIAL_PORT + offset * 16));
        }
        let mut unique = std::collections::HashSet::new();
        routes.retain(|a| a.port() != 0 && unique.insert(*a));
        routes.truncate(20);
        routes
    }

    pub fn identity_for_address(&self, ip: IpAddr) -> String {
        // VPN peers often advertise identical 192.168.x.y aliases. An alias
        // alone cannot establish the owner of a manually entered address.
        self.inner.lock().ok().and_then(|peers| peers.get(&ip)
            .filter(|p| p.last_seen.elapsed() <= PEER_TTL)
            .map(|p| p.presence.profile_id.clone())).unwrap_or_default()
    }

    pub(super) fn upsert(&self, peer: Peer) { self.insert(peer, false); }

    fn insert(&self, peer: Peer, direct: bool) {
        if !peer.presence.profile_id.is_empty() && self.local_identity.lock().map(|id|*id == peer.presence.profile_id).unwrap_or(false) { return; }
        let ip = peer.address.ip();
        if !is_private_or_local(ip) { return; }
        let mut peers = self.inner.lock().expect("imlink peers lock");
        let mut verified = self.verified.lock().expect("verified routes");
        if direct {
            verified.insert(ip, peer.last_seen);
        } else {
            if verified.get(&ip).is_some_and(|at| at.elapsed() <= PEER_TTL) { return; }
            verified.remove(&ip);
        }
        peers.insert(ip, peer);
    }
}

pub fn start_listener(port: u16, store: PeerStore, enabled: Arc<AtomicBool>) -> io::Result<thread::JoinHandle<()>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port))?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    socket.set_broadcast(true)?;
    Ok(thread::spawn(move || {
        let mut buf = [0u8; MAX_PACKET];
        loop {
            match socket.recv_from(&mut buf) {
                Ok((len, from)) => {
                    if !enabled.load(Ordering::Relaxed) { continue; }
                    if len == 0 || len >= MAX_PACKET || !is_private_or_local(from.ip()) {
                        continue;
                    }
                    let Ok(packet) = serde_json::from_slice::<WirePresence>(&buf[..len]) else { continue; };
                    if packet.magic != PROTOCOL_MAGIC || !valid_presence(&packet.presence) {
                        continue;
                    }
                    store.upsert(Peer { address: from, presence: packet.presence, last_seen: Instant::now() });
                }
                Err(err) if matches!(err.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => continue,
                Err(_) => thread::sleep(Duration::from_millis(500)),
            }
        }
    }))
}

pub fn start_announcer(port: u16, presence: Arc<Mutex<Presence>>, enabled: Arc<AtomicBool>) -> io::Result<thread::JoinHandle<()>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_broadcast(true)?;
    Ok(thread::spawn(move || {
        let target = SocketAddr::from((Ipv4Addr::BROADCAST, port));
        loop {
            if !enabled.load(Ordering::Relaxed) { thread::sleep(Duration::from_secs(2)); continue; }
            let snapshot = presence.lock().expect("imlink presence lock").clone();
            let packet = WirePresence {
                magic: PROTOCOL_MAGIC.into(),
                sent_at: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
                presence: snapshot,
            };
            if let Ok(bytes) = serde_json::to_vec(&packet) {
                if bytes.len() < MAX_PACKET {
                    let _ = socket.send_to(&bytes, target);
                }
            }
            thread::sleep(Duration::from_secs(3));
        }
    }))
}

pub fn safe_join_address(peer: &Peer) -> Option<String> {
    if !peer.presence.joinable { return None; }
    if let Some(server) = peer.presence.server_address.as_deref() {
        if let Ok(address)=server.parse::<SocketAddr>() {
            if address.ip().is_loopback() { return Some(SocketAddr::new(peer.address.ip(),address.port()).to_string()); }
        }
        let lower=server.to_ascii_lowercase();
        if lower=="localhost" || lower.starts_with("localhost:") {
            let port=lower.split_once(':').and_then(|(_,p)|p.parse::<u16>().ok()).unwrap_or(25565);
            return Some(SocketAddr::new(peer.address.ip(),port).to_string());
        }
        if is_safe_server_address(server) { return Some(server.to_string()); }
    }
    let port = peer.presence.game_port?;
    if port == 0 { return None; }
    Some(SocketAddr::new(peer.address.ip(),port).to_string())
}

pub fn sanitize_pack_path(raw: &str) -> Option<String> {
    let value = raw.replace('\\', "/");
    if value.is_empty() || value.len() > 512 || value.contains(':') || value.chars().any(|c| c.is_control())
        || std::path::Path::new(&value).components().any(|c| !matches!(c, std::path::Component::Normal(_))) { return None; }
    let lower = value.to_ascii_lowercase();
    if [".exe", ".dll", ".bat", ".cmd", ".ps1", ".scr", ".msi"].iter().any(|suffix| lower.ends_with(suffix)) { return None; }
    if !["mods/", "config/", "defaultconfigs/", "resourcepacks/", "shaderpacks/", "kubejs/", "scripts/"].iter().any(|prefix| lower.starts_with(prefix)) { return None; }
    Some(value)
}

fn valid_presence(p: &Presence) -> bool {
    p.social_addresses.len()<=8&&p.social_addresses.iter().all(|s|s.parse::<IpAddr>().is_ok_and(is_private_or_local))&&p.nickname.len() <= 48
        && p.minecraft_version.len() <= 32
        && p.loader.len() <= 24
        && p.loader_version.len() <= 48
        && p.pack_id.len() <= 128
        && p.pack_hash.len() <= 128
        && p.profile_id.len() <= 64
        && (p.cosmetics_hash.is_empty() || (p.cosmetics_hash.len() == 64 && p.cosmetics_hash.chars().all(|c| c.is_ascii_hexdigit())))
        && p.server_address.as_ref().is_none_or(|v| v.len() <= 255)
        && p.world_name.as_ref().is_none_or(|v| v.len() <= 96)
        && p.multi_servers.len() <= 3
        && p.multi_servers.iter().all(|server| {
            server.id.len() <= 64
                && server.name.len() <= 128
                && server.instance_name.len() <= 128
                && server.minecraft.len() <= 32
                && server.loader.len() <= 32
                && server.loader_version.len() <= 64
                && server.last_host.len() <= 48
                && (server.state_hash.is_empty() || (server.state_hash.len() == 64 && server.state_hash.chars().all(|c| c.is_ascii_hexdigit())))
                && (server.server_mod_hash.is_empty() || (server.server_mod_hash.len() == 64 && server.server_mod_hash.chars().all(|c| c.is_ascii_hexdigit())))
        })
}

fn is_safe_server_address(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 255
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
}

pub(crate) fn is_private_or_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                // Explicit overlay ranges used by Hamachi and Radmin VPN.
                || matches!(octets[0],25|26)
                // RFC 6598 shared address space. This is commonly used by
                // private overlay/mesh LANs and still is not public Internet.
                || (octets[0] == 100 && (64..=127).contains(&octets[1]))
        }
        IpAddr::V6(v6) => v6.to_ipv4_mapped().is_some_and(|v|is_private_or_local(IpAddr::V4(v))) || v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_unsafe_pack_paths() {
        assert!(sanitize_pack_path("mods/sodium.jar").is_some());
        assert!(sanitize_pack_path("../evil.jar").is_none());
        assert!(sanitize_pack_path("mods/evil.dll").is_none());
        assert!(sanitize_pack_path("C:/Windows/file.jar").is_none());
    }
    #[test]
    fn udp_alias_cannot_replace_the_owner_or_inherit_verification() {
        let store = PeerStore::default();
        let ip: IpAddr = "192.168.1.7".parse().unwrap();
        let bob = Presence { profile_id: "bob".into(), social_addresses: vec![ip.to_string()], ..Default::default() };
        store.upsert(Peer { address: "100.80.1.2:48888".parse().unwrap(), presence: bob.clone(), last_seen: Instant::now() });
        assert!(store.identity_for_address(ip).is_empty());
        assert!(store.verified_snapshot().is_empty());
        store.upsert_direct(ip, Presence { profile_id: "alice".into(), ..Default::default() });
        store.upsert(Peer { address: SocketAddr::new(ip, 48888), presence: bob, last_seen: Instant::now() });
        assert_eq!(store.identity_for_address(ip), "alice");
        assert_eq!(store.verified_snapshot()[0].presence.profile_id, "alice");
        assert!(store.route_candidates(ip, 48891, "").iter().all(|route| route.ip() == ip));
    }

    #[test]fn udp_announcements_do_not_replace_a_verified_route_or_duplicate_a_person(){
        let store=PeerStore::default();let p=Presence{nickname:"Bob".into(),profile_id:uuid::Uuid::new_v4().to_string(),social_port:Some(48891),social_addresses:vec!["100.90.80.70".into(),"26.1.2.3".into()],..Default::default()};
        store.upsert_direct("100.90.80.70".parse().unwrap(),p.clone());store.upsert(Peer{address:"26.1.2.3:48888".parse().unwrap(),presence:p.clone(),last_seen:Instant::now()});let peers=store.snapshot();assert_eq!(peers.len(),1);assert_eq!(peers[0].address.ip().to_string(),"100.90.80.70");let routes=store.route_candidates("26.1.2.3".parse().unwrap(),48891,&p.profile_id);assert_eq!(routes[0].ip().to_string(),"100.90.80.70");assert!(routes.iter().any(|a|a.ip().to_string()=="26.1.2.3"));
    }
}

pub fn start_log_bridge(
    game_dir: std::path::PathBuf,
    presence: Arc<Mutex<Presence>>,
    game_running: Arc<AtomicBool>,
    show_playing: bool,
    advertise_session: bool,
    sharing_allowed: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let log = game_dir.join("logs").join("latest.log");
        let mut last_stamp = std::fs::metadata(&log).ok().map(|m|(m.len(),m.modified().ok()));
        while game_running.load(Ordering::Relaxed) {
            if let Ok(meta) = std::fs::metadata(&log) {
                let stamp = (meta.len(), meta.modified().ok());
                if Some(stamp) != last_stamp && meta.len() <= 16 * 1024 * 1024 {
                    last_stamp = Some(stamp);
                    if let Ok(text) = std::fs::read_to_string(&log) {
                        let mut start = text.len().saturating_sub(256 * 1024);
                        while !text.is_char_boundary(start) { start += 1; }
                        let tail = &text[start..];
                        let mut guard = presence.lock().expect("imlink presence lock");
                        guard.playing = show_playing;
                        if advertise_session {
                            if let Some(port) = find_lan_port(tail) {
                                guard.game_port = Some(port);
                                guard.server_address = None;
                                guard.joinable = true;
                                sharing_allowed.store(true, Ordering::Relaxed);
                            } else if let Some(server) = find_multiplayer_server(tail) {
                                guard.server_address = Some(server);
                                guard.game_port = None;
                                guard.joinable = true;
                                sharing_allowed.store(true, Ordering::Relaxed);
                            } else {
                                guard.joinable=false;guard.game_port=None;guard.server_address=None;
                                if !pack_actions::manual_sharing(){sharing_allowed.store(false,Ordering::Relaxed);}
                            }
                        }
                    }
                }
            }
            thread::sleep(Duration::from_secs(2));
        }
        if !pack_actions::manual_sharing() { sharing_allowed.store(false, Ordering::Relaxed); }
        if let Ok(mut guard) = presence.lock() {
            guard.playing = false;
            guard.joinable = false;
            guard.game_port = None;
            guard.server_address = None;
            guard.world_name = None;
        }
    })
}

fn find_lan_port(text: &str) -> Option<u16> {
    for line in text.lines().rev().take(400) {
        if line.contains("Stopping singleplayer server") || line.contains("Stopping server") || line.contains("Disconnected") || line.contains("Disconnecting from") { return None; }
        for marker in ["Local game hosted on port ", "Started serving on "] {
            if let Some(pos) = line.find(marker) {
                let digits: String = line[pos + marker.len()..].chars().take_while(|c| c.is_ascii_digit()).collect();
                if let Ok(port) = digits.parse::<u16>() {
                    if port > 0 { return Some(port); }
                }
            }
        }
    }
    None
}

fn find_multiplayer_server(text: &str) -> Option<String> {
    for line in text.lines().rev().take(400) {
        if line.contains("Stopping singleplayer server") || line.contains("Stopping server") || line.contains("Disconnected") || line.contains("Disconnecting from") { return None; }
        for marker in ["Connecting to ", "Connecting to server "] {
            if let Some(pos) = line.find(marker) {
                let value = line[pos + marker.len()..]
                    .trim()
                    .trim_end_matches(|c: char| c == ',' || c == '.')
                    .split_whitespace()
                    .next()
                    .unwrap_or("");
                if is_safe_server_address(value) { return Some(value.to_string()); }
            }
        }
    }
    None
}
