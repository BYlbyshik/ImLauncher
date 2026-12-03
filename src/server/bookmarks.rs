//! Lossless bounded editing of Minecraft's Java NBT servers.dat.
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};
const LIMIT: usize = 16 * 1024 * 1024;
fn u16_at(b: &[u8], p: &mut usize) -> Result<usize, String> {
    let s = b.get(*p..*p + 2).ok_or(crate::locale::tr("NBT обрезан"))?;
    *p += 2;
    Ok(u16::from_be_bytes([s[0], s[1]]) as usize)
}
fn count(b: &[u8], p: &mut usize) -> Result<usize, String> {
    let s = b.get(*p..*p + 4).ok_or(crate::locale::tr("NBT обрезан"))?;
    *p += 4;
    let n = i32::from_be_bytes(s.try_into().unwrap());
    if n < 0 || n as usize > LIMIT {
        return Err(crate::locale::tr("Некорректная длина NBT").into());
    }
    Ok(n as usize)
}
fn string(b: &[u8], p: &mut usize) -> Result<String, String> {
    let n = u16_at(b, p)?;
    let s = b.get(*p..*p + n).ok_or(crate::locale::tr("NBT обрезан"))?;
    *p += n;
    Ok(String::from_utf8_lossy(s).into())
}
fn skip(b: &[u8], p: &mut usize, kind: u8, depth: u32) -> Result<(), String> {
    if depth > 64 {
        return Err(crate::locale::tr("Слишком глубокий NBT").into());
    }
    let size = match kind {
        0 => 0,
        1 => 1,
        2 => 2,
        3 | 5 => 4,
        4 | 6 => 8,
        7 => count(b, p)?,
        8 => u16_at(b, p)?,
        9 => {
            let t = *b.get(*p).ok_or(crate::locale::tr("NBT обрезан"))?;
            *p += 1;
            let n = count(b, p)?;
            if t == 0 && n > 0 {
                return Err(crate::locale::tr("Пустой тип списка NBT").into());
            }
            for _ in 0..n {
                skip(b, p, t, depth + 1)?;
            }
            0
        }
        10 => {
            loop {
                let t = *b.get(*p).ok_or(crate::locale::tr("NBT обрезан"))?;
                *p += 1;
                if t == 0 {
                    break;
                }
                string(b, p)?;
                skip(b, p, t, depth + 1)?;
            }
            0
        }
        11 => count(b, p)?.checked_mul(4).ok_or("NBT overflow")?,
        12 => count(b, p)?.checked_mul(8).ok_or("NBT overflow")?,
        _ => return Err(crate::locale::tr("Неизвестный тип NBT").into()),
    };
    *p = p.checked_add(size).ok_or("NBT overflow")?;
    if *p > b.len() {
        return Err(crate::locale::tr("NBT обрезан").into());
    }
    Ok(())
}
fn modified_utf8(value: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for unit in value.encode_utf16() {
        if (1..=127).contains(&unit) {
            out.push(unit as u8);
        } else if unit <= 0x7ff {
            out.extend([0xc0 | ((unit >> 6) as u8), 0x80 | ((unit & 63) as u8)]);
        } else {
            out.extend([
                0xe0 | ((unit >> 12) as u8),
                0x80 | (((unit >> 6) & 63) as u8),
                0x80 | ((unit & 63) as u8),
            ]);
        }
    }
    out
}
fn tag_string(out: &mut Vec<u8>, name: &str, value: &str) {
    let name = modified_utf8(name);
    let value = modified_utf8(value);
    out.push(8);
    out.extend((name.len() as u16).to_be_bytes());
    out.extend(name);
    out.extend((value.len() as u16).to_be_bytes());
    out.extend(value);
}

fn entry(name: &str, address: &str) -> Vec<u8> {
    let mut out = Vec::new();
    tag_string(&mut out, "name", name);
    tag_string(&mut out, "ip", address);
    out.push(0);
    out
}
fn ip_of(bytes: &[u8]) -> Result<String, String> {
    let mut p = 0;
    while p < bytes.len() {
        let kind = bytes[p];
        p += 1;
        if kind == 0 {
            break;
        }
        let name = string(bytes, &mut p)?;
        if name == "ip" && kind == 8 {
            return string(bytes, &mut p);
        }
        skip(bytes, &mut p, kind, 0)?;
    }
    Ok(String::new())
}
pub fn merge(bytes: &[u8], name: &str, address: &str) -> Result<Vec<u8>, String> {
    if bytes.first() != Some(&10) {
        return Err(crate::locale::tr("servers.dat имеет неизвестный формат; исходник сохранён").into());
    }
    let mut p = 1;
    string(bytes, &mut p)?;
    let mut out = bytes[..p].to_vec();
    let mut found = false;
    loop {
        let start = p;
        let kind = *bytes.get(p).ok_or(crate::locale::tr("NBT обрезан"))?;
        p += 1;
        if kind == 0 {
            break;
        }
        let key = string(bytes, &mut p)?;
        if key == "servers" && kind == 9 {
            if found {
                return Err(crate::locale::tr("Повторный список servers").into());
            }
            found = true;
            let t = *bytes.get(p).ok_or(crate::locale::tr("NBT обрезан"))?;
            p += 1;
            let n = count(bytes, &mut p)?;
            if t != 10 && !(t == 0 && n == 0) {
                return Err(crate::locale::tr("Некорректный список servers").into());
            }
            let mut entries = Vec::new();
            let mut exists = false;
            for _ in 0..n {
                let begin = p;
                skip(bytes, &mut p, 10, 0)?;
                let raw = &bytes[begin..p];
                if ip_of(raw)?.eq_ignore_ascii_case(address) {
                    exists = true;
                }
                entries.push(raw.to_vec());
            }
            if !exists {
                entries.push(entry(name, address));
            }
            out.extend([9, 0, 7]);
            out.extend(b"servers");
            out.push(10);
            out.extend((entries.len() as i32).to_be_bytes());
            for e in entries {
                out.extend(e);
            }
        } else {
            skip(bytes, &mut p, kind, 0)?;
            out.extend(&bytes[start..p]);
        }
    }
    if p != bytes.len() {
        return Err(crate::locale::tr("Лишние данные в NBT; файл не изменён").into());
    }
    if !found {
        out.extend([9, 0, 7]);
        out.extend(b"servers");
        out.push(10);
        out.extend(1i32.to_be_bytes());
        out.extend(entry(name, address));
    }
    out.push(0);
    Ok(out)
}
pub fn upsert(game_dir: &Path, name: &str, address: &str) -> Result<(), String> {
    let path = game_dir.join("servers.dat");
    let old = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![10, 0, 0, 0],
        Err(e) => return Err(e.to_string()),
    };
    if old.len() > LIMIT {
        return Err(crate::locale::tr("servers.dat больше 16 МБ").into());
    }
    let gz = old.starts_with(&[31, 139]);
    let bytes = if gz {
        let mut b = Vec::new();
        flate2::read::GzDecoder::new(old.as_slice())
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut b)
            .map_err(|e| e.to_string())?;
        if b.len() > LIMIT {
            return Err(crate::locale::tr("NBT больше 16 МБ").into());
        }
        b
    } else {
        old.clone()
    };
    let merged = merge(&bytes, &name.chars().take(120).collect::<String>(), address)?;
    let encoded = if gz {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&merged).map_err(|e| e.to_string())?;
        gz.finish().map_err(|e| e.to_string())?
    } else {
        merged
    };
    if path.exists() && !game_dir.join("servers.before-imlauncher.dat").exists() {
        crate::core::files::atomic_write(&game_dir.join("servers.before-imlauncher.dat"), &old)
            .map_err(|e| e.to_string())?;
    }
    crate::core::files::atomic_write(&path, &encoded).map_err(|e| e.to_string())
}
pub fn normalize_address(raw: &str) -> Result<String, String> {
    let value = raw.trim();
    if value.is_empty()
        || value.len() > 255
        || value
            .chars()
            .any(|c| c.is_whitespace() || "/\\\0\r\n".contains(c))
    {
        return Err(crate::locale::tr("Укажи адрес host:port, например play.example.org:25565").into());
    }
    if value.parse::<std::net::SocketAddr>().is_ok() {
        return Ok(value.into());
    }
    if value.parse::<std::net::IpAddr>().is_ok() {
        return Ok(if value.contains(':') {
            format!("[{value}]:25565")
        } else {
            format!("{value}:25565")
        });
    }
    let (host, port) = value
        .rsplit_once(':')
        .map(|(h, p)| (h, p.parse::<u16>().ok()))
        .unwrap_or((value, Some(25565)));
    if host.is_empty()
        || !host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
        || port.is_none_or(|p| p == 0)
    {
        return Err(crate::locale::tr("Некорректный адрес или порт сервера").into());
    }
    Ok(format!("{host}:{}", port.unwrap()))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adds_without_erasing_unknown_tags_and_is_idempotent() {
        let mut root = vec![10, 0, 0];
        tag_string(&mut root, "other", "preserved");
        root.push(0);
        let a = merge(&root, "Друг", "example.org:25565").unwrap();
        assert!(a.windows(9).any(|w| w == b"preserved"));
        assert_eq!(merge(&a, "Друг", "example.org:25565").unwrap(), a);
        let b = merge(&a, "Local", "127.0.0.1:25566").unwrap();
        assert!(b.windows(17).any(|w| w == b"example.org:25565"));
        assert!(b.windows(15).any(|w| w == b"127.0.0.1:25566"));
        assert!(b.len() > a.len());
        assert!(merge(&[10, 0], "x", "y").is_err());
    }
    #[test]
    fn validates_server_addresses() {
        assert_eq!(
            normalize_address("play.example.org").unwrap(),
            "play.example.org:25565"
        );
        assert_eq!(normalize_address("::1").unwrap(), "[::1]:25565");
        assert!(normalize_address("https://example.org").is_err());
        assert!(normalize_address("bad:0").is_err());
    }
}

#[cfg(test)]
mod unicode_tests {
    #[test]
    fn emoji_names_use_java_modified_utf8() {
        let value = super::modified_utf8("🚀");
        assert_eq!(value, vec![0xed, 0xa0, 0xbd, 0xed, 0xba, 0x80]);
    }
}
