// X25519 (RFC 7748): the key exchange every browser offers in TLS 1.3. Field elements mod 2^255-19 in five
// 51-bit limbs; the ladder swaps without branching on the secret.

type Fe = [u64; 5];
const MASK: u64 = (1 << 51) - 1;

fn load8(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}

fn from_bytes(s: &[u8; 32]) -> Fe {
    [load8(&s[0..]) & MASK, (load8(&s[6..]) >> 3) & MASK, (load8(&s[12..]) >> 6) & MASK, (load8(&s[19..]) >> 1) & MASK, (load8(&s[24..]) >> 12) & MASK]
}

fn carry(mut h: [u128; 5]) -> Fe {
    for i in 0..4 {
        h[i + 1] += h[i] >> 51;
        h[i] &= MASK as u128;
    }
    let c = h[4] >> 51;
    h[4] &= MASK as u128;
    h[0] += c * 19;
    h[1] += h[0] >> 51;
    h[0] &= MASK as u128;
    [h[0] as u64, h[1] as u64, h[2] as u64, h[3] as u64, h[4] as u64]
}

fn add(a: &Fe, b: &Fe) -> Fe {
    carry([0, 1, 2, 3, 4].map(|i| (a[i] + b[i]) as u128))
}

// a + 2p - b keeps every limb positive
fn sub(a: &Fe, b: &Fe) -> Fe {
    const P2: [u64; 5] = [0xfffffffffffda, 0xffffffffffffe, 0xffffffffffffe, 0xffffffffffffe, 0xffffffffffffe];
    carry([0, 1, 2, 3, 4].map(|i| (a[i] + P2[i] - b[i]) as u128))
}

fn mul(a: &Fe, b: &Fe) -> Fe {
    let m = |x: u64, y: u64| (x as u128) * (y as u128);
    let b19 = [b[1] * 19, b[2] * 19, b[3] * 19, b[4] * 19];
    carry([
        m(a[0], b[0]) + m(a[1], b19[3]) + m(a[2], b19[2]) + m(a[3], b19[1]) + m(a[4], b19[0]),
        m(a[0], b[1]) + m(a[1], b[0]) + m(a[2], b19[3]) + m(a[3], b19[2]) + m(a[4], b19[1]),
        m(a[0], b[2]) + m(a[1], b[1]) + m(a[2], b[0]) + m(a[3], b19[3]) + m(a[4], b19[2]),
        m(a[0], b[3]) + m(a[1], b[2]) + m(a[2], b[1]) + m(a[3], b[0]) + m(a[4], b19[3]),
        m(a[0], b[4]) + m(a[1], b[3]) + m(a[2], b[2]) + m(a[3], b[1]) + m(a[4], b[0]),
    ])
}

fn sq(a: &Fe) -> Fe {
    mul(a, a)
}

fn mul_small(a: &Fe, k: u64) -> Fe {
    carry(a.map(|x| (x as u128) * (k as u128)))
}

fn pow2k(a: &Fe, k: usize) -> Fe {
    let mut r = *a;
    for _ in 0..k {
        r = sq(&r);
    }
    r
}

// z^(p-2), the usual chain
fn invert(z: &Fe) -> Fe {
    let z2 = sq(z);
    let z9 = mul(&pow2k(&z2, 2), z);
    let z11 = mul(&z9, &z2);
    let z2_5_0 = mul(&sq(&z11), &z9);
    let z2_10_0 = mul(&pow2k(&z2_5_0, 5), &z2_5_0);
    let z2_20_0 = mul(&pow2k(&z2_10_0, 10), &z2_10_0);
    let z2_40_0 = mul(&pow2k(&z2_20_0, 20), &z2_20_0);
    let z2_50_0 = mul(&pow2k(&z2_40_0, 10), &z2_10_0);
    let z2_100_0 = mul(&pow2k(&z2_50_0, 50), &z2_50_0);
    let z2_200_0 = mul(&pow2k(&z2_100_0, 100), &z2_100_0);
    let z2_250_0 = mul(&pow2k(&z2_200_0, 50), &z2_50_0);
    mul(&pow2k(&z2_250_0, 5), &z11)
}

fn to_bytes(h: &Fe) -> [u8; 32] {
    let mut h = carry(h.map(|x| x as u128));
    // h < 2p now; subtract p once if h >= p
    let mut q = (h[0] + 19) >> 51;
    for x in h.iter().skip(1) {
        q = (x + q) >> 51;
    }
    h[0] += 19 * q;
    for i in 0..4 {
        h[i + 1] += h[i] >> 51;
        h[i] &= MASK;
    }
    h[4] &= MASK;
    let mut out = [0u8; 32];
    let words = [h[0] | (h[1] << 51), (h[1] >> 13) | (h[2] << 38), (h[2] >> 26) | (h[3] << 25), (h[3] >> 39) | (h[4] << 12)];
    for (i, w) in words.iter().enumerate() {
        out[8 * i..8 * i + 8].copy_from_slice(&w.to_le_bytes());
    }
    out
}

fn cswap(a: &mut Fe, b: &mut Fe, swap: u64) {
    let mask = 0u64.wrapping_sub(swap);
    for i in 0..5 {
        let t = mask & (a[i] ^ b[i]);
        a[i] ^= t;
        b[i] ^= t;
    }
}

pub fn x25519(scalar: &[u8; 32], point: &[u8; 32]) -> [u8; 32] {
    let mut k = *scalar;
    k[0] &= 248;
    k[31] &= 127;
    k[31] |= 64;
    let x1 = from_bytes(point);
    let (mut x2, mut z2, mut x3, mut z3) = ([1, 0, 0, 0, 0], [0; 5], x1, [1, 0, 0, 0, 0]);
    let mut swap = 0u64;
    for t in (0..255).rev() {
        let bit = ((k[t / 8] >> (t % 8)) & 1) as u64;
        swap ^= bit;
        cswap(&mut x2, &mut x3, swap);
        cswap(&mut z2, &mut z3, swap);
        swap = bit;
        let a = add(&x2, &z2);
        let aa = sq(&a);
        let b = sub(&x2, &z2);
        let bb = sq(&b);
        let e = sub(&aa, &bb);
        let c = add(&x3, &z3);
        let d = sub(&x3, &z3);
        let da = mul(&d, &a);
        let cb = mul(&c, &b);
        x3 = sq(&add(&da, &cb));
        z3 = mul(&x1, &sq(&sub(&da, &cb)));
        x2 = mul(&aa, &bb);
        z2 = mul(&e, &add(&aa, &mul_small(&e, 121665)));
    }
    cswap(&mut x2, &mut x3, swap);
    cswap(&mut z2, &mut z3, swap);
    to_bytes(&mul(&x2, &invert(&z2)))
}

pub const BASE: [u8; 32] = {
    let mut b = [0u8; 32];
    b[0] = 9;
    b
};

pub fn public(secret: &[u8; 32]) -> [u8; 32] {
    x25519(secret, &BASE)
}
