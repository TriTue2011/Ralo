//! Pure-Rust RFC 7748 X25519 Montgomery ladder over GF(2^255 - 19) using 5x51-bit limbs.

const MASK51: u64 = (1_u64 << 51) - 1;
const A24: u64 = 121_665;

/// 4*p in 5x51-bit limbs so field subtraction never underflows for limbs < 2^52.
const FOUR_P: [u64; 5] = [
    (1_u64 << 53) - 76,
    (1_u64 << 53) - 4,
    (1_u64 << 53) - 4,
    (1_u64 << 53) - 4,
    (1_u64 << 53) - 4,
];

type Fe = [u64; 5];

const FE_ZERO: Fe = [0, 0, 0, 0, 0];
const FE_ONE: Fe = [1, 0, 0, 0, 0];

fn fe_from_bytes(mut bytes: [u8; 32]) -> Fe {
    bytes[31] &= 0x7F;
    let t0 = u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]);
    let t1 = u64::from_le_bytes([
        bytes[6], bytes[7], bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13],
    ]) >> 3;
    let t2 = u64::from_le_bytes([
        bytes[12], bytes[13], bytes[14], bytes[15], bytes[16], bytes[17], bytes[18], bytes[19],
    ]) >> 6;
    let t3 = u64::from_le_bytes([
        bytes[19], bytes[20], bytes[21], bytes[22], bytes[23], bytes[24], bytes[25], bytes[26],
    ]) >> 1;
    let t4 = u64::from_le_bytes([
        bytes[24], bytes[25], bytes[26], bytes[27], bytes[28], bytes[29], bytes[30], bytes[31],
    ]) >> 12;
    [t0 & MASK51, t1 & MASK51, t2 & MASK51, t3 & MASK51, t4 & MASK51]
}

fn fe_to_bytes(f: &Fe) -> [u8; 32] {
    let mut h = *f;
    for _ in 0..2 {
        let mut c = h[0] >> 51;
        h[0] &= MASK51;
        h[1] += c;
        c = h[1] >> 51;
        h[1] &= MASK51;
        h[2] += c;
        c = h[2] >> 51;
        h[2] &= MASK51;
        h[3] += c;
        c = h[3] >> 51;
        h[3] &= MASK51;
        h[4] += c;
        c = h[4] >> 51;
        h[4] &= MASK51;
        h[0] += c * 19;
    }

    let mut q = (h[0] + 19) >> 51;
    q = (h[1] + q) >> 51;
    q = (h[2] + q) >> 51;
    q = (h[3] + q) >> 51;
    q = (h[4] + q) >> 51;

    h[0] += 19 * q;
    let c0 = h[0] >> 51;
    h[0] &= MASK51;
    h[1] += c0;
    let c1 = h[1] >> 51;
    h[1] &= MASK51;
    h[2] += c1;
    let c2 = h[2] >> 51;
    h[2] &= MASK51;
    h[3] += c2;
    let c3 = h[3] >> 51;
    h[3] &= MASK51;
    h[4] += c3;
    h[4] &= MASK51;

    let s0 = h[0] | (h[1] << 51);
    let s1 = (h[1] >> 13) | (h[2] << 38);
    let s2 = (h[2] >> 26) | (h[3] << 25);
    let s3 = (h[3] >> 39) | (h[4] << 12);

    let mut out = [0_u8; 32];
    out[0..8].copy_from_slice(&s0.to_le_bytes());
    out[8..16].copy_from_slice(&s1.to_le_bytes());
    out[16..24].copy_from_slice(&s2.to_le_bytes());
    out[24..32].copy_from_slice(&s3.to_le_bytes());
    out
}

#[inline]
fn fe_add(a: &Fe, b: &Fe) -> Fe {
    [
        a[0] + b[0],
        a[1] + b[1],
        a[2] + b[2],
        a[3] + b[3],
        a[4] + b[4],
    ]
}

#[inline]
fn fe_sub(a: &Fe, b: &Fe) -> Fe {
    [
        a[0] + FOUR_P[0] - b[0],
        a[1] + FOUR_P[1] - b[1],
        a[2] + FOUR_P[2] - b[2],
        a[3] + FOUR_P[3] - b[3],
        a[4] + FOUR_P[4] - b[4],
    ]
}

#[inline]
fn fe_mul(a: &Fe, b: &Fe) -> Fe {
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

    let t0 = a0 * b0 + 19 * (a1 * b4 + a2 * b3 + a3 * b2 + a4 * b1);
    let mut t1 = a0 * b1 + a1 * b0 + 19 * (a2 * b4 + a3 * b3 + a4 * b2);
    let mut t2 = a0 * b2 + a1 * b1 + a2 * b0 + 19 * (a3 * b4 + a4 * b3);
    let mut t3 = a0 * b3 + a1 * b2 + a2 * b1 + a3 * b0 + 19 * (a4 * b4);
    let mut t4 = a0 * b4 + a1 * b3 + a2 * b2 + a3 * b1 + a4 * b0;

    let mut r = [0_u64; 5];
    let mut c = t0 >> 51;
    r[0] = (t0 as u64) & MASK51;
    t1 += c;
    c = t1 >> 51;
    r[1] = (t1 as u64) & MASK51;
    t2 += c;
    c = t2 >> 51;
    r[2] = (t2 as u64) & MASK51;
    t3 += c;
    c = t3 >> 51;
    r[3] = (t3 as u64) & MASK51;
    t4 += c;
    c = t4 >> 51;
    r[4] = (t4 as u64) & MASK51;

    let t0_final = (r[0] as u128) + c * 19;
    r[0] = (t0_final as u64) & MASK51;
    r[1] += (t0_final >> 51) as u64;
    r
}

#[inline]
fn fe_sq(a: &Fe) -> Fe {
    fe_mul(a, a)
}

#[inline]
fn fe_mul_a24(a: &Fe) -> Fe {
    let k = A24 as u128;
    let t0 = (a[0] as u128) * k;
    let mut t1 = (a[1] as u128) * k;
    let mut t2 = (a[2] as u128) * k;
    let mut t3 = (a[3] as u128) * k;
    let mut t4 = (a[4] as u128) * k;

    let mut r = [0_u64; 5];
    let mut c = t0 >> 51;
    r[0] = (t0 as u64) & MASK51;
    t1 += c;
    c = t1 >> 51;
    r[1] = (t1 as u64) & MASK51;
    t2 += c;
    c = t2 >> 51;
    r[2] = (t2 as u64) & MASK51;
    t3 += c;
    c = t3 >> 51;
    r[3] = (t3 as u64) & MASK51;
    t4 += c;
    c = t4 >> 51;
    r[4] = (t4 as u64) & MASK51;

    let t0_final = (r[0] as u128) + c * 19;
    r[0] = (t0_final as u64) & MASK51;
    r[1] += (t0_final >> 51) as u64;
    r
}

fn fe_sq_iter(a: &Fe, n: usize) -> Fe {
    let mut r = *a;
    for _ in 0..n {
        r = fe_sq(&r);
    }
    r
}

/// Computes z^(p - 2) = z^(2^255 - 21) via Fermat's Little Theorem.
fn fe_invert(z: &Fe) -> Fe {
    let z2 = fe_sq(z);
    let z4 = fe_sq(&z2);
    let z8 = fe_sq(&z4);
    let z9 = fe_mul(&z8, z);
    let z11 = fe_mul(&z9, &z2);
    let t0 = fe_sq(&z11);
    let z_5_0 = fe_mul(&t0, &z9);

    let t1 = fe_sq_iter(&z_5_0, 5);
    let z_10_0 = fe_mul(&t1, &z_5_0);

    let t2 = fe_sq_iter(&z_10_0, 10);
    let z_20_0 = fe_mul(&t2, &z_10_0);

    let t3 = fe_sq_iter(&z_20_0, 20);
    let z_40_0 = fe_mul(&t3, &z_20_0);

    let t4 = fe_sq_iter(&z_40_0, 10);
    let z_50_0 = fe_mul(&t4, &z_10_0);

    let t5 = fe_sq_iter(&z_50_0, 50);
    let z_100_0 = fe_mul(&t5, &z_50_0);

    let t6 = fe_sq_iter(&z_100_0, 100);
    let z_200_0 = fe_mul(&t6, &z_100_0);

    let t7 = fe_sq_iter(&z_200_0, 50);
    let z_250_0 = fe_mul(&t7, &z_50_0);

    let t8 = fe_sq_iter(&z_250_0, 5);
    fe_mul(&t8, &z11)
}

#[inline]
fn cswap(swap: u64, a: &mut Fe, b: &mut Fe) {
    let mask = 0_u64.wrapping_sub(swap & 1);
    for i in 0..5 {
        let diff = mask & (a[i] ^ b[i]);
        a[i] ^= diff;
        b[i] ^= diff;
    }
}

/// Computes RFC 7748 X25519 scalar multiplication `k * u`.
pub fn x25519(mut scalar: [u8; 32], u_coord: [u8; 32]) -> [u8; 32] {
    scalar[0] &= 248;
    scalar[31] &= 127;
    scalar[31] |= 64;

    let x_1 = fe_from_bytes(u_coord);
    let mut x_2 = FE_ONE;
    let mut z_2 = FE_ZERO;
    let mut x_3 = x_1;
    let mut z_3 = FE_ONE;
    let mut swap: u64 = 0;

    for t in (0..255_usize).rev() {
        let k_t = ((scalar[t / 8] >> (t & 7)) & 1) as u64;
        swap ^= k_t;
        cswap(swap, &mut x_2, &mut x_3);
        cswap(swap, &mut z_2, &mut z_3);
        swap = k_t;

        let a = fe_add(&x_2, &z_2);
        let aa = fe_sq(&a);
        let b = fe_sub(&x_2, &z_2);
        let bb = fe_sq(&b);
        let e = fe_sub(&aa, &bb);
        let c = fe_add(&x_3, &z_3);
        let d = fe_sub(&x_3, &z_3);
        let da = fe_mul(&d, &a);
        let cb = fe_mul(&c, &b);
        let da_plus_cb = fe_add(&da, &cb);
        let da_minus_cb = fe_sub(&da, &cb);

        x_3 = fe_sq(&da_plus_cb);
        z_3 = fe_mul(&x_1, &fe_sq(&da_minus_cb));
        x_2 = fe_mul(&aa, &bb);
        let a24_e = fe_mul_a24(&e);
        z_2 = fe_mul(&e, &fe_add(&aa, &a24_e));
    }

    cswap(swap, &mut x_2, &mut x_3);
    cswap(swap, &mut z_2, &mut z_3);

    let z_2_inv = fe_invert(&z_2);
    let res = fe_mul(&x_2, &z_2_inv);
    fe_to_bytes(&res)
}

/// Derives an X25519 public key from a 32-byte scalar using basepoint `u = 9`.
pub fn x25519_public_key(scalar: [u8; 32]) -> [u8; 32] {
    let mut base = [0_u8; 32];
    base[0] = 9;
    x25519(scalar, base)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_hex_32(s: &str) -> [u8; 32] {
        let mut out = [0_u8; 32];
        let bytes = s.as_bytes();
        assert_eq!(bytes.len(), 64);
        for i in 0..32 {
            out[i] = u8::from_str_radix(std::str::from_utf8(&bytes[i * 2..i * 2 + 2]).unwrap(), 16).unwrap();
        }
        out
    }

    #[test]
    fn rfc7748_section_5_2_vector_1() {
        let scalar = decode_hex_32("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4");
        let u = decode_hex_32("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c");
        let expected = decode_hex_32("c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552");
        assert_eq!(x25519(scalar, u), expected);
    }

    #[test]
    fn rfc7748_section_5_2_vector_2() {
        let scalar = decode_hex_32("4b66e9d4d1b4673c5ad22691957d6af5c11b6421e0ea01d42ca4169e7918ba0d");
        let u = decode_hex_32("e5210f12786811d3f4b7959d0538ae2c31dbe7106fc03c3efc4cd549c715a493");
        let expected = decode_hex_32("95cbde9476e8907d7aade45cb4b873f88b595a68799fa152e6f8f7647aac7957");
        assert_eq!(x25519(scalar, u), expected);
    }

    #[test]
    fn rfc7748_section_6_1_alice_bob_dh() {
        let alice_priv = decode_hex_32("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        let alice_pub_expected = decode_hex_32("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
        let bob_priv = decode_hex_32("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
        let bob_pub_expected = decode_hex_32("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
        let shared_expected = decode_hex_32("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");

        let alice_pub = x25519_public_key(alice_priv);
        let bob_pub = x25519_public_key(bob_priv);
        assert_eq!(alice_pub, alice_pub_expected);
        assert_eq!(bob_pub, bob_pub_expected);
        assert_eq!(x25519(alice_priv, bob_pub), shared_expected);
        assert_eq!(x25519(bob_priv, alice_pub), shared_expected);
    }
}
