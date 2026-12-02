//! Read the local target/working directory from MS-SHLLINK, without COM,
//! executing shortcuts, following UNC shares, or inspecting command arguments.
use std::{
    fs,
    io::Read,
    path::PathBuf,
};
fn u16_at(b: &[u8], p: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        b.get(p..p.checked_add(2)?)?.try_into().ok()?,
    ))
}
fn u32_at(b: &[u8], p: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(p..p.checked_add(4)?)?.try_into().ok()?,
    ))
}
fn wide_z(b: &[u8], offset: usize) -> Option<String> {
    let b = b.get(offset..)?;
    let mut out = Vec::new();
    for pair in b.chunks_exact(2).take(32768) {
        let n = u16::from_le_bytes([pair[0], pair[1]]);
        if n == 0 {
            return String::from_utf16(&out).ok();
        }
        out.push(n)
    }
    None
}
fn ansi_z(b: &[u8], offset: usize) -> Option<String> {
    let b = b.get(offset..)?;
    let end = b.iter().take(32768).position(|n| *n == 0)?;
    std::str::from_utf8(&b[..end]).ok().map(str::to_string)
}
fn local(s: &str) -> Option<PathBuf> {
    let s = s.trim_matches('"');
    if s.len() < 3
        || !s.as_bytes()[0].is_ascii_alphabetic()
        || s.as_bytes()[1] != b':'
        || !matches!(s.as_bytes()[2], b'\\' | b'/')
    {
        return None;
    }
    Some(PathBuf::from(s))
}
pub fn directories(bytes: &[u8]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    const CLSID: [u8; 16] = [1, 20, 2, 0, 0, 0, 0, 0, 192, 0, 0, 0, 0, 0, 0, 70];
    if u32_at(bytes, 0) != Some(0x4c) || bytes.get(4..20) != Some(&CLSID) {
        return out;
    }
    let Some(flags) = u32_at(bytes, 20) else {
        return out;
    };
    let mut cursor = 0x4cusize;
    if flags & 1 != 0 {
        let Some(len) = u16_at(bytes, cursor) else {
            return out;
        };
        cursor = match cursor.checked_add(2 + len as usize) {
            Some(n) => n,
            None => return out,
        };
    }
    if flags & 2 != 0 {
        let Some(len) = u32_at(bytes, cursor).map(|n| n as usize) else {
            return out;
        };
        if len < 0x1c {
            return out;
        }
        let Some(end) = cursor.checked_add(len) else {
            return out;
        };
        let Some(info) = bytes.get(cursor..end) else {
            return out;
        };
        let header = u32_at(info, 4).unwrap_or(0);
        let target = if header >= 0x24 {
            u32_at(info, 0x1c)
                .filter(|n| *n >= header)
                .and_then(|n| wide_z(info, n as usize))
        } else {
            None
        }
        .or_else(|| {
            u32_at(info, 0x10)
                .filter(|n| *n >= header)
                .and_then(|n| ansi_z(info, n as usize))
        });
        if let Some(target) = target.and_then(|s| local(&s)) {
            if let Some(parent) = target.parent() {
                out.push(parent.into())
            }
        }
        cursor = end;
    }
    for bit in [2, 3, 4, 5, 6] {
        if flags & (1 << bit) != 0 {
            let Some(count) = u16_at(bytes, cursor).map(|n| n as usize) else {
                return out;
            };
            cursor += 2;
            let wide = flags & 0x80 != 0;
            let size = if wide { count * 2 } else { count };
            let Some(end) = cursor.checked_add(size) else {
                return out;
            };
            let Some(raw) = bytes.get(cursor..end) else {
                return out;
            };
            cursor = end;
            if bit == 4 {
                let text = if wide {
                    String::from_utf16(
                        &raw.chunks_exact(2)
                            .map(|p| u16::from_le_bytes([p[0], p[1]]))
                            .collect::<Vec<_>>(),
                    )
                    .ok()
                } else {
                    std::str::from_utf8(raw).ok().map(str::to_string)
                };
                if let Some(path) = text.and_then(|s| local(&s)) {
                    out.push(path)
                }
            }
        }
    }
    out
}
pub fn search(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut files = 0;
    for root in roots {
        for entry in walkdir::WalkDir::new(root)
            .max_depth(3)
            .follow_links(false)
            .into_iter()
            .filter_map(Result::ok)
            .take(4096)
        {
            if files >= 128 {
                return out;
            }
            if !entry.file_type().is_file()
                || !entry
                    .path()
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("lnk"))
            {
                continue;
            }
            files += 1;
            let Ok(file) = fs::File::open(entry.path()) else {
                continue;
            };
            if file.metadata().is_err() || file.metadata().is_ok_and(|m| m.len() > 1024 * 1024) {
                continue;
            }
            let mut bytes = Vec::new();
            if file.take(1024 * 1024).read_to_end(&mut bytes).is_ok() {
                out.extend(directories(&bytes));
            }
        }
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_unicode_working_directory_and_rejects_network_targets() {
        let mut b = vec![0u8; 0x4c];
        b[..4].copy_from_slice(&0x4cu32.to_le_bytes());
        b[4..20].copy_from_slice(&[1, 20, 2, 0, 0, 0, 0, 0, 192, 0, 0, 0, 0, 0, 0, 70]);
        b[20..24].copy_from_slice(&0x90u32.to_le_bytes());
        let s = r"D:\Игры\Portable";
        let words = s.encode_utf16().collect::<Vec<_>>();
        b.extend_from_slice(&(words.len() as u16).to_le_bytes());
        for n in words {
            b.extend_from_slice(&n.to_le_bytes())
        }
        assert_eq!(directories(&b), vec![PathBuf::from(s)]);
        assert!(local(r"\\server\share\launcher.exe").is_none());
        for n in 0..b.len() {
            let _ = directories(&b[..n]);
        }
    }
}
