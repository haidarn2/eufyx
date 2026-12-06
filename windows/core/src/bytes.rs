//! Small byte helpers used by the wire code (Kotlin `Bytes.kt`). Little-endian unless the name says BE.

#[inline]
pub(crate) fn u16le(b: &[u8], at: usize) -> u32 { u16::from_le_bytes([b[at], b[at + 1]]) as u32 }
#[inline]
pub(crate) fn u16be(b: &[u8], at: usize) -> u32 { u16::from_be_bytes([b[at], b[at + 1]]) as u32 }
#[inline]
pub(crate) fn i16le(b: &[u8], at: usize) -> i32 { i16::from_le_bytes([b[at], b[at + 1]]) as i32 }
#[inline]
pub(crate) fn u32le(b: &[u8], at: usize) -> u32 { u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) }
#[inline]
pub(crate) fn i32le(b: &[u8], at: usize) -> i32 { u32le(b, at) as i32 }
#[inline]
pub(crate) fn u32be(b: &[u8], at: usize) -> u32 { u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) }

/// Unsigned little-endian integer of `width` bytes (≤ 7).
#[inline]
pub(crate) fn ule_n(b: &[u8], at: usize, width: usize) -> i64 {
    let mut v = 0i64;
    for i in (0..width).rev() { v = (v << 8) | b[at + i] as i64; }
    v
}

const HEX: &[u8; 16] = b"0123456789abcdef";

pub(crate) fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for &x in b { s.push(HEX[(x >> 4) as usize] as char); s.push(HEX[(x & 15) as usize] as char); }
    s
}

pub(crate) fn unhex(s: &str) -> Vec<u8> {
    let s = s.trim();
    let owned;
    let s = if s.len() % 2 == 1 { owned = format!("0{s}"); owned.as_str() } else { s };
    let d = |c: u8| -> u8 { (c as char).to_digit(16).unwrap_or(0) as u8 };
    s.as_bytes().chunks(2).map(|p| (d(p[0]) << 4) | d(p[1])).collect()
}

/// Text up to the first NUL (UTF-8, lossy).
pub(crate) fn c_string(b: &[u8]) -> String {
    let end = b.iter().position(|&x| x == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

/// Mask a secret for logs: never print tokens/keys.
pub fn mask(s: Option<&str>) -> String {
    match s { None | Some("") => "∅".into(), Some(s) => format!("***({})", s.chars().count()) }
}

/// The last 4 characters (serials in logs).
pub(crate) fn tail4(s: &str) -> &str { let n = s.len(); if n > 4 { &s[n - 4..] } else { s } }

/// Base64 the way Node's `Buffer.from(s, "base64")` reads it: either alphabet, padding optional, junk skipped.
pub(crate) fn base64_lenient(s: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let mut out = String::with_capacity(s.len() + 3);
    for c in s.chars() {
        match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '+' | '/' => out.push(c),
            '-' => out.push('+'),
            '_' => out.push('/'),
            '=' => break,
            _ => {}
        }
    }
    while out.len() % 4 != 0 {
        if out.len() % 4 == 1 { out.pop(); } else { out.push('='); }
    }
    base64::engine::general_purpose::STANDARD.decode(out).ok()
}

pub(crate) fn b64(b: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(b)
}

pub(crate) fn b64_decode(s: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(s.trim()).ok().or_else(|| base64_lenient(s))
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hex_roundtrip() {
        assert_eq!(hex(&unhex("00ff10")), "00ff10");
        assert_eq!(unhex("abc"), vec![0x0a, 0xbc]);
        assert_eq!(base64_lenient("aGVsbG8").unwrap(), b"hello");
        assert_eq!(ule_n(&[1, 2, 3, 4, 5, 6], 0, 6), 0x060504030201);
    }
}
