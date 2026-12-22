// P-256 and ECDSA with SHA-256: what browsers take for a certificate's key and the TLS 1.3 handshake's
// signature (they do not take Ed25519 there). Numbers mod p and mod n in Montgomery form, four 64-bit limbs;
// points in projective coordinates with the complete formulas of Renes, Costello and Batina (2015, a = -3),
// so adding and doubling have no special cases, and the ladder swaps without branching on the secret.
// Signatures use RFC 6979's deterministic nonce.

use super::sha256::{hmac, sha256};

pub type U = [u64; 4]; // little-endian limbs

pub fn from_be(b: &[u8]) -> U {
    let mut x = [0u8; 32];
    x[32 - b.len().min(32)..].copy_from_slice(&b[b.len().saturating_sub(32)..]);
    let mut u = [0u64; 4];
    for i in 0..4 {
        u[3 - i] = u64::from_be_bytes(x[8 * i..8 * i + 8].try_into().unwrap());
    }
    u
}

pub fn to_be(u: &U) -> [u8; 32] {
    let mut b = [0u8; 32];
    for i in 0..4 {
        b[8 * i..8 * i + 8].copy_from_slice(&u[3 - i].to_be_bytes());
    }
    b
}

fn hexu(s: &str) -> U {
    let b: Vec<u8> = (0..32).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect();
    from_be(&b)
}

fn adc(a: u64, b: u64, c: u64) -> (u64, u64) {
    let t = a as u128 + b as u128 + c as u128;
    (t as u64, (t >> 64) as u64)
}

fn sbb(a: u64, b: u64, borrow: u64) -> (u64, u64) {
    let t = (a as u128).wrapping_sub(b as u128 + borrow as u128);
    (t as u64, ((t >> 64) as u64) & 1)
}

// r - m when that does not go below zero, else r (r < 2m, with a possible carry bit above)
fn reduce_once(r: U, carry: u64, m: &U) -> U {
    let mut d = [0u64; 4];
    let mut b = 0;
    for i in 0..4 {
        (d[i], b) = sbb(r[i], m[i], b);
    }
    let (_, b) = sbb(carry, 0, b);
    let keep = 0u64.wrapping_sub(b); // all ones: the subtraction went below zero, keep r
    let mut out = [0u64; 4];
    for i in 0..4 {
        out[i] = (r[i] & keep) | (d[i] & !keep);
    }
    out
}

pub fn lt(a: &U, b: &U) -> bool {
    let mut br = 0;
    for i in 0..4 {
        (_, br) = sbb(a[i], b[i], br);
    }
    br == 1
}

pub fn is_zero(a: &U) -> bool {
    (a[0] | a[1] | a[2] | a[3]) == 0
}

// arithmetic mod an odd 256-bit m in Montgomery form
pub struct Mont {
    pub m: U,
    minv: u64, // -m^-1 mod 2^64
    r2: U,     // 2^512 mod m
}

impl Mont {
    pub fn new(m: U) -> Mont {
        let mut inv: u64 = 1;
        for _ in 0..7 {
            inv = inv.wrapping_mul(2u64.wrapping_sub(m[0].wrapping_mul(inv)));
        }
        let mut s = Mont { m, minv: inv.wrapping_neg(), r2: [0; 4] };
        let mut x: U = [1, 0, 0, 0];
        for _ in 0..512 {
            x = s.add(&x, &x);
        }
        s.r2 = x;
        s
    }

    pub fn add(&self, a: &U, b: &U) -> U {
        let mut r = [0u64; 4];
        let mut c = 0;
        for i in 0..4 {
            (r[i], c) = adc(a[i], b[i], c);
        }
        reduce_once(r, c, &self.m)
    }

    pub fn sub(&self, a: &U, b: &U) -> U {
        let mut r = [0u64; 4];
        let mut br = 0;
        for i in 0..4 {
            (r[i], br) = sbb(a[i], b[i], br);
        }
        let mask = 0u64.wrapping_sub(br);
        let mut c = 0;
        for i in 0..4 {
            (r[i], c) = adc(r[i], self.m[i] & mask, c);
        }
        r
    }

    // a*b/2^256 mod m (CIOS)
    pub fn mul(&self, a: &U, b: &U) -> U {
        let mut t = [0u64; 6];
        for i in 0..4 {
            let mut c = 0;
            for j in 0..4 {
                let x = t[j] as u128 + (a[j] as u128) * (b[i] as u128) + c as u128;
                t[j] = x as u64;
                c = (x >> 64) as u64;
            }
            let (s, c2) = adc(t[4], c, 0);
            t[4] = s;
            t[5] = c2;
            let q = t[0].wrapping_mul(self.minv);
            let x = t[0] as u128 + (q as u128) * (self.m[0] as u128);
            let mut c = (x >> 64) as u64;
            for j in 1..4 {
                let x = t[j] as u128 + (q as u128) * (self.m[j] as u128) + c as u128;
                t[j - 1] = x as u64;
                c = (x >> 64) as u64;
            }
            let (s, c2) = adc(t[4], c, 0);
            t[3] = s;
            t[4] = t[5] + c2;
        }
        reduce_once([t[0], t[1], t[2], t[3]], t[4], &self.m)
    }

    pub fn to(&self, a: &U) -> U {
        self.mul(a, &self.r2)
    }

    pub fn from(&self, a: &U) -> U {
        self.mul(a, &[1, 0, 0, 0])
    }

    pub fn one(&self) -> U {
        self.to(&[1, 0, 0, 0])
    }

    // a^e for a public e (here m - 2: the inverse, m being prime)
    pub fn pow(&self, a: &U, e: &U) -> U {
        let mut r = self.one();
        for i in (0..256).rev() {
            r = self.mul(&r, &r);
            if (e[i / 64] >> (i % 64)) & 1 == 1 {
                r = self.mul(&r, a);
            }
        }
        r
    }

    pub fn inv(&self, a: &U) -> U {
        let mut e = self.m;
        e[0] -= 2;
        self.pow(a, &e)
    }

    // a (below 2^256) mod m, out of Montgomery form
    pub fn reduce(&self, a: &U) -> U {
        reduce_once(*a, 0, &self.m)
    }
}

pub struct Curve {
    pub f: Mont, // mod p
    pub n: Mont, // mod the group order
    b: U,        // in Montgomery form
    pub g: Point,
}

#[derive(Clone, Copy, Debug)]
pub struct Point {
    x: U,
    y: U,
    z: U, // projective, Montgomery form; z = 0 is the point at infinity
}

pub fn curve() -> &'static Curve {
    static C: std::sync::OnceLock<Curve> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        let f = Mont::new(hexu("ffffffff00000001000000000000000000000000ffffffffffffffffffffffff"));
        let n = Mont::new(hexu("ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551"));
        let b = f.to(&hexu("5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604b"));
        let gx = f.to(&hexu("6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296"));
        let gy = f.to(&hexu("4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5"));
        let one = f.one();
        Curve { f, n, b, g: Point { x: gx, y: gy, z: one } }
    })
}

impl Curve {
    fn infinity(&self) -> Point {
        Point { x: [0; 4], y: self.f.one(), z: [0; 4] }
    }

    // RCB 2015, algorithm 4: complete addition for a = -3 (doubling included)
    pub fn add(&self, p: &Point, q: &Point) -> Point {
        let f = &self.f;
        let (x1, y1, z1, x2, y2, z2) = (&p.x, &p.y, &p.z, &q.x, &q.y, &q.z);
        let mut t0 = f.mul(x1, x2);
        let mut t1 = f.mul(y1, y2);
        let mut t2 = f.mul(z1, z2);
        let mut t3 = f.add(x1, y1);
        let mut t4 = f.add(x2, y2);
        t3 = f.mul(&t3, &t4);
        t4 = f.add(&t0, &t1);
        t3 = f.sub(&t3, &t4);
        t4 = f.add(y1, z1);
        let mut x3 = f.add(y2, z2);
        t4 = f.mul(&t4, &x3);
        x3 = f.add(&t1, &t2);
        t4 = f.sub(&t4, &x3);
        x3 = f.add(x1, z1);
        let mut y3 = f.add(x2, z2);
        x3 = f.mul(&x3, &y3);
        y3 = f.add(&t0, &t2);
        y3 = f.sub(&x3, &y3);
        let mut z3 = f.mul(&self.b, &t2);
        x3 = f.sub(&y3, &z3);
        z3 = f.add(&x3, &x3);
        x3 = f.add(&x3, &z3);
        z3 = f.sub(&t1, &x3);
        x3 = f.add(&t1, &x3);
        y3 = f.mul(&self.b, &y3);
        t1 = f.add(&t2, &t2);
        t2 = f.add(&t1, &t2);
        y3 = f.sub(&y3, &t2);
        y3 = f.sub(&y3, &t0);
        t1 = f.add(&y3, &y3);
        y3 = f.add(&t1, &y3);
        t1 = f.add(&t0, &t0);
        t0 = f.add(&t1, &t0);
        t0 = f.sub(&t0, &t2);
        t1 = f.mul(&t4, &y3);
        t2 = f.mul(&t0, &y3);
        y3 = f.mul(&x3, &z3);
        y3 = f.add(&y3, &t2);
        x3 = f.mul(&t3, &x3);
        x3 = f.sub(&x3, &t1);
        z3 = f.mul(&t4, &z3);
        t1 = f.mul(&t3, &t0);
        z3 = f.add(&z3, &t1);
        Point { x: x3, y: y3, z: z3 }
    }

    // k*P by the Montgomery ladder (k as a plain number, below 2^256)
    pub fn mul(&self, k: &U, p: &Point) -> Point {
        let (mut r0, mut r1) = (self.infinity(), *p);
        for i in (0..256).rev() {
            let bit = (k[i / 64] >> (i % 64)) & 1;
            cswap(&mut r0, &mut r1, bit);
            r1 = self.add(&r0, &r1);
            r0 = self.add(&r0, &r0);
            cswap(&mut r0, &mut r1, bit);
        }
        r0
    }

    // (x, y) as plain numbers; None for the point at infinity
    pub fn affine(&self, p: &Point) -> Option<(U, U)> {
        if is_zero(&p.z) {
            return None;
        }
        let zi = self.f.inv(&p.z);
        Some((self.f.from(&self.f.mul(&p.x, &zi)), self.f.from(&self.f.mul(&p.y, &zi))))
    }

    // a point from plain coordinates, if it is on the curve
    pub fn point(&self, x: &U, y: &U) -> Option<Point> {
        if !lt(x, &self.f.m) || !lt(y, &self.f.m) {
            return None;
        }
        let f = &self.f;
        let (xm, ym) = (f.to(x), f.to(y));
        // y^2 = x^3 - 3x + b
        let lhs = f.mul(&ym, &ym);
        let x3 = f.mul(&f.mul(&xm, &xm), &xm);
        let three_x = f.add(&f.add(&xm, &xm), &xm);
        let rhs = f.add(&f.sub(&x3, &three_x), &self.b);
        if lhs != rhs {
            return None;
        }
        Some(Point { x: xm, y: ym, z: f.one() })
    }
}

fn cswap(a: &mut Point, b: &mut Point, bit: u64) {
    let mask = 0u64.wrapping_sub(bit);
    for (x, y) in [(&mut a.x, &mut b.x), (&mut a.y, &mut b.y), (&mut a.z, &mut b.z)] {
        for i in 0..4 {
            let t = mask & (x[i] ^ y[i]);
            x[i] ^= t;
            y[i] ^= t;
        }
    }
}

pub struct Key {
    pub d: U, // the secret, 1..n-1
}

impl Key {
    // a new key from the system's random bytes
    pub fn generate() -> std::io::Result<Key> {
        let c = curve();
        loop {
            let d = from_be(&super::rand::bytes::<32>()?);
            if !is_zero(&d) && lt(&d, &c.n.m) {
                return Ok(Key { d });
            }
        }
    }

    pub fn from_secret(b: &[u8; 32]) -> Option<Key> {
        let d = from_be(b);
        (!is_zero(&d) && lt(&d, &curve().n.m)).then_some(Key { d })
    }

    pub fn secret(&self) -> [u8; 32] {
        to_be(&self.d)
    }

    // the public key as 04 || X || Y
    pub fn public(&self) -> [u8; 65] {
        let c = curve();
        let (x, y) = c.affine(&c.mul(&self.d, &c.g)).expect("d is in 1..n-1");
        let mut out = [0u8; 65];
        out[0] = 4;
        out[1..33].copy_from_slice(&to_be(&x));
        out[33..].copy_from_slice(&to_be(&y));
        out
    }

    // RFC 6979's k for this key and message hash
    pub fn nonce(&self, h1: &[u8; 32]) -> U {
        let c = curve();
        let x = to_be(&self.d);
        let h = to_be(&c.n.reduce(&from_be(h1)));
        let mut k = [0u8; 32];
        let mut v = [1u8; 32];
        let mut m = Vec::with_capacity(97);
        for sep in [0u8, 1] {
            m.clear();
            m.extend_from_slice(&v);
            m.push(sep);
            m.extend_from_slice(&x);
            m.extend_from_slice(&h);
            k = hmac(&k, &m);
            v = hmac(&k, &v);
        }
        loop {
            v = hmac(&k, &v);
            let cand = from_be(&v);
            if !is_zero(&cand) && lt(&cand, &c.n.m) {
                return cand;
            }
            let mut m = v.to_vec();
            m.push(0);
            k = hmac(&k, &m);
            v = hmac(&k, &v);
        }
    }

    // ECDSA over SHA-256(msg): (r, s)
    pub fn sign(&self, msg: &[u8]) -> (U, U) {
        let c = curve();
        let h1 = sha256(msg);
        let e = c.n.reduce(&from_be(&h1));
        let k = self.nonce(&h1);
        let (x1, _) = c.affine(&c.mul(&k, &c.g)).expect("k is in 1..n-1");
        let r = c.n.reduce(&x1);
        let n = &c.n;
        let kinv = n.inv(&n.to(&k));
        let rd = n.mul(&n.to(&r), &n.to(&self.d));
        let s = n.from(&n.mul(&kinv, &n.add(&n.to(&e), &rd)));
        // r or s of zero has odds of about 2^-256; the hedge would be a new k, which RFC 6979 gives by going on
        (r, s)
    }
}

// check an ECDSA signature over SHA-256(msg) with a public key 04 || X || Y
pub fn verify(public: &[u8], msg: &[u8], r: &U, s: &U) -> bool {
    let c = curve();
    if public.len() != 65 || public[0] != 4 {
        return false;
    }
    let q = match c.point(&from_be(&public[1..33]), &from_be(&public[33..])) {
        Some(q) => q,
        None => return false,
    };
    let n = &c.n;
    if is_zero(r) || is_zero(s) || !lt(r, &n.m) || !lt(s, &n.m) {
        return false;
    }
    let e = n.reduce(&from_be(&sha256(msg)));
    let w = n.inv(&n.to(s));
    let u1 = n.from(&n.mul(&n.to(&e), &w));
    let u2 = n.from(&n.mul(&n.to(r), &w));
    let p = c.add(&c.mul(&u1, &c.g), &c.mul(&u2, &q));
    match c.affine(&p) {
        Some((x, _)) => n.reduce(&x) == *r,
        None => false,
    }
}

// a signature as DER: SEQUENCE { INTEGER r, INTEGER s }
pub fn sig_der(r: &U, s: &U) -> Vec<u8> {
    fn int(v: &U) -> Vec<u8> {
        let b = to_be(v);
        let mut i = 0;
        while i < 31 && b[i] == 0 {
            i += 1;
        }
        let mut out = vec![0x02];
        let pad = b[i] & 0x80 != 0;
        out.push((32 - i + pad as usize) as u8);
        if pad {
            out.push(0);
        }
        out.extend_from_slice(&b[i..]);
        out
    }
    let (a, b) = (int(r), int(s));
    let mut out = vec![0x30, (a.len() + b.len()) as u8];
    out.extend(a);
    out.extend(b);
    out
}
