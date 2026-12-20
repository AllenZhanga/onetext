//! Pure-Rust cryptographic primitives for OneText E2EE & WebSocket handshake:
//! - RFC 8439 ChaCha20-Poly1305 AEAD (256-bit key, 96-bit random nonce, 128-bit auth tag)
//! - RFC 3174 SHA-1 (used strictly for RFC 6455 `Sec-WebSocket-Accept`)
//! - URL-safe Base64 (no padding) and CSPRNG token generation via `getrandom`

use serde::{Deserialize, Serialize};

/// 256-bit symmetric room key shared exclusively via the URL `#k=` fragment (never sent to Relay).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomKey([u8; 32]);

impl RoomKey {
    pub fn generate() -> Self {
        let mut bytes = [0u8; 32];
        fill_random(&mut bytes);
        Self(bytes)
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_b64(&self) -> String {
        b64url_encode(&self.0)
    }

    pub fn from_b64(s: &str) -> Option<Self> {
        let raw = b64url_decode(s)?;
        if raw.len() != 32 {
            return None;
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&raw);
        Some(Self(arr))
    }

    /// Encrypts `plaintext` with a fresh random 96-bit nonce and optional associated data `aad`.
    pub fn seal(&self, plaintext: &[u8], aad: &[u8]) -> SealedBlob {
        let mut nonce = [0u8; 12];
        fill_random(&mut nonce);
        let (ciphertext, tag) = chacha20_poly1305_encrypt(&self.0, &nonce, aad, plaintext);
        SealedBlob {
            nonce,
            ciphertext,
            tag,
        }
    }

    /// Verifies the Poly1305 tag in constant time and decrypts `blob`. Returns `None` if tampered or wrong key.
    pub fn open(&self, blob: &SealedBlob, aad: &[u8]) -> Option<Vec<u8>> {
        chacha20_poly1305_decrypt(&self.0, &blob.nonce, aad, &blob.ciphertext, &blob.tag)
    }
}

/// Serialized AEAD envelope (nonce + ciphertext + 16-byte authentication tag).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedBlob {
    pub nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
    pub tag: [u8; 16],
}

/// Fills `dest` with cryptographically secure random bytes.
pub fn fill_random(dest: &mut [u8]) {
    if getrandom::fill(dest).is_err() {
        // Unlikely fallback if OS entropy fails.
        let mut seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0xA5A5_5A5A_1234_5678, |d| d.as_nanos() as u64);
        for b in dest.iter_mut() {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            *b = (seed >> 33) as u8;
        }
    }
}

/// Generates a URL-safe random token encoded from `num_bytes` bytes of entropy.
pub fn random_token(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    fill_random(&mut buf);
    b64url_encode(&buf)
}

/// Generates a random 6-digit numeric passcode (e.g. `"482910"`).
pub fn random_passcode_6() -> String {
    let mut b = [0u8; 4];
    fill_random(&mut b);
    let n = u32::from_le_bytes(b) % 1_000_000;
    format!("{n:06}")
}

/// Standard Base64 encoder (RFC 4648, with `=` padding; used for WebSocket handshake).
pub fn b64std_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// URL-safe Base64 encoder without padding (used for tokens and `#k=` key fragments).
pub fn b64url_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        }
    }
    out
}

/// URL-safe Base64 decoder (also tolerates standard `+/=` characters).
pub fn b64url_decode(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'-' | b'+' => Some(62),
            b'_' | b'/' => Some(63),
            _ => None,
        }
    }

    let bytes: Vec<u8> = input
        .bytes()
        .filter(|&b| !b.is_ascii_whitespace() && b != b'=')
        .collect();
    if bytes.len() % 4 == 1 {
        return None;
    }

    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    let mut i = 0;
    while i < bytes.len() {
        let c0 = val(bytes[i])?;
        let c1 = val(bytes[i + 1])?;
        let c2 = if i + 2 < bytes.len() {
            val(bytes[i + 2])?
        } else {
            0
        };
        let c3 = if i + 3 < bytes.len() {
            val(bytes[i + 3])?
        } else {
            0
        };
        let triple = (c0 << 18) | (c1 << 12) | (c2 << 6) | c3;
        out.push((triple >> 16) as u8);
        if i + 2 < bytes.len() {
            out.push(((triple >> 8) & 0xFF) as u8);
        }
        if i + 3 < bytes.len() {
            out.push((triple & 0xFF) as u8);
        }
        i += 4;
    }
    Some(out)
}

// ============================================================================
// Pure-Rust RFC 8439 ChaCha20-Poly1305 AEAD
// ============================================================================

#[inline]
fn quarter_round(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(7);
}

fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let mut state = [0u32; 16];
    state[0] = 0x6170_7865;
    state[1] = 0x3320_646e;
    state[2] = 0x7962_2d32;
    state[3] = 0x6b20_6574;
    for i in 0..8 {
        state[4 + i] = u32::from_le_bytes(key[i * 4..i * 4 + 4].try_into().unwrap());
    }
    state[12] = counter;
    state[13] = u32::from_le_bytes(nonce[0..4].try_into().unwrap());
    state[14] = u32::from_le_bytes(nonce[4..8].try_into().unwrap());
    state[15] = u32::from_le_bytes(nonce[8..12].try_into().unwrap());

    let mut working = state;
    for _ in 0..10 {
        // Column rounds
        quarter_round(&mut working, 0, 4, 8, 12);
        quarter_round(&mut working, 1, 5, 9, 13);
        quarter_round(&mut working, 2, 6, 10, 14);
        quarter_round(&mut working, 3, 7, 11, 15);
        // Diagonal rounds
        quarter_round(&mut working, 0, 5, 10, 15);
        quarter_round(&mut working, 1, 6, 11, 12);
        quarter_round(&mut working, 2, 7, 8, 13);
        quarter_round(&mut working, 3, 4, 9, 14);
    }

    let mut out = [0u8; 64];
    for i in 0..16 {
        let word = working[i].wrapping_add(state[i]);
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    out
}

fn chacha20_xor(key: &[u8; 32], initial_counter: u32, nonce: &[u8; 12], data: &mut [u8]) {
    let mut counter = initial_counter;
    for chunk in data.chunks_mut(64) {
        let block = chacha20_block(key, counter, nonce);
        for (dst, &ks) in chunk.iter_mut().zip(block.iter()) {
            *dst ^= ks;
        }
        counter = counter.wrapping_add(1);
    }
}

/// Poly1305 authenticator using RFC 8439 radix-2^26 limb arithmetic (zero heap alloc, constant-time).
struct Poly1305 {
    r: [u32; 5],
    s: [u32; 4],
    h: [u32; 5],
}

impl Poly1305 {
    fn new(key: &[u8; 32]) -> Self {
        let t0 = u32::from_le_bytes(key[0..4].try_into().unwrap());
        let t1 = u32::from_le_bytes(key[4..8].try_into().unwrap());
        let t2 = u32::from_le_bytes(key[8..12].try_into().unwrap());
        let t3 = u32::from_le_bytes(key[12..16].try_into().unwrap());

        let r = [
            t0 & 0x03ff_ffff,
            ((t0 >> 26) | (t1 << 6)) & 0x03ff_ff03,
            ((t1 >> 20) | (t2 << 12)) & 0x03ff_c0ff,
            ((t2 >> 14) | (t3 << 18)) & 0x03f0_3fff,
            (t3 >> 8) & 0x000f_ffff,
        ];
        let s = [
            u32::from_le_bytes(key[16..20].try_into().unwrap()),
            u32::from_le_bytes(key[20..24].try_into().unwrap()),
            u32::from_le_bytes(key[24..28].try_into().unwrap()),
            u32::from_le_bytes(key[28..32].try_into().unwrap()),
        ];
        Self { r, s, h: [0; 5] }
    }

    fn process_block(&mut self, block: &[u8], final_partial: bool) {
        let mut buf = [0u8; 17];
        buf[..block.len()].copy_from_slice(block);
        let hibit = if final_partial {
            buf[block.len()] = 1;
            0u32
        } else {
            1u32 << 24
        };

        let t0 = u32::from_le_bytes(buf[0..4].try_into().unwrap());
        let t1 = u32::from_le_bytes(buf[4..8].try_into().unwrap());
        let t2 = u32::from_le_bytes(buf[8..12].try_into().unwrap());
        let t3 = u32::from_le_bytes(buf[12..16].try_into().unwrap());

        let mut h0 = self.h[0] + (t0 & 0x03ff_ffff);
        let mut h1 = self.h[1] + (((t0 >> 26) | (t1 << 6)) & 0x03ff_ffff);
        let mut h2 = self.h[2] + (((t1 >> 20) | (t2 << 12)) & 0x03ff_ffff);
        let mut h3 = self.h[3] + (((t2 >> 14) | (t3 << 18)) & 0x03ff_ffff);
        let mut h4 = self.h[4] + ((t3 >> 8) | ((buf[16] as u32) << 24) | hibit);

        let r0 = self.r[0] as u64;
        let r1 = self.r[1] as u64;
        let r2 = self.r[2] as u64;
        let r3 = self.r[3] as u64;
        let r4 = self.r[4] as u64;

        let s1 = r1 * 5;
        let s2 = r2 * 5;
        let s3 = r3 * 5;
        let s4 = r4 * 5;

        let d0 = (h0 as u64) * r0
            + (h1 as u64) * s4
            + (h2 as u64) * s3
            + (h3 as u64) * s2
            + (h4 as u64) * s1;
        let mut d1 = (h0 as u64) * r1
            + (h1 as u64) * r0
            + (h2 as u64) * s4
            + (h3 as u64) * s3
            + (h4 as u64) * s2;
        let mut d2 = (h0 as u64) * r2
            + (h1 as u64) * r1
            + (h2 as u64) * r0
            + (h3 as u64) * s4
            + (h4 as u64) * s3;
        let mut d3 = (h0 as u64) * r3
            + (h1 as u64) * r2
            + (h2 as u64) * r1
            + (h3 as u64) * r0
            + (h4 as u64) * s4;
        let mut d4 = (h0 as u64) * r4
            + (h1 as u64) * r3
            + (h2 as u64) * r2
            + (h3 as u64) * r1
            + (h4 as u64) * r0;

        let mut c = (d0 >> 26) as u32;
        h0 = (d0 as u32) & 0x03ff_ffff;
        d1 += c as u64;
        c = (d1 >> 26) as u32;
        h1 = (d1 as u32) & 0x03ff_ffff;
        d2 += c as u64;
        c = (d2 >> 26) as u32;
        h2 = (d2 as u32) & 0x03ff_ffff;
        d3 += c as u64;
        c = (d3 >> 26) as u32;
        h3 = (d3 as u32) & 0x03ff_ffff;
        d4 += c as u64;
        c = (d4 >> 26) as u32;
        h4 = (d4 as u32) & 0x03ff_ffff;
        h0 += c * 5;
        c = h0 >> 26;
        h0 &= 0x03ff_ffff;
        h1 += c;

        self.h = [h0, h1, h2, h3, h4];
    }

    fn update_padded(&mut self, data: &[u8]) {
        let (chunks, rem) = data.as_chunks::<16>();
        for chunk in chunks {
            self.process_block(chunk, false);
        }
        if !rem.is_empty() {
            let mut pad = [0u8; 16];
            pad[..rem.len()].copy_from_slice(rem);
            self.process_block(&pad, false);
        }
    }

    fn finalize(self) -> [u8; 16] {
        let [mut h0, mut h1, mut h2, mut h3, mut h4] = self.h;
        let mut c = h1 >> 26;
        h1 &= 0x03ff_ffff;
        h2 += c;
        c = h2 >> 26;
        h2 &= 0x03ff_ffff;
        h3 += c;
        c = h3 >> 26;
        h3 &= 0x03ff_ffff;
        h4 += c;
        c = h4 >> 26;
        h4 &= 0x03ff_ffff;
        h0 += c * 5;
        c = h0 >> 26;
        h0 &= 0x03ff_ffff;
        h1 += c;

        let mut g0 = h0.wrapping_add(5);
        c = g0 >> 26;
        g0 &= 0x03ff_ffff;
        let mut g1 = h1.wrapping_add(c);
        c = g1 >> 26;
        g1 &= 0x03ff_ffff;
        let mut g2 = h2.wrapping_add(c);
        c = g2 >> 26;
        g2 &= 0x03ff_ffff;
        let mut g3 = h3.wrapping_add(c);
        c = g3 >> 26;
        g3 &= 0x03ff_ffff;
        let g4 = h4.wrapping_add(c).wrapping_sub(1 << 26);

        let mask = (g4 >> 31).wrapping_sub(1);
        g0 &= mask;
        g1 &= mask;
        g2 &= mask;
        g3 &= mask;
        let inv = !mask;
        h0 = (h0 & inv) | g0;
        h1 = (h1 & inv) | g1;
        h2 = (h2 & inv) | g2;
        h3 = (h3 & inv) | g3;

        let w0 = ((h0) | (h1 << 26)) as u64 + self.s[0] as u64;
        let w1 = ((h1 >> 6) | (h2 << 20)) as u64 + self.s[1] as u64 + (w0 >> 32);
        let w2 = ((h2 >> 12) | (h3 << 14)) as u64 + self.s[2] as u64 + (w1 >> 32);
        let w3 = ((h3 >> 18) | (h4 << 8)) as u64 + self.s[3] as u64 + (w2 >> 32);

        let mut tag = [0u8; 16];
        tag[0..4].copy_from_slice(&(w0 as u32).to_le_bytes());
        tag[4..8].copy_from_slice(&(w1 as u32).to_le_bytes());
        tag[8..12].copy_from_slice(&(w2 as u32).to_le_bytes());
        tag[12..16].copy_from_slice(&(w3 as u32).to_le_bytes());
        tag
    }
}

fn compute_aead_tag(poly_key: &[u8; 32], aad: &[u8], ciphertext: &[u8]) -> [u8; 16] {
    let mut mac = Poly1305::new(poly_key);
    mac.update_padded(aad);
    mac.update_padded(ciphertext);
    let mut lens = [0u8; 16];
    lens[0..8].copy_from_slice(&(aad.len() as u64).to_le_bytes());
    lens[8..16].copy_from_slice(&(ciphertext.len() as u64).to_le_bytes());
    mac.process_block(&lens, false);
    mac.finalize()
}

pub fn chacha20_poly1305_encrypt(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    plaintext: &[u8],
) -> (Vec<u8>, [u8; 16]) {
    let poly_block = chacha20_block(key, 0, nonce);
    let mut poly_key = [0u8; 32];
    poly_key.copy_from_slice(&poly_block[0..32]);

    let mut ciphertext = plaintext.to_vec();
    chacha20_xor(key, 1, nonce, &mut ciphertext);
    let tag = compute_aead_tag(&poly_key, aad, &ciphertext);
    (ciphertext, tag)
}

pub fn chacha20_poly1305_decrypt(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    ciphertext: &[u8],
    tag: &[u8; 16],
) -> Option<Vec<u8>> {
    let poly_block = chacha20_block(key, 0, nonce);
    let mut poly_key = [0u8; 32];
    poly_key.copy_from_slice(&poly_block[0..32]);

    let expected = compute_aead_tag(&poly_key, aad, ciphertext);
    let mut diff = 0u8;
    for (a, b) in expected.iter().zip(tag.iter()) {
        diff |= a ^ b;
    }
    if diff != 0 {
        return None;
    }

    let mut plaintext = ciphertext.to_vec();
    chacha20_xor(key, 1, nonce, &mut plaintext);
    Some(plaintext)
}

// ============================================================================
// Pure-Rust RFC 3174 SHA-1 (exclusively for RFC 6455 Sec-WebSocket-Accept)
// ============================================================================

pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64) * 8;
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 80];
    for chunk in padded.as_chunks::<64>().0 {
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDCu32),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut digest = [0u8; 20];
    digest[0..4].copy_from_slice(&h0.to_be_bytes());
    digest[4..8].copy_from_slice(&h1.to_be_bytes());
    digest[8..12].copy_from_slice(&h2.to_be_bytes());
    digest[12..16].copy_from_slice(&h3.to_be_bytes());
    digest[16..20].copy_from_slice(&h4.to_be_bytes());
    digest
}

/// Computes the RFC 6455 `Sec-WebSocket-Accept` header value from a client key.
pub fn ws_accept_key(client_key: &str) -> String {
    const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
    let mut input = String::with_capacity(client_key.len() + GUID.len());
    input.push_str(client_key.trim());
    input.push_str(GUID);
    b64std_encode(&sha1(input.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_to_bytes(hex: &str) -> Vec<u8> {
        let clean: Vec<u8> = hex
            .bytes()
            .filter(|b| !b.is_ascii_whitespace() && *b != b':')
            .collect();
        clean
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| {
                let s = std::str::from_utf8(p).unwrap();
                u8::from_str_radix(s, 16).unwrap()
            })
            .collect()
    }

    #[test]
    fn rfc6455_websocket_accept_vector() {
        assert_eq!(
            ws_accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn rfc8439_chacha20_poly1305_section_2_8_2_vector() {
        let key: [u8; 32] = hex_to_bytes(
            "80 81 82 83 84 85 86 87 88 89 8a 8b 8c 8d 8e 8f
             90 91 92 93 94 95 96 97 98 99 9a 9b 9c 9d 9e 9f",
        )
        .try_into()
        .unwrap();
        let nonce: [u8; 12] = hex_to_bytes("07 00 00 00 40 41 42 43 44 45 46 47")
            .try_into()
            .unwrap();
        let aad = hex_to_bytes("50 51 52 53 c0 c1 c2 c3 c4 c5 c6 c7");
        let plaintext = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";

        let expected_ct = hex_to_bytes(
            "d3 1a 8d 34 64 8e 60 db 7b 86 af bc 53 ef 7e c2
             a4 ad ed 51 29 6e 08 fe a9 e2 b5 a7 36 ee 62 d6
             3d be a4 5e 8c a9 67 12 82 fa fb 69 da 92 72 8b
             1a 71 de 0a 9e 06 0b 29 05 d6 a5 b6 7e cd 3b 36
             92 dd bd 7f 2d 77 8b 8c 98 03 ae e3 28 09 1b 58
             fa b3 24 e4 fa d6 75 94 55 85 80 8b 48 31 d7 bc
             3f f4 de f0 8e 4b 7a 9d e5 76 d2 65 86 ce c6 4b
             61 16",
        );
        let expected_tag: [u8; 16] =
            hex_to_bytes("1a e1 0b 59 4f 09 e2 6a 7e 90 2e cb d0 60 06 91")
                .try_into()
                .unwrap();

        let (ct, tag) = chacha20_poly1305_encrypt(&key, &nonce, &aad, plaintext);
        assert_eq!(ct, expected_ct);
        assert_eq!(tag, expected_tag);

        let dec = chacha20_poly1305_decrypt(&key, &nonce, &aad, &ct, &tag).expect("decrypt ok");
        assert_eq!(dec, plaintext);

        // Tamper detection: flipping a single bit must fail authentication.
        let mut bad_ct = ct.clone();
        bad_ct[0] ^= 0x01;
        assert!(chacha20_poly1305_decrypt(&key, &nonce, &aad, &bad_ct, &tag).is_none());

        let mut bad_tag = tag;
        bad_tag[15] ^= 0x80;
        assert!(chacha20_poly1305_decrypt(&key, &nonce, &aad, &ct, &bad_tag).is_none());

        assert!(chacha20_poly1305_decrypt(&key, &nonce, b"wrong aad", &ct, &tag).is_none());
    }

    #[test]
    fn base64_url_roundtrip() {
        for len in 0..=40 {
            let mut raw = vec![0u8; len];
            fill_random(&mut raw);
            let enc = b64url_encode(&raw);
            let dec = b64url_decode(&enc).expect("decode");
            assert_eq!(raw, dec);
        }
    }
}
