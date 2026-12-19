//! The cryptography that TLS 1.3 needs with one cipher suite: SHA-256, HMAC
//! and HKDF, X25519, and ChaCha20-Poly1305.
//!
//! X25519 and Poly1305 avoid branches on secrets, but nothing here has been
//! measured for timing.

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const INITIAL: [u32; 8] =
    [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];

fn rotr(value: u32, by: u32) -> u32 {
    (value >> by) | (value << (32 - by))
}

/// Mixes one 64-byte block, which starts at `at`, into the state.
fn compress(state: &mut [u32; 8], block: &[u8], at: usize) {
    let mut w = [0u32; 64];
    let mut i = 0;
    while i < 16 {
        let j = at + i * 4;
        w[i] = u32::from_be_bytes([block[j], block[j + 1], block[j + 2], block[j + 3]]);
        i += 1;
    }
    while i < 64 {
        let s0 = rotr(w[i - 15], 7) ^ rotr(w[i - 15], 18) ^ (w[i - 15] >> 3);
        let s1 = rotr(w[i - 2], 17) ^ rotr(w[i - 2], 19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        i += 1;
    }
    let mut a = state[0];
    let mut b = state[1];
    let mut c = state[2];
    let mut d = state[3];
    let mut e = state[4];
    let mut f = state[5];
    let mut g = state[6];
    let mut h = state[7];
    let mut i = 0;
    while i < 64 {
        let s1 = rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25);
        let choice = (e & f) ^ (!e & g);
        let t1 = h.wrapping_add(s1).wrapping_add(choice).wrapping_add(K[i]).wrapping_add(w[i]);
        let s0 = rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22);
        let majority = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(majority);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
        i += 1;
    }
    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}

/// A SHA-256 in progress. Cloning it forks the hash, which is how TLS hashes
/// the handshake so far and goes on.
#[derive(Clone, Copy)]
pub struct Sha256 {
    state: [u32; 8],
    block: [u8; 64],
    used: usize,
    total: u64,
}

impl Sha256 {
    pub fn new() -> Sha256 {
        Sha256 { state: INITIAL, block: [0; 64], used: 0, total: 0 }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.block[self.used] = *byte;
            self.used += 1;
            if self.used == 64 {
                compress(&mut self.state, &self.block, 0);
                self.used = 0;
            }
        }
        self.total = self.total.wrapping_add(bytes.len() as u64);
    }

    pub fn finish(mut self) -> [u8; 32] {
        self.block[self.used] = 0x80;
        self.used += 1;
        if self.used > 56 {
            while self.used < 64 {
                self.block[self.used] = 0;
                self.used += 1;
            }
            compress(&mut self.state, &self.block, 0);
            self.used = 0;
        }
        while self.used < 56 {
            self.block[self.used] = 0;
            self.used += 1;
        }
        let bits = self.total.wrapping_mul(8).to_be_bytes();
        let mut i = 0;
        while i < 8 {
            self.block[56 + i] = bits[i];
            i += 1;
        }
        compress(&mut self.state, &self.block, 0);
        let mut out = [0u8; 32];
        let mut i = 0;
        while i < 8 {
            let word = self.state[i].to_be_bytes();
            out[i * 4] = word[0];
            out[i * 4 + 1] = word[1];
            out[i * 4 + 2] = word[2];
            out[i * 4 + 3] = word[3];
            i += 1;
        }
        out
    }
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(bytes);
    hash.finish()
}

pub fn hmac(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut inner = [0x36u8; 64];
    let mut outer = [0x5cu8; 64];
    let hashed = sha256(key);
    let key = if key.len() > 64 { &hashed[..] } else { key };
    let mut i = 0;
    while i < key.len() {
        inner[i] ^= key[i];
        outer[i] ^= key[i];
        i += 1;
    }
    let mut hash = Sha256::new();
    hash.update(&inner);
    hash.update(message);
    let digest = hash.finish();
    let mut hash = Sha256::new();
    hash.update(&outer);
    hash.update(&digest);
    hash.finish()
}

/// HKDF-Extract.
pub fn extract(salt: &[u8], input: &[u8]) -> [u8; 32] {
    hmac(salt, input)
}

/// HKDF-Expand, for up to 32 bytes: one block.
pub fn expand(secret: &[u8; 32], info: &[u8]) -> [u8; 32] {
    let mut message = Vec::with_capacity(info.len() + 1);
    message.extend_from_slice(info);
    message.push(1);
    hmac(secret, &message)
}

/// HKDF-Expand-Label of TLS 1.3, for up to 32 bytes: `length` of them count.
pub fn expand_label(secret: &[u8; 32], label: &[u8], context: &[u8], length: usize) -> [u8; 32] {
    let mut info = Vec::with_capacity(10 + label.len() + context.len());
    info.push((length >> 8) as u8);
    info.push(length as u8);
    info.push((6 + label.len()) as u8);
    info.extend_from_slice(b"tls13 ");
    info.extend_from_slice(label);
    info.push(context.len() as u8);
    info.extend_from_slice(context);
    expand(secret, &info)
}

// ---- X25519

/// A number modulo 2^255 - 19, in five limbs of 51 bits.
type Field = [u64; 5];

const MASK: u64 = (1 << 51) - 1;

fn load(bytes: &[u8; 32], at: usize) -> u64 {
    u64::from_le_bytes([
        bytes[at],
        bytes[at + 1],
        bytes[at + 2],
        bytes[at + 3],
        bytes[at + 4],
        bytes[at + 5],
        bytes[at + 6],
        bytes[at + 7],
    ])
}

fn field_from_bytes(bytes: &[u8; 32]) -> Field {
    [
        load(bytes, 0) & MASK,
        (load(bytes, 6) >> 3) & MASK,
        (load(bytes, 12) >> 6) & MASK,
        (load(bytes, 19) >> 1) & MASK,
        (load(bytes, 24) >> 12) & MASK,
    ]
}

fn field_add(a: &Field, b: &Field) -> Field {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3], a[4] + b[4]]
}

/// `a - b`, with four times the modulus added so that no limb goes below zero.
fn field_sub(a: &Field, b: &Field) -> Field {
    [
        a[0] + 0x1fffffffffffb4 - b[0],
        a[1] + 0x1ffffffffffffc - b[1],
        a[2] + 0x1ffffffffffffc - b[2],
        a[3] + 0x1ffffffffffffc - b[3],
        a[4] + 0x1ffffffffffffc - b[4],
    ]
}

fn carry(wide: [u128; 5]) -> Field {
    let mut out = [0u64; 5];
    let mut over = 0u128;
    let mut i = 0;
    while i < 5 {
        let value = wide[i] + over;
        out[i] = value as u64 & MASK;
        over = value >> 51;
        i += 1;
    }
    let low = out[0] as u128 + over * 19;
    out[0] = low as u64 & MASK;
    out[1] += (low >> 51) as u64;
    out
}

fn field_mul(a: &Field, b: &Field) -> Field {
    let a0 = a[0] as u128;
    let a1 = a[1] as u128;
    let a2 = a[2] as u128;
    let a3 = a[3] as u128;
    let a4 = a[4] as u128;
    let b0 = b[0] as u128;
    let b1 = b[1] as u128;
    let b2 = b[2] as u128;
    let b3 = b[3] as u128;
    let b4 = b[4] as u128;
    carry([
        a0 * b0 + 19 * (a1 * b4 + a2 * b3 + a3 * b2 + a4 * b1),
        a0 * b1 + a1 * b0 + 19 * (a2 * b4 + a3 * b3 + a4 * b2),
        a0 * b2 + a1 * b1 + a2 * b0 + 19 * (a3 * b4 + a4 * b3),
        a0 * b3 + a1 * b2 + a2 * b1 + a3 * b0 + 19 * (a4 * b4),
        a0 * b4 + a1 * b3 + a2 * b2 + a3 * b1 + a4 * b0,
    ])
}

fn field_times_small(a: &Field, small: u64) -> Field {
    let small = small as u128;
    carry([a[0] as u128 * small, a[1] as u128 * small, a[2] as u128 * small, a[3] as u128 * small, a[4] as u128 * small])
}

fn field_squared(a: &Field, times: usize) -> Field {
    let mut out = *a;
    let mut i = 0;
    while i < times {
        out = field_mul(&out, &out);
        i += 1;
    }
    out
}

/// `z^(p - 2)`, which is the inverse of `z`.
fn field_invert(z: &Field) -> Field {
    let z2 = field_squared(z, 1);
    let z9 = field_mul(z, &field_squared(&z2, 2));
    let z11 = field_mul(&z2, &z9);
    let z_5_0 = field_mul(&z9, &field_squared(&z11, 1));
    let z_10_0 = field_mul(&field_squared(&z_5_0, 5), &z_5_0);
    let z_20_0 = field_mul(&field_squared(&z_10_0, 10), &z_10_0);
    let z_40_0 = field_mul(&field_squared(&z_20_0, 20), &z_20_0);
    let z_50_0 = field_mul(&field_squared(&z_40_0, 10), &z_10_0);
    let z_100_0 = field_mul(&field_squared(&z_50_0, 50), &z_50_0);
    let z_200_0 = field_mul(&field_squared(&z_100_0, 100), &z_100_0);
    let z_250_0 = field_mul(&field_squared(&z_200_0, 50), &z_50_0);
    field_mul(&field_squared(&z_250_0, 5), &z11)
}

fn field_to_bytes(value: &Field) -> [u8; 32] {
    let mut h = carry([value[0] as u128, value[1] as u128, value[2] as u128, value[3] as u128, value[4] as u128]);
    h = carry([h[0] as u128, h[1] as u128, h[2] as u128, h[3] as u128, h[4] as u128]);
    // Whether it is at or over the modulus: then adding 19 carries out of the top.
    let mut over = (h[0] + 19) >> 51;
    over = (h[1] + over) >> 51;
    over = (h[2] + over) >> 51;
    over = (h[3] + over) >> 51;
    over = (h[4] + over) >> 51;
    h[0] += 19 * over;
    let mut i = 0;
    while i < 4 {
        h[i + 1] += h[i] >> 51;
        h[i] &= MASK;
        i += 1;
    }
    h[4] &= MASK;
    let words = [h[0] | h[1] << 51, h[1] >> 13 | h[2] << 38, h[2] >> 26 | h[3] << 25, h[3] >> 39 | h[4] << 12];
    let mut out = [0u8; 32];
    let mut i = 0;
    while i < 4 {
        let bytes = words[i].to_le_bytes();
        let mut j = 0;
        while j < 8 {
            out[i * 8 + j] = bytes[j];
            j += 1;
        }
        i += 1;
    }
    out
}

/// Swaps `a` and `b` if `swap` is 1, without a branch.
fn field_swap(a: &mut Field, b: &mut Field, swap: u64) {
    let mask = 0u64.wrapping_sub(swap);
    let mut i = 0;
    while i < 5 {
        let both = (a[i] ^ b[i]) & mask;
        a[i] ^= both;
        b[i] ^= both;
        i += 1;
    }
}

/// X25519 of RFC 7748: the scalar times the point whose coordinate is `point`.
pub fn x25519(scalar: &[u8; 32], point: &[u8; 32]) -> [u8; 32] {
    let mut k = *scalar;
    k[0] &= 248;
    k[31] &= 127;
    k[31] |= 64;
    let mut u = *point;
    u[31] &= 127;
    let x1 = field_from_bytes(&u);
    let mut x2: Field = [1, 0, 0, 0, 0];
    let mut z2: Field = [0; 5];
    let mut x3 = x1;
    let mut z3: Field = [1, 0, 0, 0, 0];
    let mut swap = 0u64;
    let mut bit = 255;
    while bit > 0 {
        bit -= 1;
        let k_bit = (k[bit / 8] >> (bit % 8) & 1) as u64;
        swap ^= k_bit;
        field_swap(&mut x2, &mut x3, swap);
        field_swap(&mut z2, &mut z3, swap);
        swap = k_bit;
        let a = field_add(&x2, &z2);
        let aa = field_mul(&a, &a);
        let b = field_sub(&x2, &z2);
        let bb = field_mul(&b, &b);
        let e = field_sub(&aa, &bb);
        let c = field_add(&x3, &z3);
        let d = field_sub(&x3, &z3);
        let da = field_mul(&d, &a);
        let cb = field_mul(&c, &b);
        let sum = field_add(&da, &cb);
        let difference = field_sub(&da, &cb);
        x3 = field_mul(&sum, &sum);
        z3 = field_mul(&x1, &field_mul(&difference, &difference));
        x2 = field_mul(&aa, &bb);
        z2 = field_mul(&e, &field_add(&aa, &field_times_small(&e, 121665)));
    }
    field_swap(&mut x2, &mut x3, swap);
    field_swap(&mut z2, &mut z3, swap);
    field_to_bytes(&field_mul(&x2, &field_invert(&z2)))
}

/// The public key of a secret one.
pub fn x25519_public(secret: &[u8; 32]) -> [u8; 32] {
    let mut base = [0u8; 32];
    base[0] = 9;
    x25519(secret, &base)
}

// ---- ChaCha20

fn quarter(state: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    state[a] = state[a].wrapping_add(state[b]);
    state[d] = (state[d] ^ state[a]).rotate_left(16);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_left(12);
    state[a] = state[a].wrapping_add(state[b]);
    state[d] = (state[d] ^ state[a]).rotate_left(8);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_left(7);
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// One block of the key stream.
fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let mut initial = [0u32; 16];
    initial[0] = 0x61707865;
    initial[1] = 0x3320646e;
    initial[2] = 0x79622d32;
    initial[3] = 0x6b206574;
    let mut i = 0;
    while i < 8 {
        initial[4 + i] = word(key, i * 4);
        i += 1;
    }
    initial[12] = counter;
    initial[13] = word(nonce, 0);
    initial[14] = word(nonce, 4);
    initial[15] = word(nonce, 8);
    let mut state = initial;
    let mut round = 0;
    while round < 10 {
        quarter(&mut state, 0, 4, 8, 12);
        quarter(&mut state, 1, 5, 9, 13);
        quarter(&mut state, 2, 6, 10, 14);
        quarter(&mut state, 3, 7, 11, 15);
        quarter(&mut state, 0, 5, 10, 15);
        quarter(&mut state, 1, 6, 11, 12);
        quarter(&mut state, 2, 7, 8, 13);
        quarter(&mut state, 3, 4, 9, 14);
        round += 1;
    }
    let mut out = [0u8; 64];
    let mut i = 0;
    while i < 16 {
        let bytes = state[i].wrapping_add(initial[i]).to_le_bytes();
        out[i * 4] = bytes[0];
        out[i * 4 + 1] = bytes[1];
        out[i * 4 + 2] = bytes[2];
        out[i * 4 + 3] = bytes[3];
        i += 1;
    }
    out
}

/// Encrypts or decrypts `data` in place: the two are the same.
fn chacha20(key: &[u8; 32], nonce: &[u8; 12], data: &mut [u8]) {
    let mut counter = 1u32;
    let mut at = 0;
    while at < data.len() {
        let stream = chacha20_block(key, counter, nonce);
        let mut i = 0;
        while i < 64 && at + i < data.len() {
            data[at + i] ^= stream[i];
            i += 1;
        }
        at += 64;
        counter = counter.wrapping_add(1);
    }
}

// ---- Poly1305

/// The state of a MAC in progress: the sum, in five limbs of 26 bits, and the key.
struct Poly1305 {
    h: [u64; 5],
    r: [u64; 5],
}

const LIMB: u64 = (1 << 26) - 1;

impl Poly1305 {
    fn new(key: &[u8]) -> Poly1305 {
        Poly1305 {
            h: [0; 5],
            r: [
                word(key, 0) as u64 & 0x3ffffff,
                (word(key, 3) as u64 >> 2) & 0x3ffff03,
                (word(key, 6) as u64 >> 4) & 0x3ffc0ff,
                (word(key, 9) as u64 >> 6) & 0x3f03fff,
                (word(key, 12) as u64 >> 8) & 0x00fffff,
            ],
        }
    }

    /// Takes in one block of 16 bytes.
    fn block(&mut self, block: &[u8; 16]) {
        let r = self.r;
        let s = [0, r[1] * 5, r[2] * 5, r[3] * 5, r[4] * 5];
        let h0 = self.h[0] + (word(block, 0) as u64 & LIMB);
        let h1 = self.h[1] + ((word(block, 3) as u64 >> 2) & LIMB);
        let h2 = self.h[2] + ((word(block, 6) as u64 >> 4) & LIMB);
        let h3 = self.h[3] + ((word(block, 9) as u64 >> 6) & LIMB);
        let h4 = self.h[4] + ((word(block, 12) as u64 >> 8) | 1 << 24);
        let d0 = h0 * r[0] + h1 * s[4] + h2 * s[3] + h3 * s[2] + h4 * s[1];
        let mut d1 = h0 * r[1] + h1 * r[0] + h2 * s[4] + h3 * s[3] + h4 * s[2];
        let mut d2 = h0 * r[2] + h1 * r[1] + h2 * r[0] + h3 * s[4] + h4 * s[3];
        let mut d3 = h0 * r[3] + h1 * r[2] + h2 * r[1] + h3 * r[0] + h4 * s[4];
        let mut d4 = h0 * r[4] + h1 * r[3] + h2 * r[2] + h3 * r[1] + h4 * r[0];
        d1 += d0 >> 26;
        d2 += d1 >> 26;
        d3 += d2 >> 26;
        d4 += d3 >> 26;
        let low = (d0 & LIMB) + (d4 >> 26) * 5;
        self.h = [low & LIMB, (d1 & LIMB) + (low >> 26), d2 & LIMB, d3 & LIMB, d4 & LIMB];
    }

    /// Takes in `bytes`, with zeros after them up to a whole block.
    fn padded(&mut self, bytes: &[u8]) {
        let mut at = 0;
        while at < bytes.len() {
            let mut block = [0u8; 16];
            let mut i = 0;
            while i < 16 && at + i < bytes.len() {
                block[i] = bytes[at + i];
                i += 1;
            }
            self.block(&block);
            at += 16;
        }
    }

    fn finish(self, key: &[u8]) -> [u8; 16] {
        let mut h = self.h;
        let mut over = h[1] >> 26;
        h[1] &= LIMB;
        let mut i = 2;
        while i < 5 {
            h[i] += over;
            over = h[i] >> 26;
            h[i] &= LIMB;
            i += 1;
        }
        h[0] += over * 5;
        over = h[0] >> 26;
        h[0] &= LIMB;
        h[1] += over;
        // h - p, which is taken if it didn't go below zero.
        let mut g = [0u64; 5];
        over = 5;
        let mut i = 0;
        while i < 5 {
            g[i] = h[i] + over;
            over = g[i] >> 26;
            g[i] &= LIMB;
            i += 1;
        }
        let take = 0u64.wrapping_sub(over);
        let mut i = 0;
        while i < 5 {
            h[i] = (h[i] & !take) | (g[i] & take);
            i += 1;
        }
        let low = h[0] | h[1] << 26 | h[2] << 52;
        let high = h[2] >> 12 | h[3] << 14 | h[4] << 40;
        let pad_low = u64::from_le_bytes([key[16], key[17], key[18], key[19], key[20], key[21], key[22], key[23]]);
        let pad_high = u64::from_le_bytes([key[24], key[25], key[26], key[27], key[28], key[29], key[30], key[31]]);
        let (low, carried) = low.overflowing_add(pad_low);
        let high = high.wrapping_add(pad_high).wrapping_add(carried as u64);
        let mut out = [0u8; 16];
        let low = low.to_le_bytes();
        let high = high.to_le_bytes();
        let mut i = 0;
        while i < 8 {
            out[i] = low[i];
            out[8 + i] = high[i];
            i += 1;
        }
        out
    }
}

fn tag(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], sealed: &[u8]) -> [u8; 16] {
    let one_time = chacha20_block(key, 0, nonce);
    let mut mac = Poly1305::new(&one_time);
    mac.padded(aad);
    mac.padded(sealed);
    let mut lengths = [0u8; 16];
    let aad_length = (aad.len() as u64).to_le_bytes();
    let sealed_length = (sealed.len() as u64).to_le_bytes();
    let mut i = 0;
    while i < 8 {
        lengths[i] = aad_length[i];
        lengths[8 + i] = sealed_length[i];
        i += 1;
    }
    mac.block(&lengths);
    mac.finish(&one_time)
}

/// ChaCha20-Poly1305 of RFC 8439: encrypts `data` in place and appends its tag.
pub fn seal(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], data: &mut Vec<u8>) {
    chacha20(key, nonce, data);
    let tag = tag(key, nonce, aad, data);
    data.extend_from_slice(&tag);
}

/// The reverse of `seal`: checks the tag at the end of `data`, removes it and
/// decrypts in place. It gives `false`, and leaves the data sealed, if the
/// tag is wrong.
pub fn open(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], data: &mut Vec<u8>) -> bool {
    if data.len() < 16 {
        return false;
    }
    let body = data.len() - 16;
    let expected = tag(key, nonce, aad, &data[..body]);
    let mut difference = 0u8;
    let mut i = 0;
    while i < 16 {
        difference |= expected[i] ^ data[body + i];
        i += 1;
    }
    if difference != 0 {
        return false;
    }
    data.truncate(body);
    chacha20(key, nonce, data);
    true
}
