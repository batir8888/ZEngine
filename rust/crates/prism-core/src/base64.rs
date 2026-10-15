//! Standard base64 (RFC 4648) without line breaks.

const CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

const DECODE: [i8; 256] = {
    let mut t = [-1i8; 256];
    let mut i = 0;
    while i < 64 {
        t[CHARS[i] as usize] = i as i8;
        i += 1;
    }
    t
};

pub fn encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let v = (chunk[0] as u32) << 16
            | chunk.get(1).map_or(0, |&b| (b as u32) << 8)
            | chunk.get(2).map_or(0, |&b| b as u32);
        out.push(CHARS[(v >> 18) as usize & 63] as char);
        out.push(CHARS[(v >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { CHARS[(v >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { CHARS[v as usize & 63] as char } else { '=' });
    }
    out
}

/// Lenient decode, like the C++ engine: stops at the first `=`, skips characters outside the alphabet.
pub fn decode(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut buf, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        if c == b'=' {
            break;
        }
        let v = DECODE[c as usize];
        if v < 0 {
            continue;
        }
        buf = (buf << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    out
}
