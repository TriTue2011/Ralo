//! Đồng bộ lịch sử tin nhắn từ điện thoại Zalo (V1 pull_mobile_msg + ZDB4.0 + Sync V2 + lp_chat + get-last-msgs + Cloud/Group).
//! Không ghi khóa bí mật hoặc nội dung tin nhắn vào nhật ký.

use std::{
    cmp::Ordering as CmpOrdering,
    collections::{HashMap, HashSet, VecDeque},
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use aes::Aes256;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use cbc::cipher::{BlockDecryptMut, KeyIvInit, block_padding::NoPadding};
use flate2::read::{GzDecoder, ZlibDecoder};
use reqwest::StatusCode;
use rusqlite::Connection;
use serde_json::{Value, json};
use tokio::{
    sync::{Notify, mpsc},
    task::JoinHandle,
};

use crate::{
    auth,
    ingress::Ingress,
    storage::write_private_atomic,
};

use super::{
    contacts::Contacts,
    crypto,
    cursor::{Channel, Cursor, text},
    http::{ZaloEndpoints, ZaloHttp},
    session::Session,
    ws,
};

const MAX_SYNC_BYTES: usize = 256 * 1024 * 1024;
const MAX_DECOMPRESSED_BYTES: usize = 256 * 1024 * 1024;
const RSA_KEY_FILE: &str = "sync_rsa_identity.json";
const SYNC_DISPOSE_USER_CANCEL: u8 = 0;
const SYNC_DISPOSE_SUCCESS: u8 = 1;
const SYNC_DISPOSE_ERROR: u8 = 2;

const RSA_ALG_ID: &[u8] = &[
    0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00,
];

const SMALL_PRIMES: &[u64] = &[
    3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 41, 43, 47, 53, 59, 61, 67, 71, 73, 79, 83, 89, 97,
    101, 103, 107, 109, 113, 127, 131, 137, 139, 149, 151, 157, 163, 167, 173, 179, 181, 191, 193,
    197, 199, 211, 223, 227, 229, 233, 239, 241, 251, 257, 263, 269, 271, 277, 281, 283, 293, 307,
    311, 313, 317, 331, 337, 347, 349, 353, 359, 367, 373, 379, 383, 389, 397, 401, 409, 419, 421,
    431, 433, 439, 443, 449, 457, 461, 463, 467, 479, 487, 491, 499, 503, 509, 521, 523, 541,
];

// ---------------------------------------------------------------------------
// BigUint + Montgomery arithmetic + Pure-Rust RSA-2048
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BigUint {
    limbs: Vec<u64>,
}

impl Ord for BigUint {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        match self.limbs.len().cmp(&other.limbs.len()) {
            CmpOrdering::Equal => self
                .limbs
                .iter()
                .rev()
                .zip(other.limbs.iter().rev())
                .find_map(|(a, b)| match a.cmp(b) {
                    CmpOrdering::Equal => None,
                    ord => Some(ord),
                })
                .unwrap_or(CmpOrdering::Equal),
            ord => ord,
        }
    }
}

impl PartialOrd for BigUint {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl BigUint {
    pub fn zero() -> Self {
        Self { limbs: Vec::new() }
    }

    pub fn from_u64(v: u64) -> Self {
        if v == 0 {
            Self::zero()
        } else {
            Self { limbs: vec![v] }
        }
    }

    fn trim(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    pub fn from_be_bytes(bytes: &[u8]) -> Self {
        let mut limbs = Vec::with_capacity(bytes.len().div_ceil(8));
        for chunk in bytes.rchunks(8) {
            let mut arr = [0u8; 8];
            arr[8 - chunk.len()..].copy_from_slice(chunk);
            limbs.push(u64::from_be_bytes(arr));
        }
        let mut out = Self { limbs };
        out.trim();
        out
    }

    pub fn to_be_bytes(&self) -> Vec<u8> {
        if self.limbs.is_empty() {
            return vec![0];
        }
        let mut out = Vec::with_capacity(self.limbs.len() * 8);
        let top = self.limbs.last().unwrap().to_be_bytes();
        let skip = top.iter().position(|&b| b != 0).unwrap_or(8);
        out.extend_from_slice(&top[skip..]);
        for &limb in self.limbs[..self.limbs.len() - 1].iter().rev() {
            out.extend_from_slice(&limb.to_be_bytes());
        }
        out
    }

    pub fn to_be_bytes_padded(&self, len: usize) -> Vec<u8> {
        let raw = self.to_be_bytes();
        if raw.len() >= len {
            return raw[raw.len() - len..].to_vec();
        }
        let mut out = vec![0u8; len];
        out[len - raw.len()..].copy_from_slice(&raw);
        out
    }

    pub fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    pub fn is_one(&self) -> bool {
        self.limbs.len() == 1 && self.limbs[0] == 1
    }

    pub fn is_even(&self) -> bool {
        self.limbs.first().is_none_or(|&l| (l & 1) == 0)
    }

    pub fn bit_len(&self) -> usize {
        if let Some(&top) = self.limbs.last() {
            (self.limbs.len() - 1) * 64 + (64 - top.leading_zeros() as usize)
        } else {
            0
        }
    }

    fn bit(&self, idx: usize) -> bool {
        let limb_idx = idx / 64;
        if limb_idx >= self.limbs.len() {
            false
        } else {
            ((self.limbs[limb_idx] >> (idx % 64)) & 1) != 0
        }
    }

    fn trailing_zeros(&self) -> usize {
        for (i, &limb) in self.limbs.iter().enumerate() {
            if limb != 0 {
                return i * 64 + limb.trailing_zeros() as usize;
            }
        }
        0
    }

    fn shr(&self, bits: usize) -> Self {
        if bits == 0 || self.is_zero() {
            return self.clone();
        }
        let limb_shift = bits / 64;
        if limb_shift >= self.limbs.len() {
            return Self::zero();
        }
        let bit_shift = (bits % 64) as u32;
        let mut out = Vec::with_capacity(self.limbs.len() - limb_shift);
        if bit_shift == 0 {
            out.extend_from_slice(&self.limbs[limb_shift..]);
        } else {
            for i in limb_shift..self.limbs.len() {
                let low = self.limbs[i] >> bit_shift;
                let high = self
                    .limbs
                    .get(i + 1)
                    .map_or(0, |&v| v << (64 - bit_shift));
                out.push(low | high);
            }
        }
        let mut res = Self { limbs: out };
        res.trim();
        res
    }

    fn shl1_in_place(&mut self) {
        if self.limbs.is_empty() {
            return;
        }
        let mut carry = 0u64;
        for limb in &mut self.limbs {
            let next_carry = *limb >> 63;
            *limb = (*limb << 1) | carry;
            carry = next_carry;
        }
        if carry != 0 {
            self.limbs.push(carry);
        }
    }

    pub fn add(&self, other: &Self) -> Self {
        let max_len = self.limbs.len().max(other.limbs.len());
        let mut out = Vec::with_capacity(max_len + 1);
        let mut carry = 0u128;
        for i in 0..max_len {
            let a = self.limbs.get(i).copied().unwrap_or(0) as u128;
            let b = other.limbs.get(i).copied().unwrap_or(0) as u128;
            let sum = a + b + carry;
            out.push(sum as u64);
            carry = sum >> 64;
        }
        if carry > 0 {
            out.push(carry as u64);
        }
        let mut res = Self { limbs: out };
        res.trim();
        res
    }

    pub fn sub(&self, other: &Self) -> Self {
        assert!(self >= other);
        let mut out = Vec::with_capacity(self.limbs.len());
        let mut borrow = 0i128;
        for i in 0..self.limbs.len() {
            let a = self.limbs[i] as i128;
            let b = other.limbs.get(i).copied().unwrap_or(0) as i128;
            let diff = a - b - borrow;
            if diff < 0 {
                out.push((diff + (1i128 << 64)) as u64);
                borrow = 1;
            } else {
                out.push(diff as u64);
                borrow = 0;
            }
        }
        let mut res = Self { limbs: out };
        res.trim();
        res
    }

    pub fn mul(&self, other: &Self) -> Self {
        if self.is_zero() || other.is_zero() {
            return Self::zero();
        }
        let mut out = vec![0u64; self.limbs.len() + other.limbs.len()];
        for (i, &a) in self.limbs.iter().enumerate() {
            let mut carry = 0u128;
            for (j, &b) in other.limbs.iter().enumerate() {
                let prod = (a as u128) * (b as u128) + (out[i + j] as u128) + carry;
                out[i + j] = prod as u64;
                carry = prod >> 64;
            }
            out[i + other.limbs.len()] = carry as u64;
        }
        let mut res = Self { limbs: out };
        res.trim();
        res
    }

    pub fn div_rem(&self, divisor: &Self) -> (Self, Self) {
        assert!(!divisor.is_zero());
        if self < divisor {
            return (Self::zero(), self.clone());
        }
        let nbits = self.bit_len();
        let mut q = vec![0u64; self.limbs.len()];
        let mut r = Self::zero();
        for i in (0..nbits).rev() {
            r.shl1_in_place();
            if self.bit(i) {
                if r.limbs.is_empty() {
                    r.limbs.push(1);
                } else {
                    r.limbs[0] |= 1;
                }
            }
            if &r >= divisor {
                r = r.sub(divisor);
                q[i / 64] |= 1u64 << (i % 64);
            }
        }
        let mut q_big = Self { limbs: q };
        q_big.trim();
        (q_big, r)
    }

    pub fn rem_u64(&self, m: u64) -> u64 {
        let mut rem = 0u128;
        let m128 = m as u128;
        for &limb in self.limbs.iter().rev() {
            rem = ((rem << 64) | (limb as u128)) % m128;
        }
        rem as u64
    }

    pub fn mod_add(&self, other: &Self, m: &Self) -> Self {
        let a = if self >= m { self.div_rem(m).1 } else { self.clone() };
        let b = if other >= m { other.div_rem(m).1 } else { other.clone() };
        let sum = a.add(&b);
        if &sum >= m { sum.sub(m) } else { sum }
    }

    pub fn mod_sub(&self, other: &Self, m: &Self) -> Self {
        let a = if self >= m { self.div_rem(m).1 } else { self.clone() };
        let b = if other >= m { other.div_rem(m).1 } else { other.clone() };
        if a >= b {
            a.sub(&b)
        } else {
            m.sub(&b.sub(&a))
        }
    }

    pub fn mod_inv(a: &Self, m: &Self) -> Option<Self> {
        if m.is_zero() || m.is_one() {
            return None;
        }
        fn signed_add(lhs: (BigUint, bool), rhs: (BigUint, bool)) -> (BigUint, bool) {
            if lhs.1 == rhs.1 {
                let sum = lhs.0.add(&rhs.0);
                let neg = !sum.is_zero() && lhs.1;
                (sum, neg)
            } else if lhs.0 >= rhs.0 {
                let diff = lhs.0.sub(&rhs.0);
                let neg = !diff.is_zero() && lhs.1;
                (diff, neg)
            } else {
                let diff = rhs.0.sub(&lhs.0);
                let neg = !diff.is_zero() && rhs.1;
                (diff, neg)
            }
        }

        let mut r0 = m.clone();
        let mut r1 = a.div_rem(m).1;
        let mut t0 = (BigUint::zero(), false);
        let mut t1 = (BigUint::from_u64(1), false);

        while !r1.is_zero() {
            let (q, r2) = r0.div_rem(&r1);
            let qt = q.mul(&t1.0);
            let t2 = signed_add(t0, (qt, !t1.1 && !t1.0.is_zero()));
            r0 = r1;
            r1 = r2;
            t0 = t1;
            t1 = t2;
        }

        if !r0.is_one() {
            return None;
        }
        let mut res = t0.0;
        if res >= *m {
            res = res.div_rem(m).1;
        }
        if t0.1 && !res.is_zero() {
            res = m.sub(&res);
        }
        Some(res)
    }
}

fn cmp_limbs(a: &[u64], b: &[u64]) -> CmpOrdering {
    for (x, y) in a.iter().rev().zip(b.iter().rev()) {
        match x.cmp(y) {
            CmpOrdering::Equal => continue,
            ord => return ord,
        }
    }
    CmpOrdering::Equal
}

pub struct MontCtx {
    m: BigUint,
    k: usize,
    n0_inv: u64,
    r2: Vec<u64>,
}

impl MontCtx {
    pub fn new(m: &BigUint) -> Self {
        assert!(!m.is_zero() && !m.is_even());
        let k = m.limbs.len();
        let m0 = m.limbs[0];
        let mut inv = 1u64;
        for _ in 0..6 {
            inv = inv.wrapping_mul(2u64.wrapping_sub(m0.wrapping_mul(inv)));
        }
        let n0_inv = inv.wrapping_neg();
        let mut r2_val = BigUint::from_u64(1);
        for _ in 0..(2 * 64 * k) {
            r2_val = r2_val.mod_add(&r2_val, m);
        }
        let mut r2 = vec![0u64; k];
        r2[..r2_val.limbs.len()].copy_from_slice(&r2_val.limbs);
        Self {
            m: m.clone(),
            k,
            n0_inv,
            r2,
        }
    }

    fn to_padded(&self, v: &BigUint) -> Vec<u64> {
        let reduced = if v >= &self.m { v.div_rem(&self.m).1 } else { v.clone() };
        let mut out = vec![0u64; self.k];
        out[..reduced.limbs.len()].copy_from_slice(&reduced.limbs);
        out
    }

    pub fn mont_mul(&self, a: &[u64], b: &[u64]) -> Vec<u64> {
        let k = self.k;
        let mut t = vec![0u64; 2 * k + 1];
        for i in 0..k {
            let mut carry = 0u128;
            for j in 0..k {
                let prod = (a[i] as u128) * (b[j] as u128) + (t[i + j] as u128) + carry;
                t[i + j] = prod as u64;
                carry = prod >> 64;
            }
            t[i + k] = carry as u64;
        }
        for i in 0..k {
            let u = t[i].wrapping_mul(self.n0_inv);
            let mut carry = 0u128;
            for j in 0..k {
                let prod = (u as u128) * (self.m.limbs[j] as u128) + (t[i + j] as u128) + carry;
                t[i + j] = prod as u64;
                carry = prod >> 64;
            }
            let mut idx = i + k;
            while carry > 0 {
                let sum = (t[idx] as u128) + carry;
                t[idx] = sum as u64;
                carry = sum >> 64;
                idx += 1;
            }
        }
        let mut out = t[k..2 * k].to_vec();
        if t[2 * k] != 0 || cmp_limbs(&out, &self.m.limbs) != CmpOrdering::Less {
            let mut borrow = 0i128;
            for j in 0..k {
                let diff = (out[j] as i128) - (self.m.limbs[j] as i128) - borrow;
                if diff < 0 {
                    out[j] = (diff + (1i128 << 64)) as u64;
                    borrow = 1;
                } else {
                    out[j] = diff as u64;
                    borrow = 0;
                }
            }
        }
        out
    }

    fn to_mont(&self, v: &BigUint) -> Vec<u64> {
        let padded = self.to_padded(v);
        self.mont_mul(&padded, &self.r2)
    }

    fn from_mont(&self, a: &[u64]) -> BigUint {
        let mut one = vec![0u64; self.k];
        one[0] = 1;
        let mut limbs = self.mont_mul(a, &one);
        while limbs.last() == Some(&0) {
            limbs.pop();
        }
        BigUint { limbs }
    }

    fn mod_pow_mont(&self, base: &BigUint, exp: &BigUint) -> Vec<u64> {
        let base_m = self.to_mont(base);
        let mut acc = self.to_mont(&BigUint::from_u64(1));
        for i in (0..exp.bit_len()).rev() {
            acc = self.mont_mul(&acc, &acc);
            if exp.bit(i) {
                acc = self.mont_mul(&acc, &base_m);
            }
        }
        acc
    }

    pub fn mod_pow(&self, base: &BigUint, exp: &BigUint) -> BigUint {
        let acc = self.mod_pow_mont(base, exp);
        self.from_mont(&acc)
    }
}

fn is_probable_prime(n: &BigUint) -> bool {
    if n.bit_len() < 2 || n.is_even() {
        return n.limbs == [2];
    }
    for &p in SMALL_PRIMES {
        if n.limbs.len() == 1 && n.limbs[0] == p {
            return true;
        }
        if n.rem_u64(p) == 0 {
            return false;
        }
    }
    let one = BigUint::from_u64(1);
    let n_minus_1 = n.sub(&one);
    let s = n_minus_1.trailing_zeros();
    let d = n_minus_1.shr(s);
    let mont = MontCtx::new(n);
    let one_m = mont.to_mont(&one);
    let n1_m = mont.to_mont(&n_minus_1);

    let mut bases: Vec<BigUint> = [2u64, 3, 5, 7, 11, 13, 17, 19]
        .into_iter()
        .map(BigUint::from_u64)
        .filter(|b| b < &n_minus_1)
        .collect();
    let byte_len = n.bit_len().div_ceil(8);
    let mut buf = vec![0u8; byte_len];
    for _ in 0..16 {
        if getrandom::fill(&mut buf).is_ok() {
            let mut a = BigUint::from_be_bytes(&buf);
            if a >= n_minus_1 {
                a = a.div_rem(&n_minus_1).1;
            }
            if a > one {
                bases.push(a);
            }
        }
    }

    for a in bases {
        let mut x = mont.mod_pow_mont(&a, &d);
        if x == one_m || x == n1_m {
            continue;
        }
        let mut passed = false;
        for _ in 1..s {
            x = mont.mont_mul(&x, &x);
            if x == n1_m {
                passed = true;
                break;
            }
            if x == one_m {
                return false;
            }
        }
        if !passed {
            return false;
        }
    }
    true
}

fn generate_prime_1024() -> Result<BigUint, &'static str> {
    let mut bytes = [0u8; 128];
    loop {
        getrandom::fill(&mut bytes).map_err(|_| "khong_lay_duoc_ngau_nhien")?;
        bytes[0] |= 0xc0;
        bytes[127] |= 1;
        let p = BigUint::from_be_bytes(&bytes);
        if p.rem_u64(65537) == 1 {
            continue;
        }
        if is_probable_prime(&p) {
            return Ok(p);
        }
    }
}

#[derive(Clone)]
pub struct RsaIdentity {
    n: BigUint,
    e: BigUint,
    d: BigUint,
    p: BigUint,
    q: BigUint,
    dp: BigUint,
    dq: BigUint,
    qinv: BigUint,
}

fn der_len(len: usize) -> Vec<u8> {
    if len < 128 {
        vec![len as u8]
    } else if len <= 255 {
        vec![0x81, len as u8]
    } else {
        vec![0x82, (len >> 8) as u8, len as u8]
    }
}

fn der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let len = der_len(content.len());
    let mut out = Vec::with_capacity(1 + len.len() + content.len());
    out.push(tag);
    out.extend_from_slice(&len);
    out.extend_from_slice(content);
    out
}

fn der_integer(val: &BigUint) -> Vec<u8> {
    let mut bytes = val.to_be_bytes();
    if bytes.is_empty() {
        bytes.push(0);
    }
    if bytes[0] & 0x80 != 0 {
        bytes.insert(0, 0);
    }
    der_tlv(0x02, &bytes)
}

fn read_tlv(buf: &[u8], offset: usize) -> Option<(u8, &[u8], usize)> {
    let tag = *buf.get(offset)?;
    let len_byte = *buf.get(offset + 1)?;
    let (len, hdr) = if len_byte < 0x80 {
        (len_byte as usize, 2usize)
    } else {
        let count = (len_byte & 0x7f) as usize;
        if count == 0 || count > 4 {
            return None;
        }
        let mut len = 0usize;
        for i in 0..count {
            len = (len << 8) | (*buf.get(offset + 2 + i)? as usize);
        }
        (len, 2 + count)
    };
    let start = offset + hdr;
    let end = start.checked_add(len)?;
    if end > buf.len() {
        return None;
    }
    Some((tag, &buf[start..end], end))
}

fn read_der_int(buf: &[u8], offset: usize) -> Option<(BigUint, usize)> {
    let (tag, content, next) = read_tlv(buf, offset)?;
    if tag != 0x02 || content.is_empty() {
        return None;
    }
    Some((BigUint::from_be_bytes(content), next))
}

impl RsaIdentity {
    pub fn generate_rsa2048() -> Result<Self, &'static str> {
        let e = BigUint::from_u64(65537);
        let one = BigUint::from_u64(1);
        loop {
            let mut p = generate_prime_1024()?;
            let mut q = generate_prime_1024()?;
            if p == q {
                continue;
            }
            if p < q {
                std::mem::swap(&mut p, &mut q);
            }
            let n = p.mul(&q);
            if n.bit_len() != 2048 {
                continue;
            }
            let p1 = p.sub(&one);
            let q1 = q.sub(&one);
            let phi = p1.mul(&q1);
            let Some(d) = BigUint::mod_inv(&e, &phi) else {
                continue;
            };
            let dp = d.div_rem(&p1).1;
            let dq = d.div_rem(&q1).1;
            let Some(qinv) = BigUint::mod_inv(&q, &p) else {
                continue;
            };
            return Ok(Self {
                n,
                e,
                d,
                p,
                q,
                dp,
                dq,
                qinv,
            });
        }
    }

    pub fn spki_der(&self) -> Vec<u8> {
        let mut rsa_pub = Vec::new();
        rsa_pub.extend_from_slice(&der_integer(&self.n));
        rsa_pub.extend_from_slice(&der_integer(&self.e));
        let rsa_pub_seq = der_tlv(0x30, &rsa_pub);

        let mut bit_string = Vec::with_capacity(1 + rsa_pub_seq.len());
        bit_string.push(0x00);
        bit_string.extend_from_slice(&rsa_pub_seq);
        let bit_tlv = der_tlv(0x03, &bit_string);

        let mut spki = Vec::with_capacity(RSA_ALG_ID.len() + bit_tlv.len());
        spki.extend_from_slice(RSA_ALG_ID);
        spki.extend_from_slice(&bit_tlv);
        der_tlv(0x30, &spki)
    }

    pub fn pkcs8_pem(&self) -> String {
        let mut rsa_priv = Vec::new();
        rsa_priv.extend_from_slice(&der_integer(&BigUint::zero()));
        rsa_priv.extend_from_slice(&der_integer(&self.n));
        rsa_priv.extend_from_slice(&der_integer(&self.e));
        rsa_priv.extend_from_slice(&der_integer(&self.d));
        rsa_priv.extend_from_slice(&der_integer(&self.p));
        rsa_priv.extend_from_slice(&der_integer(&self.q));
        rsa_priv.extend_from_slice(&der_integer(&self.dp));
        rsa_priv.extend_from_slice(&der_integer(&self.dq));
        rsa_priv.extend_from_slice(&der_integer(&self.qinv));
        let rsa_priv_der = der_tlv(0x30, &rsa_priv);

        let mut pkcs8 = Vec::new();
        pkcs8.extend_from_slice(&der_integer(&BigUint::zero()));
        pkcs8.extend_from_slice(RSA_ALG_ID);
        pkcs8.extend_from_slice(&der_tlv(0x04, &rsa_priv_der));
        let der = der_tlv(0x30, &pkcs8);

        let b64 = STANDARD.encode(&der);
        let mut pem = String::from("-----BEGIN PRIVATE KEY-----\n");
        for chunk in b64.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(chunk).unwrap_or(""));
            pem.push('\n');
        }
        pem.push_str("-----END PRIVATE KEY-----\n");
        pem
    }

    pub fn from_pkcs8_pem(pem: &str) -> Option<Self> {
        let start = pem.find("-----BEGIN PRIVATE KEY-----")? + "-----BEGIN PRIVATE KEY-----".len();
        let end = pem[start..].find("-----END PRIVATE KEY-----")? + start;
        let b64: String = pem[start..end]
            .chars()
            .filter(|c| !c.is_ascii_whitespace())
            .collect();
        let der = STANDARD.decode(b64).ok()?;
        let (outer_tag, outer, outer_end) = read_tlv(&der, 0)?;
        if outer_tag != 0x30 || outer_end != der.len() {
            return None;
        }
        let (ver, off) = read_der_int(outer, 0)?;
        if !ver.is_zero() {
            return None;
        }
        let (alg_tag, _, off) = read_tlv(outer, off)?;
        if alg_tag != 0x30 {
            return None;
        }
        let (oct_tag, oct_bytes, _) = read_tlv(outer, off)?;
        if oct_tag != 0x04 {
            return None;
        }
        let (priv_tag, priv_seq, priv_end) = read_tlv(oct_bytes, 0)?;
        if priv_tag != 0x30 || priv_end != oct_bytes.len() {
            return None;
        }
        let (rsa_ver, off) = read_der_int(priv_seq, 0)?;
        if !rsa_ver.is_zero() {
            return None;
        }
        let (n, off) = read_der_int(priv_seq, off)?;
        let (e, off) = read_der_int(priv_seq, off)?;
        let (d, off) = read_der_int(priv_seq, off)?;
        let (p, off) = read_der_int(priv_seq, off)?;
        let (q, off) = read_der_int(priv_seq, off)?;
        let (dp, off) = read_der_int(priv_seq, off)?;
        let (dq, off) = read_der_int(priv_seq, off)?;
        let (qinv, _) = read_der_int(priv_seq, off)?;
        if n.bit_len() != 2048 || p.is_even() || q.is_even() || d.is_zero() || qinv.is_zero() {
            return None;
        }
        Some(Self {
            n,
            e,
            d,
            p,
            q,
            dp,
            dq,
            qinv,
        })
    }

    pub fn decrypt_pkcs1v15(&self, ciphertext: &[u8]) -> Result<Vec<u8>, &'static str> {
        let k = self.n.bit_len().div_ceil(8);
        if ciphertext.is_empty() || ciphertext.len() > k {
            return Err("do_dai_ban_ma_rsa_khong_hop_le");
        }
        let c = BigUint::from_be_bytes(ciphertext);
        if c >= self.n {
            return Err("ban_ma_rsa_vuot_mod");
        }
        let m1 = MontCtx::new(&self.p).mod_pow(&c, &self.dp);
        let m2 = MontCtx::new(&self.q).mod_pow(&c, &self.dq);
        let m2_mod_p = m2.div_rem(&self.p).1;
        let diff = m1.mod_sub(&m2_mod_p, &self.p);
        let h = self.qinv.mul(&diff).div_rem(&self.p).1;
        let m = m2.add(&h.mul(&self.q));
        let em = m.to_be_bytes_padded(k);

        if em.len() < 11 || em[0] != 0x00 || em[1] != 0x02 {
            return Err("dem_pkcs1_khong_hop_le");
        }
        let Some(sep_rel) = em[2..].iter().position(|&b| b == 0x00) else {
            return Err("thieu_dau_ngan_pkcs1");
        };
        if sep_rel < 8 {
            return Err("dem_pkcs1_qua_ngan");
        }
        Ok(em[2 + sep_rel + 1..].to_vec())
    }

    #[cfg(test)]
    pub(crate) fn encrypt_pkcs1v15_for_test(&self, plaintext: &[u8]) -> Vec<u8> {
        let k = self.n.bit_len().div_ceil(8);
        assert!(plaintext.len() + 11 <= k);
        let ps_len = k - 3 - plaintext.len();
        let mut em = Vec::with_capacity(k);
        em.push(0x00);
        em.push(0x02);
        let mut rnd = vec![0u8; ps_len];
        getrandom::fill(&mut rnd).unwrap();
        for b in &mut rnd {
            if *b == 0 {
                *b = 0x55;
            }
        }
        em.extend_from_slice(&rnd);
        em.push(0x00);
        em.extend_from_slice(plaintext);
        let m = BigUint::from_be_bytes(&em);
        let c = MontCtx::new(&self.n).mod_pow(&m, &self.e);
        c.to_be_bytes_padded(k)
    }
}

pub fn load_or_create_rsa_identity(dir: &Path) -> Result<RsaIdentity, &'static str> {
    let path = dir.join(RSA_KEY_FILE);
    if let Ok(raw) = std::fs::read_to_string(&path)
        && let Ok(v) = serde_json::from_str::<Value>(&raw)
        && let Some(pem) = v.get("private_pem").and_then(Value::as_str)
        && let Some(identity) = RsaIdentity::from_pkcs8_pem(pem)
    {
        return Ok(identity);
    }
    let identity = RsaIdentity::generate_rsa2048()?;
    let doc = json!({
        "private_pem": identity.pkcs8_pem(),
        "public_spki_b64": STANDARD.encode(identity.spki_der()),
    });
    let bytes = serde_json::to_vec_pretty(&doc).map_err(|_| "khong_ma_hoa_json_rsa")?;
    write_private_atomic(&path, &bytes).map_err(|_| "khong_luu_duoc_khoa_rsa")?;
    Ok(identity)
}

// ---------------------------------------------------------------------------
// Mobile Sync Control Event Parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MobileSyncControlEvent {
    TransferAfterLogin {
        temp_key: String,
    },
    WaitingConfirmOnPhone {
        sync_id: String,
    },
    UserConfirmed,
    UserRejected,
    MobileBusyRestoring,
    BackupReady {
        url: String,
        file_name: String,
        encrypted_key: String,
        checksum: String,
    },
    SyncV2Batch {
        url: String,
        sync_id: String,
        batch_type: u8,
        is_last: bool,
    },
    SyncV2EmptyDone {
        sync_id: String,
    },
    SyncV2MobileIdle {
        sync_id: String,
    },
    SyncV2Error {
        sync_id: String,
        err: i64,
        message: String,
        is_last: bool,
    },
}

fn uid_tail(uid: &str) -> String {
    if uid.is_empty() {
        return "-".to_owned();
    }
    let mut chars: Vec<char> = uid.chars().rev().take(4).collect();
    chars.reverse();
    chars.into_iter().collect()
}

fn log_sync(uid: &str, step: &str, detail: &str) {
    if detail.is_empty() {
        eprintln!("[dong_bo_dt] buoc={step} tai_khoan={}", uid_tail(uid));
    } else {
        eprintln!(
            "[dong_bo_dt] buoc={step} tai_khoan={} {detail}",
            uid_tail(uid)
        );
    }
}

fn json_i64(val: Option<&Value>) -> Option<i64> {
    val.and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_str()?.trim().parse::<i64>().ok())
            .or_else(|| v.as_bool().map(|b| if b { 1 } else { 0 }))
    })
}

fn parse_json_str(v: &Value) -> Value {
    if let Value::String(s) = v {
        serde_json::from_str::<Value>(s.trim()).unwrap_or_else(|_| v.clone())
    } else {
        v.clone()
    }
}

fn push_item_or_controls(item: &Value, candidates: &mut Vec<Value>) {
    if let Some(sub_val) = item.get("controls").map(parse_json_str)
        && let Some(sub_arr) = sub_val.as_array()
    {
        candidates.extend(sub_arr.iter().cloned());
    } else {
        candidates.push(item.clone());
    }
}

fn collect_sync_control_candidates(data_node: &Value) -> Vec<Value> {
    let has_known_key = data_node.get("controls").is_some()
        || data_node.get("items").is_some()
        || data_node.get("act_type").is_some()
        || data_node.get("actType").is_some()
        || data_node.get("content").is_some();
    let root_owned = if !has_known_key && !data_node.is_array() {
        if let Some(d) = data_node.get("data") {
            let parsed = parse_json_str(d);
            if parsed.is_object() || parsed.is_array() {
                parsed
            } else {
                data_node.clone()
            }
        } else {
            data_node.clone()
        }
    } else {
        data_node.clone()
    };

    let mut candidates = Vec::new();
    if let Some(ctrl_val) = root_owned.get("controls").map(parse_json_str)
        && let Some(arr) = ctrl_val.as_array()
    {
        candidates.extend(arr.iter().cloned());
    } else if let Some(items_val) = root_owned.get("items").map(parse_json_str)
        && let Some(arr) = items_val.as_array()
    {
        for item in arr {
            push_item_or_controls(item, &mut candidates);
        }
    } else if let Some(arr) = root_owned.as_array() {
        for item in arr {
            push_item_or_controls(item, &mut candidates);
        }
    } else {
        candidates.push(root_owned);
    }
    candidates
}

fn field_from<'a>(
    c: &'a Value,
    parsed_data: &'a Value,
    inner_data: Option<&'a Value>,
    keys: &[&str],
) -> Option<&'a Value> {
    for src in [Some(parsed_data), inner_data, Some(c)].into_iter().flatten() {
        for key in keys {
            if let Some(v) = src.get(*key)
                && !v.is_null()
            {
                return Some(v);
            }
        }
    }
    None
}

fn sanitize_ctrl_token(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(32)
        .collect()
}

fn parse_sync_control_item(item: &Value) -> (String, String, Option<MobileSyncControlEvent>) {
    let c = item
        .get("content")
        .map(parse_json_str)
        .unwrap_or_else(|| parse_json_str(item));
    let parsed_data = c.get("data").map(parse_json_str).unwrap_or(Value::Null);
    let inner_data = parsed_data
        .get("data")
        .map(parse_json_str)
        .filter(|v| v.is_object());
    let act_type = c
        .get("act_type")
        .or_else(|| c.get("actType"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let mut act = c
        .get("act")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            parsed_data
                .get("act")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            inner_data
                .as_ref()
                .and_then(|d| d.get("act"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            c.get("action")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            parsed_data
                .get("action")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_default()
        .to_ascii_lowercase();

    let accepted = matches!(
        act_type.as_str(),
        "transfer_msg" | "syncmsgmb" | "transfer_sync2" | "sync_msg" | "transfer_after_login"
    ) || matches!(act.as_str(), "transfer_after_login" | "syncmsg_info");

    if !accepted {
        return (act_type, act, None);
    }

    if act.is_empty() && act_type == "transfer_after_login" {
        act = "transfer_after_login".to_owned();
    }

    let inner_ref = inner_data.as_ref();
    let event = match act.as_str() {
        "transfer_after_login" => {
            field_from(&c, &parsed_data, inner_ref, &["temp_key", "tempKey", "tempkey"])
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|tk| MobileSyncControlEvent::TransferAfterLogin {
                    temp_key: tk.to_owned(),
                })
        }
        "user_confirm" => {
            match json_i64(field_from(
                &c,
                &parsed_data,
                inner_ref,
                &["user_action", "userAction"],
            ))
            .unwrap_or(-1)
            {
                1 | 3 => Some(MobileSyncControlEvent::UserConfirmed),
                2 => Some(MobileSyncControlEvent::MobileBusyRestoring),
                0 => Some(MobileSyncControlEvent::UserRejected),
                _ => None,
            }
        }
        "transfer_status" => {
            let st = json_i64(field_from(&c, &parsed_data, inner_ref, &["status"])).unwrap_or(-1);
            let sid = field_from(&c, &parsed_data, inner_ref, &["syncId", "sync_id"])
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            match st {
                2 => Some(MobileSyncControlEvent::SyncV2MobileIdle { sync_id: sid }),
                3 => Some(MobileSyncControlEvent::WaitingConfirmOnPhone { sync_id: sid }),
                4 | 5 => Some(MobileSyncControlEvent::UserConfirmed),
                6 | 7 => Some(MobileSyncControlEvent::UserRejected),
                8 => Some(MobileSyncControlEvent::MobileBusyRestoring),
                9 => Some(MobileSyncControlEvent::SyncV2Error {
                    sync_id: sid,
                    err: 1105,
                    message: "Điện thoại hết dung lượng trống".to_owned(),
                    is_last: true,
                }),
                10 => Some(MobileSyncControlEvent::SyncV2Error {
                    sync_id: sid,
                    err: 1107,
                    message: "Zalo trên điện thoại đã đăng xuất".to_owned(),
                    is_last: true,
                }),
                _ => None,
            }
        }
        "upload_batch" => {
            let err = json_i64(field_from(
                &c,
                &parsed_data,
                inner_ref,
                &["err", "errorCode"],
            ))
            .unwrap_or(0);
            let sid = field_from(&c, &parsed_data, inner_ref, &["syncId", "sync_id"])
                .and_then(Value::as_str)
                .unwrap_or("sync_v2_batch")
                .to_owned();
            let batch_type = json_i64(field_from(
                &c,
                &parsed_data,
                inner_ref,
                &["batchType", "batch_type"],
            ))
            .unwrap_or(0) as u8;
            let is_last = json_i64(field_from(
                &c,
                &parsed_data,
                inner_ref,
                &["isLast", "is_last"],
            ))
            .unwrap_or(0)
                == 1;
            if err != 0 {
                let message = field_from(
                    &c,
                    &parsed_data,
                    inner_ref,
                    &["errorMessage", "message"],
                )
                .and_then(Value::as_str)
                .unwrap_or("Điện thoại báo lỗi upload batch")
                .to_owned();
                Some(MobileSyncControlEvent::SyncV2Error {
                    sync_id: sid,
                    err,
                    message,
                    is_last: is_last || batch_type == 2,
                })
            } else {
                let url = field_from(&c, &parsed_data, inner_ref, &["msgUrl", "url"])
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                if !url.is_empty() {
                    Some(MobileSyncControlEvent::SyncV2Batch {
                        url,
                        sync_id: sid,
                        batch_type,
                        is_last,
                    })
                } else if is_last && act_type == "transfer_sync2" {
                    Some(MobileSyncControlEvent::SyncV2EmptyDone { sync_id: sid })
                } else {
                    Some(MobileSyncControlEvent::MobileBusyRestoring)
                }
            }
        }
        "transfer_error" => {
            let sid = field_from(&c, &parsed_data, inner_ref, &["syncId", "sync_id"])
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let err = json_i64(field_from(
                &c,
                &parsed_data,
                inner_ref,
                &["errorCode", "err"],
            ))
            .unwrap_or(-1);
            let batch_type = json_i64(field_from(
                &c,
                &parsed_data,
                inner_ref,
                &["batchType", "batch_type"],
            ))
            .unwrap_or(0) as u8;
            let is_last = json_i64(field_from(
                &c,
                &parsed_data,
                inner_ref,
                &["isLast", "is_last"],
            ))
            .unwrap_or(0)
                == 1;
            let message = field_from(
                &c,
                &parsed_data,
                inner_ref,
                &["errorMessage", "message"],
            )
            .and_then(Value::as_str)
            .unwrap_or("Điện thoại báo lỗi đồng bộ")
            .to_owned();
            Some(MobileSyncControlEvent::SyncV2Error {
                sync_id: sid,
                err,
                message,
                is_last: is_last || batch_type == 2,
            })
        }
        "syncmsg_info" => {
            let url = field_from(&c, &parsed_data, inner_ref, &["url"])
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let file_name = field_from(&c, &parsed_data, inner_ref, &["file_name", "fileName"])
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let encrypted_key = field_from(
                &c,
                &parsed_data,
                inner_ref,
                &["encrypted_key", "encryptedKey"],
            )
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
            let checksum = field_from(
                &c,
                &parsed_data,
                inner_ref,
                &["checksum_code", "checksum", "checksumCode"],
            )
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
            if !url.is_empty() {
                Some(MobileSyncControlEvent::BackupReady {
                    url,
                    file_name,
                    encrypted_key,
                    checksum,
                })
            } else {
                None
            }
        }
        _ => None,
    };

    (act_type, act, event)
}

pub fn extract_mobile_sync_controls(data_node: &Value) -> Vec<MobileSyncControlEvent> {
    collect_sync_control_candidates(data_node)
        .iter()
        .filter_map(|item| parse_sync_control_item(item).2)
        .collect()
}

fn inspect_unhandled_sync_controls(data_node: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for item in collect_sync_control_candidates(data_node) {
        let (act_type, act, ev) = parse_sync_control_item(&item);
        if ev.is_none() && (act_type.contains("sync") || act_type.contains("transfer")) {
            out.push((sanitize_ctrl_token(&act_type), sanitize_ctrl_token(&act)));
            if out.len() >= 8 {
                break;
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Payload Decoders: Decompress, ZDB4.0 Decrypt/Unpack, SQLite Import, Sync V2 Protobuf
// ---------------------------------------------------------------------------

pub fn decompress_sync_payload(buf: &[u8]) -> Vec<u8> {
    if buf.len() >= 2 && buf[0] == 0x1f && buf[1] == 0x8b {
        let mut out = Vec::new();
        if GzDecoder::new(buf)
            .take(MAX_DECOMPRESSED_BYTES as u64 + 1)
            .read_to_end(&mut out)
            .is_ok()
            && out.len() <= MAX_DECOMPRESSED_BYTES
        {
            return out;
        }
        return buf.to_vec();
    }
    if buf.len() >= 2 && buf[0] == 0x78 {
        let mut out = Vec::new();
        if ZlibDecoder::new(buf)
            .take(MAX_DECOMPRESSED_BYTES as u64 + 1)
            .read_to_end(&mut out)
            .is_ok()
            && out.len() <= MAX_DECOMPRESSED_BYTES
        {
            return out;
        }
    }
    buf.to_vec()
}

/// Các cách dựng (khoá AES-256, IV) từ khoá RSA giải ra; thử lần lượt, NHẬN cách nào ra đầu tệp «ZDB4.0\0» (kiểm bằng dữ liệu, không đoán).
/// Căn cứ APK (xe1/g.java:164-193, p60/e.java:2016-2021, s92/c.java:7,57): điện thoại sinh khoá ngẫu nhiên `bArr`, đổi thành chuỗi HEX HOA,
/// chép chuỗi đó vào bộ đệm 256 byte toàn 0 rồi đưa thư viện C `Zadb.backupDBBytePwdTask` mã hoá. Khoá 16 byte ⇒ 32 ký tự ⇒ khoá = 32 ký tự, phần sau toàn 0
/// (khớp đồng bộ tay chạy được với IV 0). Khoá 32 byte (đo 28/11: luồng PC hiện nay) ⇒ 64 ký tự ⇒ giả thuyết: khoá = ký tự 0..32, IV = ký tự 32..48.
fn zdb_key_candidates(raw_key: &[u8]) -> Vec<(&'static str, Vec<u8>, [u8; 16])> {
    let mut out = Vec::new();
    let hex_up: String = raw_key.iter().map(|b| format!("{b:02X}")).collect();
    let mut buf = [0u8; 256];
    let n = hex_up.len().min(256);
    buf[..n].copy_from_slice(&hex_up.as_bytes()[..n]);
    let mut iv_buf = [0u8; 16];
    iv_buf.copy_from_slice(&buf[32..48]);
    if hex_up.len() >= 32 {
        out.push(("hex_hoa_iv_dem", buf[..32].to_vec(), iv_buf));
        if iv_buf != [0u8; 16] { out.push(("hex_hoa_iv0", buf[..32].to_vec(), [0u8; 16])); }
    }
    if raw_key.len() >= 32 { out.push(("tho_32", raw_key[..32].to_vec(), [0u8; 16])); }
    out
}

pub fn decrypt_zdb_container(crypt_data: &[u8], raw_key: &[u8]) -> Result<Vec<u8>, &'static str> {
    let candidates = zdb_key_candidates(raw_key);
    if candidates.is_empty() {
        return Err("khoa_backup_khong_hop_le");
    }
    let mut first: Option<Vec<u8>> = None;
    for (_cach, key, iv) in &candidates {
        let out = decrypt_zdb_with_key(crypt_data, key, iv)?;
        if zdb4_magic(&out).is_some() {
            return Ok(out);
        }
        if first.is_none() { first = Some(out); }
    }
    // không cách nào ra ZDB4 ⇒ trả kết quả cách 1 để lớp trên báo sai_dinh_dang_zdb4 + nhật ký chẩn đoán
    Ok(first.unwrap_or_default())
}

fn decrypt_zdb_with_key(crypt_data: &[u8], key_32: &[u8], iv: &[u8; 16]) -> Result<Vec<u8>, &'static str> {
    if crypt_data.len() < 48 {
        return Err("goi_backup_qua_nho");
    }
    let mut decrypted = Vec::with_capacity(crypt_data.len());
    type Aes256CbcDec = cbc::Decryptor<Aes256>;

    for chunk in crypt_data.chunks(65536) {
        let rem = chunk.len() % 16;
        let aligned_len = chunk.len() - rem;
        if aligned_len > 0 {
            let mut buf = chunk[..aligned_len].to_vec();
            let dec = Aes256CbcDec::new_from_slices(key_32, iv)
                .map_err(|_| "khoa_aes_khong_hop_le")?;
            dec.decrypt_padded_mut::<NoPadding>(&mut buf)
                .map_err(|_| "giai_ma_zdb_that_bai")?;
            decrypted.extend_from_slice(&buf);
        }
        if rem > 0 {
            decrypted.extend_from_slice(&chunk[aligned_len..]);
        }
    }
    Ok(decrypted)
}

/// Giải nén khối XZ của bản sao lưu ZDB4.0 bằng `lzma-rs` (Rust thuần, như ctdozlite history_sync.rs:777-786).
/// 28/11 đo thật: bản cũ gọi chương trình `xz` ngoài — container/add-on không có ⇒ `khong_chay_duoc_xz`, đồng bộ ra 0 tin.
fn decompress_xz_subprocess(slice: &[u8]) -> Result<Vec<u8>, &'static str> {
    let end_pos = slice
        .windows(2)
        .rposition(|w| w == b"YZ")
        .map(|p| p + 2)
        .ok_or("thieu_chan_xz")?;
    let mut cursor = std::io::Cursor::new(&slice[..end_pos]);
    let mut out = Vec::new();
    lzma_rs::xz_decompress(&mut cursor, &mut out).map_err(|_| "giai_nen_xz_that_bai")?;
    Ok(out)
}

/// Magic ZDB4 chỉ 6 byte («ZDB4.0» | «ZDB4.1»), KHÔNG có \0: byte 6 là byte cao của `sizeInfo` (u32 BE) — bản sao lưu ≥ 16 MiB có byte này ≠ 0
/// (dịch ngược libzalosqlite.so 28/11: ghi magic 0x277acc..0x277b3c dài 6). Trả Some(phiên bản phụ 0|1).
pub fn zdb4_magic(b: &[u8]) -> Option<u8> {
    match b.get(..6) {
        Some(b"ZDB4.0") => Some(0),
        Some(b"ZDB4.1") => Some(1),
        _ => None,
    }
}

pub fn unpack_zdb4(decrypted: &[u8]) -> Result<Vec<(String, Vec<u8>)>, &'static str> {
    let Some(minor) = zdb4_magic(decrypted) else {
        return Err("sai_dinh_dang_zdb4");
    };
    // sizeInfo (offset 6, u32 BE) = độ dài phần ZDB4 hợp lệ; sau đó là rác giải mã của đuôi ExtraInfo không mã hoá.
    let size_info = decrypted.get(6..10).map(|b| u32::from_be_bytes(b.try_into().unwrap()) as usize).unwrap_or(0);
    let decrypted = if size_info >= 18 && size_info <= decrypted.len() { &decrypted[..size_info] } else { decrypted };
    let mut offset = 14usize;
    if offset + 4 > decrypted.len() {
        return Err("thieu_header_zdb4");
    }
    let n_files = u32::from_be_bytes(decrypted[offset..offset + 4].try_into().unwrap()) as usize;
    offset += 4;

    let mut toc = Vec::with_capacity(n_files.min(4096));
    for _ in 0..n_files {
        if offset + 4 > decrypted.len() {
            break;
        }
        let name_len =
            u32::from_be_bytes(decrypted[offset..offset + 4].try_into().unwrap()) as usize;
        offset += 4;
        if offset.checked_add(name_len).is_none_or(|e| e > decrypted.len()) {
            break;
        }
        let name = String::from_utf8_lossy(&decrypted[offset..offset + name_len]).into_owned();
        offset += name_len;
        if offset + 4 > decrypted.len() {
            break;
        }
        // ZDB4.0: cỡ tệp u32 BE; ZDB4.1: u64 LE (libzalosqlite.so 0x27ab60 / 0x27ea9c)
        let size = if minor == 1 {
            if offset + 8 > decrypted.len() {
                break;
            }
            let v = u64::from_le_bytes(decrypted[offset..offset + 8].try_into().unwrap()) as usize;
            offset += 8;
            v
        } else {
            let v = u32::from_be_bytes(decrypted[offset..offset + 4].try_into().unwrap()) as usize;
            offset += 4;
            v
        };
        toc.push((name, size));
    }
    if offset >= decrypted.len() {
        return Err("zdb4_het_du_lieu");
    }
    let comp_slice = &decrypted[offset..];
    let payload = if comp_slice.starts_with(&[0x1f, 0x8b]) || comp_slice.starts_with(&[0x78]) {
        decompress_sync_payload(comp_slice)
    } else if comp_slice.starts_with(&[0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00]) {
        decompress_xz_subprocess(comp_slice)?
    } else {
        comp_slice.to_vec()
    };

    let mut out = Vec::with_capacity(toc.len());
    let mut curr = 0usize;
    for (name, size) in toc {
        let Some(end) = curr.checked_add(size) else {
            break;
        };
        if end > payload.len() {
            break;
        }
        out.push((name, payload[curr..end].to_vec()));
        curr = end;
    }
    Ok(out)
}

fn sqlite_val_to_string(v: &rusqlite::types::Value) -> String {
    match v {
        rusqlite::types::Value::Integer(i) => i.to_string(),
        rusqlite::types::Value::Real(f) => (*f as i64).to_string(),
        rusqlite::types::Value::Text(s) => s.clone(),
        _ => String::new(),
    }
}

fn sqlite_val_to_i64(v: &rusqlite::types::Value) -> i64 {
    match v {
        rusqlite::types::Value::Integer(i) => *i,
        rusqlite::types::Value::Real(f) => *f as i64,
        rusqlite::types::Value::Text(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

fn parse_attach_type_value(at: &str) -> Value {
    at.trim()
        .parse::<i64>()
        .map_or_else(|_| json!(at), |n| json!(n))
}

fn insert_attach_ids(
    obj: &mut serde_json::Map<String, Value>,
    att: &ParsedProtoAttach,
    include_type: bool,
) {
    if let Some(cat_id) = att.cat_id && cat_id > 0 {
        obj.entry("catId".to_owned()).or_insert_with(|| json!(cat_id));
    }
    if let Some(id) = att.id && id > 0 {
        obj.entry("id".to_owned()).or_insert_with(|| json!(id));
    }
    if include_type && let Some(at) = &att.attach_type && !at.trim().is_empty() {
        obj.entry("type".to_owned())
            .or_insert_with(|| parse_attach_type_value(at));
    }
}

struct TempCleanup(PathBuf);

impl Drop for TempCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn open_temp_sqlite_bytes(db_bytes: &[u8]) -> Result<(TempCleanup, Connection), &'static str> {
    let mut rnd = [0u8; 8];
    let _ = getrandom::fill(&mut rnd);
    let hex: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let temp_path = std::env::temp_dir().join(format!("ralo_zdb_{}_{hex}.db", std::process::id()));
    std::fs::write(&temp_path, db_bytes).map_err(|_| "khong_ghi_duoc_db_tam")?;
    let cleanup = TempCleanup(temp_path.clone());
    let conn = Connection::open(&temp_path).map_err(|_| "khong_mo_duoc_db_sqlite")?;
    Ok((cleanup, conn))
}

/// Quét các `SenderId` dạng UIN (5-15 chữ số) trong `ChatContent` để ánh xạ qua `/api/znoise`.
fn collect_sqlite_sender_uins(db_bytes: &[u8], own_uid: &str, own_uin: &str) -> Vec<i64> {
    let Ok((_cleanup, conn)) = open_temp_sqlite_bytes(db_bytes) else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare("SELECT DISTINCT SenderId FROM ChatContent") else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |r| r.get::<_, rusqlite::types::Value>(0)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for val in rows.flatten() {
        let sender_str = sqlite_val_to_string(&val);
        let s = sender_str.trim();
        if (5..=15).contains(&s.len())
            && s.bytes().all(|b| b.is_ascii_digit())
            && s != "0"
            && s != own_uid
            && s != own_uin
        {
            if let Ok(n) = s.parse::<i64>() {
                if n > 0 {
                    out.push(n);
                }
            }
        }
    }
    out
}

pub fn import_sqlite_db_bytes(
    db_bytes: &[u8],
    is_group: bool,
    thread_id: &str,
    own_uid: &str,
    own_uin: &str,
    sender_map: Option<&HashMap<String, String>>,
) -> Result<(Value, serde_json::Map<String, Value>), &'static str> {
    let (_cleanup, conn) = open_temp_sqlite_bytes(db_bytes)?;
    let mut table_stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")
        .map_err(|_| "khong_doc_duoc_sqlite_master")?;
    let tables: Vec<String> = table_stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|_| "khong_doc_duoc_bang_sqlite")?
        .filter_map(Result::ok)
        .collect();

    let mut schema = serde_json::Map::new();
    for tbl in &tables {
        let escaped = tbl.replace('"', "\"\"");
        let count: u64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM \"{escaped}\""), [], |r| {
                r.get(0)
            })
            .unwrap_or(0);
        schema.insert(tbl.clone(), json!({ "rows": count }));
    }

    let mut batch_items = Vec::new();
    if tables.iter().any(|t| t == "ChatContent")
        && let Ok(mut stmt) = conn.prepare(
            "SELECT SenderId, CliMsgId, GlbMsgId, MsgStatus, MsgType, TimeStamp, MsgContent, BinNet \
             FROM ChatContent ORDER BY TimeStamp ASC",
        )
        && let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, rusqlite::types::Value>(0)?,
                row.get::<_, rusqlite::types::Value>(1)?,
                row.get::<_, rusqlite::types::Value>(2)?,
                row.get::<_, rusqlite::types::Value>(3)?,
                row.get::<_, rusqlite::types::Value>(4)?,
                row.get::<_, rusqlite::types::Value>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<Vec<u8>>>(7)?,
            ))
        })
    {
        for r in rows.flatten() {
            let (sender_v, cli_v, glb_v, _status_v, mtype_v, ts_v, content_opt, bin_net_opt) = r;
            let sender_str = sqlite_val_to_string(&sender_v);
            let cli_msg_id = sqlite_val_to_i64(&cli_v);
            let glb_msg_id = sqlite_val_to_i64(&glb_v);
            let msg_type_num = sqlite_val_to_i64(&mtype_v);
            let ts_val = sqlite_val_to_i64(&ts_v);

            let mapped_opt = sender_map
                .and_then(|m| m.get(&sender_str))
                .map(String::as_str)
                .filter(|s| !s.is_empty() && *s != "0");
            let is_outgoing = sender_str == "0"
                || (!own_uid.is_empty()
                    && (sender_str == own_uid || mapped_opt.is_some_and(|m| m == own_uid)))
                || (!own_uin.is_empty() && sender_str == own_uin);
            let uid_from = if is_outgoing {
                if own_uid.is_empty() {
                    "0".to_owned()
                } else {
                    own_uid.to_owned()
                }
            } else if is_group {
                if let Some(mapped) = mapped_opt {
                    mapped.to_owned()
                } else if !sender_str.is_empty() && sender_str != "0" {
                    sender_str
                } else {
                    thread_id.to_owned()
                }
            } else {
                thread_id.to_owned()
            };
            let id_to = if is_group || is_outgoing {
                thread_id.to_owned()
            } else if own_uid.is_empty() {
                "0".to_owned()
            } else {
                own_uid.to_owned()
            };

            let msg_id = if glb_msg_id > 0 {
                glb_msg_id.to_string()
            } else {
                cli_msg_id.to_string()
            };

            let mut text = content_opt.unwrap_or_default().trim().to_owned();
            let mut msg_type_str = match msg_type_num {
                3 | 4 | 31 => "chat.photo",
                6 => "chat.voice",
                10 => "chat.sticker",
                12 => "chat.link",
                19 | 25 => "chat.video.msg",
                22 => "share.file",
                23 => "chat.gif",
                36 => "chat.undo",
                _ => "webchat",
            };

            if text.is_empty()
                && let Some(bn) = &bin_net_opt
            {
                let s_latin = String::from_utf8_lossy(bn);
                if let Some(pos) = s_latin.find("maps.app.goo.gl") {
                    msg_type_str = "chat.link";
                    let sub = &s_latin[pos..];
                    let end_url = sub.find(['"', '}', '\\', ' ']).unwrap_or(sub.len());
                    text = format!("https://{}", &sub[..end_url]);
                }
            }
            let content_val: Value = if msg_type_num == 10 {
                let mut obj = if text.starts_with('{')
                    && let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text)
                {
                    map
                } else {
                    serde_json::Map::new()
                };
                let has_id = ["id", "stickerId", "sticker_id"]
                    .iter()
                    .any(|k| obj.contains_key(*k));
                let has_cat_id = ["catId", "cateId", "cat_id", "cate_id"]
                    .iter()
                    .any(|k| obj.contains_key(*k));
                if (!has_id || !has_cat_id)
                    && let Some(bn) = &bin_net_opt
                {
                    if let Some(Value::Object(map)) = serde_json::from_slice::<Value>(bn).ok() {
                        for (k, v) in map {
                            obj.entry(k).or_insert(v);
                        }
                    } else if let Some(att) = parse_proto_metadata(bn)
                        .and_then(|(atts, _)| {
                            atts.into_iter().find(|att| {
                                att.id.is_some_and(|v| v > 0) || att.cat_id.is_some_and(|v| v > 0)
                            })
                        })
                        .or_else(|| {
                            parse_proto_attach(bn).filter(|att| att.id.is_some_and(|v| v > 0))
                        })
                    {
                        insert_attach_ids(&mut obj, &att, true);
                    }
                }
                if !obj.is_empty() {
                    Value::Object(obj)
                } else if !text.is_empty() {
                    json!(text)
                } else {
                    Value::Object(serde_json::Map::new())
                }
            } else {
                if text.is_empty() {
                    text = match msg_type_num {
                        3 | 4 | 23 | 31 => "[Hình ảnh]".to_owned(),
                        6 => "[Tin nhắn thoại]".to_owned(),
                        12 => "[Liên kết]".to_owned(),
                        19 | 25 => "[Video]".to_owned(),
                        22 => "[Tập tin]".to_owned(),
                        _ => String::new(),
                    };
                }
                json!(text)
            };

            batch_items.push(json!({
                "uidFrom": uid_from,
                "idTo": id_to,
                "msgId": msg_id,
                "cliMsgId": cli_msg_id.to_string(),
                "globalMsgId": if glb_msg_id > 0 { glb_msg_id.to_string() } else { String::new() },
                "msgType": msg_type_str,
                "content": content_val,
                "ts": ts_val,
            }));
        }
    }

    let key = if is_group { "groupMsgs" } else { "msgs" };
    Ok((json!({ key: batch_items }), schema))
}

// ---------------------------------------------------------------------------
// Sync V2 Protobuf Parser
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone)]
pub struct ParsedProtoAttach {
    pub attach_type: Option<String>,
    pub ext_info: Option<String>,
    pub action: Option<String>,
    pub params: Option<String>,
    pub title: Option<String>,
    pub href: Option<String>,
    pub thumb: Option<String>,
    pub description: Option<String>,
    pub cat_id: Option<i32>,
    pub id: Option<i32>,
    pub child_number: Option<i32>,
    pub remains: Option<String>,
}

#[derive(Debug, Default, Clone)]
pub struct ParsedProtoQuote {
    pub owner_id: String,
    pub from_d: String,
    pub cli_msg_id: u64,
    pub global_msg_id: String,
    pub msg: String,
}

#[derive(Debug, Default)]
pub struct ParsedProtoMsg {
    pub sender_id: String,
    pub client_id: u64,
    pub msg_status: i32,
    pub msg_type: i32,
    pub timestamp: u64,
    pub global_id: String,
    pub content: String,
    pub attaches: Vec<ParsedProtoAttach>,
    pub quote: Option<ParsedProtoQuote>,
}

#[derive(Debug, Default)]
pub struct ParsedProtoPartition {
    pub id: String,
    pub messages: Vec<ParsedProtoMsg>,
}

fn parse_vli(buf: &[u8], mut offset: usize) -> Option<(u64, usize)> {
    let mut result: u64 = 0;
    let mut shift = 0;
    while offset < buf.len() {
        let b = buf[offset];
        offset += 1;
        result |= ((b & 0x7F) as u64) << shift;
        if (b & 0x80) == 0 {
            return Some((result, offset));
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
    None
}

fn skip_wire_field(buf: &[u8], wire_type: u64, offset: usize) -> Option<usize> {
    match wire_type {
        0 => parse_vli(buf, offset).map(|(_, next)| next),
        1 => offset.checked_add(8).filter(|&e| e <= buf.len()),
        2 => {
            let (len, next) = parse_vli(buf, offset)?;
            next.checked_add(len as usize).filter(|&e| e <= buf.len())
        }
        5 => offset.checked_add(4).filter(|&e| e <= buf.len()),
        _ => None,
    }
}

fn parse_proto_attach(buf: &[u8]) -> Option<ParsedProtoAttach> {
    let mut att = ParsedProtoAttach::default();
    let mut offset = 0;
    while offset < buf.len() {
        let (tag, next) = parse_vli(buf, offset)?;
        offset = next;
        let field_num = tag >> 3;
        let wire_type = tag & 0x07;
        match wire_type {
            0 => {
                let (val, next) = parse_vli(buf, offset)?;
                offset = next;
                match field_num {
                    9 => att.cat_id = Some(val as i32),
                    10 => att.id = Some(val as i32),
                    11 => att.child_number = Some(val as i32),
                    _ => {}
                }
            }
            2 => {
                let (len, next) = parse_vli(buf, offset)?;
                let end = next.checked_add(len as usize).filter(|&e| e <= buf.len())?;
                let s = String::from_utf8_lossy(&buf[next..end]).into_owned();
                offset = end;
                match field_num {
                    1 => att.attach_type = Some(s),
                    2 => att.ext_info = Some(s),
                    3 => att.action = Some(s),
                    4 => att.params = Some(s),
                    5 => att.title = Some(s),
                    6 => att.href = Some(s),
                    7 => att.thumb = Some(s),
                    8 => att.description = Some(s),
                    12 => att.remains = Some(s),
                    _ => {}
                }
            }
            _ => offset = skip_wire_field(buf, wire_type, offset)?,
        }
    }
    Some(att)
}

fn parse_proto_quote(buf: &[u8]) -> Option<ParsedProtoQuote> {
    let mut q = ParsedProtoQuote::default();
    let mut offset = 0;
    while offset < buf.len() {
        let (tag, next) = parse_vli(buf, offset)?;
        offset = next;
        let field_num = tag >> 3;
        let wire_type = tag & 0x07;
        match wire_type {
            0 => {
                let (val, next) = parse_vli(buf, offset)?;
                offset = next;
                if field_num == 5 {
                    q.cli_msg_id = val;
                }
            }
            2 => {
                let (len, next) = parse_vli(buf, offset)?;
                let end = next.checked_add(len as usize).filter(|&e| e <= buf.len())?;
                let s = String::from_utf8_lossy(&buf[next..end]).into_owned();
                offset = end;
                match field_num {
                    2 => q.owner_id = s,
                    4 => q.from_d = s,
                    6 => q.global_msg_id = s,
                    7 => q.msg = s,
                    _ => {}
                }
            }
            _ => offset = skip_wire_field(buf, wire_type, offset)?,
        }
    }
    Some(q)
}

fn parse_proto_metadata(buf: &[u8]) -> Option<(Vec<ParsedProtoAttach>, Option<ParsedProtoQuote>)> {
    let mut attaches = Vec::new();
    let mut quote = None;
    let mut offset = 0;
    while offset < buf.len() {
        let (tag, next) = parse_vli(buf, offset)?;
        offset = next;
        let field_num = tag >> 3;
        let wire_type = tag & 0x07;
        match wire_type {
            2 => {
                let (len, next) = parse_vli(buf, offset)?;
                let end = next.checked_add(len as usize).filter(|&e| e <= buf.len())?;
                if field_num == 1 {
                    if let Some(att) = parse_proto_attach(&buf[next..end]) {
                        attaches.push(att);
                    }
                } else if field_num == 4
                    && let Some(q) = parse_proto_quote(&buf[next..end])
                {
                    quote = Some(q);
                }
                offset = end;
            }
            _ => offset = skip_wire_field(buf, wire_type, offset)?,
        }
    }
    Some((attaches, quote))
}

fn parse_message(buf: &[u8]) -> Option<ParsedProtoMsg> {
    let mut msg = ParsedProtoMsg::default();
    let mut offset = 0;
    while offset < buf.len() {
        let (tag, next) = parse_vli(buf, offset)?;
        offset = next;
        let field_num = tag >> 3;
        let wire_type = tag & 0x07;
        match wire_type {
            0 => {
                let (val, next) = parse_vli(buf, offset)?;
                offset = next;
                match field_num {
                    2 => msg.client_id = val,
                    3 => msg.msg_status = val as i32,
                    4 => msg.msg_type = val as i32,
                    5 => msg.timestamp = val,
                    _ => {}
                }
            }
            2 => {
                let (len, next) = parse_vli(buf, offset)?;
                let end = next.checked_add(len as usize).filter(|&e| e <= buf.len())?;
                let bytes = &buf[next..end];
                offset = end;
                match field_num {
                    1 => msg.sender_id = String::from_utf8_lossy(bytes).into_owned(),
                    6 => msg.global_id = String::from_utf8_lossy(bytes).into_owned(),
                    7 => msg.content = String::from_utf8_lossy(bytes).into_owned(),
                    8 => {
                        if let Some((atts, q)) = parse_proto_metadata(bytes) {
                            msg.attaches.extend(atts);
                            if q.is_some() {
                                msg.quote = q;
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => offset = skip_wire_field(buf, wire_type, offset)?,
        }
    }
    Some(msg)
}

fn parse_partition(buf: &[u8]) -> Option<ParsedProtoPartition> {
    let mut part = ParsedProtoPartition::default();
    let mut offset = 0;
    while offset < buf.len() {
        let (tag, next) = parse_vli(buf, offset)?;
        offset = next;
        let field_num = tag >> 3;
        let wire_type = tag & 0x07;
        match (field_num, wire_type) {
            (1, 2) => {
                let (len, next) = parse_vli(buf, offset)?;
                let end = next.checked_add(len as usize).filter(|&e| e <= buf.len())?;
                part.id = String::from_utf8_lossy(&buf[next..end]).into_owned();
                offset = end;
            }
            (2, 2) => {
                let (len, next) = parse_vli(buf, offset)?;
                let end = next.checked_add(len as usize).filter(|&e| e <= buf.len())?;
                if let Some(m) = parse_message(&buf[next..end]) {
                    part.messages.push(m);
                }
                offset = end;
            }
            _ => offset = skip_wire_field(buf, wire_type, offset)?,
        }
    }
    Some(part)
}

pub fn parse_sync_chunk(buf: &[u8]) -> Option<Vec<ParsedProtoPartition>> {
    let mut parts = Vec::new();
    let mut offset = 0;
    while offset < buf.len() {
        let (tag, next) = parse_vli(buf, offset)?;
        offset = next;
        let field_num = tag >> 3;
        let wire_type = tag & 0x07;
        match (field_num, wire_type) {
            (2, 2) => {
                let (len, next) = parse_vli(buf, offset)?;
                let end = next.checked_add(len as usize).filter(|&e| e <= buf.len())?;
                if let Some(p) = parse_partition(&buf[next..end]) {
                    parts.push(p);
                }
                offset = end;
            }
            _ => offset = skip_wire_field(buf, wire_type, offset)?,
        }
    }
    Some(parts)
}

pub fn sync_chunks_to_json_batch(parts: Vec<ParsedProtoPartition>, own_uid: &str) -> Value {
    sync_chunks_to_json_batch_with_uin(parts, own_uid, "")
}

/// Chuyển các phân vùng Sync V2 sang JSON batch, nhận diện cả `own_uid` lẫn `own_uin` là tin của chính mình.
pub fn sync_chunks_to_json_batch_with_uin(
    parts: Vec<ParsedProtoPartition>,
    own_uid: &str,
    own_uin: &str,
) -> Value {
    let mut msgs = Vec::new();
    let mut group_msgs = Vec::new();

    for part in parts {
        let is_group = part.id.starts_with("group/");
        let raw_tid = part
            .id
            .strip_prefix("group/")
            .or_else(|| part.id.strip_prefix("oneone/"))
            .unwrap_or(&part.id)
            .trim()
            .to_owned();
        let fallback_peer = if !is_group {
            part.messages
                .iter()
                .map(|m| m.sender_id.trim())
                .find(|sid| {
                    !sid.is_empty()
                        && *sid != own_uid
                        && (own_uin.is_empty() || *sid != own_uin)
                        && *sid != "0"
                })
                .map(str::to_owned)
        } else {
            None
        };
        let thread_id = if !raw_tid.is_empty() {
            raw_tid
        } else {
            fallback_peer.unwrap_or_default()
        };
        if thread_id.is_empty() {
            continue;
        }

        for m in part.messages {
            let sid = m.sender_id.trim();
            let is_self = sid == "0"
                || (!own_uid.is_empty() && sid == own_uid)
                || (!own_uin.is_empty() && sid == own_uin);
            let uid_from = if is_self {
                if own_uid.is_empty() {
                    "0".to_owned()
                } else {
                    own_uid.to_owned()
                }
            } else if !sid.is_empty() {
                sid.to_owned()
            } else {
                thread_id.clone()
            };
            let id_to = if is_group || is_self {
                thread_id.clone()
            } else if own_uid.is_empty() {
                "0".to_owned()
            } else {
                own_uid.to_owned()
            };
            let msg_id = if !m.global_id.is_empty() && m.global_id != "0" {
                m.global_id.clone()
            } else {
                m.client_id.to_string()
            };
            let att = m.attaches.into_iter().next();
            let msg_type_str = match m.msg_type {
                2 => "chat.doodle",
                3 | 4 | 31 => "chat.photo",
                6 => "chat.voice",
                10 => "chat.sticker",
                12 => "chat.recommended",
                18 => "chat.location.new",
                19 | 25 => "chat.video.msg",
                22 => "share.file",
                23 => "chat.gif",
                26 => "group.poll",
                33 => "chat.delete",
                36 => "chat.undo",
                _ => "webchat",
            };
            let content_val = if let Some(ref a) = att {
                let mut obj = serde_json::Map::new();
                let mut parsed_sticker_json = false;
                if m.msg_type == 10
                    && m.content.trim().starts_with('{')
                    && let Some(Value::Object(map)) =
                        serde_json::from_str::<Value>(m.content.trim()).ok()
                {
                    obj.extend(map);
                    parsed_sticker_json = true;
                }
                if !parsed_sticker_json && !m.content.is_empty() {
                    obj.insert("msg".into(), json!(m.content));
                }
                if let Some(t) = &a.title {
                    obj.insert("title".into(), json!(t));
                }
                if let Some(h) = &a.href {
                    obj.insert("href".into(), json!(h));
                }
                if let Some(th) = &a.thumb {
                    obj.insert("thumb".into(), json!(th));
                }
                if let Some(act) = &a.action {
                    obj.insert("action".into(), json!(act));
                }
                if let Some(p) = &a.params {
                    obj.insert("params".into(), json!(p));
                }
                if let Some(d) = &a.description {
                    obj.insert("description".into(), json!(d));
                }
                insert_attach_ids(&mut obj, a, m.msg_type == 10);
                Value::Object(obj)
            } else if m.msg_type == 10 && m.content.trim().starts_with('{') {
                serde_json::from_str::<Value>(m.content.trim())
                    .ok()
                    .filter(Value::is_object)
                    .unwrap_or_else(|| json!(m.content))
            } else {
                json!(m.content)
            };

            let mut item = json!({
                "uidFrom": uid_from,
                "idTo": id_to,
                "msgId": msg_id,
                "cliMsgId": m.client_id.to_string(),
                "globalMsgId": m.global_id,
                "msgType": msg_type_str,
                "content": content_val,
                "ts": m.timestamp,
            });
            if let Some(q) = m.quote {
                item["quote"] = json!({
                    "ownerId": q.owner_id,
                    "fromD": q.from_d,
                    "cliMsgId": q.cli_msg_id.to_string(),
                    "globalMsgId": q.global_msg_id,
                    "msg": q.msg,
                });
            }
            if is_group {
                group_msgs.push(item);
            } else {
                msgs.push(item);
            }
        }
    }

    json!({
        "msgs": msgs,
        "groupMsgs": group_msgs,
    })
}

// ---------------------------------------------------------------------------
// Zalo HTTP & WS Sync Helpers
// ---------------------------------------------------------------------------

fn normalize_host(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        format!("https://{trimmed}")
    }
}

fn service_host(session: &Session, keys: &[&str], fallback: &str) -> String {
    for key in keys {
        if let Some(raw) = session.service(key).filter(|s| !s.trim().is_empty()) {
            return normalize_host(raw);
        }
    }
    fallback.to_owned()
}

fn service_url_with_identity(
    endpoints: &ZaloEndpoints,
    host: &str,
    path: &str,
    identity: (i64, i64),
) -> Result<reqwest::Url, String> {
    let mut url = endpoints
        .service_url(host, path)
        .map_err(|_| "url_khong_hop_le".to_owned())?;
    url.query_pairs_mut()
        .append_pair("zpw_ver", &identity.1.to_string())
        .append_pair("zpw_type", &identity.0.to_string());
    Ok(url)
}

async fn encrypted_request_detailed(
    is_post: bool,
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    host: &str,
    path: &str,
    body: &Value,
    timeout: Duration,
) -> Result<Value, String> {
    let mut url = service_url_with_identity(endpoints, host, path, identity)?;
    let enc = crypto::session_encrypt(session.encryption_key(), body)
        .map_err(|_| "khoa_ma_hoa_loi".to_owned())?;
    let (status, payload) = if is_post {
        let form = format!(
            "params={}",
            percent_encoding::utf8_percent_encode(&enc, percent_encoding::NON_ALPHANUMERIC)
        );
        http.post_form(url, form, timeout)
            .await
            .map_err(|err| format!("http:{err}"))?
    } else {
        url.query_pairs_mut().append_pair("params", &enc);
        http.get_json(url, timeout)
            .await
            .map_err(|err| format!("http:{err}"))?
    };
    if status != StatusCode::OK {
        return Err(format!("http_status:{}", status.as_u16()));
    }
    crypto::postlogin(&payload, session.encryption_key()).map_err(|err| match err {
        crypto::Error::Outer(Some(c)) => format!("zalo_outer:{c}"),
        crypto::Error::Inner(Some(c)) => format!("zalo_inner:{c}"),
        _ => "giai_ma_phan_hoi".to_owned(),
    })
}

async fn encrypted_get_detailed(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    host: &str,
    path: &str,
    body: &Value,
    timeout: Duration,
) -> Result<Value, String> {
    encrypted_request_detailed(
        false, endpoints, http, session, identity, host, path, body, timeout,
    )
    .await
}

async fn encrypted_post_detailed(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    host: &str,
    path: &str,
    body: &Value,
    timeout: Duration,
) -> Result<Value, String> {
    encrypted_request_detailed(
        true, endpoints, http, session, identity, host, path, body, timeout,
    )
    .await
}

pub async fn request_phone_sync(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    public_key: &str,
    temp_key: &str,
) -> Result<Value, String> {
    let host = service_host(session, &["file", "files"], "https://files-wpa.zalo.me");
    let pc_name = if session.computer_name().is_empty() {
        "ZaloPC"
    } else {
        session.computer_name()
    };
    let body = json!({
        "pc_name": pc_name,
        "public_key": public_key,
        "from_seq_id": 0,
        "is_retry": 0,
        "min_seq_id": 0,
        "temp_key": temp_key,
        "imei": session.device_id,
    });
    match encrypted_get_detailed(
        endpoints,
        http,
        session,
        identity,
        &host,
        "/api/message/pull_mobile_msg",
        &body,
        Duration::from_secs(20),
    )
    .await
    {
        Ok(dec) => Ok(dec),
        Err(err) => {
            log_sync(
                &session.uid_text(),
                "pull_mobile_thu_post",
                &format!("loi_get={err}"),
            );
            encrypted_post_detailed(
                endpoints,
                http,
                session,
                identity,
                &host,
                "/api/message/pull_mobile_msg",
                &body,
                Duration::from_secs(20),
            )
            .await
        }
    }
}

pub async fn cancel_phone_sync(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    public_key: &str,
) -> Result<Value, String> {
    let host = service_host(session, &["file", "files"], "https://files-wpa.zalo.me");
    let pc_name = if session.computer_name().is_empty() {
        "ZaloPC"
    } else {
        session.computer_name()
    };
    let body = json!({
        "pc_name": pc_name,
        "public_key": public_key,
        "imei": session.device_id,
    });
    encrypted_get_detailed(
        endpoints,
        http,
        session,
        identity,
        &host,
        "/api/message/cancel_pull_mobile_msg",
        &body,
        Duration::from_secs(15),
    )
    .await
}

pub async fn clean_sync(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    public_key: &str,
) -> Result<Value, String> {
    let host = service_host(session, &["file", "files"], "https://files-wpa.zalo.me");
    let body = json!({
        "public_key": public_key,
        "imei": session.device_id,
    });
    encrypted_get_detailed(
        endpoints,
        http,
        session,
        identity,
        &host,
        "/api/message/delete_snapshot_mobile_msg",
        &body,
        Duration::from_secs(15),
    )
    .await
}

pub async fn request_phone_sync_v2_http(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    req_id: &str,
    sync_data: &Value,
) -> Result<Value, String> {
    let host = service_host(session, &["file", "files"], "https://files-wpa.zalo.me");
    let body = json!({
        "reqId": req_id,
        "data": sync_data.to_string(),
    });
    match encrypted_get_detailed(
        endpoints,
        http,
        session,
        identity,
        &host,
        "/api/transfer-sync-v2/request-sync",
        &body,
        Duration::from_secs(20),
    )
    .await
    {
        Ok(dec) => Ok(dec),
        Err(_) => {
            encrypted_post_detailed(
                endpoints,
                http,
                session,
                identity,
                &host,
                "/api/transfer-sync-v2/request-sync",
                &body,
                Duration::from_secs(20),
            )
            .await
        }
    }
}

pub fn send_ws_sync_ack_delete(
    ws_outbound: &Arc<Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>>,
    sync_id: &str,
    reason: u8,
) -> bool {
    let now_ms = (auth::now() * 1000.0) as u64;
    let body = json!({
        "reqId": format!("req_591_{now_ms}"),
        "data": {
            "syncId": sync_id,
            "toDevice": 0,
            "reason": reason,
        }
    });
    let frame = ws::encode(591, 0, &body);
    let guard = ws_outbound.lock().unwrap();
    guard.as_ref().is_some_and(|tx| tx.send(frame).is_ok())
}

async fn resolve_znoise_map(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    file_names: &[String],
) -> Result<HashMap<String, (bool, String)>, String> {
    let mut fids = Vec::new();
    let mut gids = Vec::new();
    for name in file_names {
        let stem = name.trim_end_matches(".db");
        if let Some(rest) = stem.strip_prefix("group_") {
            if let Ok(gid) = rest.parse::<i64>() {
                gids.push(gid);
            }
        } else if let Ok(fid) = stem.parse::<i64>() {
            fids.push(fid);
        }
    }
    if fids.is_empty() && gids.is_empty() {
        return Ok(HashMap::new());
    }
    let body = json!({
        "fids": fids,
        "gids": gids,
    });
    let dec = encrypted_post_detailed(
        endpoints,
        http,
        session,
        identity,
        "https://zwid.api.zalo.me",
        "/api/znoise",
        &body,
        Duration::from_secs(20),
    )
    .await?;

    let data_node = dec.get("data").filter(|v| v.is_object()).unwrap_or(&dec);
    let mut map = HashMap::new();
    if let Some(arr) = data_node.get("fids").and_then(Value::as_array) {
        for (fid, val) in fids.iter().zip(arr.iter()) {
            let tid = text(val);
            if !tid.is_empty() && tid != "0" {
                map.insert(format!("{fid}.db"), (false, tid));
            }
        }
    }
    if let Some(arr) = data_node.get("gids").and_then(Value::as_array) {
        for (gid, val) in gids.iter().zip(arr.iter()) {
            let tid = text(val);
            if !tid.is_empty() && tid != "0" {
                map.insert(format!("group_{gid}.db"), (true, tid));
            }
        }
    }
    Ok(map)
}

/// Ánh xạ danh sách UIN người gửi trong nhóm sang UID chuẩn qua `/api/znoise` (tối đa 100 `fids` mỗi lô).
async fn resolve_znoise_fids(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    fids: &[i64],
) -> Result<HashMap<String, String>, String> {
    let mut map = HashMap::new();
    for chunk in fids.chunks(100) {
        let body = json!({
            "fids": chunk,
            "gids": [],
        });
        let dec = encrypted_post_detailed(
            endpoints,
            http,
            session,
            identity,
            "https://zwid.api.zalo.me",
            "/api/znoise",
            &body,
            Duration::from_secs(20),
        )
        .await?;
        let data_node = dec.get("data").filter(|v| v.is_object()).unwrap_or(&dec);
        if let Some(arr) = data_node.get("fids").and_then(Value::as_array) {
            for (fid, val) in chunk.iter().zip(arr.iter()) {
                let tid = text(val);
                if !tid.is_empty() && tid != "0" {
                    map.insert(fid.to_string(), tid);
                }
            }
        }
    }
    Ok(map)
}

fn unwrap_nested_json_data(val: &Value) -> Value {
    let mut cur = val.clone();
    if let Some(s) = cur.as_str()
        && let Ok(parsed) = serde_json::from_str::<Value>(s.trim())
    {
        cur = parsed;
    }
    if let Some(inner) = cur.get("data") {
        if let Some(s) = inner.as_str()
            && let Ok(parsed) = serde_json::from_str::<Value>(s.trim())
        {
            return parsed;
        }
        if inner.is_object() || inner.is_array() {
            return inner.clone();
        }
    }
    cur
}

fn normalize_cloud_batch(resp: &Value, is_group: bool, clean_id: &str) -> Value {
    let node = unwrap_nested_json_data(resp);
    let mut msgs = Vec::new();
    let mut group_msgs = Vec::new();

    if let Some(arr) = node.as_array() {
        for item in arr {
            if is_group {
                let mut m = item.clone();
                if text(&m["idTo"]).is_empty() {
                    m["idTo"] = json!(clean_id);
                }
                group_msgs.push(m);
            } else {
                msgs.push(item.clone());
            }
        }
    } else if let Some(obj) = node.as_object() {
        if let Some(arr) = obj.get("msgs").and_then(Value::as_array) {
            msgs.extend(arr.iter().cloned());
        }
        if let Some(arr) = obj.get("groupMsgs").and_then(Value::as_array) {
            for item in arr {
                let mut m = item.clone();
                if text(&m["idTo"]).is_empty() {
                    m["idTo"] = json!(clean_id);
                }
                group_msgs.push(m);
            }
        }
        if let Some(arr) = obj.get("messages").and_then(Value::as_array) {
            for item in arr {
                if is_group {
                    let mut m = item.clone();
                    if text(&m["idTo"]).is_empty() {
                        m["idTo"] = json!(clean_id);
                    }
                    group_msgs.push(m);
                } else {
                    msgs.push(item.clone());
                }
            }
        }
    }

    json!({
        "msgs": msgs,
        "groupMsgs": group_msgs,
    })
}

fn parse_cloud_page_meta(resp: &Value) -> (bool, bool, Option<String>) {
    let data_node = unwrap_nested_json_data(resp);
    let has_more = json_i64(data_node.get("hasMore")).unwrap_or(0) != 0;
    let is_old = json_i64(data_node.get("isOld")).unwrap_or(0) != 0;
    let last_msg_id = data_node
        .get("lastMsgId")
        .map(text)
        .filter(|s| !s.is_empty() && s != "0" && s.bytes().all(|b| b.is_ascii_digit()));
    (has_more, is_old, last_msg_id)
}

async fn drain_lp_chat(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    ingress: &Ingress,
    cancel_flag: &AtomicBool,
    valid: &AtomicBool,
) -> (usize, HashSet<(String, String)>, usize) {
    let mut added = 0usize;
    let mut threads = HashSet::new();
    let mut read_points = 0usize;

    let (msg_urls, _) = session.poll(Channel::Msg);
    if msg_urls.is_empty() {
        return (0, threads, 0);
    }
    let mut cursor = Cursor::default();

    for idx in 0..5 {
        if cancel_flag.load(Ordering::Acquire) || !valid.load(Ordering::Acquire) {
            break;
        }
        let base = &msg_urls[idx % msg_urls.len()];
        let Ok(mut url) = endpoints.server_url(base) else {
            break;
        };
        let path = format!("{}/", url.path().trim_end_matches('/'));
        url.set_path(&path);
        let existing = url.query().map(|q| format!("{q}&")).unwrap_or_default();
        url.set_query(Some(&format!(
            "{existing}zpw_ver={}&zpw_type={}&params={}&ts={}",
            identity.1,
            identity.0,
            cursor.param(),
            auth::now() as u64
        )));
        let Ok((status, payload)) = http.poll_json(url, Duration::from_secs(12)).await else {
            break;
        };
        if status != StatusCode::OK || payload.is_null() {
            break;
        }
        if let Some(code) = payload["error_code"].as_i64()
            && code != 0
        {
            break;
        }
        let Ok(data) = crypto::postlogin(&payload, session.encryption_key()) else {
            break;
        };
        if !data.is_object() {
            break;
        }
        cursor.update(&data);
        let more = json_i64(data.get("more")).unwrap_or(0);
        let reset = text(&data["resetLastActionId"]);
        let has_reset = !reset.is_empty() && reset != "0" && reset != "NaN";
        if let Ok(stats) = ingress.ingest_history(data).await {
            added += stats.added;
            threads.extend(stats.threads);
            read_points += stats.read_points;
        }
        if more == 0 && !has_reset {
            break;
        }
    }
    (added, threads, read_points)
}

fn normalize_last_msgs_payload(data: Value) -> Option<Value> {
    let has_direct = data.get("msgs").is_some()
        || data.get("groupMsgs").is_some()
        || data.get("statusMap").is_some();
    let normalized = if !has_direct && data.get("data").is_some() {
        unwrap_nested_json_data(&data)
    } else {
        data
    };
    normalized.is_object().then_some(normalized)
}

async fn fetch_last_msgs_chunk(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    host: &str,
    chunk: &[String],
) -> Result<Value, String> {
    let mut map = serde_json::Map::new();
    for id in chunk {
        let clean = id.trim_start_matches("group_").trim_start_matches('g');
        let key = if id.starts_with("group_") || id.starts_with('g') {
            format!("{clean}_1")
        } else {
            format!("{clean}_0")
        };
        map.insert(key, json!("1"));
    }
    let body = json!({
        "threadIdLocalMsgId": serde_json::to_string(&map).unwrap_or_else(|_| "{}".into()),
        "imei": session.device_id,
    });
    encrypted_get_detailed(
        endpoints,
        http,
        session,
        identity,
        host,
        "/api/preloadconvers/get-last-msgs",
        &body,
        Duration::from_secs(20),
    )
    .await
}

async fn sync_last_msgs(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    ingress: &Ingress,
    contacts: &Contacts,
    cancel_flag: &AtomicBool,
    valid: &AtomicBool,
) -> (usize, HashSet<(String, String)>, usize) {
    let host = service_host(
        session,
        &["convers", "convers_api", "conversation"],
        "https://tt-convers-wpa.chat.zalo.me",
    );
    let mut added = 0usize;
    let mut threads = HashSet::new();
    let mut read_points = 0usize;

    if let Ok(data) = fetch_last_msgs_chunk(endpoints, http, session, identity, &host, &[]).await
        && let Some(normalized) = normalize_last_msgs_payload(data)
        && let Ok(stats) = ingress.ingest_history(normalized).await
    {
        added += stats.added;
        threads.extend(stats.threads);
        read_points += stats.read_points;
    }

    let mut known_ids: Vec<String> = Vec::new();
    let mut seen_ids = HashSet::new();
    if let Ok(db_threads) = ingress.store.threads() {
        for t in db_threads {
            let tid = text(&t["thread_id"]);
            if tid.is_empty() {
                continue;
            }
            let key = if t["thread_type"] == "group" {
                format!("g{}", tid.trim_start_matches('g'))
            } else {
                tid
            };
            if seen_ids.insert(key.clone()) {
                known_ids.push(key);
            }
        }
    }
    let book = contacts.book();
    if let Some(gids) = book.group_ids() {
        for gid in gids {
            let key = format!("g{}", gid.trim_start_matches('g'));
            if seen_ids.insert(key.clone()) {
                known_ids.push(key);
            }
        }
    }
    if let Some(fids) = book.friend_ids() {
        for fid in fids {
            if !fid.is_empty() && seen_ids.insert(fid.clone()) {
                known_ids.push(fid);
            }
        }
    }

    for chunk in known_ids.chunks(25) {
        if cancel_flag.load(Ordering::Acquire) || !valid.load(Ordering::Acquire) {
            break;
        }
        if let Ok(data) =
            fetch_last_msgs_chunk(endpoints, http, session, identity, &host, chunk).await
            && let Some(normalized) = normalize_last_msgs_payload(data)
            && let Ok(stats) = ingress.ingest_history(normalized).await
        {
            added += stats.added;
            threads.extend(stats.threads);
            read_points += stats.read_points;
        }
    }

    (added, threads, read_points)
}

async fn fetch_cloud_page(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    host: &str,
    clean_id: &str,
    global_msg_id: &str,
    is_old: bool,
    is_send2me: bool,
) -> Result<Value, String> {
    let mut map = serde_json::Map::new();
    map.insert("groupId".into(), json!(clean_id));
    map.insert(
        "globalMsgId".into(),
        json!(if global_msg_id.is_empty() || global_msg_id == "0" {
            "9223372036854775808"
        } else {
            global_msg_id
        }),
    );
    map.insert("count".into(), json!(50));
    map.insert("msgIds".into(), json!([]));
    map.insert("imei".into(), json!(session.device_id));
    if is_send2me {
        map.insert("isOA".into(), json!(1));
    }
    map.insert("src".into(), json!(if is_old { 3 } else { 1 }));

    let ep = if is_old {
        "/api/cm/getoldv2"
    } else {
        "/api/cm/getrecentv2"
    };
    encrypted_get_detailed(
        endpoints,
        http,
        session,
        identity,
        host,
        ep,
        &Value::Object(map),
        Duration::from_secs(20),
    )
    .await
}

async fn sync_cloud_and_groups(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    ingress: &Ingress,
    contacts: &Contacts,
    cancel_flag: &AtomicBool,
    valid: &AtomicBool,
) -> (usize, HashSet<(String, String)>, usize) {
    let host = service_host(
        session,
        &["cloud_msg", "group_cloud_message"],
        "https://tt-group-cm.api.zaloapp.com",
    );
    let mut added = 0usize;
    let mut threads = HashSet::new();
    let mut read_points = 0usize;

    // (clean_id, is_group, is_send2me)
    let mut targets: Vec<(String, bool, bool)> = Vec::new();
    let mut seen = HashSet::new();
    let s2m = session.send2me_id().trim();
    if !s2m.is_empty() && seen.insert((false, s2m.to_owned())) {
        targets.push((s2m.to_owned(), false, true));
    }
    if let Ok(db_threads) = ingress.store.threads() {
        for t in db_threads {
            if t["thread_type"] == "group" {
                let clean = text(&t["thread_id"]).trim_start_matches('g').to_owned();
                if !clean.is_empty() && seen.insert((true, clean.clone())) {
                    targets.push((clean, true, false));
                }
            }
        }
    }
    if let Some(gids) = contacts.book().group_ids() {
        for gid in gids {
            let clean = gid.trim_start_matches('g').to_owned();
            if !clean.is_empty() && seen.insert((true, clean.clone())) {
                targets.push((clean, true, false));
            }
        }
    }

    for (clean_id, is_group, is_send2me) in targets {
        if cancel_flag.load(Ordering::Acquire) || !valid.load(Ordering::Acquire) {
            break;
        }
        let Ok(resp) = fetch_cloud_page(
            endpoints,
            http,
            session,
            identity,
            &host,
            &clean_id,
            "0",
            false,
            is_send2me,
        )
        .await
        else {
            continue;
        };
        let batch = normalize_cloud_batch(&resp, is_group, &clean_id);
        if let Ok(stats) = ingress.ingest_history(batch).await {
            added += stats.added;
            threads.extend(stats.threads);
            read_points += stats.read_points;
        }
        let (has_more, is_old, last_msg_id) = parse_cloud_page_meta(&resp);
        if has_more
            && let Some(cursor_id) = last_msg_id
            && !cancel_flag.load(Ordering::Acquire)
            && valid.load(Ordering::Acquire)
            && let Ok(old_resp) = fetch_cloud_page(
                endpoints,
                http,
                session,
                identity,
                &host,
                &clean_id,
                &cursor_id,
                is_old,
                is_send2me,
            )
            .await
        {
            let old_batch = normalize_cloud_batch(&old_resp, is_group, &clean_id);
            if let Ok(stats) = ingress.ingest_history(old_batch).await {
                added += stats.added;
                threads.extend(stats.threads);
                read_points += stats.read_points;
            }
        }
    }

    (added, threads, read_points)
}

// ---------------------------------------------------------------------------
// PhoneSync State Machine & Orchestrator
// ---------------------------------------------------------------------------

enum PendingBatch {
    Backup {
        url: String,
        file_name: String,
        encrypted_key: String,
    },
    V2 {
        url: String,
        sync_id: String,
        is_last: bool,
    },
}

struct SyncState {
    stage: &'static str,
    detail: String,
    progress: f64,
    added_messages: usize,
    synced_threads: usize,
    last_error: String,
    updated_at: f64,
    started_at: Option<f64>,
    files: Vec<String>,
    events: Vec<String>,
    schema: serde_json::Map<String, Value>,
    busy: bool,
    import_stage: &'static str,
    import_detail: String,

    temp_key: String,
    temp_key_seq: u64,
    last_dispatched_temp_key: String,
    auto_qr_pending: bool,
    v1_public_key: Option<String>,
    active_v2_sync_id: Option<String>,
    last_backup: Option<(String, String, String)>,
    confirmed: bool,
    rejected: bool,
    v2_done: bool,
    fatal_error: bool,
    seen_urls: HashSet<String>,
    pending_batches: VecDeque<PendingBatch>,
}

impl SyncState {
    fn new() -> Self {
        Self {
            stage: "idle",
            detail: String::new(),
            progress: 0.0,
            added_messages: 0,
            synced_threads: 0,
            last_error: String::new(),
            updated_at: 0.0,
            started_at: None,
            files: Vec::new(),
            events: Vec::new(),
            schema: serde_json::Map::new(),
            busy: false,
            import_stage: "idle",
            import_detail: "Chưa nhập".to_owned(),
            temp_key: String::new(),
            temp_key_seq: 0,
            last_dispatched_temp_key: String::new(),
            auto_qr_pending: false,
            v1_public_key: None,
            active_v2_sync_id: None,
            last_backup: None,
            confirmed: false,
            rejected: false,
            v2_done: false,
            fatal_error: false,
            seen_urls: HashSet::new(),
            pending_batches: VecDeque::new(),
        }
    }

    fn push_event(&mut self, name: impl Into<String>) {
        if self.events.len() >= 100 {
            self.events.remove(0);
        }
        self.events.push(name.into());
    }

    fn can_retry(&self) -> bool {
        !self.busy && (self.last_backup.is_some() || self.stage == "error")
    }

    fn to_json(&self) -> Value {
        json!({
            "stage": self.stage,
            "detail": self.detail,
            "progress": self.progress,
            "added_messages": self.added_messages,
            "synced_threads": self.synced_threads,
            "last_error": self.last_error,
            "updated_at": self.updated_at,
            "started_at": self.started_at,
            "files": self.files,
            "events": self.events,
            "schema": Value::Object(self.schema.clone()),
            "busy": self.busy,
            "can_retry": self.can_retry(),
            "import_state": {
                "stage": self.import_stage,
                "detail": self.import_detail,
            },
        })
    }
}

pub struct PhoneSync {
    dir: PathBuf,
    session: Session,
    endpoints: ZaloEndpoints,
    http: Arc<ZaloHttp>,
    identity: (i64, i64),
    ingress: Arc<Ingress>,
    contacts: Arc<Contacts>,
    valid: Arc<AtomicBool>,
    ws_outbound: Arc<Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>>,
    state: Mutex<SyncState>,
    notify: Notify,
    cancel_flag: AtomicBool,
    worker: Mutex<Option<JoinHandle<()>>>,
    timeouts: Mutex<(Duration, Duration)>,
    qr_wait_timeout: Mutex<Duration>,
}

impl PhoneSync {
    pub fn new(
        dir: PathBuf,
        session: Session,
        endpoints: ZaloEndpoints,
        http: Arc<ZaloHttp>,
        identity: (i64, i64),
        ingress: Arc<Ingress>,
        contacts: Arc<Contacts>,
        valid: Arc<AtomicBool>,
        ws_outbound: Arc<Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>>,
    ) -> Self {
        Self {
            dir,
            session,
            endpoints,
            http,
            identity,
            ingress,
            contacts,
            valid,
            ws_outbound,
            state: Mutex::new(SyncState::new()),
            notify: Notify::new(),
            cancel_flag: AtomicBool::new(false),
            worker: Mutex::new(None),
            timeouts: Mutex::new((Duration::from_secs(90), Duration::from_secs(180))),
            qr_wait_timeout: Mutex::new(Duration::from_secs(10)),
        }
    }

    #[cfg(test)]
    pub fn set_timeouts_for_test(&self, confirm: Duration, finish: Duration) {
        *self.timeouts.lock().unwrap() = (confirm, finish);
    }

    #[cfg(test)]
    pub fn set_qr_wait_timeout_for_test(&self, wait: Duration) {
        *self.qr_wait_timeout.lock().unwrap() = wait;
    }

    pub fn status(&self) -> Value {
        self.state.lock().unwrap().to_json()
    }

    pub fn start(self: &Arc<Self>) -> Result<Value, &'static str> {
        self.start_internal("thu_cong", false)
    }

    fn start_internal(
        self: &Arc<Self>,
        source: &'static str,
        server_only: bool,
    ) -> Result<Value, &'static str> {
        if !self.valid.load(Ordering::Acquire) {
            return Err("phien_khong_hoat_dong");
        }
        let own = self.session.uid_text();
        let (snapshot, was_auto_qr_pending) = {
            let mut st = self.state.lock().unwrap();
            if st.busy {
                return Err("dang_dong_bo");
            }
            let was_auto = st.auto_qr_pending;
            let has_queued = !st.pending_batches.is_empty();
            let now = auth::now();
            st.auto_qr_pending = false;
            if server_only && !has_queued {
                st.stage = "draining_queues";
                st.detail = "Đang đồng bộ tin nhắn từ máy chủ Zalo…".to_owned();
            } else {
                st.stage = "requesting";
                st.detail = "Đang chuẩn bị yêu cầu đồng bộ tới điện thoại…".to_owned();
            }
            st.progress = 5.0;
            st.added_messages = 0;
            st.synced_threads = 0;
            st.last_error.clear();
            st.started_at = Some(now);
            st.updated_at = now;
            st.files.clear();
            st.events.clear();
            st.schema.clear();
            st.busy = true;
            st.v1_public_key = None;
            st.active_v2_sync_id = None;
            st.confirmed = has_queued;
            st.rejected = false;
            st.v2_done = false;
            st.fatal_error = false;
            if !has_queued {
                st.seen_urls.clear();
                st.last_backup = None;
            }
            // temp_key là khoá MỘT LẦN điện thoại cấp ngay sau quét QR (transfer_after_login). Đo 28/11 11:43: đồng bộ tay gửi lại temp_key cũ
            // ⇒ điện thoại trả transfer_error ngay lập tức; đồng bộ tay không temp_key (tài khoản chính sáng 28/11) chạy được 12.504 tin.
            if source == "thu_cong" {
                st.temp_key.clear();
                st.last_dispatched_temp_key.clear();
            }
            log_sync(
                &own,
                "bat_dau",
                &format!(
                    "nguon={source} chi_may_chu={server_only} co_temp_key={} goi_cho={}",
                    !st.temp_key.is_empty(),
                    st.pending_batches.len()
                ),
            );
            (st.to_json(), was_auto)
        };
        self.cancel_flag.store(false, Ordering::Release);
        if was_auto_qr_pending {
            self.notify.notify_waiters();
        }
        let this = self.clone();
        let handle = tokio::spawn(async move {
            this.run_sync(server_only).await;
        });
        *self.worker.lock().unwrap() = Some(handle);
        Ok(snapshot)
    }

    pub fn retry(self: &Arc<Self>) -> Result<Value, &'static str> {
        let own = self.session.uid_text();
        let backup = {
            let mut st = self.state.lock().unwrap();
            if st.busy {
                return Err("dang_dong_bo");
            }
            if let Some(b) = st.last_backup.clone() {
                let now = auth::now();
                st.stage = "downloading";
                st.detail = "Đang thử tải lại gói sao lưu từ máy chủ…".to_owned();
                st.progress = 35.0;
                st.last_error.clear();
                st.updated_at = now;
                st.busy = true;
                Some((b, st.to_json()))
            } else if st.stage == "error" {
                None
            } else {
                return Err("khong_co_goi_de_thu_lai");
            }
        };
        let Some(((url, file_name, encrypted_key), snapshot)) = backup else {
            log_sync(&own, "thu_lai", "che_do=bat_dau_lai");
            return self.start();
        };
        log_sync(&own, "thu_lai", "che_do=backup");
        self.cancel_flag.store(false, Ordering::Release);
        let this = self.clone();
        let handle = tokio::spawn(async move {
            this.run_retry_backup(url, file_name, encrypted_key).await;
        });
        *self.worker.lock().unwrap() = Some(handle);
        Ok(snapshot)
    }

    async fn run_retry_backup(self: Arc<Self>, url: String, file_name: String, encrypted_key: String) {
        let own = self.session.uid_text();
        let dir = self.dir.clone();
        let rsa = match tokio::task::spawn_blocking(move || load_or_create_rsa_identity(&dir)).await {
            Ok(Ok(id)) => id,
            _ => {
                log_sync(&own, "rsa", "ok=false loi=loi_doc_khoa_rsa");
                let mut st = self.state.lock().unwrap();
                st.last_error = "loi_doc_khoa_rsa".to_owned();
                st.stage = "error";
                st.detail = "Không đọc được khoá RSA".to_owned();
                st.busy = false;
                st.updated_at = auth::now();
                return;
            }
        };
        let pub_key_b64 = STANDARD.encode(rsa.spki_der());
        let mut total_added = 0usize;
        let mut all_threads = HashSet::new();
        match self.process_backup_batch(&rsa, &pub_key_b64, &url, &file_name, &encrypted_key, &own).await {
            Ok((b_added, b_threads)) => {
                log_sync(
                    &own,
                    "tai_backup",
                    &format!("ok=true them={b_added} hoi_thoai={}", b_threads.len()),
                );
                total_added += b_added;
                all_threads.extend(b_threads);
            }
            Err(err) => {
                log_sync(&own, "tai_backup", &format!("ok=false loi={err}"));
                let mut st = self.state.lock().unwrap();
                st.last_error = err.to_owned();
                st.stage = "error";
                st.detail = format!("Thử tải lại thất bại ({err})");
                st.busy = false;
                st.updated_at = auth::now();
                return;
            }
        }
        let (srv_added, srv_threads) = self.run_server_and_cloud_phases().await;
        total_added += srv_added;
        all_threads.extend(srv_threads);
        if total_added > 0 {
            self.ingress.events.publish_for(
                &own,
                json!({ "type": "history_imported", "added": total_added, "at": auth::now() }),
            );
        }
        let mut st = self.state.lock().unwrap();
        st.added_messages = total_added;
        st.synced_threads = all_threads.len();
        st.stage = "done";
        st.progress = 100.0;
        st.detail = format!("Đồng bộ xong +{total_added} tin nhắn ({} hội thoại)", all_threads.len());
        st.busy = false;
        st.updated_at = auth::now();
        log_sync(
            &own,
            "xong",
            &format!("them={total_added} hoi_thoai={}", all_threads.len()),
        );
    }

    pub fn cancel(self: &Arc<Self>) -> Value {
        self.cancel_flag.store(true, Ordering::Release);
        let (v2_sid, v1_pub, snapshot) = {
            let mut st = self.state.lock().unwrap();
            let v2_sid = st.active_v2_sync_id.take();
            let v1_pub = st.v1_public_key.take();
            if st.busy {
                st.stage = "cancelled";
                st.detail = "Đã huỷ đồng bộ".to_owned();
                st.busy = false;
                st.updated_at = auth::now();
            }
            (v2_sid, v1_pub, st.to_json())
        };
        log_sync(
            &self.session.uid_text(),
            "huy",
            &format!("co_v2={} co_v1={}", v2_sid.is_some(), v1_pub.is_some()),
        );
        self.notify.notify_waiters();
        if let Some(sid) = v2_sid {
            let _ = send_ws_sync_ack_delete(&self.ws_outbound, &sid, SYNC_DISPOSE_USER_CANCEL);
        }
        if let Some(pub_k) = v1_pub
            && self.valid.load(Ordering::Acquire)
        {
            let (ep, http, sess, id) = (
                self.endpoints.clone(),
                self.http.clone(),
                self.session.clone(),
                self.identity,
            );
            tokio::spawn(async move {
                let _ = cancel_phone_sync(&ep, &http, &sess, id, &pub_k).await;
            });
        }
        snapshot
    }

    pub fn shutdown(&self) {
        self.cancel_flag.store(true, Ordering::Release);
        self.notify.notify_waiters();
        if let Some(handle) = self.worker.lock().unwrap().take() {
            handle.abort();
        }
        let mut st = self.state.lock().unwrap();
        st.busy = false;
        st.auto_qr_pending = false;
    }

    pub fn schedule_auto_sync_after_qr(self: &Arc<Self>) {
        if !self.valid.load(Ordering::Acquire) {
            return;
        }
        {
            let mut st = self.state.lock().unwrap();
            if st.busy || st.started_at.is_some() || st.auto_qr_pending {
                return;
            }
            st.auto_qr_pending = true;
        }
        let wait_dur = *self.qr_wait_timeout.lock().unwrap();
        let own = self.session.uid_text();
        log_sync(
            &own,
            "hen_sau_qr",
            &format!("cho_toi_da_ms={}", wait_dur.as_millis()),
        );

        let rsa_dir = self.dir.clone();
        tokio::task::spawn_blocking(move || {
            let _ = load_or_create_rsa_identity(&rsa_dir);
        });

        let this = self.clone();
        let handle = tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + wait_dur;
            loop {
                let notified = this.notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                {
                    let mut st = this.state.lock().unwrap();
                    if !this.valid.load(Ordering::Acquire)
                        || this.cancel_flag.load(Ordering::Acquire)
                    {
                        st.auto_qr_pending = false;
                        drop(st);
                        log_sync(&own, "hen_sau_qr_huy", "");
                        return;
                    }
                    if st.busy || st.started_at.is_some() {
                        st.auto_qr_pending = false;
                        return;
                    }
                    if !st.temp_key.is_empty() || !st.pending_batches.is_empty() {
                        st.auto_qr_pending = false;
                        drop(st);
                        let _ = this.start_internal("sau_qr", false);
                        return;
                    }
                }
                if tokio::time::Instant::now() >= deadline {
                    {
                        let mut st = this.state.lock().unwrap();
                        st.auto_qr_pending = false;
                    }
                    log_sync(&own, "hen_sau_qr_het_gio", "co_temp_key=false");
                    let _ = this.start_internal("sau_qr_may_chu", true);
                    return;
                }
                tokio::select! {
                    _ = &mut notified => {}
                    _ = tokio::time::sleep_until(deadline) => {}
                }
            }
        });
        let mut worker = self.worker.lock().unwrap();
        if worker.as_ref().is_none_or(JoinHandle::is_finished) {
            *worker = Some(handle);
        } else {
            handle.abort();
            drop(worker);
            let mut st = self.state.lock().unwrap();
            if !st.busy {
                st.auto_qr_pending = false;
            }
        }
    }

    pub fn handle_control_batch(self: &Arc<Self>, data: &Value) {
        let src = match data.get("_ws_cmd").and_then(Value::as_u64) {
            Some(c) => format!("ws_{c}"),
            None => "poll".to_owned(),
        };
        let events = extract_mobile_sync_controls(data);
        if events.is_empty() {
            let unhandled = inspect_unhandled_sync_controls(data);
            if !unhandled.is_empty() {
                log_sync(
                    &self.session.uid_text(),
                    "dieu_khien_la",
                    &format!("nguon={src} loai={unhandled:?}"),
                );
            }
            return;
        }
        let mut should_notify = false;
        let mut names: Vec<&'static str> = Vec::with_capacity(events.len());
        let (trigger_temp_key, trigger_drain) = {
            let mut st = self.state.lock().unwrap();
            let now = auth::now();
            for ev in events {
                match ev {
                    MobileSyncControlEvent::TransferAfterLogin { temp_key } => {
                        if temp_key != st.temp_key {
                            st.temp_key = temp_key;
                            st.temp_key_seq += 1;
                        }
                        st.push_event("transfer_after_login");
                        names.push("transfer_after_login");
                        should_notify = true;
                    }
                    MobileSyncControlEvent::WaitingConfirmOnPhone { sync_id } => {
                        if !sync_id.is_empty() && st.active_v2_sync_id.is_none() {
                            st.active_v2_sync_id = Some(sync_id);
                        }
                        if st.busy {
                            st.stage = "waiting_phone";
                            st.detail = "Đang chờ xác nhận trên điện thoại…".to_owned();
                            st.progress = st.progress.max(20.0);
                        }
                        st.push_event("waiting_confirm");
                        names.push("waiting_confirm");
                        should_notify = true;
                    }
                    MobileSyncControlEvent::UserConfirmed => {
                        st.confirmed = true;
                        if st.busy {
                            st.stage = "receiving";
                            st.detail = "Điện thoại đã xác nhận đồng bộ…".to_owned();
                            st.progress = st.progress.max(35.0);
                        }
                        st.push_event("user_confirm");
                        names.push("user_confirm");
                        should_notify = true;
                    }
                    MobileSyncControlEvent::UserRejected => {
                        st.rejected = true;
                        st.last_error = "Người dùng đã từ chối đồng bộ trên điện thoại".to_owned();
                        st.push_event("user_rejected");
                        names.push("user_rejected");
                        should_notify = true;
                    }
                    MobileSyncControlEvent::MobileBusyRestoring => {
                        if st.busy {
                            st.stage = "receiving";
                            st.detail = "Điện thoại đang chuẩn bị dữ liệu đồng bộ…".to_owned();
                            st.progress = st.progress.max(40.0);
                        }
                        st.push_event("busy_restoring");
                        names.push("busy_restoring");
                        should_notify = true;
                    }
                    MobileSyncControlEvent::BackupReady {
                        url,
                        file_name,
                        encrypted_key,
                        ..
                    } => {
                        st.confirmed = true;
                        st.last_backup = Some((url.clone(), file_name.clone(), encrypted_key.clone()));
                        names.push("syncmsg_info");
                        if st.seen_urls.insert(url.clone()) {
                            st.pending_batches.push_back(PendingBatch::Backup {
                                url,
                                file_name,
                                encrypted_key,
                            });
                            st.push_event("syncmsg_info");
                            should_notify = true;
                        }
                    }
                    MobileSyncControlEvent::SyncV2Batch {
                        url,
                        sync_id,
                        batch_type,
                        is_last,
                    } => {
                        st.confirmed = true;
                        names.push("upload_batch");
                        let dedup_key = format!("v2:{sync_id}:{batch_type}:{url}");
                        if st.seen_urls.insert(dedup_key) {
                            st.pending_batches.push_back(PendingBatch::V2 {
                                url,
                                sync_id,
                                is_last,
                            });
                            st.push_event("upload_batch");
                            should_notify = true;
                        }
                    }
                    MobileSyncControlEvent::SyncV2EmptyDone { .. } => {
                        st.confirmed = true;
                        st.v2_done = true;
                        st.push_event("sync_v2_empty_done");
                        names.push("sync_v2_empty_done");
                        should_notify = true;
                    }
                    MobileSyncControlEvent::SyncV2MobileIdle { .. } => {
                        st.push_event("mobile_idle");
                        names.push("mobile_idle");
                        should_notify = true;
                    }
                    MobileSyncControlEvent::SyncV2Error {
                        message, is_last, ..
                    } => {
                        st.last_error = message;
                        if is_last {
                            st.fatal_error = true;
                        }
                        st.push_event("transfer_error");
                        names.push("transfer_error");
                        should_notify = true;
                    }
                }
            }
            st.updated_at = now;
            let trigger_temp_key = !st.busy
                && !st.auto_qr_pending
                && !st.temp_key.is_empty()
                && st.temp_key != st.last_dispatched_temp_key;
            let trigger_drain = !trigger_temp_key
                && !st.busy
                && !st.auto_qr_pending
                && !st.pending_batches.is_empty();
            (trigger_temp_key, trigger_drain)
        };
        log_sync(
            &self.session.uid_text(),
            "nhan_dieu_khien",
            &format!("nguon={src} su_kien={names:?} so_luong={}", names.len()),
        );
        if should_notify {
            self.notify.notify_waiters();
        }
        if trigger_temp_key
            && self.valid.load(Ordering::Acquire)
            && !self.cancel_flag.load(Ordering::Acquire)
        {
            let _ = self.start_internal("transfer_after_login", false);
        } else if trigger_drain
            && self.valid.load(Ordering::Acquire)
            && !self.cancel_flag.load(Ordering::Acquire)
        {
            let _ = self.start_internal("goi_cho_muon", true);
        }
    }

    pub async fn import_local(self: &Arc<Self>) -> Result<Value, &'static str> {
        if !self.valid.load(Ordering::Acquire) {
            return Err("phien_khong_hoat_dong");
        }
        {
            let mut st = self.state.lock().unwrap();
            if st.busy {
                return Err("dang_dong_bo");
            }
            let now = auth::now();
            st.busy = true;
            st.import_stage = "running";
            st.import_detail = "Đang nhập lịch sử vào khung chat…".to_owned();
            st.stage = "importing_local";
            st.detail = "Đang nhập lịch sử từ tệp cục bộ & máy chủ Zalo…".to_owned();
            st.progress = 10.0;
            st.last_error.clear();
            st.started_at = Some(now);
            st.updated_at = now;
            st.files.clear();
            st.schema.clear();
        }
        self.cancel_flag.store(false, Ordering::Release);

        let own = self.session.uid_text();
        let own_uin = self.session.uin_text();
        log_sync(&own, "nhap_cuc_bo", "bat_dau=true");
        let mut total_added = 0usize;
        let mut all_threads = HashSet::new();

        let import_dir = self.dir.join("import");
        if import_dir.is_dir()
            && let Ok(entries) = std::fs::read_dir(&import_dir)
        {
            for entry in entries.flatten() {
                if self.cancel_flag.load(Ordering::Acquire) {
                    break;
                }
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_owned();
                if name.starts_with("messages") && name.ends_with(".db") {
                    continue;
                }
                if name.ends_with(".db")
                    && let Ok(bytes) = std::fs::read(&path)
                {
                    let stem = name.trim_end_matches(".db");
                    let (is_group, tid) = if let Some(g) = stem.strip_prefix("group_") {
                        (true, g.to_owned())
                    } else {
                        (false, stem.to_owned())
                    };
                    if let Ok((batch, schema_map)) =
                        import_sqlite_db_bytes(&bytes, is_group, &tid, &own, &own_uin, None)
                    {
                        {
                            let mut st = self.state.lock().unwrap();
                            st.files.push(name.clone());
                            st.schema.insert(name, Value::Object(schema_map));
                        }
                        if let Ok(stats) = self.ingress.ingest_history(batch).await {
                            total_added += stats.added;
                            all_threads.extend(stats.threads);
                        }
                    }
                }
            }
        }

        let (srv_added, srv_threads) = self.run_server_and_cloud_phases().await;
        total_added += srv_added;
        all_threads.extend(srv_threads);

        if total_added > 0 {
            self.ingress.events.publish_for(
                &own,
                json!({
                    "type": "history_imported",
                    "added": total_added,
                    "at": auth::now(),
                }),
            );
        }

        let snapshot = {
            let mut st = self.state.lock().unwrap();
            let cancelled = self.cancel_flag.load(Ordering::Acquire);
            st.added_messages = total_added;
            st.synced_threads = all_threads.len();
            st.busy = false;
            st.import_stage = if cancelled { "cancelled" } else { "done" };
            st.import_detail = if cancelled {
                "Đã huỷ nhập lịch sử".to_owned()
            } else {
                format!("Đã nhập +{total_added} tin nhắn ({} hội thoại)", all_threads.len())
            };
            st.stage = if cancelled { "cancelled" } else { "done" };
            st.progress = 100.0;
            st.detail = st.import_detail.clone();
            st.updated_at = auth::now();
            log_sync(
                &own,
                "nhap_cuc_bo",
                &format!(
                    "them={total_added} hoi_thoai={} huy={cancelled}",
                    all_threads.len()
                ),
            );
            st.to_json()
        };
        Ok(snapshot)
    }

    async fn drain_queued_batches_once(
        &self,
        rsa: &RsaIdentity,
        pub_key_b64: &str,
        own: &str,
        total_added: &mut usize,
        all_threads: &mut HashSet<(String, String)>,
    ) -> bool {
        let mut backup_done = false;
        while let Some(batch) = self.pop_pending_batch() {
            if self.cancel_flag.load(Ordering::Acquire) || !self.valid.load(Ordering::Acquire) {
                break;
            }
            match batch {
                PendingBatch::Backup {
                    url,
                    file_name,
                    encrypted_key,
                } => {
                    match self
                        .process_backup_batch(rsa, pub_key_b64, &url, &file_name, &encrypted_key, own)
                        .await
                    {
                        Ok((b_added, b_threads)) => {
                            log_sync(
                                own,
                                "tai_backup",
                                &format!("ok=true them={b_added} hoi_thoai={}", b_threads.len()),
                            );
                            *total_added += b_added;
                            all_threads.extend(b_threads);
                        }
                        Err(err) => {
                            log_sync(own, "tai_backup", &format!("ok=false loi={err}"));
                        }
                    }
                    backup_done = true;
                }
                PendingBatch::V2 {
                    url,
                    sync_id,
                    is_last,
                } => {
                    match self.process_v2_batch(&url, own).await {
                        Ok((v_added, v_threads)) => {
                            log_sync(
                                own,
                                "tai_v2",
                                &format!(
                                    "ok=true them={v_added} hoi_thoai={} cuoi={is_last}",
                                    v_threads.len()
                                ),
                            );
                            *total_added += v_added;
                            all_threads.extend(v_threads);
                        }
                        Err(err) => {
                            log_sync(own, "tai_v2", &format!("ok=false loi={err} cuoi={is_last}"));
                        }
                    }
                    if is_last {
                        let _ = send_ws_sync_ack_delete(
                            &self.ws_outbound,
                            &sync_id,
                            SYNC_DISPOSE_SUCCESS,
                        );
                        let mut st = self.state.lock().unwrap();
                        st.v2_done = true;
                    }
                }
            }
        }
        backup_done
    }

    async fn run_sync(self: Arc<Self>, mut server_only: bool) {
        let own = self.session.uid_text();
        let started = std::time::Instant::now();
        let (confirm_timeout, finish_timeout) = *self.timeouts.lock().unwrap();

        let rsa_started = std::time::Instant::now();
        let rsa_res = {
            let dir = self.dir.clone();
            tokio::task::spawn_blocking(move || load_or_create_rsa_identity(&dir)).await
        };
        let rsa = match rsa_res {
            Ok(Ok(id)) => {
                log_sync(
                    &own,
                    "rsa",
                    &format!("ok=true ms={}", rsa_started.elapsed().as_millis()),
                );
                id
            }
            Ok(Err(err)) => {
                log_sync(&own, "rsa", &format!("ok=false loi={err}"));
                let mut st = self.state.lock().unwrap();
                st.last_error = err.to_owned();
                st.stage = "error";
                st.busy = false;
                st.updated_at = auth::now();
                return;
            }
            Err(_) => {
                log_sync(&own, "rsa", "ok=false loi=loi_tao_khoa_rsa");
                let mut st = self.state.lock().unwrap();
                st.last_error = "loi_tao_khoa_rsa".to_owned();
                st.stage = "error";
                st.busy = false;
                st.updated_at = auth::now();
                return;
            }
        };
        let pub_key_b64 = STANDARD.encode(rsa.spki_der());

        let mut total_added = 0usize;
        let mut all_threads = HashSet::new();
        let mut extra_phone_rounds: u8 = 0;

        loop {
            if server_only {
                let has_pending = !self.state.lock().unwrap().pending_batches.is_empty();
                if has_pending {
                    let _ = self
                        .drain_queued_batches_once(
                            &rsa,
                            &pub_key_b64,
                            &own,
                            &mut total_added,
                            &mut all_threads,
                        )
                        .await;
                }
            } else {
                let (mut sent_temp_key, mut dispatched_seq) = {
                    let mut st = self.state.lock().unwrap();
                    st.v1_public_key = Some(pub_key_b64.clone());
                    let tk = st.temp_key.clone();
                    let seq = st.temp_key_seq;
                    if !tk.is_empty() {
                        st.last_dispatched_temp_key = tk.clone();
                    }
                    (tk, seq)
                };

                log_sync(
                    &own,
                    "gui_pull_mobile",
                    &format!("co_temp_key={} thu_lai=false", !sent_temp_key.is_empty()),
                );
                let req_res = request_phone_sync(
                    &self.endpoints,
                    &self.http,
                    &self.session,
                    self.identity,
                    &pub_key_b64,
                    &sent_temp_key,
                )
                .await;

                let should_wait_phone = match req_res {
                    Ok(_) => {
                        log_sync(&own, "ket_qua_pull_mobile", "ok=true");
                        let mut st = self.state.lock().unwrap();
                        if st.stage == "requesting" {
                            st.stage = "waiting_phone";
                            st.detail = "Đã gửi yêu cầu đồng bộ tới điện thoại…".to_owned();
                            st.progress = 15.0;
                            st.updated_at = auth::now();
                        }
                        true
                    }
                    Err(err) => {
                        log_sync(&own, "ket_qua_pull_mobile", &format!("ok=false loi={err}"));
                        let (has_queued_or_confirmed, has_new_temp_key) = {
                            let mut st = self.state.lock().unwrap();
                            st.last_error = err;
                            st.detail = "Không gửi được tín hiệu tới điện thoại, chuyển sang đồng bộ máy chủ…".to_owned();
                            st.updated_at = auth::now();
                            let hqc = st.confirmed || !st.pending_batches.is_empty();
                            let hnt = st.temp_key_seq != dispatched_seq
                                && !st.temp_key.is_empty()
                                && st.temp_key != sent_temp_key;
                            (hqc, hnt)
                        };
                        has_queued_or_confirmed || has_new_temp_key
                    }
                };

                if should_wait_phone {
                    let wait_started = std::time::Instant::now();
                    let mut confirm_deadline = tokio::time::Instant::now() + confirm_timeout;
                    let mut outcome = "het_gio";
                    loop {
                        let notified = self.notify.notified();
                        tokio::pin!(notified);
                        notified.as_mut().enable();
                        let (cancelled, confirmed, rejected, fatal, has_batch, new_temp_key) = {
                            let st = self.state.lock().unwrap();
                            let new_tk = if st.temp_key_seq != dispatched_seq
                                && !st.temp_key.is_empty()
                                && st.temp_key != sent_temp_key
                            {
                                Some((st.temp_key.clone(), st.temp_key_seq))
                            } else {
                                None
                            };
                            (
                                self.cancel_flag.load(Ordering::Acquire)
                                    || !self.valid.load(Ordering::Acquire),
                                st.confirmed || st.v2_done,
                                st.rejected,
                                st.fatal_error,
                                !st.pending_batches.is_empty(),
                                new_tk,
                            )
                        };
                        if cancelled {
                            outcome = "huy";
                            break;
                        }
                        if rejected {
                            outcome = "tu_choi";
                            break;
                        }
                        if fatal {
                            outcome = "loi_nghiem_trong";
                            break;
                        }
                        if confirmed || has_batch {
                            outcome = "xac_nhan";
                            break;
                        }
                        if let Some((new_tk, new_seq)) = new_temp_key {
                            sent_temp_key = new_tk;
                            dispatched_seq = new_seq;
                            {
                                let mut st = self.state.lock().unwrap();
                                st.last_dispatched_temp_key = sent_temp_key.clone();
                            }
                            log_sync(&own, "gui_lai_pull_mobile", "ly_do=co_temp_key_moi");
                            match request_phone_sync(
                                &self.endpoints,
                                &self.http,
                                &self.session,
                                self.identity,
                                &pub_key_b64,
                                &sent_temp_key,
                            )
                            .await
                            {
                                Ok(_) => {
                                    log_sync(&own, "ket_qua_pull_mobile", "ok=true");
                                    let mut st = self.state.lock().unwrap();
                                    if st.stage == "requesting" {
                                        st.stage = "waiting_phone";
                                        st.detail = "Đã gửi yêu cầu đồng bộ tới điện thoại…".to_owned();
                                        st.progress = st.progress.max(15.0);
                                        st.updated_at = auth::now();
                                    }
                                }
                                Err(err) => {
                                    log_sync(&own, "ket_qua_pull_mobile", &format!("ok=false loi={err}"));
                                }
                            }
                            confirm_deadline = tokio::time::Instant::now() + confirm_timeout;
                            continue;
                        }
                        let now_inst = tokio::time::Instant::now();
                        if now_inst >= confirm_deadline {
                            outcome = "het_gio";
                            break;
                        }
                        tokio::select! {
                            _ = &mut notified => {}
                            _ = tokio::time::sleep_until(confirm_deadline) => {}
                        }
                    }
                    log_sync(
                        &own,
                        "cho_xac_nhan",
                        &format!(
                            "ket_qua={outcome} ms={}",
                            wait_started.elapsed().as_millis()
                        ),
                    );

                    let (cancelled, rejected) = {
                        let st = self.state.lock().unwrap();
                        (
                            self.cancel_flag.load(Ordering::Acquire) || !self.valid.load(Ordering::Acquire),
                            st.rejected,
                        )
                    };
                    if cancelled {
                        let _ = cancel_phone_sync(
                            &self.endpoints,
                            &self.http,
                            &self.session,
                            self.identity,
                            &pub_key_b64,
                        )
                        .await;
                        self.finish_cancelled();
                        return;
                    }
                    if rejected {
                        let _ = cancel_phone_sync(
                            &self.endpoints,
                            &self.http,
                            &self.session,
                            self.identity,
                            &pub_key_b64,
                        )
                        .await;
                    } else {
                        let confirmed = {
                            let st = self.state.lock().unwrap();
                            st.confirmed || !st.pending_batches.is_empty()
                        };
                        if confirmed {
                            let finish_started = std::time::Instant::now();
                            let finish_deadline = tokio::time::Instant::now() + finish_timeout;
                            let mut backup_done = false;
                            let mut batch_outcome = "het_gio";
                            loop {
                                if self
                                    .drain_queued_batches_once(
                                        &rsa,
                                        &pub_key_b64,
                                        &own,
                                        &mut total_added,
                                        &mut all_threads,
                                    )
                                    .await
                                {
                                    backup_done = true;
                                }

                                let notified = self.notify.notified();
                                tokio::pin!(notified);
                                notified.as_mut().enable();
                                let (cancelled_now, done_now, fatal_now, has_more_batches) = {
                                    let st = self.state.lock().unwrap();
                                    let c = self.cancel_flag.load(Ordering::Acquire)
                                        || !self.valid.load(Ordering::Acquire);
                                    (
                                        c,
                                        backup_done || st.v2_done,
                                        st.fatal_error,
                                        !st.pending_batches.is_empty(),
                                    )
                                };
                                if has_more_batches && !cancelled_now {
                                    continue;
                                }
                                if cancelled_now {
                                    batch_outcome = "huy";
                                    break;
                                }
                                if fatal_now {
                                    batch_outcome = "loi";
                                    break;
                                }
                                if done_now {
                                    batch_outcome = "xong";
                                    break;
                                }
                                if tokio::time::Instant::now() >= finish_deadline {
                                    batch_outcome = "het_gio";
                                    break;
                                }
                                tokio::select! {
                                    _ = &mut notified => {}
                                    _ = tokio::time::sleep_until(finish_deadline) => {}
                                }
                            }
                            log_sync(
                                &own,
                                "cho_goi",
                                &format!(
                                    "ket_qua={batch_outcome} ms={}",
                                    finish_started.elapsed().as_millis()
                                ),
                            );
                        }
                    }
                }
            }

            if self.cancel_flag.load(Ordering::Acquire) || !self.valid.load(Ordering::Acquire) {
                self.finish_cancelled();
                return;
            }

            let (srv_added, srv_threads) = self.run_server_and_cloud_phases().await;
            total_added += srv_added;
            all_threads.extend(srv_threads);

            if self.cancel_flag.load(Ordering::Acquire) || !self.valid.load(Ordering::Acquire) {
                self.finish_cancelled();
                return;
            }

            let (should_extra, has_new_tk, has_tk, pending_len) = {
                let st = self.state.lock().unwrap();
                let has_new_tk =
                    !st.temp_key.is_empty() && st.temp_key != st.last_dispatched_temp_key;
                let has_pending = !st.pending_batches.is_empty();
                (
                    extra_phone_rounds < 2 && (has_new_tk || has_pending),
                    has_new_tk,
                    !st.temp_key.is_empty(),
                    st.pending_batches.len(),
                )
            };
            if should_extra {
                server_only = !has_new_tk;
                extra_phone_rounds += 1;
                log_sync(
                    &own,
                    "chay_them_vi_tin_hieu_muon",
                    &format!(
                        "luot={extra_phone_rounds} chi_may_chu={server_only} co_temp_key={has_tk} goi_cho={pending_len}"
                    ),
                );
                continue;
            }
            break;
        }

        if total_added > 0 {
            self.ingress.events.publish_for(
                &own,
                json!({
                    "type": "history_imported",
                    "added": total_added,
                    "at": auth::now(),
                }),
            );
        }

        {
            let mut st = self.state.lock().unwrap();
            st.added_messages = total_added;
            st.synced_threads = all_threads.len();
            st.stage = "done";
            st.progress = 100.0;
            st.detail = format!("Đồng bộ xong +{total_added} tin nhắn ({} hội thoại)", all_threads.len());
            st.busy = false;
            st.updated_at = auth::now();
        }
        log_sync(
            &own,
            "xong",
            &format!(
                "them={total_added} hoi_thoai={} ms={}",
                all_threads.len(),
                started.elapsed().as_millis()
            ),
        );
    }

    fn finish_cancelled(&self) {
        {
            let mut st = self.state.lock().unwrap();
            st.stage = "cancelled";
            st.detail = "Đã huỷ đồng bộ".to_owned();
            st.busy = false;
            st.updated_at = auth::now();
        }
        log_sync(&self.session.uid_text(), "da_huy", "");
    }

    fn pop_pending_batch(&self) -> Option<PendingBatch> {
        self.state.lock().unwrap().pending_batches.pop_front()
    }

    async fn run_server_and_cloud_phases(&self) -> (usize, HashSet<(String, String)>) {
        let mut total_added = 0usize;
        let mut all_threads = HashSet::new();

        {
            let mut st = self.state.lock().unwrap();
            st.stage = "draining_queues";
            st.detail = "Đang nhận hàng đợi tin nhắn từ máy chủ Zalo…".to_owned();
            st.progress = st.progress.max(50.0);
            st.updated_at = auth::now();
        }
        let (lp_added, lp_threads, _) = drain_lp_chat(
            &self.endpoints,
            &self.http,
            &self.session,
            self.identity,
            &self.ingress,
            &self.cancel_flag,
            &self.valid,
        )
        .await;
        total_added += lp_added;
        all_threads.extend(lp_threads);

        if self.cancel_flag.load(Ordering::Acquire) || !self.valid.load(Ordering::Acquire) {
            return (total_added, all_threads);
        }

        {
            let mut st = self.state.lock().unwrap();
            st.stage = "syncing_previews";
            st.detail = "Đang đồng bộ tin nhắn cuối các hội thoại 1-1 & nhóm…".to_owned();
            st.progress = st.progress.max(65.0);
            st.updated_at = auth::now();
        }
        let (lm_added, lm_threads, _) = sync_last_msgs(
            &self.endpoints,
            &self.http,
            &self.session,
            self.identity,
            &self.ingress,
            &self.contacts,
            &self.cancel_flag,
            &self.valid,
        )
        .await;
        total_added += lm_added;
        all_threads.extend(lm_threads);

        if self.cancel_flag.load(Ordering::Acquire) || !self.valid.load(Ordering::Acquire) {
            return (total_added, all_threads);
        }

        {
            let mut st = self.state.lock().unwrap();
            st.stage = "syncing_cloud";
            st.detail = "Đang đồng bộ lịch sử Cloud & nhóm…".to_owned();
            st.progress = st.progress.max(85.0);
            st.updated_at = auth::now();
        }
        let (cm_added, cm_threads, _) = sync_cloud_and_groups(
            &self.endpoints,
            &self.http,
            &self.session,
            self.identity,
            &self.ingress,
            &self.contacts,
            &self.cancel_flag,
            &self.valid,
        )
        .await;
        total_added += cm_added;
        all_threads.extend(cm_threads);

        log_sync(
            &self.session.uid_text(),
            "pha_may_chu",
            &format!("lp_them={lp_added} last_msgs_them={lm_added} cloud_them={cm_added}"),
        );

        (total_added, all_threads)
    }

    async fn process_backup_batch(
        &self,
        rsa: &RsaIdentity,
        pub_key_b64: &str,
        url_str: &str,
        file_name: &str,
        encrypted_key: &str,
        own: &str,
    ) -> Result<(usize, HashSet<(String, String)>), &'static str> {
        let enc_bytes = STANDARD
            .decode(encrypted_key.trim())
            .map_err(|_| "khoa_backup_base64_loi")?;
        let raw_key = rsa.decrypt_pkcs1v15(&enc_bytes)?;
        let url = self
            .endpoints
            .server_url(url_str)
            .map_err(|_| "url_backup_bi_chan")?;
        let (status, crypt_data) = self
            .http
            .get_bytes(url, Duration::from_secs(60), MAX_SYNC_BYTES)
            .await
            .map_err(|_| "loi_tai_goi_backup")?;
        if status != StatusCode::OK {
            return Err("tai_backup_http_loi");
        }
        let decrypted = decrypt_zdb_container(&crypt_data, &raw_key)?;
        if zdb4_magic(&decrypted).is_none() {
            // Chẩn đoán 28/11: đồng bộ sau QR (tài khoản phụ) báo sai_dinh_dang_zdb4 trong khi đồng bộ tay tài khoản chính chạy.
            // Ghi dạng dữ liệu (không lộ khoá/nội dung): tệp tải về là chữ (trang lỗi) hay nhị phân, kích thước, 8 byte đầu sau giải mã.
            let head = |b: &[u8]| b.iter().take(8).map(|x| format!("{x:02x}")).collect::<String>();
            let la_chu = crypt_data.iter().take(64).all(|b| b.is_ascii_graphic() || b.is_ascii_whitespace());
            log_sync(own, "tai_backup_chan_doan", &format!("dai={} la_chu={} dau_tai={} dau_giai_ma={} khoa_dai={} ten={}",
                crypt_data.len(), la_chu, head(&crypt_data), head(&decrypted), raw_key.len(), file_name));
            // Giữ MẪU (tệp mã hoá + khoá) trong thư mục dữ liệu riêng của tài khoản (0600, cùng chỗ đã có toàn bộ tin) để thử giải mã ngoại tuyến,
            // khỏi bắt chủ máy bấm đồng bộ lại cho mỗi giả thuyết. Chỉ giữ bản mới nhất.
            // 28/11: giữ 4 CẶP gần nhất (đặt tên theo thời điểm) — so chéo MD5 khoá lần N với ExtraInfo pwd_md5 của tệp lần N±1 để biết tệp tải về có
            // phải của lần chuyển TRƯỚC (tên tệp không đổi giữa các lần) hay không.
            let mau = self.dir.join("chan-doan-dong-bo");
            if std::fs::create_dir_all(&mau).is_ok() {
                let tag = auth::now() as u64;
                let _ = crate::storage::write_private_atomic(&mau.join(format!("{tag}-backup.db.crypt")), &crypt_data);
                let _ = crate::storage::write_private_atomic(&mau.join(format!("{tag}-khoa.bin")), &raw_key);
                if let Ok(rd) = std::fs::read_dir(&mau) {
                    let mut tags: Vec<String> = rd.filter_map(|e| e.ok()?.file_name().into_string().ok())
                        .filter_map(|n| n.strip_suffix("-khoa.bin").map(str::to_owned)).collect();
                    tags.sort();
                    for old in tags.iter().rev().skip(4) {
                        let _ = std::fs::remove_file(mau.join(format!("{old}-backup.db.crypt")));
                        let _ = std::fs::remove_file(mau.join(format!("{old}-khoa.bin")));
                    }
                }
            }
            let url_goc = url_str.split(['?', '#']).next().unwrap_or("");
            log_sync(own, "tai_backup_url", &format!("duong_dan={url_goc}"));
        }
        let files = tokio::task::spawn_blocking(move || unpack_zdb4(&decrypted))
            .await
            .map_err(|_| "loi_unpack_zdb4")??;

        let file_names: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();
        let znoise_res = resolve_znoise_map(
            &self.endpoints,
            &self.http,
            &self.session,
            self.identity,
            &file_names,
        )
        .await;
        match &znoise_res {
            Ok(map) => log_sync(own, "znoise", &format!("ok=true anh_xa={}", map.len())),
            Err(err) => log_sync(own, "znoise", &format!("ok=false loi={err}")),
        }
        let fallback_allowed = znoise_res.is_err();
        let id_map = znoise_res.unwrap_or_default();

        let mut uin_to_uid: HashMap<String, String> = HashMap::new();
        for (fname, (is_g, tid)) in &id_map {
            if !*is_g {
                let stem = fname.trim_end_matches(".db");
                if !stem.is_empty() && !tid.is_empty() {
                    uin_to_uid.insert(stem.to_owned(), tid.clone());
                }
            }
        }
        let own_uin = self.session.uin_text();

        let mut added = 0usize;
        let mut threads = HashSet::new();
        {
            let mut st = self.state.lock().unwrap();
            if !file_name.is_empty() && !st.files.iter().any(|f| f == file_name) {
                st.files.push(file_name.to_owned());
            }
            for n in &file_names {
                if !st.files.iter().any(|f| f == n) {
                    st.files.push(n.clone());
                }
            }
        }

        let mut mapped_files: Vec<(String, bool, String, Vec<u8>)> = Vec::with_capacity(files.len());
        for (name, db_bytes) in files {
            let mapped = id_map.get(&name).cloned().or_else(|| {
                if !fallback_allowed {
                    return None;
                }
                let stem = name.trim_end_matches(".db");
                if let Some(g) = stem.strip_prefix("group_") {
                    Some((true, g.to_owned()))
                } else {
                    Some((false, stem.to_owned()))
                }
            });
            if let Some((is_group, thread_id)) = mapped {
                mapped_files.push((name, is_group, thread_id, db_bytes));
            }
        }

        if mapped_files.iter().any(|(_, is_g, _, _)| *is_g) {
            let own_for_scan = own.to_owned();
            let uin_for_scan = own_uin.clone();
            let (returned_files, raw_fids) = tokio::task::spawn_blocking(move || {
                let mut seen = HashSet::new();
                let mut fids = Vec::new();
                for (_, is_g, _, db_bytes) in &mapped_files {
                    if *is_g {
                        for fid in collect_sqlite_sender_uins(db_bytes, &own_for_scan, &uin_for_scan) {
                            if seen.insert(fid) {
                                fids.push(fid);
                            }
                        }
                    }
                }
                (mapped_files, fids)
            })
            .await
            .map_err(|_| "loi_quet_sender_nhom")?;
            mapped_files = returned_files;

            let missing_fids: Vec<i64> = raw_fids
                .into_iter()
                .filter(|u| !uin_to_uid.contains_key(&u.to_string()))
                .collect();
            if !missing_fids.is_empty() {
                match resolve_znoise_fids(
                    &self.endpoints,
                    &self.http,
                    &self.session,
                    self.identity,
                    &missing_fids,
                )
                .await
                {
                    Ok(extra) => {
                        let count = extra.len();
                        uin_to_uid.extend(extra);
                        log_sync(
                            own,
                            "znoise_sender",
                            &format!("ok=true hoi={} anh_xa={count}", missing_fids.len()),
                        );
                    }
                    Err(err) => {
                        log_sync(
                            own,
                            "znoise_sender",
                            &format!("ok=false hoi={} loi={err}", missing_fids.len()),
                        );
                    }
                }
            }
        }

        let uin_map_arc = Arc::new(uin_to_uid);
        for (name, is_group, thread_id, db_bytes) in mapped_files {
            let own_owned = own.to_owned();
            let own_uin_owned = own_uin.clone();
            let tid_owned = thread_id.clone();
            let uin_map_clone = Arc::clone(&uin_map_arc);
            let parsed = tokio::task::spawn_blocking(move || {
                import_sqlite_db_bytes(
                    &db_bytes,
                    is_group,
                    &tid_owned,
                    &own_owned,
                    &own_uin_owned,
                    Some(uin_map_clone.as_ref()),
                )
            })
            .await;
            if let Ok(Ok((batch, schema_map))) = parsed {
                {
                    let mut st = self.state.lock().unwrap();
                    st.schema.insert(name, Value::Object(schema_map));
                }
                if let Ok(stats) = self.ingress.ingest_history(batch).await {
                    added += stats.added;
                    threads.extend(stats.threads);
                }
            }
        }

        match clean_sync(
            &self.endpoints,
            &self.http,
            &self.session,
            self.identity,
            pub_key_b64,
        )
        .await
        {
            Ok(_) => log_sync(own, "don_snapshot", "ok=true"),
            Err(err) => log_sync(own, "don_snapshot", &format!("ok=false loi={err}")),
        }
        Ok((added, threads))
    }

    async fn process_v2_batch(
        &self,
        url_str: &str,
        own: &str,
    ) -> Result<(usize, HashSet<(String, String)>), &'static str> {
        let url = self
            .endpoints
            .server_url(url_str)
            .map_err(|_| "url_syncv2_bi_chan")?;
        let (status, bytes) = self
            .http
            .get_bytes(url, Duration::from_secs(60), MAX_SYNC_BYTES)
            .await
            .map_err(|_| "loi_tai_syncv2")?;
        if status != StatusCode::OK {
            return Err("tai_syncv2_http_loi");
        }
        let decompressed = decompress_sync_payload(&bytes);
        let batch = if let Some(parts) = parse_sync_chunk(&decompressed) {
            sync_chunks_to_json_batch_with_uin(parts, own, &self.session.uin_text())
        } else if let Ok(v) = serde_json::from_slice::<Value>(&decompressed)
            && v.is_object()
        {
            v
        } else {
            return Err("khong_phan_tich_duoc_syncv2");
        };
        let stats = self
            .ingress
            .ingest_history(batch)
            .await
            .map_err(|_| "khong_luu_duoc_syncv2")?;
        Ok((stats.added, stats.threads))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn zdb4_magic_is_six_bytes_byte6_is_size_high_byte() {
        // Bản sao lưu ≥ 16 MiB: sizeInfo (u32 BE ở offset 6) có byte cao ≠ 0 — magic 7 byte «ZDB4.0\0» cũ luôn từ chối (đo 28/11).
        assert_eq!(super::zdb4_magic(b"ZDB4.0\x01\x77\x00\x10"), Some(0));
        assert_eq!(super::zdb4_magic(b"ZDB4.1\x00\x00"), Some(1));
        assert_eq!(super::zdb4_magic(b"ZDB3.0\x00"), None);
        assert_eq!(super::zdb4_magic(b"ZDB4"), None);
    }

    #[test]
    fn zdb_container_accepts_ascii_32_byte_key_from_qr_sync() {
        // 28/11: đồng bộ SAU QR trả khoá RSA giải ra 32 byte (chuỗi ký tự) — cách hex của ctdozlite giải ra rác; phải nhận cách dùng thẳng 32 byte.
        use cbc::cipher::BlockEncryptMut;
        type Enc = cbc::Encryptor<Aes256>;
        let raw_key = b"0123456789ABCDEF0123456789ABCDEF".to_vec();
        let mut plain = b"ZDB4.0\0".to_vec();
        plain.resize(64, 7);
        let mut buf = plain.clone();
        Enc::new_from_slices(&raw_key, &[0u8; 16]).unwrap().encrypt_padded_mut::<NoPadding>(&mut buf, 64).unwrap();
        let out = super::decrypt_zdb_container(&buf, &raw_key).unwrap();
        assert_eq!(out, plain);
        // khoá 16 byte kiểu cũ (hex hoa 32 ký tự) vẫn chạy
        let k16 = [0xABu8; 16];
        let hex: String = k16.iter().map(|b| format!("{b:02X}")).collect();
        let mut buf2 = plain.clone();
        Enc::new_from_slices(hex.as_bytes(), &[0u8; 16]).unwrap().encrypt_padded_mut::<NoPadding>(&mut buf2, 64).unwrap();
        assert_eq!(super::decrypt_zdb_container(&buf2, &k16).unwrap(), plain);
        // khoá 32 byte theo APK: chuỗi HEX HOA 64 ký tự trong bộ đệm ⇒ khoá = ký tự 0..32, IV = ký tự 32..48
        let k32: Vec<u8> = (0u8..32).map(|i| i.wrapping_mul(37).wrapping_add(11)).collect();
        let hex32: String = k32.iter().map(|b| format!("{b:02X}")).collect();
        let mut iv = [0u8; 16];
        iv.copy_from_slice(&hex32.as_bytes()[32..48]);
        let mut buf3 = plain.clone();
        Enc::new_from_slices(&hex32.as_bytes()[..32], &iv).unwrap().encrypt_padded_mut::<NoPadding>(&mut buf3, 64).unwrap();
        assert_eq!(super::decrypt_zdb_container(&buf3, &k32).unwrap(), plain);
    }

    #[test]
    fn xz_backup_block_decompresses_in_process_without_external_xz() {
        // khối xz thật (Python lzma, CRC64) + rác sau chân «YZ» như khối trong ZDB4.0
        let mut block: Vec<u8> = vec![0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00, 0x00, 0x04, 0xe6, 0xd6, 0xb4, 0x46, 0x02, 0x00, 0x21, 0x01, 0x16, 0x00, 0x00, 0x00, 0x74, 0x2f, 0xe5, 0xa3, 0xe0, 0x01, 0x8f, 0x00, 0x1e, 0x5d, 0x00, 0x2d, 0x11, 0x04, 0x49, 0xf8, 0xf8, 0x12, 0xcd, 0xe0, 0xd1, 0x5d, 0xb5, 0x39, 0x82, 0xf1, 0x06, 0x8c, 0xab, 0x4c, 0x21, 0xd6, 0x05, 0x1b, 0xcf, 0xa9, 0xca, 0x74, 0x44, 0x00, 0x00, 0x00, 0x00, 0x00, 0xd7, 0x9f, 0xa1, 0x60, 0x9e, 0xdb, 0x91, 0x61, 0x00, 0x01, 0x3a, 0x90, 0x03, 0x00, 0x00, 0x00, 0xe8, 0x78, 0x07, 0xa5, 0xb1, 0xc4, 0x67, 0xfb, 0x02, 0x00, 0x00, 0x00, 0x00, 0x04, 0x59, 0x5a];
        block.extend_from_slice(b"\0\0rac-sau-chan");
        let out = super::decompress_xz_subprocess(&block).unwrap();
        assert_eq!(out, b"ZDB4.0 ralo xz test ".repeat(20));
        assert_eq!(super::decompress_xz_subprocess(b"khong-phai-xz"), Err("thieu_chan_xz"));
    }

    use super::*;
    use axum::{
        Json, Router,
        http::Uri,
        routing::{get, post},
    };
    use cbc::cipher::BlockEncryptMut;
    use flate2::{Compression, write::GzEncoder, write::ZlibEncoder};
    use std::io::Write;
    use std::sync::atomic::AtomicUsize;

    use crate::{
        events::EventHub,
        store::Store,
        test_support::{FakeZalo, Fixture},
        webhooks::Webhooks,
    };

    const KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";

    fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    fn encode_pb_bytes(field: u64, data: &[u8], out: &mut Vec<u8>) {
        encode_varint((field << 3) | 2, out);
        encode_varint(data.len() as u64, out);
        out.extend_from_slice(data);
    }

    fn encode_pb_varint(field: u64, val: u64, out: &mut Vec<u8>) {
        encode_varint((field << 3) | 0, out);
        encode_varint(val, out);
    }

    #[test]
    fn rsa_identity_is_valid_spki_der_reused_across_loads_and_roundtrips_pkcs1v15() {
        let root = Fixture::new();
        let id1 = load_or_create_rsa_identity(&root.0).unwrap();
        let id2 = load_or_create_rsa_identity(&root.0).unwrap();

        let spki1 = id1.spki_der();
        let spki2 = id2.spki_der();
        assert_eq!(spki1, spki2);
        assert_eq!(spki1.len(), 294);
        assert_eq!(&spki1[spki1.len() - 5..], &[0x02, 0x03, 0x01, 0x00, 0x01]);
        let b64 = STANDARD.encode(&spki1);
        assert!(
            b64.starts_with("MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA"),
            "unexpected SPKI prefix: {b64}"
        );

        let pem = id1.pkcs8_pem();
        let parsed = RsaIdentity::from_pkcs8_pem(&pem).unwrap();
        assert_eq!(parsed.spki_der(), spki1);

        let secret = b"0123456789abcdef0123456789abcdef";
        let ct = id1.encrypt_pkcs1v15_for_test(secret);
        assert_eq!(ct.len(), 256);
        assert_eq!(id2.decrypt_pkcs1v15(&ct).unwrap(), secret);
        assert_eq!(parsed.decrypt_pkcs1v15(&ct).unwrap(), secret);

        // Tampered padding must be rejected
        let mut bad_ct = ct.clone();
        bad_ct[0] ^= 0x01;
        assert!(id2.decrypt_pkcs1v15(&bad_ct).is_err());

        // File must not be readable by group/world on unix
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(root.0.join(RSA_KEY_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn extract_mobile_sync_controls_parses_v1_v2_and_transfer_after_login() {
        let payload = json!({
            "controls": [
                {
                    "content": {
                        "act_type": "transfer_msg",
                        "act": "transfer_after_login",
                        "data": "{\"temp_key\":\"tk-secret-123\"}"
                    }
                },
                {
                    "content": {
                        "act_type": "transfer_sync2",
                        "act": "transfer_status",
                        "data": "{\"syncId\":\"abc123\",\"fromDevice\":0,\"status\":3}"
                    }
                },
                {
                    "content": {
                        "act_type": "syncmsgmb",
                        "act": "user_confirm",
                        "data": "{\"user_action\":2,\"pc_name\":\"ADMIN-PC\"}"
                    }
                },
                {
                    "content": {
                        "act_type": "transfer_sync2",
                        "act": "upload_batch",
                        "data": "{\"syncId\":\"abc123\",\"err\":0,\"msgUrl\":\"https://f.zalo.me/batch1\",\"isLast\":1}"
                    }
                },
                {
                    "content": {
                        "act_type": "syncmsgmb",
                        "act": "syncmsg_info",
                        "data": "{\"url\":\"https://f.zalo.me/backup.crypt\",\"file_name\":\"b.crypt\",\"encrypted_key\":\"ek==\",\"checksum\":\"cs\"}"
                    }
                }
            ]
        });
        let evs = extract_mobile_sync_controls(&payload);
        assert_eq!(
            evs,
            vec![
                MobileSyncControlEvent::TransferAfterLogin {
                    temp_key: "tk-secret-123".into()
                },
                MobileSyncControlEvent::WaitingConfirmOnPhone {
                    sync_id: "abc123".into()
                },
                MobileSyncControlEvent::MobileBusyRestoring,
                MobileSyncControlEvent::SyncV2Batch {
                    url: "https://f.zalo.me/batch1".into(),
                    sync_id: "abc123".into(),
                    batch_type: 0,
                    is_last: true,
                },
                MobileSyncControlEvent::BackupReady {
                    url: "https://f.zalo.me/backup.crypt".into(),
                    file_name: "b.crypt".into(),
                    encrypted_key: "ek==".into(),
                    checksum: "cs".into(),
                },
            ]
        );
    }

    #[test]
    fn sync_v2_protobuf_and_decompress_decode_messages_accurately() {
        let raw = b"hello sync payload";
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(raw).unwrap();
        let gz_bytes = gz.finish().unwrap();
        assert_eq!(decompress_sync_payload(&gz_bytes), raw);

        let mut zl = ZlibEncoder::new(Vec::new(), Compression::fast());
        zl.write_all(raw).unwrap();
        let zl_bytes = zl.finish().unwrap();
        assert_eq!(decompress_sync_payload(&zl_bytes), raw);
        assert_eq!(decompress_sync_payload(raw), raw);

        let mut msg_bytes = Vec::new();
        encode_pb_bytes(1, b"peer-10", &mut msg_bytes);
        encode_pb_varint(2, 1001, &mut msg_bytes);
        encode_pb_varint(4, 0, &mut msg_bytes);
        encode_pb_varint(5, 1_700_000_005_000, &mut msg_bytes);
        encode_pb_bytes(6, b"glb-1001", &mut msg_bytes);
        encode_pb_bytes(7, b"tin nhan v2", &mut msg_bytes);

        let mut quote_bytes = Vec::new();
        encode_pb_bytes(2, b"own-1", &mut quote_bytes);
        encode_pb_varint(5, 555, &mut quote_bytes);
        encode_pb_bytes(6, b"glb-555", &mut quote_bytes);
        encode_pb_bytes(7, b"tin goc", &mut quote_bytes);
        let mut meta_bytes = Vec::new();
        encode_pb_bytes(4, &quote_bytes, &mut meta_bytes);
        encode_pb_bytes(8, &meta_bytes, &mut msg_bytes);

        let mut part_bytes = Vec::new();
        encode_pb_bytes(1, b"oneone/peer-10", &mut part_bytes);
        encode_pb_bytes(2, &msg_bytes, &mut part_bytes);

        let mut chunk_bytes = Vec::new();
        encode_pb_bytes(2, &part_bytes, &mut chunk_bytes);

        let parts = parse_sync_chunk(&chunk_bytes).unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].id, "oneone/peer-10");
        assert_eq!(parts[0].messages.len(), 1);
        assert_eq!(parts[0].messages[0].content, "tin nhan v2");
        assert_eq!(parts[0].messages[0].quote.as_ref().unwrap().msg, "tin goc");

        let batch = sync_chunks_to_json_batch(parts, "own-1");
        assert_eq!(batch["msgs"].as_array().unwrap().len(), 1);
        assert_eq!(batch["msgs"][0]["msgId"], "glb-1001");
        assert_eq!(batch["msgs"][0]["uidFrom"], "peer-10");
        assert_eq!(batch["msgs"][0]["quote"]["msg"], "tin goc");
    }

    fn build_fake_zdb4_encrypted(raw_key: &[u8; 16], db_name: &str, db_bytes: &[u8]) -> Vec<u8> {
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(db_bytes).unwrap();
        let gz_payload = gz.finish().unwrap();

        let mut plain = Vec::new();
        plain.extend_from_slice(b"ZDB4.0\0");
        plain.extend_from_slice(&[0u8; 7]);
        plain.extend_from_slice(&1u32.to_be_bytes());
        plain.extend_from_slice(&(db_name.len() as u32).to_be_bytes());
        plain.extend_from_slice(db_name.as_bytes());
        plain.extend_from_slice(&(db_bytes.len() as u32).to_be_bytes());
        plain.extend_from_slice(&gz_payload);

        let hex_key: String = raw_key.iter().map(|b| format!("{b:02X}")).collect();
        let key_32 = &hex_key.as_bytes()[..32];
        let iv_zero = [0u8; 16];
        type Aes256CbcEnc = cbc::Encryptor<Aes256>;
        let mut out = Vec::with_capacity(plain.len() + 16);
        for chunk in plain.chunks(65536) {
            let rem = chunk.len() % 16;
            let aligned = chunk.len() - rem;
            if aligned > 0 {
                let mut buf = chunk[..aligned].to_vec();
                Aes256CbcEnc::new_from_slices(key_32, &iv_zero)
                    .unwrap()
                    .encrypt_padded_mut::<NoPadding>(&mut buf, aligned)
                    .unwrap();
                out.extend_from_slice(&buf);
            }
            if rem > 0 {
                out.extend_from_slice(&chunk[aligned..]);
            }
        }
        out
    }

    fn build_sqlite_backup_bytes() -> Vec<u8> {
        let root = Fixture::new();
        let path = root.0.join("src_backup.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE ChatContent (SenderId INTEGER, CliMsgId INTEGER, GlbMsgId INTEGER, MsgStatus INTEGER, MsgType INTEGER, TimeStamp INTEGER, MsgContent TEXT, BinNet BLOB);
             INSERT INTO ChatContent VALUES (1000, 12, 5002, 0, 0, 1700000005000, 'tin cua minh', NULL);
             INSERT INTO ChatContent VALUES (2001, 11, 5001, 0, 0, 1700000010000, 'tin backup 1', NULL);",
        )
        .unwrap();
        drop(conn);
        std::fs::read(&path).unwrap()
    }

    #[tokio::test]
    async fn fake_server_phone_sync_ingests_batches_dedups_applies_read_points_and_changes_stages() {
        let root = Fixture::new();
        let rsa_pre = load_or_create_rsa_identity(&root.0).unwrap();
        let pub_b64_expected = STANDARD.encode(rsa_pre.spki_der());

        let raw_aes_key: [u8; 16] = *b"zalo-backup-key1";
        let db_bytes = build_sqlite_backup_bytes();
        let crypt_zdb = build_fake_zdb4_encrypted(&raw_aes_key, "901.db", &db_bytes);
        let enc_key_b64 = STANDARD.encode(rsa_pre.encrypt_pkcs1v15_for_test(&raw_aes_key));

        let mut pb_msg = Vec::new();
        encode_pb_bytes(1, b"peer-v2", &mut pb_msg);
        encode_pb_varint(2, 2001, &mut pb_msg);
        encode_pb_varint(4, 0, &mut pb_msg);
        encode_pb_varint(5, 1700000030000, &mut pb_msg);
        encode_pb_bytes(6, b"v2-m1", &mut pb_msg);
        encode_pb_bytes(7, b"tin sync v2", &mut pb_msg);
        let mut pb_part = Vec::new();
        encode_pb_bytes(1, b"oneone/peer-v2", &mut pb_part);
        encode_pb_bytes(2, &pb_msg, &mut pb_part);
        let mut pb_chunk = Vec::new();
        encode_pb_bytes(2, &pb_part, &mut pb_chunk);
        let mut gz_v2 = GzEncoder::new(Vec::new(), Compression::fast());
        gz_v2.write_all(&pb_chunk).unwrap();
        let v2_batch_bytes = gz_v2.finish().unwrap();

        let pull_hits = Arc::new(AtomicUsize::new(0));
        let clean_hits = Arc::new(AtomicUsize::new(0));
        let cancel_hits = Arc::new(AtomicUsize::new(0));
        let hook_hits = Arc::new(AtomicUsize::new(0));

        let ph = pull_hits.clone();
        let ch = clean_hits.clone();
        let cah = cancel_hits.clone();
        let zdb_clone = crypt_zdb.clone();
        let v2_clone = v2_batch_bytes.clone();

        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/api/message/pull_mobile_msg",
                    get(move || {
                        let ph = ph.clone();
                        async move {
                            ph.fetch_add(1, Ordering::Relaxed);
                            Json(json!({"error_code": 0, "data": {}}))
                        }
                    }),
                )
                .route(
                    "/api/message/delete_snapshot_mobile_msg",
                    get(move || {
                        let ch = ch.clone();
                        async move {
                            ch.fetch_add(1, Ordering::Relaxed);
                            Json(json!({"error_code": 0, "data": {}}))
                        }
                    }),
                )
                .route(
                    "/api/message/cancel_pull_mobile_msg",
                    get(move || {
                        let cah = cah.clone();
                        async move {
                            cah.fetch_add(1, Ordering::Relaxed);
                            Json(json!({"error_code": 0, "data": {}}))
                        }
                    }),
                )
                .route(
                    "/api/znoise",
                    post(|| async {
                        Json(json!({
                            "error_code": 0,
                            "data": crypto::session_encrypt(KEY, &json!({
                                "error_code": 0,
                                "data": {"fids": ["2001"], "gids": []}
                            })).unwrap()
                        }))
                    }),
                )
                .route(
                    "/backup.zdb.crypt",
                    get(move || {
                        let zdb = zdb_clone.clone();
                        async move { zdb }
                    }),
                )
                .route(
                    "/v2batch.bin",
                    get(move || {
                        let v2 = v2_clone.clone();
                        async move { v2 }
                    }),
                )
                .route(
                    "/lp_chat/",
                    get(|| async {
                        let data = json!({
                            "error_code": 0,
                            "data": {
                                "lastActionId": "50",
                                "more": 0,
                                "msgs": [{"msgId": "lp-1", "uidFrom": "peer-lp", "idTo": "1000", "content": "tin lp", "ts": 1700000040000_i64}],
                                "clearUnreads": [{"idTo": "2001", "isGroup": 0, "lastMsgId": "5001", "ts": 1700000015000_i64, "type": 0}]
                            }
                        });
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                )
                .route(
                    "/api/preloadconvers/get-last-msgs",
                    get(|| async {
                        let data = json!({
                            "error_code": 0,
                            "data": {
                                "msgs": [{"msgId": "lm-1", "uidFrom": "peer-lm", "idTo": "1000", "content": "tin preview", "ts": 1700000050000_i64}],
                                "statusMap": {
                                    "clearUnreads": [
                                        {"idTo": "peer-lm", "isGroup": 0, "lastMsgId": "lm-1", "ts": 1700000060000_i64, "type": 0},
                                        {"idTo": "peer-lm", "isGroup": 0, "lastMsgId": "999", "ts": 1700000090000_i64, "type": 2, "sct": 1},
                                        {"idTo": "peer-v2", "isGroup": 0, "lastMsgId": "0", "ts": 1700000090000_i64, "type": 0}
                                    ]
                                }
                            }
                        });
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                )
                .route(
                    "/api/cm/getrecentv2",
                    get(|| async {
                        let data = json!({
                            "error_code": 0,
                            "data": {
                                "msgs": [{"msgId": "cm-1", "uidFrom": "1000", "idTo": "s2m-1", "content": "cloud note", "ts": 1700000070000_i64}],
                                "hasMore": 0
                            }
                        });
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                ),
        )
        .await;

        let hh = hook_hits.clone();
        let hook_sink = FakeZalo::spawn(Router::new().route(
            "/hook",
            post(move || {
                let hh = hh.clone();
                async move {
                    hh.fetch_add(1, Ordering::Relaxed);
                    Json(json!({"ok": true}))
                }
            }),
        ))
        .await;

        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let session: Session = serde_json::from_value(json!({
            "uid": "1000",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "dev-1",
            "computer": "TEST-PC",
            "client": "pc",
            "send2me_id": "s2m-1",
            "poll_msg_urls": [format!("http://{}/lp_chat", fake.addr)]
        }))
        .unwrap();

        let store = Arc::new(Store::open(&root.0, "1000").unwrap());
        let hub = Arc::new(EventHub::default());
        let sub = hub.subscribe(None).unwrap();
        let hooks = Webhooks::open(
            &root.0,
            &json!({"message_webhook_url": format!("http://{}/hook", hook_sink.addr)}),
        );
        let ingress = Arc::new(Ingress::new(store.clone(), hub, hooks, "1000".into()));
        let contacts = Arc::new(Contacts::new(
            http.clone(),
            endpoints.clone(),
            session.clone(),
            (24, 697),
        ));
        let valid = Arc::new(AtomicBool::new(true));
        let ws_out = Arc::new(Mutex::new(None));

        let ps = Arc::new(PhoneSync::new(
            root.0.clone(),
            session,
            endpoints,
            http,
            (24, 697),
            ingress.clone(),
            contacts,
            valid,
            ws_out,
        ));
        ps.set_timeouts_for_test(Duration::from_secs(2), Duration::from_secs(2));
        let ps_hook = ps.clone();
        ingress.set_phone_sync_hook(Arc::new(move |d| ps_hook.handle_control_batch(d)));

        // Start sync -> immediately deliver control batches via Ingress
        let st0 = ps.start().unwrap();
        assert_eq!(st0["busy"], true);
        assert!(st0.get("error").is_none());

        tokio::time::timeout(Duration::from_secs(2), async {
            while pull_hits.load(Ordering::Relaxed) == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();

        let backup_url = format!("http://{}/backup.zdb.crypt", fake.addr);
        let v2_url = format!("http://{}/v2batch.bin", fake.addr);
        ps.handle_control_batch(&json!({
            "controls": [
                {"content": {"act_type": "transfer_msg", "act": "transfer_after_login", "data": "{\"temp_key\":\"tk-1\"}"}},
                {"content": {"act_type": "syncmsgmb", "act": "user_confirm", "data": "{\"user_action\":1}"}},
                {"content": {"act_type": "transfer_sync2", "act": "upload_batch", "data": json!({"syncId":"s1","err":0,"msgUrl":v2_url,"isLast":0}).to_string()}},
                {"content": {"act_type": "syncmsgmb", "act": "syncmsg_info", "data": json!({"url":backup_url,"file_name":"901.db","encrypted_key":enc_key_b64}).to_string()}}
            ]
        }));

        tokio::time::timeout(Duration::from_secs(5), async {
            while ps.status()["busy"] == true {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let st_done = ps.status();
        assert_eq!(st_done["stage"], "done", "{st_done}");
        assert!(st_done.get("error").is_none());
        assert_eq!(st_done["added_messages"], 6, "{st_done}");
        assert!(st_done["import_state"].is_object(), "{st_done}");
        assert_eq!(
            st_done["schema"]["901.db"]["ChatContent"]["rows"].as_u64(),
            Some(2),
            "{st_done}"
        );
        assert!(st_done["files"].as_array().unwrap().iter().any(|f| f == "901.db"));
        assert_eq!(clean_hits.load(Ordering::Relaxed), 1);

        // SSE history_imported published once; zero message webhooks fired!
        let ev = tokio::time::timeout(Duration::from_secs(1), sub.next())
            .await
            .unwrap();
        assert_eq!(ev["type"], "history_imported");
        assert_eq!(ev["added"], 6);
        assert!(tokio::time::timeout(Duration::from_millis(50), sub.next()).await.is_err());
        assert_eq!(hook_hits.load(Ordering::Relaxed), 0);

        // Read points applied: peer 2001 cleared, peer-lm cleared (ignoring type=2+sct), peer-v2 NOT cleared (lastMsgId=0)
        let threads = store.threads().unwrap();
        let unread_of = |tid: &str| {
            threads
                .iter()
                .find(|t| t["thread_id"] == tid)
                .unwrap()["unread"]
                .as_u64()
                .unwrap()
        };
        assert_eq!(unread_of("2001"), 0);
        assert_eq!(unread_of("peer-lm"), 0);
        // 28/11: tin LỊCH SỬ cũ (>10 phút) không thành chưa đọc (như ctdozlite) ⇒ peer-v2 cũng 0 dù mốc lastMsgId=0 bị bỏ
        assert_eq!(unread_of("peer-v2"), 0);

        // 2nd run: RSA identity reused & messages deduped (added_messages == 0)
        let rsa_after = load_or_create_rsa_identity(&root.0).unwrap();
        assert_eq!(STANDARD.encode(rsa_after.spki_der()), pub_b64_expected);

        ps.set_timeouts_for_test(Duration::from_millis(80), Duration::from_secs(2));
        ps.start().unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while ps.status()["busy"] == true {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(ps.status()["added_messages"], 0);

        // Cancel test
        ps.set_timeouts_for_test(Duration::from_secs(10), Duration::from_secs(10));
        ps.start().unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        let cancelled = ps.cancel();
        assert_eq!(cancelled["stage"], "cancelled");
        assert_eq!(cancelled["busy"], false);
        assert!(cancelled.get("error").is_none());
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(cancel_hits.load(Ordering::Relaxed) >= 1);
    }

    #[test]
    fn extract_mobile_sync_controls_handles_nested_act_stringified_content_and_camel_case() {
        let payload = json!({
            "data": {
                "items": [
                    {
                        "controls": serde_json::to_string(&json!([
                            {
                                "content": serde_json::to_string(&json!({
                                    "actType": "transfer_msg",
                                    "data": {
                                        "act": "transfer_after_login",
                                        "tempKey": "tk-camel-1"
                                    }
                                })).unwrap()
                            },
                            {
                                "content": {
                                    "act_type": "transfer_after_login",
                                    "data": {
                                        "data": {
                                            "temp_key": "tk-nested-2"
                                        }
                                    }
                                }
                            },
                            {
                                "content": {
                                    "act_type": "syncmsgmb",
                                    "data": serde_json::to_string(&json!({
                                        "act": "syncmsg_info",
                                        "url": "https://f.zalo.me/camel.crypt",
                                        "fileName": "camel.db",
                                        "encryptedKey": "ek-camel==",
                                        "checksumCode": "cs-camel"
                                    })).unwrap()
                                }
                            }
                        ])).unwrap()
                    }
                ]
            }
        });
        let evs = extract_mobile_sync_controls(&payload);
        assert_eq!(
            evs,
            vec![
                MobileSyncControlEvent::TransferAfterLogin {
                    temp_key: "tk-camel-1".into(),
                },
                MobileSyncControlEvent::TransferAfterLogin {
                    temp_key: "tk-nested-2".into(),
                },
                MobileSyncControlEvent::BackupReady {
                    url: "https://f.zalo.me/camel.crypt".into(),
                    file_name: "camel.db".into(),
                    encrypted_key: "ek-camel==".into(),
                    checksum: "cs-camel".into(),
                },
            ]
        );

        let unhandled = inspect_unhandled_sync_controls(&json!({
            "controls": [
                {
                    "content": {
                        "act_type": "sync_unknown$!@very_long_name_exceeding_32_chars",
                        "act": "weird/act?1"
                    }
                }
            ]
        }));
        assert_eq!(
            unhandled,
            vec![(
                "sync_unknownvery_long_name_excee".to_owned(),
                "weirdact1".to_owned()
            )]
        );
    }

    fn build_v2_batch_bytes(peer: &str, msg_id: &str, body: &str) -> Vec<u8> {
        let mut pb_msg = Vec::new();
        encode_pb_bytes(1, peer.as_bytes(), &mut pb_msg);
        encode_pb_varint(2, 2001, &mut pb_msg);
        encode_pb_varint(4, 0, &mut pb_msg);
        encode_pb_varint(5, 1_700_000_030_000, &mut pb_msg);
        encode_pb_bytes(6, msg_id.as_bytes(), &mut pb_msg);
        encode_pb_bytes(7, body.as_bytes(), &mut pb_msg);
        let mut pb_part = Vec::new();
        encode_pb_bytes(1, format!("oneone/{peer}").as_bytes(), &mut pb_part);
        encode_pb_bytes(2, &pb_msg, &mut pb_part);
        let mut pb_chunk = Vec::new();
        encode_pb_bytes(2, &pb_part, &mut pb_chunk);
        let mut gz_v2 = GzEncoder::new(Vec::new(), Compression::fast());
        gz_v2.write_all(&pb_chunk).unwrap();
        gz_v2.finish().unwrap()
    }

    #[tokio::test]
    async fn schedule_auto_sync_after_qr_waits_for_temp_key_repulls_on_late_temp_key_and_drains_late_batch() {
        let pulled_temp_keys: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let keys_clone = pulled_temp_keys.clone();
        let v2_bytes = build_v2_batch_bytes("peer-late", "v2-late-1", "tin muon v2");

        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/api/message/pull_mobile_msg",
                    get(move |uri: Uri| {
                        let keys = keys_clone.clone();
                        async move {
                            let tk = reqwest::Url::parse(&format!("http://localhost{uri}"))
                                .ok()
                                .and_then(|u| {
                                    u.query_pairs()
                                        .find(|(k, _)| k == "params")
                                        .map(|(_, v)| v.into_owned())
                                })
                                .and_then(|enc| crypto::postlogin(&json!({"data": enc}), KEY).ok())
                                .and_then(|body| {
                                    body.get("temp_key").and_then(Value::as_str).map(str::to_owned)
                                })
                                .unwrap_or_default();
                            keys.lock().unwrap().push(tk);
                            Json(json!({"error_code": 0, "data": {}}))
                        }
                    }),
                )
                .route(
                    "/v2late.bin",
                    get(move || {
                        let bytes = v2_bytes.clone();
                        async move { bytes }
                    }),
                )
                .route(
                    "/lp_chat/",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": {"more": 0, "msgs": []}});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                )
                .route(
                    "/api/preloadconvers/get-last-msgs",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": {"msgs": []}});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                )
                .route(
                    "/api/cm/getrecentv2",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": {"msgs": [], "hasMore": 0}});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                ),
        )
        .await;

        let make_sync = |root: &Fixture| {
            let endpoints = ZaloEndpoints::loopback(fake.addr);
            let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
            let session: Session = serde_json::from_value(json!({
                "uid": "1000",
                "zpw_sek": "fake-cookie",
                "zpw_enk": KEY,
                "device_id": "dev-1",
                "computer": "TEST-PC",
                "client": "pc",
                "send2me_id": "s2m-1",
                "poll_msg_urls": [format!("http://{}/lp_chat", fake.addr)]
            }))
            .unwrap();
            let store = Arc::new(Store::open(&root.0, "1000").unwrap());
            let hub = Arc::new(EventHub::default());
            let hooks = Webhooks::open(&root.0, &json!({}));
            let ingress = Arc::new(Ingress::new(store.clone(), hub, hooks, "1000".into()));
            let contacts = Arc::new(Contacts::new(
                http.clone(),
                endpoints.clone(),
                session.clone(),
                (24, 697),
            ));
            let ps = Arc::new(PhoneSync::new(
                root.0.clone(),
                session,
                endpoints,
                http,
                (24, 697),
                ingress,
                contacts,
                Arc::new(AtomicBool::new(true)),
                Arc::new(Mutex::new(None)),
            ));
            (ps, store)
        };

        // 1) schedule_auto_sync_after_qr waits for temp_key instead of pulling with ""
        let root1 = Fixture::new();
        let (ps1, _store1) = make_sync(&root1);
        ps1.set_qr_wait_timeout_for_test(Duration::from_millis(800));
        ps1.set_timeouts_for_test(Duration::from_millis(80), Duration::from_millis(120));
        ps1.schedule_auto_sync_after_qr();

        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            pulled_temp_keys.lock().unwrap().is_empty(),
            "must wait for transfer_after_login before calling pull_mobile_msg"
        );

        ps1.handle_control_batch(&json!({
            "_ws_cmd": 601,
            "controls": [{
                "content": {
                    "act_type": "transfer_msg",
                    "act": "transfer_after_login",
                    "data": "{\"temp_key\":\"tk-qr-1\"}"
                }
            }]
        }));

        tokio::time::timeout(Duration::from_secs(2), async {
            while pulled_temp_keys.lock().unwrap().is_empty() || ps1.status()["busy"] == true {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(*pulled_temp_keys.lock().unwrap(), vec!["tk-qr-1"]);

        // 2) start() before temp_key arrives -> repulls when late temp_key arrives, and drains late batch
        pulled_temp_keys.lock().unwrap().clear();
        let root2 = Fixture::new();
        let (ps2, store2) = make_sync(&root2);
        ps2.set_timeouts_for_test(Duration::from_millis(350), Duration::from_millis(350));
        ps2.start().unwrap();

        tokio::time::timeout(Duration::from_secs(2), async {
            while pulled_temp_keys.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(pulled_temp_keys.lock().unwrap()[0], "");

        ps2.handle_control_batch(&json!({
            "_ws_cmd": 602,
            "controls": [{
                "content": {
                    "act_type": "transfer_msg",
                    "act": "transfer_after_login",
                    "data": "{\"temp_key\":\"tk-late-2\"}"
                }
            }]
        }));

        tokio::time::timeout(Duration::from_secs(2), async {
            while pulled_temp_keys.lock().unwrap().len() < 2 || ps2.status()["busy"] == true {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(pulled_temp_keys.lock().unwrap()[1], "tk-late-2");

        let late_v2_url = format!("http://{}/v2late.bin", fake.addr);
        ps2.handle_control_batch(&json!({
            "_ws_cmd": 603,
            "controls": [{
                "content": {
                    "act_type": "transfer_sync2",
                    "act": "upload_batch",
                    "data": json!({"syncId":"s-late","err":0,"msgUrl":late_v2_url,"isLast":1}).to_string()
                }
            }]
        }));

        tokio::time::timeout(Duration::from_secs(2), async {
            while ps2.status()["busy"] == true {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let threads = store2.threads().unwrap();
        assert!(
            threads.iter().any(|t| t["thread_id"] == "peer-late"),
            "late batch must be drained into store: {threads:?}"
        );
    }

    #[test]
    fn import_sqlite_db_bytes_maps_own_uin_and_group_sender_map() {
        let root = Fixture::new();
        let path = root.0.join("uin_map.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE ChatContent (SenderId INTEGER, CliMsgId INTEGER, GlbMsgId INTEGER, MsgStatus INTEGER, MsgType INTEGER, TimeStamp INTEGER, MsgContent TEXT, BinNet BLOB);
             INSERT INTO ChatContent VALUES (900000311, 1, 1001, 0, 0, 1700000001000, 'tin cua minh', NULL);
             INSERT INTO ChatContent VALUES (910000325, 2, 1002, 0, 0, 1700000002000, 'tin ban da map', NULL);
             INSERT INTO ChatContent VALUES (443490570, 3, 1003, 0, 0, 1700000003000, 'tin ban chua map', NULL);",
        )
        .unwrap();
        drop(conn);
        let db_bytes = std::fs::read(&path).unwrap();

        let own_uid = "900000000000001393";
        let own_uin = "900000311";

        let (dm_batch, _) =
            import_sqlite_db_bytes(&db_bytes, false, "peer-uid-1", own_uid, own_uin, None).unwrap();
        let dm_msgs = dm_batch["msgs"].as_array().unwrap();
        assert_eq!(dm_msgs[0]["uidFrom"], own_uid);
        assert_eq!(dm_msgs[0]["idTo"], "peer-uid-1");
        assert_eq!(dm_msgs[1]["uidFrom"], "peer-uid-1");
        assert_eq!(dm_msgs[1]["idTo"], own_uid);

        let mut sender_map = HashMap::new();
        sender_map.insert("910000325".to_owned(), "999888777666555444".to_owned());
        let (grp_batch, _) = import_sqlite_db_bytes(
            &db_bytes,
            true,
            "grp-uid-1",
            own_uid,
            own_uin,
            Some(&sender_map),
        )
        .unwrap();
        let grp_msgs = grp_batch["groupMsgs"].as_array().unwrap();
        assert_eq!(grp_msgs[0]["uidFrom"], own_uid);
        assert_eq!(grp_msgs[0]["idTo"], "grp-uid-1");
        assert_eq!(grp_msgs[1]["uidFrom"], "999888777666555444");
        assert_eq!(grp_msgs[2]["uidFrom"], "443490570");
    }

    #[test]
    fn sync_chunks_to_json_batch_with_uin_recognizes_own_uin() {
        let parts = vec![ParsedProtoPartition {
            id: "oneone/peer-uid-2".into(),
            messages: vec![
                ParsedProtoMsg {
                    sender_id: "900000311".into(),
                    client_id: 101,
                    global_id: "g-101".into(),
                    content: "minh gui v2".into(),
                    timestamp: 1_700_000_010_000,
                    ..ParsedProtoMsg::default()
                },
                ParsedProtoMsg {
                    sender_id: "peer-uid-2".into(),
                    client_id: 102,
                    global_id: "g-102".into(),
                    content: "ban gui v2".into(),
                    timestamp: 1_700_000_020_000,
                    ..ParsedProtoMsg::default()
                },
            ],
        }];
        let batch = sync_chunks_to_json_batch_with_uin(parts, "900000000000001393", "900000311");
        let msgs = batch["msgs"].as_array().unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0]["uidFrom"], "900000000000001393");
        assert_eq!(msgs[0]["idTo"], "peer-uid-2");
        assert_eq!(msgs[1]["uidFrom"], "peer-uid-2");
        assert_eq!(msgs[1]["idTo"], "900000000000001393");
    }

    #[test]
    fn sticker_messages_preserve_structured_content_in_proto_and_sqlite() {
        let parts = vec![ParsedProtoPartition {
            id: "oneone/peer-sticker".into(),
            messages: vec![ParsedProtoMsg {
                sender_id: "peer-sticker".into(),
                client_id: 201,
                msg_type: 10,
                timestamp: 1_700_000_030_000,
                global_id: "g-sticker-1".into(),
                content: String::new(),
                attaches: vec![ParsedProtoAttach {
                    attach_type: Some("1".into()),
                    cat_id: Some(100),
                    id: Some(200),
                    ..Default::default()
                }],
                ..ParsedProtoMsg::default()
            }],
        }];
        let proto_batch = sync_chunks_to_json_batch(parts, "own-1");
        let proto_msg = &proto_batch["msgs"].as_array().unwrap()[0];
        assert_eq!(proto_msg["msgType"], "chat.sticker");
        assert!(proto_msg["content"].is_object());
        assert_eq!(proto_msg["content"]["catId"], 100);
        assert_eq!(proto_msg["content"]["id"], 200);
        assert_eq!(proto_msg["content"]["type"], 1);
        assert_ne!(proto_msg["content"], "[Sticker]");

        let mut att_bytes = Vec::new();
        encode_pb_bytes(1, b"2", &mut att_bytes);
        encode_pb_varint(9, 101, &mut att_bytes);
        encode_pb_varint(10, 202, &mut att_bytes);
        let mut meta_bytes = Vec::new();
        encode_pb_bytes(1, &att_bytes, &mut meta_bytes);

        let root = Fixture::new();
        let path = root.0.join("sticker.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE ChatContent (SenderId INTEGER, CliMsgId INTEGER, GlbMsgId INTEGER, MsgStatus INTEGER, MsgType INTEGER, TimeStamp INTEGER, MsgContent TEXT, BinNet BLOB);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO ChatContent VALUES (2001, 1, 3001, 0, 10, 1700000001000, ?1, NULL)",
            rusqlite::params![r#"{"catId":100,"id":200,"type":1}"#],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO ChatContent VALUES (2001, 2, 3002, 0, 10, 1700000002000, '', ?1)",
            rusqlite::params![meta_bytes.as_slice()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO ChatContent VALUES (2001, 3, 3003, 0, 10, 1700000003000, '', NULL)",
            [],
        )
        .unwrap();
        drop(conn);
        let db_bytes = std::fs::read(&path).unwrap();

        let (sql_batch, _) =
            import_sqlite_db_bytes(&db_bytes, false, "2001", "1000", "", None).unwrap();
        let sql_msgs = sql_batch["msgs"].as_array().unwrap();
        assert_eq!(sql_msgs.len(), 3);

        assert_eq!(sql_msgs[0]["msgType"], "chat.sticker");
        assert_eq!(
            sql_msgs[0]["content"],
            json!({"catId": 100, "id": 200, "type": 1})
        );

        assert_eq!(sql_msgs[1]["msgType"], "chat.sticker");
        assert_eq!(
            sql_msgs[1]["content"],
            json!({"catId": 101, "id": 202, "type": 2})
        );

        assert_eq!(sql_msgs[2]["msgType"], "chat.sticker");
        assert_eq!(sql_msgs[2]["content"], json!({}));
        assert_ne!(sql_msgs[2]["content"], "[Sticker]");
    }
}
