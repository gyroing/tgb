//! Pure-Rust Base64 encoder & decoder (zero external crate dependencies).

const ENC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(((input.len() + 2) / 3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i];
        let b1 = if i + 1 < input.len() { input[i + 1] } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] } else { 0 };
        let triple = ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32);

        out.push(ENC[((triple >> 18) & 0x3F) as usize] as char);
        out.push(ENC[((triple >> 12) & 0x3F) as usize] as char);
        if i + 1 < input.len() {
            out.push(ENC[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < input.len() {
            out.push(ENC[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

fn dec_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

pub fn decode(input: &str) -> Result<Vec<u8>, String> {
    let bytes: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    let mut i = 0;
    while i + 3 < bytes.len() {
        let v0 = dec_val(bytes[i]).ok_or_else(|| "invalid base64".to_string())?;
        let v1 = dec_val(bytes[i + 1]).ok_or_else(|| "invalid base64".to_string())?;
        let p2 = bytes[i + 2] == b'=';
        let p3 = bytes[i + 3] == b'=';
        let v2 = if p2 { 0 } else { dec_val(bytes[i + 2]).ok_or_else(|| "invalid base64".to_string())? };
        let v3 = if p3 { 0 } else { dec_val(bytes[i + 3]).ok_or_else(|| "invalid base64".to_string())? };

        out.push((v0 << 2) | (v1 >> 4));
        if !p2 {
            out.push((v1 << 4) | (v2 >> 2));
        }
        if !p3 {
            out.push((v2 << 6) | v3);
        }
        i += 4;
    }
    Ok(out)
}
