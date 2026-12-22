// ChaCha20-Poly1305 (RFC 8439): TLS 1.3's TLS_CHACHA20_POLY1305_SHA256. Fast without AES instructions, so it
// suits a phone as well as a PC, and it has no table lookups that leak timing.

fn quarter(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(7);
}

pub fn block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let mut s = [0u32; 16];
    s[0] = 0x61707865;
    s[1] = 0x3320646e;
    s[2] = 0x79622d32;
    s[3] = 0x6b206574;
    for i in 0..8 {
        s[4 + i] = u32::from_le_bytes([key[4 * i], key[4 * i + 1], key[4 * i + 2], key[4 * i + 3]]);
    }
    s[12] = counter;
    for i in 0..3 {
        s[13 + i] = u32::from_le_bytes([nonce[4 * i], nonce[4 * i + 1], nonce[4 * i + 2], nonce[4 * i + 3]]);
    }
    let init = s;
    for _ in 0..10 {
        quarter(&mut s, 0, 4, 8, 12);
        quarter(&mut s, 1, 5, 9, 13);
        quarter(&mut s, 2, 6, 10, 14);
        quarter(&mut s, 3, 7, 11, 15);
        quarter(&mut s, 0, 5, 10, 15);
        quarter(&mut s, 1, 6, 11, 12);
        quarter(&mut s, 2, 7, 8, 13);
        quarter(&mut s, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        out[4 * i..4 * i + 4].copy_from_slice(&s[i].wrapping_add(init[i]).to_le_bytes());
    }
    out
}

// xor the key stream from `counter` on into data
pub fn xor(key: &[u8; 32], counter: u32, nonce: &[u8; 12], data: &mut [u8]) {
    for (i, chunk) in data.chunks_mut(64).enumerate() {
        let ks = block(key, counter.wrapping_add(i as u32), nonce);
        for (b, k) in chunk.iter_mut().zip(ks.iter()) {
            *b ^= k;
        }
    }
}

// Poly1305 with 26-bit limbs (the "donna" layout): every product fits in u64
pub struct Poly1305 {
    r: [u32; 5],
    h: [u32; 5],
    pad: [u32; 4],
    buf: [u8; 16],
    n: usize,
}

impl Poly1305 {
    pub fn new(key: &[u8; 32]) -> Poly1305 {
        let le = |i: usize| u32::from_le_bytes([key[i], key[i + 1], key[i + 2], key[i + 3]]);
        let r = [le(0) & 0x3ffffff, (le(3) >> 2) & 0x3ffff03, (le(6) >> 4) & 0x3ffc0ff, (le(9) >> 6) & 0x3f03fff, (le(12) >> 8) & 0x00fffff];
        Poly1305 { r, h: [0; 5], pad: [le(16), le(20), le(24), le(28)], buf: [0; 16], n: 0 }
    }

    fn block(&mut self, m: &[u8; 16], hibit: u32) {
        let le = |i: usize| u32::from_le_bytes([m[i], m[i + 1], m[i + 2], m[i + 3]]);
        let [r0, r1, r2, r3, r4] = self.r.map(|x| x as u64);
        let (s1, s2, s3, s4) = (r1 * 5, r2 * 5, r3 * 5, r4 * 5);
        let mut h = self.h.map(|x| x as u64);
        h[0] += (le(0) & 0x3ffffff) as u64;
        h[1] += ((le(3) >> 2) & 0x3ffffff) as u64;
        h[2] += ((le(6) >> 4) & 0x3ffffff) as u64;
        h[3] += ((le(9) >> 6) & 0x3ffffff) as u64;
        h[4] += ((le(12) >> 8) | hibit) as u64;
        let d0 = h[0] * r0 + h[1] * s4 + h[2] * s3 + h[3] * s2 + h[4] * s1;
        let mut d1 = h[0] * r1 + h[1] * r0 + h[2] * s4 + h[3] * s3 + h[4] * s2;
        let mut d2 = h[0] * r2 + h[1] * r1 + h[2] * r0 + h[3] * s4 + h[4] * s3;
        let mut d3 = h[0] * r3 + h[1] * r2 + h[2] * r1 + h[3] * r0 + h[4] * s4;
        let mut d4 = h[0] * r4 + h[1] * r3 + h[2] * r2 + h[3] * r1 + h[4] * r0;
        let mut c = d0 >> 26;
        let mut h0 = d0 & 0x3ffffff;
        d1 += c;
        c = d1 >> 26;
        let h1 = d1 & 0x3ffffff;
        d2 += c;
        c = d2 >> 26;
        let h2 = d2 & 0x3ffffff;
        d3 += c;
        c = d3 >> 26;
        let h3 = d3 & 0x3ffffff;
        d4 += c;
        c = d4 >> 26;
        let h4 = d4 & 0x3ffffff;
        h0 += c * 5;
        c = h0 >> 26;
        h0 &= 0x3ffffff;
        let h1 = h1 + c;
        self.h = [h0 as u32, h1 as u32, h2 as u32, h3 as u32, h4 as u32];
    }

    pub fn update(&mut self, mut data: &[u8]) {
        if self.n > 0 {
            let take = (16 - self.n).min(data.len());
            self.buf[self.n..self.n + take].copy_from_slice(&data[..take]);
            self.n += take;
            data = &data[take..];
            if self.n == 16 {
                let b = self.buf;
                self.block(&b, 1 << 24);
                self.n = 0;
            }
        }
        while data.len() >= 16 {
            let mut b = [0u8; 16];
            b.copy_from_slice(&data[..16]);
            self.block(&b, 1 << 24);
            data = &data[16..];
        }
        self.buf[..data.len()].copy_from_slice(data);
        self.n += data.len();
    }

    // zeros up to the next 16 bytes (the AEAD construction pads each part)
    pub fn pad16(&mut self) {
        if self.n > 0 {
            let z = [0u8; 16];
            let k = 16 - self.n;
            self.update(&z[..k]);
        }
    }

    pub fn finish(mut self) -> [u8; 16] {
        if self.n > 0 {
            let mut b = [0u8; 16];
            b[..self.n].copy_from_slice(&self.buf[..self.n]);
            b[self.n] = 1;
            self.block(&b, 0);
        }
        let mut h = self.h;
        // full carry
        let mut c = h[1] >> 26;
        h[1] &= 0x3ffffff;
        for i in 2..5 {
            h[i] += c;
            c = h[i] >> 26;
            h[i] &= 0x3ffffff;
        }
        h[0] += c * 5;
        c = h[0] >> 26;
        h[0] &= 0x3ffffff;
        h[1] += c;
        // h - p, chosen without branching
        let mut g = [0u32; 5];
        g[0] = h[0].wrapping_add(5);
        c = g[0] >> 26;
        g[0] &= 0x3ffffff;
        for i in 1..5 {
            g[i] = h[i].wrapping_add(c);
            c = g[i] >> 26;
            g[i] &= 0x3ffffff;
        }
        g[4] = g[4].wrapping_sub(1 << 26);
        let mask = (g[4] >> 31).wrapping_sub(1); // all ones when h >= p
        for i in 0..5 {
            h[i] = (h[i] & !mask) | (g[i] & mask);
        }
        let h0 = h[0] | (h[1] << 26);
        let h1 = (h[1] >> 6) | (h[2] << 20);
        let h2 = (h[2] >> 12) | (h[3] << 14);
        let h3 = (h[3] >> 18) | (h[4] << 8);
        let mut f: u64 = h0 as u64 + self.pad[0] as u64;
        let o0 = f as u32;
        f = h1 as u64 + self.pad[1] as u64 + (f >> 32);
        let o1 = f as u32;
        f = h2 as u64 + self.pad[2] as u64 + (f >> 32);
        let o2 = f as u32;
        f = h3 as u64 + self.pad[3] as u64 + (f >> 32);
        let o3 = f as u32;
        let mut out = [0u8; 16];
        out[..4].copy_from_slice(&o0.to_le_bytes());
        out[4..8].copy_from_slice(&o1.to_le_bytes());
        out[8..12].copy_from_slice(&o2.to_le_bytes());
        out[12..].copy_from_slice(&o3.to_le_bytes());
        out
    }
}

fn tag(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], ct: &[u8]) -> [u8; 16] {
    let otk = block(key, 0, nonce);
    let mut pk = [0u8; 32];
    pk.copy_from_slice(&otk[..32]);
    let mut p = Poly1305::new(&pk);
    p.update(aad);
    p.pad16();
    p.update(ct);
    p.pad16();
    p.update(&(aad.len() as u64).to_le_bytes());
    p.update(&(ct.len() as u64).to_le_bytes());
    p.finish()
}

// encrypt in place; the 16-byte tag goes after the text
pub fn seal(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], data: &mut Vec<u8>) {
    xor(key, 1, nonce, data);
    let t = tag(key, nonce, aad, data);
    data.extend_from_slice(&t);
}

// check the tag and decrypt in place (the tag removed); false: the record was changed or the key is wrong
pub fn open(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], data: &mut Vec<u8>) -> bool {
    if data.len() < 16 {
        return false;
    }
    let n = data.len() - 16;
    let t = tag(key, nonce, aad, &data[..n]);
    if !super::sha256::same(&t, &data[n..]) {
        return false;
    }
    data.truncate(n);
    xor(key, 1, nonce, data);
    true
}
