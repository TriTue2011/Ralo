//! Đồng bộ lịch sử tin nhắn từ điện thoại Zalo (V1 pull_mobile_msg + ZDB4.0 + Sync V2 + lp_chat + get-last-msgs + Cloud/Group).
//! Không ghi khóa bí mật hoặc nội dung tin nhắn vào nhật ký.

use std::{
    cmp::Ordering as CmpOrdering,
    collections::{HashMap, HashSet, VecDeque},
    io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write as _},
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
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    sync::{Notify, Semaphore, mpsc},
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
    cursor::{Channel, Cursor, CursorStore, text},
    http::{ZaloEndpoints, ZaloHttp},
    session::Session,
    ws,
};

const MAX_SYNC_BYTES: usize = 256 * 1024 * 1024;
const MAX_DECOMPRESSED_BYTES: usize = 256 * 1024 * 1024;
const ZDB_AES_BLOCK_SIZE: usize = 65536;
const MAX_ZDB4_UNCOMPRESSED_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const SQLITE_IMPORT_CHUNK: usize = 2000;
const RSA_KEY_FILE: &str = "sync_rsa_identity.json";
const SYNC_DISPOSE_USER_CANCEL: u8 = 0;
const SYNC_DISPOSE_SUCCESS: u8 = 1;
const SYNC_DISPOSE_ERROR: u8 = 2;
/// Trần số lượt «bù tin thiếu» chạy/đợi cùng lúc (mỗi lượt là một task giữ Arc<PhoneSync>); vượt trần thì bỏ lượt mới.
const MAX_CATCHUP_TASKS: usize = 64;
/// Trần gói chờ nhập và số khoá chống trùng do điện thoại báo (SyncState); vượt trần thì bỏ gói mới thay vì phình RAM.
const MAX_PENDING_BATCHES: usize = 1024;
const MAX_SEEN_URLS: usize = 8192;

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
        from_seq_id: Option<i64>,
        is_full_transfer: Option<bool>,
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

fn json_bool(val: Option<&Value>) -> Option<bool> {
    val.and_then(|v| match v {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n
            .as_i64()
            .map(|x| x != 0)
            .or_else(|| n.as_f64().map(|x| x != 0.0)),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "true" => Some(true),
            "0" | "false" => Some(false),
            _ => None,
        },
        _ => None,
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct TransferErrorStructure {
    act_type: String,
    err_code: Option<i64>,
    has_sync_id: bool,
    batch_type: Option<i64>,
    is_last: Option<bool>,
    progress: Option<i64>,
    has_url: bool,
    keys: Vec<String>,
}

fn collect_json_key_names(
    c: &Value,
    parsed_data: &Value,
    inner_data: Option<&Value>,
) -> Vec<String> {
    let mut keys = Vec::new();
    if let Some(obj) = c.as_object() {
        for k in obj.keys() {
            if k == "data" || k == "content" {
                continue;
            }
            let tok = sanitize_ctrl_token(k);
            if !tok.is_empty() {
                keys.push(tok);
            }
        }
    }
    if let Some(obj) = parsed_data.as_object() {
        for k in obj.keys() {
            let tok = sanitize_ctrl_token(k);
            if !tok.is_empty() {
                keys.push(tok);
            }
        }
    }
    if let Some(obj) = inner_data.and_then(Value::as_object) {
        for k in obj.keys() {
            let tok = sanitize_ctrl_token(k);
            if !tok.is_empty() {
                keys.push(tok);
            }
        }
    }
    keys.sort();
    keys.dedup();
    keys.truncate(24);
    keys
}

fn extract_control_parts(item: &Value) -> (Value, Value, Option<Value>, String, String) {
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
    let act = c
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
    (c, parsed_data, inner_data, act_type, act)
}

fn is_phone_sync_control_candidate(item: &Value) -> bool {
    if let Some(sub_val) = item.get("controls").map(parse_json_str)
        && let Some(sub_arr) = sub_val.as_array()
    {
        return sub_arr.iter().all(is_phone_sync_control_candidate);
    }
    let (c, _, _, act_type, act) = extract_control_parts(item);
    if !c.is_object() {
        return false;
    }
    matches!(
        act_type.as_str(),
        "transfer_msg" | "syncmsgmb" | "transfer_sync2" | "sync_msg" | "transfer_after_login"
    ) || matches!(act.as_str(), "transfer_after_login" | "syncmsg_info")
        || act_type.contains("sync")
        || act_type.contains("transfer")
}

fn payload_has_non_phone_sync_activity(data: &Value) -> bool {
    payload_has_non_phone_sync_activity_depth(data, 0)
}

fn payload_has_non_phone_sync_activity_depth(data: &Value, depth: u8) -> bool {
    if depth > 3 {
        return false;
    }
    let val = parse_json_str(data);
    if let Some(arr) = val.as_array() {
        return arr.iter().any(|el| !is_phone_sync_control_candidate(el));
    }
    let Some(obj) = val.as_object() else {
        return false;
    };
    if is_phone_sync_control_candidate(&val) {
        return false;
    }
    for (k, v) in obj {
        if matches!(
            k.as_str(),
            "_ws_cmd"
                | "_ws_sub"
                | "more"
                | "lastActionId"
                | "resetLastActionId"
                | "error_code"
                | "errorCode"
                | "error_message"
                | "errorMessage"
                | "ts"
                | "timestamp"
                | "version"
                | "status"
        ) {
            continue;
        }
        let parsed = parse_json_str(v);
        match k.as_str() {
            "controls" | "items" => {
                if let Some(arr) = parsed.as_array() {
                    if arr.iter().any(|el| !is_phone_sync_control_candidate(el)) {
                        return true;
                    }
                } else if parsed.as_object().is_some_and(|m| !m.is_empty())
                    && !is_phone_sync_control_candidate(&parsed)
                {
                    return true;
                }
            }
            "data" => {
                if payload_has_non_phone_sync_activity_depth(&parsed, depth + 1) {
                    return true;
                }
            }
            _ => {
                let non_empty = parsed.as_array().is_some_and(|a| !a.is_empty())
                    || parsed.as_object().is_some_and(|m| !m.is_empty());
                if non_empty {
                    return true;
                }
            }
        }
    }
    false
}

fn parse_sync_control_item(item: &Value) -> (String, String, Option<MobileSyncControlEvent>) {
    let (act_type, act, ev, _) = parse_sync_control_item_detailed(item);
    (act_type, act, ev)
}

fn parse_sync_control_item_detailed(
    item: &Value,
) -> (
    String,
    String,
    Option<MobileSyncControlEvent>,
    Option<TransferErrorStructure>,
) {
    let (c, parsed_data, inner_data, act_type, mut act) = extract_control_parts(item);

    let accepted = matches!(
        act_type.as_str(),
        "transfer_msg" | "syncmsgmb" | "transfer_sync2" | "sync_msg" | "transfer_after_login"
    ) || matches!(act.as_str(), "transfer_after_login" | "syncmsg_info");

    if !accepted {
        return (act_type, act, None, None);
    }

    if act.is_empty() && act_type == "transfer_after_login" {
        act = "transfer_after_login".to_owned();
    }

    let inner_ref = inner_data.as_ref();
    let mut err_structure = None;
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
            let sid_is_empty = sid.is_empty();
            let err_opt = json_i64(field_from(
                &c,
                &parsed_data,
                inner_ref,
                &["errorCode", "error_code", "err", "code", "status", "error"],
            ));
            let batch_type_opt = json_i64(field_from(
                &c,
                &parsed_data,
                inner_ref,
                &["batchType", "batch_type"],
            ));
            let is_last_opt = json_bool(field_from(
                &c,
                &parsed_data,
                inner_ref,
                &["isLast", "is_last"],
            ));
            let progress_opt = json_i64(field_from(
                &c,
                &parsed_data,
                inner_ref,
                &["progress", "percent", "stage", "step"],
            ));
            let has_url = field_from(&c, &parsed_data, inner_ref, &["url", "msgUrl"])
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty());
            let message = field_from(
                &c,
                &parsed_data,
                inner_ref,
                &["errorMessage", "error_message", "message"],
            )
            .and_then(Value::as_str)
            .unwrap_or("Điện thoại báo lỗi đồng bộ")
            .to_owned();
            let err = err_opt.unwrap_or(-1);
            // tham-khao-apk/xe1/g.java:359-373 — errorCode == 0 báo kết thúc thành công, không phải lỗi kết thúc.
            let is_terminal = if err_opt == Some(0) {
                false
            } else {
                is_last_opt.unwrap_or(false) || batch_type_opt == Some(2)
            };
            let keys = collect_json_key_names(&c, &parsed_data, inner_ref);
            err_structure = Some(TransferErrorStructure {
                act_type: act_type.clone(),
                err_code: err_opt,
                has_sync_id: !sid_is_empty,
                batch_type: batch_type_opt,
                is_last: is_last_opt,
                progress: progress_opt,
                has_url,
                keys,
            });
            Some(MobileSyncControlEvent::SyncV2Error {
                sync_id: sid,
                err,
                message,
                is_last: is_terminal,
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
            let from_seq_id = json_i64(field_from(
                &c,
                &parsed_data,
                inner_ref,
                &["from_seq_id", "fromSeqId"],
            ));
            let is_full_transfer = json_bool(field_from(
                &c,
                &parsed_data,
                inner_ref,
                &["is_full_transfer", "isFullTransfer"],
            ));
            if !url.is_empty() {
                Some(MobileSyncControlEvent::BackupReady {
                    url,
                    file_name,
                    encrypted_key,
                    checksum,
                    from_seq_id,
                    is_full_transfer,
                })
            } else {
                None
            }
        }
        _ => None,
    };

    (act_type, act, event, err_structure)
}

fn extract_mobile_sync_controls_detailed(
    data_node: &Value,
) -> (Vec<MobileSyncControlEvent>, Vec<TransferErrorStructure>) {
    let mut events = Vec::new();
    let mut structures = Vec::new();
    for item in collect_sync_control_candidates(data_node) {
        let (_, _, ev, st) = parse_sync_control_item_detailed(&item);
        if let Some(e) = ev {
            events.push(e);
        }
        if let Some(s) = st {
            structures.push(s);
        }
    }
    (events, structures)
}

pub fn extract_mobile_sync_controls(data_node: &Value) -> Vec<MobileSyncControlEvent> {
    extract_mobile_sync_controls_detailed(data_node).0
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
        // dịch ngược libzalosqlite.so 28/11 (CipherStrategy 0x2b9d70, AES::EncryptCBC 0x28df84): khoá = 32 byte đầu bộ đệm, IV = 0 mỗi khối 64 KiB
        out.push(("hex_hoa_iv0", buf[..32].to_vec(), [0u8; 16]));
        if iv_buf != [0u8; 16] { out.push(("hex_hoa_iv_dem", buf[..32].to_vec(), iv_buf)); }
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

pub fn decrypt_zdb_file_to_file(
    crypt_path: &Path,
    crypt_len: u64,
    out_path: &Path,
    raw_key: &[u8],
) -> Result<bool, &'static str> {
    let candidates = zdb_key_candidates(raw_key);
    if candidates.is_empty() {
        return Err("khoa_backup_khong_hop_le");
    }
    let mut reader = std::fs::File::open(crypt_path).map_err(|_| "khong_mo_duoc_tep_crypt")?;
    let file_len = reader
        .metadata()
        .map_err(|_| "loi_doc_tep_crypt")?
        .len();
    let effective_len = crypt_len.min(file_len);
    if effective_len < 48 {
        return Err("goi_backup_qua_nho");
    }
    let mut head_enc = [0u8; 16];
    reader
        .read_exact(&mut head_enc)
        .map_err(|_| "loi_doc_tep_crypt")?;

    type Aes256CbcDec = cbc::Decryptor<Aes256>;
    let mut matched: Option<(Vec<u8>, [u8; 16])> = None;
    let mut first_probe: Option<[u8; 16]> = None;

    for (_cach, key, iv) in &candidates {
        let mut probe = head_enc;
        let dec =
            Aes256CbcDec::new_from_slices(key, iv).map_err(|_| "khoa_aes_khong_hop_le")?;
        dec.decrypt_padded_mut::<NoPadding>(&mut probe)
            .map_err(|_| "giai_ma_zdb_that_bai")?;
        if zdb4_magic(&probe).is_some() {
            matched = Some((key.clone(), *iv));
            break;
        }
        if first_probe.is_none() {
            first_probe = Some(probe);
        }
    }

    let Some((key_32, iv)) = matched else {
        let mut out_file =
            create_private_file(out_path).map_err(|_| "khong_tao_duoc_tep_giai_ma")?;
        if let Some(probe) = first_probe {
            out_file
                .write_all(&probe)
                .map_err(|_| "khong_ghi_duoc_tep_giai_ma")?;
            out_file
                .flush()
                .map_err(|_| "khong_ghi_duoc_tep_giai_ma")?;
        }
        return Ok(false);
    };

    reader
        .seek(SeekFrom::Start(0))
        .map_err(|_| "loi_doc_tep_crypt")?;
    let out_file = create_private_file(out_path).map_err(|_| "khong_tao_duoc_tep_giai_ma")?;
    let mut writer = BufWriter::with_capacity(ZDB_AES_BLOCK_SIZE, out_file);
    let mut buf = vec![0u8; ZDB_AES_BLOCK_SIZE];

    let res: Result<(), &'static str> = (|| {
        let mut remaining = effective_len;
        while remaining > 0 {
            let chunk_len = remaining.min(ZDB_AES_BLOCK_SIZE as u64) as usize;
            reader
                .read_exact(&mut buf[..chunk_len])
                .map_err(|_| "loi_doc_tep_crypt")?;
            let rem = chunk_len % 16;
            let aligned_len = chunk_len - rem;
            if aligned_len > 0 {
                let dec = Aes256CbcDec::new_from_slices(&key_32, &iv)
                    .map_err(|_| "khoa_aes_khong_hop_le")?;
                dec.decrypt_padded_mut::<NoPadding>(&mut buf[..aligned_len])
                    .map_err(|_| "giai_ma_zdb_that_bai")?;
            }
            writer
                .write_all(&buf[..chunk_len])
                .map_err(|_| "khong_ghi_duoc_tep_giai_ma")?;
            remaining -= chunk_len as u64;
        }
        writer.flush().map_err(|_| "khong_ghi_duoc_tep_giai_ma")?;
        Ok(())
    })();

    if let Err(err) = res {
        drop(writer);
        let _ = std::fs::remove_file(out_path);
        return Err(err);
    }
    Ok(true)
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

/// Đuôi ExtraInfo KHÔNG mã hoá điện thoại nối vào cuối `.crypt` (libzalosqlite.so `ExtraInfoBackupHandler`, 0x2b0100):
/// 32×00 + TLV (mỗi mục u32 BE type, u32 BE len, value) + u32 LE độ dài TLV + 32×00. Trả (độ dài phần mã hoá, pwd_md5 nếu có — TLV type 2).
pub fn zdb_extra_info(crypt: &[u8]) -> Option<(usize, Option<String>)> {
    let n = crypt.len();
    if n < 68 || crypt[n - 32..].iter().any(|&b| b != 0) {
        return None;
    }
    let tlv_len = u32::from_le_bytes(crypt[n - 36..n - 32].try_into().ok()?) as usize;
    let tlv_start = (n - 36).checked_sub(tlv_len)?;
    let head = tlv_start.checked_sub(32)?;
    if crypt[head..tlv_start].iter().any(|&b| b != 0) {
        return None;
    }
    let tlv = &crypt[tlv_start..n - 36];
    let (mut i, mut md5) = (0usize, None);
    while i + 8 <= tlv.len() {
        let ty = u32::from_be_bytes(tlv[i..i + 4].try_into().ok()?);
        let len = u32::from_be_bytes(tlv[i + 4..i + 8].try_into().ok()?) as usize;
        let v = tlv.get(i + 8..i + 8 + len)?;
        if ty == 2 {
            md5 = std::str::from_utf8(v).ok().map(|x| x.to_ascii_lowercase());
        }
        i += 8 + len;
    }
    Some((head, md5))
}

pub fn zdb_extra_info_file(path: &Path) -> Option<(u64, Option<String>)> {
    let mut file = std::fs::File::open(path).ok()?;
    let n = file.metadata().ok()?.len();
    if n < 68 {
        return None;
    }
    file.seek(SeekFrom::Start(n - 36)).ok()?;
    let mut tail = [0u8; 36];
    file.read_exact(&mut tail).ok()?;
    if tail[4..].iter().any(|&b| b != 0) {
        return None;
    }
    let tlv_len = u32::from_le_bytes(tail[..4].try_into().ok()?) as u64;
    if tlv_len > 1024 * 1024 {
        return None;
    }
    let tlv_start = (n - 36).checked_sub(tlv_len)?;
    let head = tlv_start.checked_sub(32)?;
    file.seek(SeekFrom::Start(head)).ok()?;
    let mut buf = vec![0u8; 32 + tlv_len as usize];
    file.read_exact(&mut buf).ok()?;
    if buf[..32].iter().any(|&b| b != 0) {
        return None;
    }
    let tlv = &buf[32..];
    let (mut i, mut md5) = (0usize, None);
    while i + 8 <= tlv.len() {
        let ty = u32::from_be_bytes(tlv[i..i + 4].try_into().ok()?);
        let len = u32::from_be_bytes(tlv[i + 4..i + 8].try_into().ok()?) as usize;
        let end = i.checked_add(8)?.checked_add(len)?;
        let v = tlv.get(i + 8..end)?;
        if ty == 2 {
            md5 = std::str::from_utf8(v).ok().map(|x| x.to_ascii_lowercase());
        }
        i = end;
    }
    Some((head, md5))
}

/// MD5 của bộ đệm mật khẩu 256 byte điện thoại dựng từ khoá (xe1/g.java:164 → HEX HOA → p60/e.java:2016 chép vào byte[256] toàn 0)
/// — trùng TLV pwd_md5 thì đúng khoá (BytePwd::hash 0x2b8500).
pub fn zdb_pwd_md5(raw_key: &[u8]) -> String {
    use md5::{Digest, Md5};
    let mut buf = [0u8; 256];
    let hex: String = raw_key.iter().map(|b| format!("{b:02X}")).collect();
    let n = hex.len().min(256);
    buf[..n].copy_from_slice(&hex.as_bytes()[..n]);
    format!("{:x}", Md5::digest(buf))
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

fn find_last_yz_in_file(
    file: &mut std::fs::File,
    comp_start: u64,
    data_end: u64,
) -> Result<u64, &'static str> {
    if data_end.saturating_sub(comp_start) < 2 {
        return Err("thieu_chan_xz");
    }
    let mut buf = vec![0u8; 65537];
    let mut win_end = data_end;
    while win_end.saturating_sub(comp_start) >= 2 {
        let win_start = win_end.saturating_sub(buf.len() as u64).max(comp_start);
        let len = (win_end - win_start) as usize;
        file.seek(SeekFrom::Start(win_start))
            .map_err(|_| "loi_doc_zdb4")?;
        file.read_exact(&mut buf[..len])
            .map_err(|_| "loi_doc_zdb4")?;
        if let Some(pos) = buf[..len].windows(2).rposition(|w| w == b"YZ") {
            return Ok(win_start + pos as u64 + 2);
        }
        if win_start == comp_start {
            break;
        }
        win_end = win_start + 1;
    }
    Err("thieu_chan_xz")
}

struct TocSplittingWriter {
    toc: Vec<(String, u64)>,
    out_dir: PathBuf,
    idx: usize,
    curr_written: u64,
    curr_writer: Option<BufWriter<std::fs::File>>,
    curr_path: Option<PathBuf>,
    completed: Vec<(String, PathBuf)>,
    created_paths: Vec<PathBuf>,
    total_written: u64,
    finished: bool,
}

impl TocSplittingWriter {
    fn new(toc: Vec<(String, u64)>, out_dir: PathBuf) -> Self {
        Self {
            toc,
            out_dir,
            idx: 0,
            curr_written: 0,
            curr_writer: None,
            curr_path: None,
            completed: Vec::new(),
            created_paths: Vec::new(),
            total_written: 0,
            finished: false,
        }
    }

    fn flush_zero_sized(&mut self) -> std::io::Result<()> {
        while self.curr_writer.is_none()
            && self.idx < self.toc.len()
            && self.toc[self.idx].1 == 0
        {
            let path = self.out_dir.join(format!("{}.db", self.idx));
            let f = create_private_file(&path)?;
            drop(f);
            self.created_paths.push(path.clone());
            self.completed.push((self.toc[self.idx].0.clone(), path));
            self.idx += 1;
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Vec<(String, PathBuf)>, &'static str> {
        if let Some(mut w) = self.curr_writer.take() {
            let _ = w.flush();
            drop(w);
            if let Some(p) = self.curr_path.take() {
                remove_sqlite_file(&p);
            }
        } else {
            self.flush_zero_sized()
                .map_err(|_| "khong_tao_duoc_tep_giai_nen")?;
        }
        self.finished = true;
        Ok(std::mem::take(&mut self.completed))
    }
}

impl std::io::Write for TocSplittingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let new_total = self
            .total_written
            .checked_add(buf.len() as u64)
            .ok_or_else(|| std::io::Error::other("vuot_gioi_han_giai_nen_zdb4"))?;
        if new_total > MAX_ZDB4_UNCOMPRESSED_BYTES {
            return Err(std::io::Error::other("vuot_gioi_han_giai_nen_zdb4"));
        }
        self.total_written = new_total;

        let mut rem = buf;
        while !rem.is_empty() {
            self.flush_zero_sized()?;
            if self.idx >= self.toc.len() {
                break;
            }
            if self.curr_writer.is_none() {
                let path = self.out_dir.join(format!("{}.db", self.idx));
                let f = create_private_file(&path)?;
                self.created_paths.push(path.clone());
                self.curr_path = Some(path);
                self.curr_writer = Some(BufWriter::with_capacity(64 * 1024, f));
                self.curr_written = 0;
            }
            let expected = self.toc[self.idx].1;
            let need = (expected - self.curr_written).min(rem.len() as u64) as usize;
            if let Some(w) = &mut self.curr_writer {
                w.write_all(&rem[..need])?;
            }
            self.curr_written += need as u64;
            rem = &rem[need..];
            if self.curr_written == expected {
                if let Some(mut w) = self.curr_writer.take() {
                    w.flush()?;
                }
                if let Some(p) = self.curr_path.take() {
                    self.completed.push((self.toc[self.idx].0.clone(), p));
                }
                self.idx += 1;
                self.curr_written = 0;
                self.flush_zero_sized()?;
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(w) = &mut self.curr_writer {
            w.flush()?;
        }
        Ok(())
    }
}

impl Drop for TocSplittingWriter {
    fn drop(&mut self) {
        self.curr_writer.take();
        if !self.finished {
            for p in &self.created_paths {
                remove_sqlite_file(p);
            }
        }
    }
}

pub fn unpack_zdb4_file_to_dir(
    decrypted_path: &Path,
    out_dir: &Path,
) -> Result<Vec<(String, PathBuf)>, &'static str> {
    let mut file = std::fs::File::open(decrypted_path).map_err(|_| "khong_mo_duoc_tep_giai_ma")?;
    let file_len = file
        .metadata()
        .map_err(|_| "khong_mo_duoc_tep_giai_ma")?
        .len();
    let mut magic = [0u8; 6];
    if file.read_exact(&mut magic).is_err() {
        return Err("sai_dinh_dang_zdb4");
    }
    let Some(minor) = zdb4_magic(&magic) else {
        return Err("sai_dinh_dang_zdb4");
    };
    if file_len < 18 {
        return Err("thieu_header_zdb4");
    }
    let mut hdr_rest = [0u8; 12];
    file.read_exact(&mut hdr_rest)
        .map_err(|_| "thieu_header_zdb4")?;
    let size_info = u32::from_be_bytes(hdr_rest[0..4].try_into().unwrap()) as u64;
    let data_end = if size_info >= 18 && size_info <= file_len {
        size_info
    } else {
        file_len
    };
    let n_files = u32::from_be_bytes(hdr_rest[8..12].try_into().unwrap()) as usize;
    let mut offset = 18u64;

    let mut toc: Vec<(String, u64)> = Vec::with_capacity(n_files.min(4096));
    for _ in 0..n_files {
        if offset + 4 > data_end {
            break;
        }
        let mut len_buf = [0u8; 4];
        file.read_exact(&mut len_buf).map_err(|_| "loi_doc_zdb4")?;
        offset += 4;
        let name_len = u32::from_be_bytes(len_buf) as usize;
        if name_len > 65536 {
            return Err("loi_doc_zdb4");
        }
        if offset.checked_add(name_len as u64).is_none_or(|e| e > data_end) {
            break;
        }
        let mut name_buf = vec![0u8; name_len];
        file.read_exact(&mut name_buf).map_err(|_| "loi_doc_zdb4")?;
        offset += name_len as u64;
        let name = String::from_utf8_lossy(&name_buf).into_owned();
        let size_len = if minor == 1 { 8u64 } else { 4u64 };
        if offset + size_len > data_end {
            break;
        }
        let size = if minor == 1 {
            let mut sb = [0u8; 8];
            file.read_exact(&mut sb).map_err(|_| "loi_doc_zdb4")?;
            offset += 8;
            u64::from_le_bytes(sb)
        } else {
            let mut sb = [0u8; 4];
            file.read_exact(&mut sb).map_err(|_| "loi_doc_zdb4")?;
            offset += 4;
            u32::from_be_bytes(sb) as u64
        };
        toc.push((name, size));
    }
    if offset >= data_end {
        return Err("zdb4_het_du_lieu");
    }

    crate::storage::private_dir(out_dir).map_err(|_| "khong_tao_thu_muc_tam")?;

    let comp_start = offset;
    let avail = data_end - comp_start;
    let mut head = [0u8; 6];
    let head_len = avail.min(6) as usize;
    file.seek(SeekFrom::Start(comp_start))
        .map_err(|_| "loi_doc_zdb4")?;
    file.read_exact(&mut head[..head_len])
        .map_err(|_| "loi_doc_zdb4")?;
    file.seek(SeekFrom::Start(comp_start))
        .map_err(|_| "loi_doc_zdb4")?;

    let toc_xz = toc.clone();
    let mut writer = TocSplittingWriter::new(toc, out_dir.to_path_buf());
    if head_len == 6 && head == [0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00] {
        // Chân luồng xz kết thúc bằng «YZ», nhưng phía sau có thể còn byte rác chứa «YZ» ⇒ thử các «YZ» từ cuối về đầu, cái nào giải nén
        // trọn vẹn thì nhận (tối đa 8 lần; mỗi lần dựng lại bộ tách tệp — tệp ra bị ghi đè).
        let mut end = data_end;
        let mut lan = 0;
        loop {
            // lần đầu không có «YZ» nào ⇒ thiếu chân xz; đã thử rồi mà hết «YZ» ⇒ lỗi là giải nén thất bại
            let xz_end = match find_last_yz_in_file(&mut file, comp_start, end) {
                Ok(v) => v,
                Err(e) if lan == 0 => return Err(e),
                Err(_) => return Err("giai_nen_xz_that_bai"),
            };
            file.seek(SeekFrom::Start(comp_start))
                .map_err(|_| "loi_doc_zdb4")?;
            let mut thu = TocSplittingWriter::new(toc_xz.clone(), out_dir.to_path_buf());
            let ok = {
                let mut reader =
                    BufReader::with_capacity(64 * 1024, Read::take(&mut file, xz_end - comp_start));
                lzma_rs::xz_decompress(&mut reader, &mut thu).is_ok()
            };
            if ok {
                writer = thu;
                break;
            }
            lan += 1;
            if lan >= 8 || xz_end < comp_start + 3 {
                return Err("giai_nen_xz_that_bai");
            }
            end = xz_end - 1;
        }
    } else if head_len >= 2 && head[0] == 0x1f && head[1] == 0x8b {
        let mut gz = GzDecoder::new(BufReader::with_capacity(
            64 * 1024,
            Read::take(&mut file, avail),
        ));
        if std::io::copy(&mut gz, &mut writer).is_err() {
            if writer.total_written == 0 {
                drop(gz);
                file.seek(SeekFrom::Start(comp_start))
                    .map_err(|_| "loi_doc_zdb4")?;
                let mut raw = BufReader::with_capacity(64 * 1024, Read::take(&mut file, avail));
                std::io::copy(&mut raw, &mut writer)
                    .map_err(|_| "giai_nen_gzip_that_bai")?;
            } else {
                return Err("giai_nen_gzip_that_bai");
            }
        }
    } else if head_len >= 2 && head[0] == 0x78 {
        let mut zl = ZlibDecoder::new(BufReader::with_capacity(
            64 * 1024,
            Read::take(&mut file, avail),
        ));
        if std::io::copy(&mut zl, &mut writer).is_err() {
            if writer.total_written == 0 {
                drop(zl);
                file.seek(SeekFrom::Start(comp_start))
                    .map_err(|_| "loi_doc_zdb4")?;
                let mut raw = BufReader::with_capacity(64 * 1024, Read::take(&mut file, avail));
                std::io::copy(&mut raw, &mut writer)
                    .map_err(|_| "giai_nen_zlib_that_bai")?;
            } else {
                return Err("giai_nen_zlib_that_bai");
            }
        }
    } else {
        let mut raw = BufReader::with_capacity(64 * 1024, Read::take(&mut file, avail));
        std::io::copy(&mut raw, &mut writer).map_err(|_| "loi_doc_zdb4")?;
    }

    writer.finish()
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
        remove_sqlite_file(&self.0);
    }
}

struct TempDirCleanup(PathBuf, AtomicBool);

impl TempDirCleanup {
    fn disarm(&self) {
        self.1.store(false, Ordering::Release);
    }
}

fn remove_dir_and_empty_parent(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
    if let Some(parent) = dir.parent() {
        let _ = std::fs::remove_dir(parent);
    }
}

impl Drop for TempDirCleanup {
    fn drop(&mut self) {
        if !self.1.load(Ordering::Acquire) {
            return;
        }
        remove_dir_and_empty_parent(&self.0);
    }
}

fn create_private_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).truncate(true).write(true).read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

fn make_sync_work_dir(base_dir: &Path) -> Result<TempDirCleanup, &'static str> {
    let tam_dir = base_dir.join("tam-dong-bo");
    crate::storage::private_dir(&tam_dir).map_err(|_| "khong_tao_thu_muc_tam")?;
    let mut rnd = [0u8; 8];
    getrandom::fill(&mut rnd).map_err(|_| "loi_tao_ngau_nhien")?;
    let hex: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let run_dir = tam_dir.join(format!("run-{}-{hex}", std::process::id()));
    crate::storage::private_dir(&run_dir).map_err(|_| "khong_tao_thu_muc_tam")?;
    Ok(TempDirCleanup(run_dir, AtomicBool::new(true)))
}

fn remove_sqlite_file(path: &Path) {
    let _ = std::fs::remove_file(path);
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut os = path.as_os_str().to_os_string();
        os.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(os));
    }
}

fn read_head_bytes(path: &Path, max_len: usize) -> Vec<u8> {
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let _ = file.take(max_len as u64).read_to_end(&mut out);
    out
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

fn is_http_media_url(s: &str) -> bool {
    let t = s.trim();
    t.starts_with("http://") || t.starts_with("https://")
}

fn is_phone_local_path(s: &str) -> bool {
    let t = s.trim();
    t.starts_with("/storage/")
        || t.starts_with("/data/")
        || t.starts_with("/sdcard/")
        || t.starts_with("file://")
        || t.starts_with("content://")
        || (t.starts_with('/') && t.len() > 1)
}

fn resolve_uid_str(
    raw: &str,
    own_uid: &str,
    own_uin: &str,
    sender_map: Option<&HashMap<String, String>>,
) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return String::new();
    }
    if t == "-1" {
        return "-1".to_owned();
    }
    let mapped_opt = sender_map
        .and_then(|m| m.get(t))
        .map(String::as_str)
        .filter(|s| !s.is_empty() && *s != "0");
    if t == "0"
        || (!own_uin.is_empty() && t == own_uin)
        || (!own_uid.is_empty() && (t == own_uid || mapped_opt.is_some_and(|m| m == own_uid)))
    {
        if own_uid.is_empty() {
            return "0".to_owned();
        }
        return own_uid.to_owned();
    }
    if let Some(mapped) = mapped_opt {
        return mapped.to_owned();
    }
    t.to_owned()
}

fn is_valid_msg_type(t: &str) -> bool {
    let t = t.trim();
    !t.is_empty()
        && t.len() <= 64
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
}

fn sqlite_val_to_opt_string(v: &rusqlite::types::Value) -> Option<String> {
    match v {
        rusqlite::types::Value::Null => None,
        rusqlite::types::Value::Text(s) => Some(s.clone()),
        rusqlite::types::Value::Blob(b) => Some(String::from_utf8_lossy(b).into_owned()),
        rusqlite::types::Value::Integer(i) => Some(i.to_string()),
        rusqlite::types::Value::Real(f) => Some((*f as i64).to_string()),
    }
}

fn sqlite_val_to_opt_bytes(v: &rusqlite::types::Value) -> Option<Vec<u8>> {
    match v {
        rusqlite::types::Value::Null => None,
        rusqlite::types::Value::Blob(b) => Some(b.clone()),
        rusqlite::types::Value::Text(s) => Some(s.as_bytes().to_vec()),
        _ => None,
    }
}

fn json_val_id_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn json_val_i64(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_u64().and_then(|u| i64::try_from(u).ok()))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
}

fn json_val_u64(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_i64().and_then(|n| u64::try_from(n).ok()))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
}

fn first_json_id(obj: &Value, keys: &[&str]) -> String {
    for k in keys {
        if let Some(v) = obj.get(*k) {
            let s = json_val_id_str(v);
            if !s.is_empty() {
                return s;
            }
        }
    }
    String::new()
}

fn first_json_i64(obj: &Value, keys: &[&str]) -> Option<i64> {
    keys.iter().find_map(|k| obj.get(*k).and_then(json_val_i64))
}

fn decompress_maybe(bytes: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    if bytes.len() >= 2
        && ((bytes[0] == 0x1f && bytes[1] == 0x8b)
            || (bytes[0] == 0x78 && matches!(bytes[1], 0x01 | 0x5e | 0x9c | 0xda)))
    {
        let dec = decompress_sync_payload(bytes);
        if dec.as_slice() != bytes {
            return std::borrow::Cow::Owned(dec);
        }
    }
    std::borrow::Cow::Borrowed(bytes)
}

fn parse_json_value_from_str(s: &str) -> Option<Value> {
    let t = s.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
    if (t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']')) {
        serde_json::from_str::<Value>(t).ok()
    } else {
        None
    }
}

fn scan_balanced_json_objects(bytes: &[u8]) -> Vec<Value> {
    const KNOWN_KEYS: &[&str] = &[
        "href",
        "thumb",
        "oriUrl",
        "normalUrl",
        "hd",
        "thumbUrl",
        "fileUrl",
        "params",
        "mentions",
        "quote",
        "catId",
        "stickerId",
        "action",
        "localPath",
        "attach",
        "stickerWebpUrl",
        "pollId",
        "callId",
        "backgroundUrl",
        "ownerId",
        "globalMsgId",
        "fileSize",
        "fileExt",
        "extraData",
        "propertyExt",
        "title",
    ];
    let mut out = Vec::new();
    let scan_limit = bytes.len().min(1024 * 1024);
    let mut step_budget: usize = 2 * 1024 * 1024;
    let mut i = 0usize;
    while i < scan_limit && step_budget > 0 {
        if bytes[i] != b'{' {
            i += 1;
            step_budget -= 1;
            continue;
        }
        let mut depth = 0usize;
        let mut in_str = false;
        let mut escape = false;
        let max_end = scan_limit.min(i + 256 * 1024).min(i + step_budget);
        let mut matched_end: Option<usize> = None;
        let mut j = i;
        while j < max_end {
            let b = bytes[j];
            if in_str {
                if escape {
                    escape = false;
                } else if b == b'\\' {
                    escape = true;
                } else if b == b'"' {
                    in_str = false;
                }
            } else if b == b'"' {
                in_str = true;
            } else if b == b'{' {
                depth += 1;
            } else if b == b'}' {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    matched_end = Some(j);
                    break;
                }
            }
            j += 1;
        }
        let consumed = (j - i).max(1);
        step_budget = step_budget.saturating_sub(consumed);
        if let Some(end) = matched_end
            && let Ok(s) = std::str::from_utf8(&bytes[i..=end])
            && KNOWN_KEYS.iter().any(|k| s.contains(k))
            && let Ok(val @ Value::Object(_)) = serde_json::from_str::<Value>(s)
        {
            out.push(val);
            i = end + 1;
            continue;
        }
        i += 1;
    }
    out
}

#[derive(Debug, Default)]
struct ChatContentCols {
    all_names: Vec<String>,
    sender_id: Option<String>,
    cli_msg_id: Option<String>,
    glb_msg_id: Option<String>,
    msg_status: Option<String>,
    msg_type: Option<String>,
    timestamp: Option<String>,
    msg_content: Option<String>,
    bin_net: Option<String>,
    bin_local: Option<String>,
    ext_info: Option<String>,
    property_ext: Option<String>,
    mention: Option<String>,
    quote: Option<String>,
    attach: Option<String>,
    ttl: Option<String>,
    d_name: Option<String>,
    local_path: Option<String>,
}

fn find_col(names: &[String], candidates: &[&str]) -> Option<String> {
    for cand in candidates {
        if let Some(found) = names.iter().find(|n| n.eq_ignore_ascii_case(cand)) {
            return Some(found.clone());
        }
    }
    None
}

fn col_select_expr(col: &Option<String>) -> String {
    match col {
        Some(name) => format!("\"{}\"", name.replace('"', "\"\"")),
        None => "NULL".to_owned(),
    }
}

fn inspect_chat_content_cols(conn: &Connection) -> ChatContentCols {
    let mut cols = ChatContentCols::default();
    if let Ok(mut stmt) = conn.prepare("PRAGMA table_info(ChatContent)")
        && let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1))
    {
        for name in rows.flatten() {
            cols.all_names.push(name);
        }
    }
    cols.sender_id = find_col(&cols.all_names, &["SenderId"]);
    cols.cli_msg_id = find_col(&cols.all_names, &["CliMsgId"]);
    cols.glb_msg_id = find_col(&cols.all_names, &["GlbMsgId"]);
    cols.msg_status = find_col(&cols.all_names, &["MsgStatus"]);
    cols.msg_type = find_col(&cols.all_names, &["MsgType"]);
    cols.timestamp = find_col(&cols.all_names, &["TimeStamp"]);
    cols.msg_content = find_col(&cols.all_names, &["MsgContent"]);
    cols.bin_net = find_col(&cols.all_names, &["BinNet"]);
    cols.bin_local = find_col(&cols.all_names, &["BinLocal"]);
    cols.ext_info = find_col(&cols.all_names, &["ExtInfo", "ExtraData", "Extra", "Ext"]);
    cols.property_ext = find_col(&cols.all_names, &["PropertyExt", "PropExt"]);
    cols.mention = find_col(&cols.all_names, &["Mention", "Mentions", "MentionInfo"]);
    cols.quote = find_col(&cols.all_names, &["Quote", "QuoteInfo", "ReplyInfo"]);
    cols.attach = find_col(&cols.all_names, &["Attach", "AttachInfo", "MsgAttach"]);
    cols.ttl = find_col(&cols.all_names, &["Ttl", "MsgTtl", "ExpireTime"]);
    cols.d_name = find_col(&cols.all_names, &["DName", "SenderName"]);
    cols.local_path = find_col(&cols.all_names, &["LocalPath", "FilePath", "ThumbPath"]);
    cols
}

fn push_uin_candidate(
    raw: &str,
    own_uid: &str,
    own_uin: &str,
    seen: &mut HashSet<i64>,
    out: &mut Vec<i64>,
) {
    let s = raw.trim();
    if (5..=15).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_digit())
        && s != "0"
        && s != own_uid
        && s != own_uin
        && let Ok(n) = s.parse::<i64>()
        && n > 0
        && seen.insert(n)
    {
        out.push(n);
    }
}

fn collect_uins_from_json_value(
    val: &Value,
    own_uid: &str,
    own_uin: &str,
    seen: &mut HashSet<i64>,
    out: &mut Vec<i64>,
) {
    match val {
        Value::Array(arr) => {
            for item in arr {
                if item.is_object() {
                    let uid = first_json_id(item, &["uid", "userId", "id", "ownerId", "owner_id"]);
                    if !uid.is_empty() {
                        push_uin_candidate(&uid, own_uid, own_uin, seen, out);
                    }
                    collect_uins_from_json_value(item, own_uid, own_uin, seen, out);
                }
            }
        }
        Value::Object(map) => {
            for key in ["mentions", "quote", "params", "attach", "extInfo", "data"] {
                if let Some(sub) = map.get(key) {
                    if let Some(s) = sub.as_str()
                        && let Some(parsed_sub) = parse_json_value_from_str(s)
                    {
                        collect_uins_from_json_value(&parsed_sub, own_uid, own_uin, seen, out);
                    } else {
                        collect_uins_from_json_value(sub, own_uid, own_uin, seen, out);
                    }
                }
            }
            let owner = first_json_id(val, &["ownerId", "owner_id"]);
            if !owner.is_empty() {
                push_uin_candidate(&owner, own_uid, own_uin, seen, out);
            }
        }
        Value::String(s) => {
            if let Some(parsed_v) = parse_json_value_from_str(s) {
                collect_uins_from_json_value(&parsed_v, own_uid, own_uin, seen, out);
            }
        }
        _ => {}
    }
}

/// Quét các `SenderId` (cùng UIN trong `mentions`/`quote` nếu có) dạng 5-15 chữ số trong `ChatContent` từ tệp SQLite trên đĩa để ánh xạ qua `/api/znoise`.
fn collect_sqlite_sender_uins_path(db_path: &Path, own_uid: &str, own_uin: &str) -> Vec<i64> {
    let Ok(conn) = Connection::open(db_path) else {
        return Vec::new();
    };
    let _ = conn.execute_batch("PRAGMA cache_size = -4000; PRAGMA temp_store = FILE;");
    let cols = inspect_chat_content_cols(&conn);
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    if let Some(ref sender_col) = cols.sender_id {
        let sender_expr = format!("\"{}\"", sender_col.replace('"', "\"\""));
        if let Ok(mut stmt) = conn.prepare(&format!("SELECT DISTINCT {sender_expr} FROM ChatContent"))
            && let Ok(rows) = stmt.query_map([], |r| r.get::<_, rusqlite::types::Value>(0))
        {
            for val in rows.flatten() {
                let sender_str = sqlite_val_to_string(&val);
                push_uin_candidate(&sender_str, own_uid, own_uin, &mut seen, &mut out);
            }
        }
    }

    let extra_cols: Vec<String> = [
        &cols.bin_net,
        &cols.mention,
        &cols.quote,
        &cols.ext_info,
        &cols.attach,
    ]
    .into_iter()
    .filter_map(|c| c.as_ref().map(|n| format!("\"{}\"", n.replace('"', "\"\""))))
    .collect();
    if !extra_cols.is_empty() {
        let select_list = extra_cols.join(", ");
        let where_clause = extra_cols
            .iter()
            .map(|c| format!("{c} IS NOT NULL"))
            .collect::<Vec<_>>()
            .join(" OR ");
        let sql = format!("SELECT {select_list} FROM ChatContent WHERE {where_clause}");
        if let Ok(mut stmt) = conn.prepare(&sql) {
            let col_count = extra_cols.len();
            if let Ok(rows) = stmt.query_map([], |r| {
                let mut vals = Vec::with_capacity(col_count);
                for idx in 0..col_count {
                    vals.push(r.get::<_, rusqlite::types::Value>(idx)?);
                }
                Ok(vals)
            }) {
                for row_vals in rows.flatten() {
                    for v in row_vals {
                        let Some(raw_bytes) = sqlite_val_to_opt_bytes(&v) else {
                            continue;
                        };
                        if raw_bytes.is_empty() {
                            continue;
                        }
                        let dec = decompress_maybe(&raw_bytes);
                        if let Ok(s) = std::str::from_utf8(&dec)
                            && let Some(jv) = parse_json_value_from_str(s)
                        {
                            collect_uins_from_json_value(&jv, own_uid, own_uin, &mut seen, &mut out);
                        } else {
                            if let Some(meta) = parse_proto_metadata(&dec) {
                                if let Some(q) = &meta.quote {
                                    push_uin_candidate(&q.owner_id, own_uid, own_uin, &mut seen, &mut out);
                                }
                                for m in &meta.mentions {
                                    let uid = first_json_id(m, &["uid", "userId", "id"]);
                                    if !uid.is_empty() {
                                        push_uin_candidate(&uid, own_uid, own_uin, &mut seen, &mut out);
                                    }
                                }
                            }
                            for jv in scan_balanced_json_objects(&dec) {
                                collect_uins_from_json_value(&jv, own_uid, own_uin, &mut seen, &mut out);
                            }
                        }
                    }
                }
            }
        }
    }

    out
}

fn normalize_ts_ms(ts: i64) -> i64 {
    if ts > 0 && ts < 1_000_000_000_000 {
        ts.saturating_mul(1000)
    } else {
        ts
    }
}

fn inspect_chat_content_summary(conn: &Connection) -> Option<(u64, i64, i64)> {
    conn.query_row(
        "SELECT COUNT(*), COALESCE(MAX(TimeStamp), 0), COALESCE(MIN(TimeStamp), 0) FROM ChatContent",
        [],
        |r| {
            let count: i64 = r.get(0)?;
            let max_v: rusqlite::types::Value = r.get(1)?;
            let min_v: rusqlite::types::Value = r.get(2)?;
            Ok((
                count.max(0) as u64,
                normalize_ts_ms(sqlite_val_to_i64(&max_v)),
                normalize_ts_ms(sqlite_val_to_i64(&min_v)),
            ))
        },
    )
    .ok()
}

struct RawChatSqliteRow {
    sender: rusqlite::types::Value,
    cli_id: rusqlite::types::Value,
    glb_id: rusqlite::types::Value,
    _status: rusqlite::types::Value,
    msg_type: rusqlite::types::Value,
    ts: rusqlite::types::Value,
    msg_content: rusqlite::types::Value,
    bin_net: rusqlite::types::Value,
    bin_local: rusqlite::types::Value,
    ext_info: rusqlite::types::Value,
    property_ext: rusqlite::types::Value,
    mention: rusqlite::types::Value,
    quote: rusqlite::types::Value,
    attach: rusqlite::types::Value,
    ttl: rusqlite::types::Value,
    d_name: rusqlite::types::Value,
    local_path: rusqlite::types::Value,
}

fn map_chat_sqlite_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawChatSqliteRow> {
    Ok(RawChatSqliteRow {
        sender: row.get::<_, rusqlite::types::Value>(0)?,
        cli_id: row.get::<_, rusqlite::types::Value>(1)?,
        glb_id: row.get::<_, rusqlite::types::Value>(2)?,
        _status: row.get::<_, rusqlite::types::Value>(3)?,
        msg_type: row.get::<_, rusqlite::types::Value>(4)?,
        ts: row.get::<_, rusqlite::types::Value>(5)?,
        msg_content: row.get::<_, rusqlite::types::Value>(6)?,
        bin_net: row.get::<_, rusqlite::types::Value>(7)?,
        bin_local: row.get::<_, rusqlite::types::Value>(8)?,
        ext_info: row.get::<_, rusqlite::types::Value>(9)?,
        property_ext: row.get::<_, rusqlite::types::Value>(10)?,
        mention: row.get::<_, rusqlite::types::Value>(11)?,
        quote: row.get::<_, rusqlite::types::Value>(12)?,
        attach: row.get::<_, rusqlite::types::Value>(13)?,
        ttl: row.get::<_, rusqlite::types::Value>(14)?,
        d_name: row.get::<_, rusqlite::types::Value>(15)?,
        local_path: row.get::<_, rusqlite::types::Value>(16)?,
    })
}

fn is_media_msg_type(msg_type_str: &str) -> bool {
    matches!(
        msg_type_str,
        "chat.photo" | "chat.video.msg" | "share.file" | "chat.voice" | "chat.gif"
    )
}

fn normalize_mentions_list(
    raw_mentions: &[Value],
    own_uid: &str,
    own_uin: &str,
    sender_map: Option<&HashMap<String, String>>,
) -> Vec<Value> {
    let mut out = Vec::new();
    let mut seen: HashSet<(String, i64, i64)> = HashSet::new();
    for m in raw_mentions {
        if !m.is_object() {
            continue;
        }
        let raw_uid = first_json_id(m, &["uid", "userId", "id"]);
        let uid = resolve_uid_str(&raw_uid, own_uid, own_uin, sender_map);
        let pos = first_json_i64(m, &["pos", "offset", "start"]).unwrap_or(0);
        let len = first_json_i64(m, &["len", "length"]).unwrap_or(0);
        if uid.is_empty() || len <= 0 || pos < 0 {
            continue;
        }
        let mtype: i64 = if uid == "-1" { 1 } else { 0 };
        if seen.insert((uid.clone(), pos, len)) {
            out.push(json!({
                "uid": uid,
                "pos": pos,
                "len": len,
                "type": mtype,
            }));
        }
    }
    out
}

fn normalize_quote_value(
    q: &ParsedProtoQuote,
    own_uid: &str,
    own_uin: &str,
    sender_map: Option<&HashMap<String, String>>,
) -> Option<Value> {
    let owner_id = resolve_uid_str(&q.owner_id, own_uid, own_uin, sender_map);
    let cli_str = if q.cli_msg_id > 0 {
        q.cli_msg_id.to_string()
    } else {
        String::new()
    };
    let gmid_raw = q.global_msg_id.trim();
    let gmid_clean = if gmid_raw == "0" { "" } else { gmid_raw };
    if owner_id.is_empty() && gmid_clean.is_empty() && cli_str.is_empty() && q.msg.is_empty() {
        return None;
    }
    let mut obj = serde_json::Map::new();
    obj.insert("ownerId".into(), json!(owner_id));
    obj.insert("fromD".into(), json!(q.from_d.trim()));
    obj.insert("cliMsgId".into(), json!(cli_str));
    obj.insert("globalMsgId".into(), json!(gmid_clean));
    obj.insert("msg".into(), json!(q.msg));
    if let Some(cmt) = q.cli_msg_type {
        obj.insert("cliMsgType".into(), json!(cmt));
    }
    if let Some(att) = &q.attach
        && !att.trim().is_empty()
    {
        obj.insert("attach".into(), json!(att));
    }
    if let Some(ts) = q.ts
        && ts > 0
    {
        obj.insert("ts".into(), json!(ts));
    }
    if let Some(ttl) = q.ttl
        && ttl > 0
    {
        obj.insert("ttl".into(), json!(ttl));
    }
    Some(Value::Object(obj))
}

fn merge_proto_meta(dst: &mut ParsedProtoMetadata, src: ParsedProtoMetadata) {
    dst.attaches.extend(src.attaches);
    if dst.quote.is_none() {
        dst.quote = src.quote;
    }
    dst.mentions.extend(src.mentions);
    if dst.extra_data.is_none() {
        dst.extra_data = src.extra_data;
    }
    if dst.property_ext.is_none() {
        dst.property_ext = src.property_ext;
    }
    if dst.ttl.is_none() {
        dst.ttl = src.ttl;
    }
    if dst.d_name.is_none() {
        dst.d_name = src.d_name;
    }
    if dst.msg_type.is_none() {
        dst.msg_type = src.msg_type;
    }
    if src.local_only {
        dst.local_only = true;
    }
}

fn parse_bytes_sources(
    raw_bytes: &[u8],
    proto_attaches: &mut Vec<ParsedProtoAttach>,
    proto_meta: &mut ParsedProtoMetadata,
    json_objs: &mut Vec<Value>,
    json_arrays: &mut Vec<Value>,
) {
    if raw_bytes.is_empty() {
        return;
    }
    let dec = decompress_maybe(raw_bytes);
    let mut whole_parsed = false;
    if let Ok(s) = std::str::from_utf8(&dec)
        && let Some(val) = parse_json_value_from_str(s)
    {
        match val {
            Value::Object(_) => {
                json_objs.push(val);
                whole_parsed = true;
            }
            Value::Array(_) => {
                json_arrays.push(val);
                whole_parsed = true;
            }
            _ => {}
        }
    }
    if !whole_parsed {
        let prev_att_len = proto_attaches.len();
        if let Some(meta) = parse_proto_metadata(&dec) {
            proto_attaches.extend(meta.attaches.iter().filter(|a| a.has_any_field()).cloned());
            merge_proto_meta(proto_meta, meta);
        }
        if !proto_attaches[prev_att_len..]
            .iter()
            .any(ParsedProtoAttach::has_any_field)
            && let Some(att) = parse_proto_attach(&dec)
            && att.has_any_field()
        {
            inspect_attach_embedded_json(&att, proto_meta);
            proto_attaches.push(att);
        }
        json_objs.extend(scan_balanced_json_objects(&dec));
    }
}

struct ExtractedSqliteRich {
    msg_type_str: String,
    content_val: Value,
    mentions: Vec<Value>,
    quote: Option<Value>,
    extra_data: Option<Value>,
    property_ext: Option<Value>,
    ttl: Option<i64>,
    d_name: Option<String>,
    local_only: bool,
}

fn extract_sqlite_rich_metadata(
    row: &RawChatSqliteRow,
    msg_type_num: i64,
    raw_text: &str,
    own_uid: &str,
    own_uin: &str,
    sender_map: Option<&HashMap<String, String>>,
) -> ExtractedSqliteRich {
    let mut proto_attaches: Vec<ParsedProtoAttach> = Vec::new();
    let mut proto_meta = ParsedProtoMetadata::default();
    let mut json_objs: Vec<Value> = Vec::new();
    let mut json_arrays: Vec<Value> = Vec::new();
    let mut saw_local_path = false;
    let mut extra_data: Option<Value> = None;
    let mut property_ext: Option<Value> = None;
    let mut col_local_http_href: Option<String> = None;

    if let Some(bn) = sqlite_val_to_opt_bytes(&row.bin_net) {
        parse_bytes_sources(
            &bn,
            &mut proto_attaches,
            &mut proto_meta,
            &mut json_objs,
            &mut json_arrays,
        );
    }
    if let Some(att_bytes) = sqlite_val_to_opt_bytes(&row.attach) {
        parse_bytes_sources(
            &att_bytes,
            &mut proto_attaches,
            &mut proto_meta,
            &mut json_objs,
            &mut json_arrays,
        );
    }
    if let Some(ext_bytes) = sqlite_val_to_opt_bytes(&row.ext_info) {
        let dec = decompress_maybe(&ext_bytes);
        if let Ok(s) = std::str::from_utf8(&dec)
            && let Some(jv) = parse_json_value_from_str(s)
        {
            if let Some(ed) = jv.get("extraData").or_else(|| jv.get("extra_data")) {
                if !ed.is_null() {
                    extra_data = Some(ed.clone());
                }
            } else if jv.as_object().is_some_and(|m| !m.is_empty()) {
                extra_data = Some(jv.clone());
            }
        }
        parse_bytes_sources(
            &ext_bytes,
            &mut proto_attaches,
            &mut proto_meta,
            &mut json_objs,
            &mut json_arrays,
        );
    }
    if let Some(prop_str) = sqlite_val_to_opt_string(&row.property_ext)
        && let Some(jv) = parse_json_value_from_str(&prop_str)
    {
        if !jv.is_null() {
            property_ext = Some(jv.clone());
        }
        if jv.is_object() {
            json_objs.push(jv);
        }
    }
    if let Some(bl_bytes) = sqlite_val_to_opt_bytes(&row.bin_local) {
        let prev_len = json_objs.len();
        parse_bytes_sources(
            &bl_bytes,
            &mut proto_attaches,
            &mut proto_meta,
            &mut json_objs,
            &mut json_arrays,
        );
        if json_objs.len() == prev_len
            && let Ok(s) = std::str::from_utf8(&bl_bytes)
            && is_phone_local_path(s)
        {
            saw_local_path = true;
        }
    }
    if raw_text.starts_with('{')
        && let Some(jv @ Value::Object(_)) = parse_json_value_from_str(raw_text)
    {
        json_objs.push(jv);
    }
    if let Some(lp) = sqlite_val_to_opt_string(&row.local_path) {
        let t = lp.trim();
        if !t.is_empty() {
            if is_http_media_url(t) {
                col_local_http_href = Some(t.to_owned());
            } else {
                saw_local_path = true;
            }
        }
    }

    // Absorb metadata fields from all collected JSON objects & arrays.
    for arr in &json_arrays {
        absorb_metadata_json(arr, &mut proto_meta);
    }
    let mut attach_objs: Vec<Value> = Vec::new();
    for obj in &json_objs {
        absorb_metadata_json(obj, &mut proto_meta);
        attach_objs.push(obj.clone());
        if let Some(nested_att) = obj.get("attach") {
            if nested_att.is_object() {
                attach_objs.push(nested_att.clone());
            } else if let Some(s) = nested_att.as_str()
                && let Some(parsed_att @ Value::Object(_)) = parse_json_value_from_str(s)
            {
                attach_objs.push(parsed_att);
            }
        }
    }

    // Mentions from Mention column + proto/JSON metadata.
    let mut raw_mentions: Vec<Value> = Vec::new();
    if let Some(m_bytes) = sqlite_val_to_opt_bytes(&row.mention) {
        let dec = decompress_maybe(&m_bytes);
        if let Ok(m_str) = std::str::from_utf8(&dec)
            && let Some(jv) = parse_json_value_from_str(m_str)
        {
            match jv {
                Value::Array(arr) => raw_mentions.extend(arr),
                Value::Object(_) => {
                    if let Some(arr) = jv
                        .get("mentions")
                        .or_else(|| jv.get("data"))
                        .or_else(|| jv.get("list"))
                        .and_then(Value::as_array)
                    {
                        raw_mentions.extend(arr.iter().cloned());
                    } else if let Some(s) = jv.get("mentions").and_then(Value::as_str)
                        && let Some(Value::Array(arr)) = parse_json_value_from_str(s)
                    {
                        raw_mentions.extend(arr);
                    }
                }
                _ => {}
            }
        }
    }
    raw_mentions.extend(proto_meta.mentions.iter().cloned());
    let mentions = normalize_mentions_list(&raw_mentions, own_uid, own_uin, sender_map);

    // Quote from Quote column + proto/JSON metadata.
    let col_quote = sqlite_val_to_opt_bytes(&row.quote).and_then(|q_bytes| {
        let dec = decompress_maybe(&q_bytes);
        if let Ok(s) = std::str::from_utf8(&dec)
            && let Some(jv) = parse_json_value_from_str(s)
            && let Some(q) = parse_quote_from_json(&jv)
        {
            return Some(q);
        }
        parse_proto_quote(&dec)
    });
    let quote = col_quote
        .as_ref()
        .or(proto_meta.quote.as_ref())
        .and_then(|q| normalize_quote_value(q, own_uid, own_uin, sender_map));

    if extra_data.is_none() {
        extra_data = proto_meta.extra_data.clone();
    }
    if property_ext.is_none() {
        property_ext = proto_meta.property_ext.clone();
    }
    let col_ttl = sqlite_val_to_i64(&row.ttl);
    let ttl = if col_ttl > 0 {
        Some(col_ttl)
    } else {
        proto_meta.ttl.filter(|&t| t > 0)
    };
    let d_name = sqlite_val_to_opt_string(&row.d_name)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| proto_meta.d_name.clone().filter(|s| !s.trim().is_empty()));

    // Extract attach/content fields.
    let mut action_str = String::new();
    for att in &proto_attaches {
        if let Some(a) = &att.action
            && !a.trim().is_empty()
        {
            action_str = a.trim().to_owned();
            break;
        }
    }
    if action_str.is_empty() {
        for obj in &attach_objs {
            if let Some(a) = obj.get("action").and_then(Value::as_str)
                && !a.trim().is_empty()
            {
                action_str = a.trim().to_owned();
                break;
            }
        }
    }

    let mut msg_type_str: String = match msg_type_num {
        2 => "chat.doodle".to_owned(),
        3 | 4 | 31 => "chat.photo".to_owned(),
        6 => "chat.voice".to_owned(),
        10 => "chat.sticker".to_owned(),
        12 => {
            if action_str.starts_with("recommened.") || action_str.starts_with("recommended.") {
                "chat.recommended".to_owned()
            } else {
                "chat.link".to_owned()
            }
        }
        18 => "chat.location.new".to_owned(),
        19 | 25 => "chat.video.msg".to_owned(),
        22 => "share.file".to_owned(),
        23 => "chat.gif".to_owned(),
        26 => "group.poll".to_owned(),
        29 => "chat.sync.theme".to_owned(),
        33 => "chat.delete".to_owned(),
        36 => "chat.undo".to_owned(),
        _ => match proto_meta.msg_type.as_deref() {
            Some(t) if is_valid_msg_type(t) => t.trim().to_owned(),
            _ => "webchat".to_owned(),
        },
    };

    // Build params_map and collect href/thumb/title/description.
    let mut params_map = serde_json::Map::new();
    let mut raw_non_json_params: Option<String> = None;
    for att in &proto_attaches {
        if let Some(p) = &att.params
            && !p.trim().is_empty()
        {
            if let Some(Value::Object(m)) = parse_json_value_from_str(p) {
                for (k, v) in m {
                    params_map.entry(k).or_insert(v);
                }
            } else if raw_non_json_params.is_none() {
                raw_non_json_params = Some(p.clone());
            }
        }
    }
    for obj in &attach_objs {
        if let Some(p_val) = obj.get("params") {
            if let Some(m) = p_val.as_object() {
                for (k, v) in m {
                    params_map.entry(k.clone()).or_insert_with(|| v.clone());
                }
            } else if let Some(s) = p_val.as_str()
                && !s.trim().is_empty()
            {
                if let Some(Value::Object(m)) = parse_json_value_from_str(s) {
                    for (k, v) in m {
                        params_map.entry(k).or_insert(v);
                    }
                } else if raw_non_json_params.is_none() {
                    raw_non_json_params = Some(s.to_owned());
                }
            }
        }
    }
    if msg_type_num != 10 {
        const PARAM_KEYS: &[&str] = &[
            "width",
            "height",
            "hd",
            "fileSize",
            "fileExt",
            "checksum",
            "fType",
            "duration",
            "video_width",
            "video_height",
            "is_group_layout",
            "group_layout_id",
            "id_in_group",
            "total_item_in_group",
            "pollId",
            "question",
            "msg",
            "callId",
            "isCaller",
            "backgroundUrl",
            "actionBarColor",
        ];
        for obj in &attach_objs {
            for k in PARAM_KEYS {
                if let Some(v) = obj.get(*k)
                    && !v.is_null()
                {
                    let skip_empty_msg = *k == "msg" && v.as_str().is_some_and(|s| s.trim().is_empty());
                    if !skip_empty_msg {
                        params_map.entry((*k).to_owned()).or_insert_with(|| v.clone());
                    }
                }
            }
            if !params_map.contains_key("fileSize")
                && let Some(v) = obj.get("size")
                && !v.is_null()
            {
                params_map.insert("fileSize".into(), v.clone());
            }
            if !params_map.contains_key("fileExt")
                && let Some(v) = obj.get("ext")
                && !v.is_null()
            {
                params_map.insert("fileExt".into(), v.clone());
            }
        }
    }

    let mut href: Option<String> = None;
    let mut thumb: Option<String> = None;
    fn record_url_candidate(
        s: &str,
        is_thumb: bool,
        href: &mut Option<String>,
        thumb: &mut Option<String>,
        saw_local_path: &mut bool,
    ) {
        let t = s.trim();
        if t.is_empty() {
            return;
        }
        if is_http_media_url(t) {
            if is_thumb {
                if thumb.is_none() {
                    *thumb = Some(t.to_owned());
                }
            } else if href.is_none() {
                *href = Some(t.to_owned());
            }
        } else if is_phone_local_path(t) {
            *saw_local_path = true;
        }
    }

    for att in &proto_attaches {
        if let Some(h) = &att.href {
            record_url_candidate(h, false, &mut href, &mut thumb, &mut saw_local_path);
        }
        if let Some(th) = &att.thumb {
            record_url_candidate(th, true, &mut href, &mut thumb, &mut saw_local_path);
        }
    }
    const HREF_KEYS: &[&str] = &[
        "href",
        "oriUrl",
        "normalUrl",
        "hd",
        "hdUrl",
        "fileUrl",
        "file_url",
        "mUrl",
        "url",
    ];
    const THUMB_KEYS: &[&str] = &["thumb", "thumbUrl", "thumb_url", "mThumb"];
    const LOCAL_KEYS: &[&str] = &["localPath", "local_path", "filePath", "thumbPath"];
    for obj in &attach_objs {
        for k in HREF_KEYS {
            if let Some(s) = obj.get(*k).and_then(Value::as_str) {
                record_url_candidate(s, false, &mut href, &mut thumb, &mut saw_local_path);
            }
        }
        for k in THUMB_KEYS {
            if let Some(s) = obj.get(*k).and_then(Value::as_str) {
                record_url_candidate(s, true, &mut href, &mut thumb, &mut saw_local_path);
            }
        }
        for k in LOCAL_KEYS {
            if let Some(s) = obj.get(*k).and_then(Value::as_str)
                && is_phone_local_path(s)
            {
                saw_local_path = true;
            }
        }
    }
    for k in HREF_KEYS {
        if let Some(s) = params_map.get(*k).and_then(Value::as_str) {
            record_url_candidate(s, false, &mut href, &mut thumb, &mut saw_local_path);
        }
    }
    for k in THUMB_KEYS {
        if let Some(s) = params_map.get(*k).and_then(Value::as_str) {
            record_url_candidate(s, true, &mut href, &mut thumb, &mut saw_local_path);
        }
    }
    for k in LOCAL_KEYS {
        if let Some(s) = params_map.get(*k).and_then(Value::as_str)
            && is_phone_local_path(s)
        {
            saw_local_path = true;
        }
    }
    if let Some(ref lp_http) = col_local_http_href {
        record_url_candidate(lp_http, false, &mut href, &mut thumb, &mut saw_local_path);
    }

    let mut title: Option<String> = None;
    for a in &proto_attaches {
        if let Some(s) = a.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if crate::store::is_phone_local_media_ref(s) {
                saw_local_path = true;
            } else if title.is_none() {
                title = Some(s.to_owned());
            }
        }
    }
    if title.is_none() {
        for obj in &attach_objs {
            for k in ["title", "fileName", "file_name"] {
                if let Some(s) = obj.get(k).and_then(Value::as_str) {
                    let trimmed = s.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if crate::store::is_phone_local_media_ref(trimmed) {
                        saw_local_path = true;
                    } else {
                        title = Some(trimmed.to_owned());
                        break;
                    }
                }
            }
            if title.is_some() {
                break;
            }
        }
    }

    let mut description: Option<String> = None;
    for a in &proto_attaches {
        if let Some(s) = a.description.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if crate::store::is_phone_local_media_ref(s) {
                saw_local_path = true;
            } else if description.is_none() {
                description = Some(s.to_owned());
            }
        }
    }
    if description.is_none() {
        for obj in &attach_objs {
            for k in ["description", "desc"] {
                if let Some(s) = obj.get(k).and_then(Value::as_str) {
                    let trimmed = s.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if crate::store::is_phone_local_media_ref(trimmed) {
                        saw_local_path = true;
                    } else {
                        description = Some(trimmed.to_owned());
                        break;
                    }
                }
            }
            if description.is_some() {
                break;
            }
        }
    }

    let mut text = raw_text.to_owned();
    if text.is_empty()
        && msg_type_str == "webchat"
        && let Some(bn) = sqlite_val_to_opt_bytes(&row.bin_net)
    {
        let s_latin = String::from_utf8_lossy(&bn);
        if let Some(pos) = s_latin.find("maps.app.goo.gl") {
            msg_type_str = "chat.link".to_owned();
            let sub = &s_latin[pos..];
            let end_url = sub.find(['"', '}', '\\', ' ']).unwrap_or(sub.len());
            text = format!("https://{}", &sub[..end_url]);
        }
    }

    let mut content_obj = serde_json::Map::new();
    if let Some(h) = &href {
        content_obj.insert("href".into(), json!(h));
    }
    if let Some(th) = &thumb {
        content_obj.insert("thumb".into(), json!(th));
    }
    if let Some(t) = &title {
        content_obj.insert("title".into(), json!(t));
    }
    if let Some(d) = &description {
        content_obj.insert("description".into(), json!(d));
    }
    if !action_str.is_empty() {
        content_obj.insert("action".into(), json!(action_str));
    }
    if !params_map.is_empty() {
        content_obj.insert(
            "params".into(),
            json!(Value::Object(params_map).to_string()),
        );
    } else if let Some(raw_p) = raw_non_json_params {
        content_obj.insert("params".into(), json!(raw_p));
    }

    if msg_type_num == 10 || msg_type_str == "chat.sticker" {
        for obj in &attach_objs {
            if let Some(v) = obj
                .get("catId")
                .or_else(|| obj.get("cateId"))
                .or_else(|| obj.get("cat_id"))
                .or_else(|| obj.get("cate_id"))
                && !v.is_null()
            {
                content_obj.entry("catId").or_insert_with(|| v.clone());
            }
            if let Some(v) = obj
                .get("id")
                .or_else(|| obj.get("stickerId"))
                .or_else(|| obj.get("sticker_id"))
                && !v.is_null()
            {
                content_obj.entry("id").or_insert_with(|| v.clone());
            }
            if let Some(v) = obj
                .get("type")
                .or_else(|| obj.get("stickerType"))
                .or_else(|| obj.get("sticker_type"))
                && !v.is_null()
            {
                content_obj.entry("type").or_insert_with(|| v.clone());
            }
            for (src_k, dst_k) in [
                ("stickerWebpUrl", "stickerWebpUrl"),
                ("webp_url", "stickerWebpUrl"),
                ("stickerSpriteUrl", "stickerSpriteUrl"),
                ("sprite_url", "stickerSpriteUrl"),
                ("stickerGifUrl", "stickerGifUrl"),
                ("gif_url", "stickerGifUrl"),
                ("stickerUrl", "stickerUrl"),
                ("static_url", "stickerUrl"),
                ("totalFrames", "totalFrames"),
                ("duration", "duration"),
                ("ext", "ext"),
                ("fkey", "fkey"),
                ("source", "source"),
                ("checksum", "checksum"),
                ("version", "version"),
            ] {
                if let Some(v) = obj.get(src_k)
                    && !v.is_null()
                {
                    content_obj.entry(dst_k).or_insert_with(|| v.clone());
                }
            }
        }
        for att in &proto_attaches {
            insert_attach_ids(&mut content_obj, att, true);
        }
    }

    if msg_type_num == 29 || msg_type_str == "chat.sync.theme" {
        for obj in &attach_objs {
            for k in ["id", "title", "data", "backgroundUrl", "actionBarColor"] {
                if let Some(v) = obj.get(k)
                    && !v.is_null()
                {
                    content_obj.entry(k).or_insert_with(|| v.clone());
                }
            }
        }
    }

    let is_media = is_media_msg_type(&msg_type_str);
    if is_media && crate::store::is_phone_local_media_ref(&text) {
        saw_local_path = true;
        text.clear();
    }
    let has_http_href = href.is_some();
    let has_http_thumb = thumb.is_some();
    let local_only = (is_media && !has_http_href && !has_http_thumb)
        || ((proto_meta.local_only || saw_local_path) && !has_http_href && !has_http_thumb);

    let content_val: Value = if msg_type_num == 10 || msg_type_str == "chat.sticker" {
        if !content_obj.is_empty() {
            Value::Object(content_obj)
        } else if !text.is_empty() {
            json!(text)
        } else {
            Value::Object(serde_json::Map::new())
        }
    } else if is_media {
        let has_structured = has_http_href
            || has_http_thumb
            || content_obj.contains_key("title")
            || content_obj.contains_key("description")
            || content_obj.contains_key("params");
        if has_structured {
            if matches!(msg_type_num, 3 | 4 | 31 | 19 | 25)
                && !content_obj.contains_key("description")
                && !content_obj.contains_key("msg")
                && !text.is_empty()
                && !text.starts_with('{')
            {
                let is_bare_placeholder = matches!(
                    text.as_str(),
                    "[Hình ảnh]"
                        | "[Video]"
                        | "[Tập tin]"
                        | "[Tin nhắn thoại]"
                        | "[Sticker]"
                        | "[GIF]"
                );
                if !is_bare_placeholder {
                    if let Some(rest) = text
                        .strip_prefix("[Hình ảnh] ")
                        .or_else(|| text.strip_prefix("[Video] "))
                    {
                        let clean = rest.trim();
                        if !clean.is_empty() {
                            content_obj.insert("description".into(), json!(clean));
                        }
                    } else if !text.starts_with("[Hình ảnh]")
                        && !text.starts_with("[Video]")
                        && !text.starts_with("[Tập tin]")
                        && !text.starts_with("[Tin nhắn thoại]")
                        && !text.starts_with("[Sticker]")
                    {
                        content_obj.insert("description".into(), json!(text));
                    }
                }
            }
            if msg_type_num == 22
                && !content_obj.contains_key("title")
                && !text.is_empty()
                && !text.starts_with('{')
            {
                let clean = text.strip_prefix("[Tập tin] ").unwrap_or(&text).trim();
                if !clean.is_empty() && clean != "[Tập tin]" {
                    content_obj.insert("title".into(), json!(clean));
                }
            }
            Value::Object(content_obj)
        } else {
            if text.is_empty() {
                text = match msg_type_num {
                    3 | 4 | 23 | 31 => "[Hình ảnh]".to_owned(),
                    6 => "[Tin nhắn thoại]".to_owned(),
                    19 | 25 => "[Video]".to_owned(),
                    22 => "[Tập tin]".to_owned(),
                    _ => String::new(),
                };
            }
            json!(text)
        }
    } else if !content_obj.is_empty()
        && (msg_type_num != 0 || has_http_href || content_obj.contains_key("action"))
    {
        if matches!(msg_type_num, 0 | 12)
            && !text.is_empty()
            && !text.starts_with('{')
            && text != "[Liên kết]"
        {
            content_obj.entry("msg").or_insert_with(|| json!(text));
            if msg_type_num == 12 && is_http_media_url(&text) {
                content_obj.entry("href").or_insert_with(|| json!(text));
            }
        }
        Value::Object(content_obj)
    } else {
        if text.is_empty() && msg_type_num == 12 {
            text = "[Liên kết]".to_owned();
        }
        json!(text)
    };

    ExtractedSqliteRich {
        msg_type_str,
        content_val,
        mentions,
        quote,
        extra_data,
        property_ext,
        ttl,
        d_name,
        local_only,
    }
}

fn sqlite_import_conn_chunks<F>(
    conn: &Connection,
    is_group: bool,
    thread_id: &str,
    own_uid: &str,
    own_uin: &str,
    sender_map: Option<&HashMap<String, String>>,
    chunk_size: usize,
    on_chunk: F,
) -> Result<serde_json::Map<String, Value>, &'static str>
where
    F: FnMut(Value) -> Result<(), &'static str>,
{
    let (schema, _, _) = sqlite_import_conn_chunks_since(
        conn,
        is_group,
        thread_id,
        own_uid,
        own_uin,
        sender_map,
        chunk_size,
        None,
        on_chunk,
    )?;
    Ok(schema)
}

fn sqlite_import_conn_chunks_since<F>(
    conn: &Connection,
    is_group: bool,
    thread_id: &str,
    own_uid: &str,
    own_uin: &str,
    sender_map: Option<&HashMap<String, String>>,
    chunk_size: usize,
    min_timestamp_ms: Option<i64>,
    mut on_chunk: F,
) -> Result<(serde_json::Map<String, Value>, i64, u64), &'static str>
where
    F: FnMut(Value) -> Result<(), &'static str>,
{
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
        if tbl == "ChatContent" {
            continue;
        }
        let escaped = tbl.replace('"', "\"\"");
        let count: u64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM \"{escaped}\""), [], |r| {
                r.get(0)
            })
            .unwrap_or(0);
        schema.insert(tbl.clone(), json!({ "rows": count }));
    }

    let key = if is_group { "groupMsgs" } else { "msgs" };
    let mut batch_items = Vec::new();
    let mut max_ts_ms: i64 = 0;
    let mut rows_read: u64 = 0;
    if tables.iter().any(|t| t == "ChatContent") {
        let cols = inspect_chat_content_cols(conn);
        let ts_col_opt = cols.timestamp.as_ref().map(|c| format!("\"{}\"", c.replace('"', "\"\"")));
        let filter_ts = ts_col_opt.as_ref().and_then(|ts_col| {
            min_timestamp_ms.filter(|&t| t > 0).map(|min_ts| {
                let max_raw_ts = conn
                    .query_row(
                        &format!("SELECT COALESCE(MAX({ts_col}), 0) FROM ChatContent"),
                        [],
                        |r| r.get::<_, rusqlite::types::Value>(0),
                    )
                    .map(|v| sqlite_val_to_i64(&v))
                    .unwrap_or(0);
                if max_raw_ts > 0 && max_raw_ts < 1_000_000_000_000 {
                    min_ts / 1000
                } else {
                    min_ts
                }
            })
        });
        let select_cols = [
            &cols.sender_id,
            &cols.cli_msg_id,
            &cols.glb_msg_id,
            &cols.msg_status,
            &cols.msg_type,
            &cols.timestamp,
            &cols.msg_content,
            &cols.bin_net,
            &cols.bin_local,
            &cols.ext_info,
            &cols.property_ext,
            &cols.mention,
            &cols.quote,
            &cols.attach,
            &cols.ttl,
            &cols.d_name,
            &cols.local_path,
        ]
        .into_iter()
        .map(col_select_expr)
        .collect::<Vec<_>>()
        .join(", ");
        let sql = match (&ts_col_opt, filter_ts.is_some()) {
            (Some(ts_col), true) => {
                format!("SELECT {select_cols} FROM ChatContent WHERE {ts_col} >= ?1 ORDER BY {ts_col} ASC")
            }
            (Some(ts_col), false) => {
                format!("SELECT {select_cols} FROM ChatContent ORDER BY {ts_col} ASC")
            }
            (None, _) => format!("SELECT {select_cols} FROM ChatContent"),
        };
        if let Ok(mut stmt) = conn.prepare(&sql) {
            let param_arr: [&dyn rusqlite::ToSql; 1];
            let params_ref: &[&dyn rusqlite::ToSql] = if let Some(ref ts_thresh) = filter_ts {
                param_arr = [ts_thresh];
                &param_arr
            } else {
                &[]
            };
            if let Ok(rows) = stmt.query_map(params_ref, map_chat_sqlite_row) {
                for r in rows.flatten() {
                    rows_read += 1;
                    let sender_str = sqlite_val_to_string(&r.sender);
                    let cli_msg_id = sqlite_val_to_i64(&r.cli_id);
                    let glb_msg_id = sqlite_val_to_i64(&r.glb_id);
                    let msg_type_num = sqlite_val_to_i64(&r.msg_type);
                    let ts_val = sqlite_val_to_i64(&r.ts);
                    let ts_norm = normalize_ts_ms(ts_val);
                    if ts_norm > max_ts_ms {
                        max_ts_ms = ts_norm;
                    }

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

                    let raw_text = sqlite_val_to_opt_string(&r.msg_content)
                        .unwrap_or_default()
                        .trim()
                        .to_owned();
                    let rich = extract_sqlite_rich_metadata(
                        &r,
                        msg_type_num,
                        &raw_text,
                        own_uid,
                        own_uin,
                        sender_map,
                    );

                    let mut item = json!({
                        "uidFrom": uid_from,
                        "idTo": id_to,
                        "msgId": msg_id,
                        "cliMsgId": cli_msg_id.to_string(),
                        "globalMsgId": if glb_msg_id > 0 { glb_msg_id.to_string() } else { String::new() },
                        "msgType": rich.msg_type_str,
                        "content": rich.content_val,
                        "ts": ts_val,
                    });
                    if !rich.mentions.is_empty() {
                        item["mentions"] = Value::Array(rich.mentions);
                    }
                    if let Some(q) = rich.quote {
                        item["quote"] = q;
                    }
                    if let Some(ed) = rich.extra_data {
                        item["extraData"] = ed;
                    }
                    if let Some(pe) = rich.property_ext {
                        item["propertyExt"] = pe;
                    }
                    if let Some(t) = rich.ttl
                        && t > 0
                    {
                        item["ttl"] = json!(t);
                    }
                    if let Some(dn) = rich.d_name
                        && !dn.is_empty()
                    {
                        item["dName"] = json!(dn);
                    }
                    if rich.local_only {
                        item["localOnly"] = json!(true);
                    }
                    batch_items.push(item);

                    if chunk_size > 0 && batch_items.len() >= chunk_size {
                        let chunk_val = json!({ key: std::mem::take(&mut batch_items) });
                        on_chunk(chunk_val)?;
                    }
                }
            }
        }
        schema.insert(
            "ChatContent".to_owned(),
            json!({ "rows": rows_read, "columns": cols.all_names }),
        );
    }

    if !batch_items.is_empty() || chunk_size == 0 {
        let chunk_val = json!({ key: batch_items });
        on_chunk(chunk_val)?;
    }

    Ok((schema, max_ts_ms, rows_read))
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
    let mut out_batch = Value::Null;
    let schema = sqlite_import_conn_chunks(
        &conn,
        is_group,
        thread_id,
        own_uid,
        own_uin,
        sender_map,
        0,
        |chunk| {
            out_batch = chunk;
            Ok(())
        },
    )?;
    Ok((out_batch, schema))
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

impl ParsedProtoAttach {
    fn has_any_field(&self) -> bool {
        self.attach_type.as_deref().is_some_and(|s| !s.is_empty())
            || self.ext_info.as_deref().is_some_and(|s| !s.is_empty())
            || self.action.as_deref().is_some_and(|s| !s.is_empty())
            || self.params.as_deref().is_some_and(|s| !s.is_empty())
            || self.title.as_deref().is_some_and(|s| !s.is_empty())
            || self.href.as_deref().is_some_and(|s| !s.is_empty())
            || self.thumb.as_deref().is_some_and(|s| !s.is_empty())
            || self.description.as_deref().is_some_and(|s| !s.is_empty())
            || self.remains.as_deref().is_some_and(|s| !s.is_empty())
            || self.cat_id.is_some()
            || self.id.is_some()
            || self.child_number.is_some()
    }
}

#[derive(Debug, Default, Clone)]
pub struct ParsedProtoQuote {
    pub ts: Option<u64>,
    pub owner_id: String,
    pub cli_msg_type: Option<i64>,
    pub from_d: String,
    pub cli_msg_id: u64,
    pub global_msg_id: String,
    pub msg: String,
    pub attach: Option<String>,
    pub ttl: Option<i64>,
}

#[derive(Debug, Default, Clone)]
pub struct ParsedProtoMetadata {
    pub attaches: Vec<ParsedProtoAttach>,
    pub quote: Option<ParsedProtoQuote>,
    pub mentions: Vec<Value>,
    pub extra_data: Option<Value>,
    pub property_ext: Option<Value>,
    pub ttl: Option<i64>,
    pub d_name: Option<String>,
    pub msg_type: Option<String>,
    pub local_only: bool,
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
    pub mentions: Vec<Value>,
    pub extra_data: Option<Value>,
    pub property_ext: Option<Value>,
    pub ttl: Option<i64>,
    pub d_name: Option<String>,
    pub msg_type_str: Option<String>,
    pub local_only: bool,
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
        if field_num == 0 {
            return None;
        }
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
        if field_num == 0 {
            return None;
        }
        let wire_type = tag & 0x07;
        match wire_type {
            0 => {
                let (val, next) = parse_vli(buf, offset)?;
                offset = next;
                match field_num {
                    1 => q.ts = Some(val),
                    2 => {
                        if val != 0 {
                            q.owner_id = val.to_string();
                        }
                    }
                    3 => q.cli_msg_type = Some(val as i64),
                    5 => q.cli_msg_id = val,
                    6 => {
                        if val != 0 {
                            q.global_msg_id = val.to_string();
                        }
                    }
                    9 => q.ttl = Some(val as i64),
                    _ => {}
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
                    5 => {
                        if let Ok(n) = s.trim().parse::<u64>() {
                            q.cli_msg_id = n;
                        }
                    }
                    6 => q.global_msg_id = s,
                    7 => q.msg = s,
                    8 => q.attach = Some(s),
                    _ => {}
                }
            }
            _ => offset = skip_wire_field(buf, wire_type, offset)?,
        }
    }
    Some(q)
}

fn parse_quote_from_json(val: &Value) -> Option<ParsedProtoQuote> {
    let owned;
    let v = match val {
        Value::String(s) => {
            owned = parse_json_value_from_str(s)?;
            &owned
        }
        _ => val,
    };
    if !v.is_object() {
        return None;
    }
    let owner_id = first_json_id(v, &["ownerId", "owner_id", "uidFrom"]);
    let from_d = v
        .get("fromD")
        .or_else(|| v.get("from_d"))
        .or_else(|| v.get("dName"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let cli_msg_id = v
        .get("cliMsgId")
        .or_else(|| v.get("cliMsgID"))
        .or_else(|| v.get("cli_msg_id"))
        .and_then(json_val_u64)
        .unwrap_or(0);
    let global_msg_id = first_json_id(v, &["globalMsgId", "global_msg_id", "glbMsgId"]);
    let msg = v
        .get("msg")
        .or_else(|| v.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let cli_msg_type = v
        .get("cliMsgType")
        .or_else(|| v.get("cli_msg_type"))
        .and_then(json_val_i64);
    let attach = v.get("attach").or_else(|| v.get("attachInfo")).and_then(|a| match a {
        Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        Value::Object(_) => Some(a.to_string()),
        _ => None,
    });
    let ts = v
        .get("ts")
        .or_else(|| v.get("time"))
        .or_else(|| v.get("timestamp"))
        .and_then(json_val_u64)
        .filter(|&n| n > 0);
    let ttl = v
        .get("ttl")
        .or_else(|| v.get("msgTtl"))
        .and_then(json_val_i64)
        .filter(|&n| n > 0);
    if owner_id.is_empty() && global_msg_id.is_empty() && cli_msg_id == 0 && msg.is_empty() {
        return None;
    }
    Some(ParsedProtoQuote {
        ts,
        owner_id,
        cli_msg_type,
        from_d,
        cli_msg_id,
        global_msg_id,
        msg,
        attach,
        ttl,
    })
}

fn absorb_metadata_json(val: &Value, meta: &mut ParsedProtoMetadata) {
    match val {
        Value::Array(arr) => {
            for item in arr {
                if item.is_object() && (item.get("uid").is_some() || item.get("userId").is_some()) {
                    meta.mentions.push(item.clone());
                }
            }
        }
        Value::Object(map) => {
            if let Some(m) = map.get("mentions") {
                if let Some(arr) = m.as_array() {
                    for item in arr {
                        if item.is_object() {
                            meta.mentions.push(item.clone());
                        }
                    }
                } else if let Some(s) = m.as_str()
                    && let Some(Value::Array(arr)) = parse_json_value_from_str(s)
                {
                    for item in arr {
                        if item.is_object() {
                            meta.mentions.push(item);
                        }
                    }
                }
            }
            if meta.quote.is_none()
                && let Some(q_val) = map.get("quote")
                && let Some(q) = parse_quote_from_json(q_val)
            {
                meta.quote = Some(q);
            }
            if meta.extra_data.is_none()
                && let Some(ed) = map.get("extraData").or_else(|| map.get("extra_data"))
                && !ed.is_null()
            {
                meta.extra_data = Some(
                    ed.as_str()
                        .and_then(parse_json_value_from_str)
                        .unwrap_or_else(|| ed.clone()),
                );
            }
            if meta.property_ext.is_none()
                && let Some(pe) = map.get("propertyExt").or_else(|| map.get("property_ext"))
                && !pe.is_null()
            {
                meta.property_ext = Some(
                    pe.as_str()
                        .and_then(parse_json_value_from_str)
                        .unwrap_or_else(|| pe.clone()),
                );
            }
            if meta.ttl.is_none()
                && let Some(t) = map
                    .get("ttl")
                    .or_else(|| map.get("msgTtl"))
                    .and_then(json_val_i64)
                    .filter(|&n| n > 0)
            {
                meta.ttl = Some(t);
            }
            if meta.d_name.is_none()
                && let Some(dn) = map
                    .get("dName")
                    .or_else(|| map.get("d_name"))
                    .or_else(|| map.get("senderName"))
                    .and_then(Value::as_str)
                && !dn.trim().is_empty()
            {
                meta.d_name = Some(dn.trim().to_owned());
            }
            if meta.msg_type.is_none()
                && let Some(mt) = map
                    .get("msgType")
                    .or_else(|| map.get("msg_type"))
                    .and_then(Value::as_str)
                && is_valid_msg_type(mt)
            {
                meta.msg_type = Some(mt.trim().to_owned());
            }
            if map
                .get("localOnly")
                .or_else(|| map.get("local_only"))
                .is_some_and(|v| v.as_bool() == Some(true) || json_val_i64(v) == Some(1))
            {
                meta.local_only = true;
            }
            for lk in ["localPath", "local_path", "filePath", "thumbPath"] {
                if let Some(s) = map.get(lk).and_then(Value::as_str)
                    && is_phone_local_path(s)
                {
                    meta.local_only = true;
                }
            }
        }
        _ => {}
    }
}

fn inspect_attach_embedded_json(att: &ParsedProtoAttach, meta: &mut ParsedProtoMetadata) {
    for opt_s in [&att.ext_info, &att.params, &att.remains] {
        if let Some(s) = opt_s
            && let Some(jv) = parse_json_value_from_str(s)
        {
            absorb_metadata_json(&jv, meta);
        }
    }
}

fn parse_proto_metadata(buf: &[u8]) -> Option<ParsedProtoMetadata> {
    let mut meta = ParsedProtoMetadata::default();
    let mut offset = 0;
    while offset < buf.len() {
        let (tag, next) = parse_vli(buf, offset)?;
        offset = next;
        let field_num = tag >> 3;
        if field_num == 0 {
            return None;
        }
        let wire_type = tag & 0x07;
        match wire_type {
            2 => {
                let (len, next) = parse_vli(buf, offset)?;
                let end = next.checked_add(len as usize).filter(|&e| e <= buf.len())?;
                let slice = &buf[next..end];
                offset = end;
                if field_num == 1 {
                    if let Some(att) = parse_proto_attach(slice) {
                        inspect_attach_embedded_json(&att, &mut meta);
                        if att.has_any_field() {
                            meta.attaches.push(att);
                        }
                    }
                } else if field_num == 4 {
                    if let Some(q) = parse_proto_quote(slice) {
                        meta.quote = Some(q);
                    }
                } else if let Ok(s) = std::str::from_utf8(slice)
                    && let Some(jv) = parse_json_value_from_str(s)
                {
                    absorb_metadata_json(&jv, &mut meta);
                }
            }
            _ => offset = skip_wire_field(buf, wire_type, offset)?,
        }
    }
    Some(meta)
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
                        if let Some(meta) = parse_proto_metadata(bytes) {
                            msg.attaches.extend(meta.attaches);
                            if meta.quote.is_some() {
                                msg.quote = meta.quote;
                            }
                            if !meta.mentions.is_empty() {
                                msg.mentions.extend(meta.mentions);
                            }
                            if msg.extra_data.is_none() {
                                msg.extra_data = meta.extra_data;
                            }
                            if msg.property_ext.is_none() {
                                msg.property_ext = meta.property_ext;
                            }
                            if msg.ttl.is_none() {
                                msg.ttl = meta.ttl;
                            }
                            if msg.d_name.is_none() {
                                msg.d_name = meta.d_name;
                            }
                            if msg.msg_type_str.is_none() {
                                msg.msg_type_str = meta.msg_type;
                            }
                            if meta.local_only {
                                msg.local_only = true;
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
                29 => "chat.sync.theme",
                33 => "chat.delete",
                36 => "chat.undo",
                _ => m
                    .msg_type_str
                    .as_deref()
                    .filter(|s| is_valid_msg_type(s))
                    .unwrap_or("webchat"),
            };
            let has_http_href = att
                .as_ref()
                .and_then(|a| a.href.as_deref())
                .is_some_and(is_http_media_url);
            let has_http_thumb = att
                .as_ref()
                .and_then(|a| a.thumb.as_deref())
                .is_some_and(is_http_media_url);
            let att_has_local_path = att.as_ref().is_some_and(|a| {
                a.href.as_deref().is_some_and(is_phone_local_path)
                    || a.thumb.as_deref().is_some_and(is_phone_local_path)
                    || [a.ext_info.as_deref(), a.params.as_deref(), a.remains.as_deref()]
                        .into_iter()
                        .flatten()
                        .any(|s| {
                            parse_json_value_from_str(s).is_some_and(|jv| {
                                ["localPath", "local_path", "filePath", "thumbPath"]
                                    .iter()
                                    .any(|k| {
                                        jv.get(*k)
                                            .and_then(Value::as_str)
                                            .is_some_and(is_phone_local_path)
                                    })
                            })
                        })
            });
            let local_only = (is_media_msg_type(msg_type_str) && !has_http_href && !has_http_thumb)
                || ((m.local_only || att_has_local_path) && !has_http_href && !has_http_thumb);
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
                if let Some(h) = &a.href
                    && !is_phone_local_path(h)
                {
                    obj.insert("href".into(), json!(h));
                }
                if let Some(th) = &a.thumb
                    && !is_phone_local_path(th)
                {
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
            let norm_mentions = normalize_mentions_list(&m.mentions, own_uid, own_uin, None);
            if !norm_mentions.is_empty() {
                item["mentions"] = Value::Array(norm_mentions);
            }
            if let Some(ref q) = m.quote
                && let Some(nq) = normalize_quote_value(q, own_uid, own_uin, None)
            {
                item["quote"] = nq;
            }
            if let Some(ed) = m.extra_data {
                item["extraData"] = ed;
            }
            if let Some(pe) = m.property_ext {
                item["propertyExt"] = pe;
            }
            if let Some(t) = m.ttl
                && t > 0
            {
                item["ttl"] = json!(t);
            }
            if let Some(dn) = m.d_name
                && !dn.trim().is_empty()
            {
                item["dName"] = json!(dn.trim());
            }
            if local_only {
                item["localOnly"] = json!(true);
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
    extra_query: &[(&str, &str)],
    timeout: Duration,
) -> Result<Value, String> {
    let mut url = service_url_with_identity(endpoints, host, path, identity)?;
    if !extra_query.is_empty() {
        let mut qp = url.query_pairs_mut();
        for (k, v) in extra_query {
            qp.append_pair(k, v);
        }
    }
    let enc = crypto::session_encrypt(session.encryption_key(), body)
        .map_err(|_| "khoa_ma_hoa_loi".to_owned())?;
    let (status, payload) = if is_post {
        let form = format!(
            "params={}",
            percent_encoding::utf8_percent_encode(&enc, percent_encoding::NON_ALPHANUMERIC)
        );
        http.post_form_detailed(url, form, timeout)
            .await
            .map_err(|err| format!("http:{}", err.kind))?
    } else {
        url.query_pairs_mut().append_pair("params", &enc);
        http.get_json_detailed(url, timeout)
            .await
            .map_err(|err| format!("http:{}", err.kind))?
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
        false, endpoints, http, session, identity, host, path, body, &[], timeout,
    )
    .await
}

async fn encrypted_get_detailed_with_query(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    host: &str,
    path: &str,
    body: &Value,
    extra_query: &[(&str, &str)],
    timeout: Duration,
) -> Result<Value, String> {
    encrypted_request_detailed(
        false, endpoints, http, session, identity, host, path, body, extra_query, timeout,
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
        true, endpoints, http, session, identity, host, path, body, &[], timeout,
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
    request_phone_sync_from(
        endpoints, http, session, identity, public_key, temp_key, 0, 0,
    )
    .await
}

pub async fn request_phone_sync_from(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    public_key: &str,
    temp_key: &str,
    from_seq_id: i64,
    min_seq_id: i64,
) -> Result<Value, String> {
    let host = service_host(session, &["file", "files"], "https://files-wpa.zalo.me");
    let pc_name = session
        .client()
        .unwrap_or_else(|| super::qr_login::ClientKind::from_identity(identity))
        .resolve_computer_name(session.computer_name(), "");
    let safe_from = from_seq_id.max(0);
    let safe_min = if min_seq_id > 0 && min_seq_id <= safe_from {
        min_seq_id
    } else {
        0
    };
    let body = json!({
        "pc_name": pc_name,
        "public_key": public_key,
        "from_seq_id": safe_from,
        "is_retry": 0,
        "min_seq_id": safe_min,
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
    let pc_name = session
        .client()
        .unwrap_or_else(|| super::qr_login::ClientKind::from_identity(identity))
        .resolve_computer_name(session.computer_name(), "");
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
    ws_outbound: &Arc<Mutex<Option<mpsc::Sender<Vec<u8>>>>>,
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
    guard.as_ref().is_some_and(|tx| tx.try_send(frame).is_ok())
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

fn normalize_cloud_batch_for(
    resp: &Value,
    is_group: bool,
    clean_id: &str,
    tag_is_oa: bool,
) -> Value {
    let node = unwrap_nested_json_data(resp);
    let mut msgs = Vec::new();
    let mut page_msgs = Vec::new();
    let mut group_msgs = Vec::new();

    let normalize_user_item = |item: &Value, force_oa: bool| -> Value {
        let mut m = item.clone();
        if let Some(obj) = m.as_object_mut() {
            if !is_group
                && !clean_id.is_empty()
                && obj.get("idTo").is_none_or(|v| {
                    let s = text(v);
                    s.is_empty() || s == "0"
                })
            {
                obj.insert("idTo".into(), json!(clean_id));
            }
            if force_oa && obj.get("isOA").is_none_or(Value::is_null) {
                obj.insert("isOA".into(), json!(true));
            }
        }
        m
    };

    if let Some(arr) = node.as_array() {
        for item in arr {
            if is_group {
                let mut m = item.clone();
                if m.is_object() && text(&m["idTo"]).is_empty() {
                    m["idTo"] = json!(clean_id);
                }
                group_msgs.push(m);
            } else {
                msgs.push(normalize_user_item(item, tag_is_oa));
            }
        }
    } else if let Some(obj) = node.as_object() {
        if let Some(arr) = obj.get("msgs").and_then(Value::as_array) {
            for item in arr {
                msgs.push(normalize_user_item(item, tag_is_oa));
            }
        }
        if let Some(arr) = obj.get("pageMsgs").and_then(Value::as_array) {
            for item in arr {
                page_msgs.push(normalize_user_item(item, true));
            }
        }
        if let Some(arr) = obj.get("groupMsgs").and_then(Value::as_array) {
            for item in arr {
                let mut m = item.clone();
                if m.is_object() && text(&m["idTo"]).is_empty() {
                    m["idTo"] = json!(clean_id);
                }
                group_msgs.push(m);
            }
        }
        if let Some(arr) = obj.get("messages").and_then(Value::as_array) {
            for item in arr {
                if is_group {
                    let mut m = item.clone();
                    if m.is_object() && text(&m["idTo"]).is_empty() {
                        m["idTo"] = json!(clean_id);
                    }
                    group_msgs.push(m);
                } else {
                    msgs.push(normalize_user_item(item, tag_is_oa));
                }
            }
        }
        if is_group
            && !clean_id.is_empty()
            && let Some(group_val) = obj.get(clean_id)
        {
            let group_node = parse_json_str(group_val);
            if let Some(arr) = group_node.as_array() {
                for item in arr {
                    let mut m = item.clone();
                    if m.is_object() && text(&m["idTo"]).is_empty() {
                        m["idTo"] = json!(clean_id);
                    }
                    group_msgs.push(m);
                }
            } else if let Some(gobj) = group_node.as_object() {
                for key in ["msgs", "groupMsgs", "messages"] {
                    if let Some(arr) = gobj.get(key).and_then(Value::as_array) {
                        for item in arr {
                            let mut m = item.clone();
                            if m.is_object() && text(&m["idTo"]).is_empty() {
                                m["idTo"] = json!(clean_id);
                            }
                            group_msgs.push(m);
                        }
                    }
                }
            }
        }
    }

    json!({
        "msgs": msgs,
        "pageMsgs": page_msgs,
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

fn count_ttl_in_batch(val: &Value) -> usize {
    let mut count = 0usize;
    for key in ["msgs", "pageMsgs", "groupMsgs"] {
        if let Some(arr) = val.get(key).and_then(Value::as_array) {
            for item in arr {
                let has_ttl = json_i64(item.get("ttl"))
                    .or_else(|| json_i64(item.get("msgTtl")))
                    .is_some_and(|t| t > 0);
                if has_ttl {
                    count += 1;
                }
            }
        }
    }
    count
}

fn strip_group_prefix(id: &str) -> &str {
    if let Some(rest) = id.strip_prefix("group_") {
        rest
    } else if let Some(rest) = id.strip_prefix('g')
        && !rest.is_empty()
        && rest.bytes().all(|b| b.is_ascii_digit())
    {
        rest
    } else {
        id
    }
}

fn is_group_prefixed_id(id: &str) -> bool {
    id.starts_with("group_")
        || (id.starts_with('g')
            && id.len() > 1
            && id[1..].bytes().all(|b| b.is_ascii_digit()))
}

fn safe_manifest_rel_path(rel_path: &str) -> Option<&Path> {
    let p = Path::new(rel_path);
    let mut has_comp = false;
    for c in p.components() {
        match c {
            std::path::Component::Normal(_) => has_comp = true,
            _ => return None,
        }
    }
    has_comp.then_some(p)
}

fn extract_message_array_flex(val: &Value) -> Vec<Value> {
    let parsed = parse_json_str(val);
    match parsed {
        Value::Array(arr) => arr,
        Value::Object(map) => {
            if map.contains_key("msgId")
                || map.contains_key("msgID")
                || map.contains_key("cliMsgId")
                || map.contains_key("uidFrom")
            {
                vec![Value::Object(map)]
            } else {
                let mut out = Vec::new();
                for v in map.into_values() {
                    let vp = parse_json_str(&v);
                    match vp {
                        Value::Array(sub) => out.extend(sub),
                        Value::Object(_) => out.push(vp),
                        _ => {}
                    }
                }
                out
            }
        }
        _ => Vec::new(),
    }
}

fn push_classified_msg(
    mut m: Value,
    default_group: bool,
    map_key_hint: Option<&str>,
    msgs: &mut Vec<Value>,
    group_msgs: &mut Vec<Value>,
) {
    if !m.is_object() {
        return;
    }
    let key_is_group = map_key_hint.is_some_and(|k| k.ends_with("_1"));
    let hint_tid = map_key_hint.and_then(|k| {
        k.strip_suffix("_1")
            .or_else(|| k.strip_suffix("_0"))
            .filter(|s| !s.is_empty())
    });
    let is_group = default_group
        || key_is_group
        || json_bool(m.get("isGroup").or_else(|| m.get("is_group"))).unwrap_or(false)
        || !text(&m["groupId"]).is_empty()
        || !text(&m["grid"]).is_empty();
    if is_group {
        let cur_id_to = text(&m["idTo"]);
        let raw_gid = if !cur_id_to.is_empty() && cur_id_to != "0" {
            cur_id_to
        } else {
            let g = crate::store::first(&m, &["groupId", "grid", "threadId"]);
            if g.is_empty() {
                hint_tid.unwrap_or_default().to_owned()
            } else {
                g
            }
        };
        let clean_gid = strip_group_prefix(&raw_gid);
        if !clean_gid.is_empty() {
            m["idTo"] = json!(clean_gid);
        }
        group_msgs.push(m);
    } else {
        msgs.push(m);
    }
}

fn collect_keyed_or_array_msgs(
    val: &Value,
    default_group: bool,
    msgs: &mut Vec<Value>,
    group_msgs: &mut Vec<Value>,
) {
    let parsed = parse_json_str(val);
    match parsed {
        Value::Array(arr) => {
            for item in arr {
                push_classified_msg(item, default_group, None, msgs, group_msgs);
            }
        }
        Value::Object(map) => {
            if map.contains_key("msgId")
                || map.contains_key("msgID")
                || map.contains_key("cliMsgId")
                || map.contains_key("uidFrom")
            {
                push_classified_msg(Value::Object(map), default_group, None, msgs, group_msgs);
            } else {
                for (k, v) in map {
                    let vp = parse_json_str(&v);
                    match vp {
                        Value::Array(sub) => {
                            for item in sub {
                                push_classified_msg(item, default_group, Some(&k), msgs, group_msgs);
                            }
                        }
                        Value::Object(_) => {
                            push_classified_msg(vp, default_group, Some(&k), msgs, group_msgs);
                        }
                        _ => {}
                    }
                }
            }
        }
        _ => {}
    }
}

fn normalize_last_msgs_payload(data: Value) -> Option<Value> {
    let root = parse_json_str(&data);
    if !root.is_object() {
        return None;
    }
    let nested = root
        .get("data")
        .map(parse_json_str)
        .filter(|v| v.is_object());
    let mut sources: Vec<&Value> = vec![&root];
    if let Some(ref n) = nested {
        sources.push(n);
    }

    let mut msgs = Vec::new();
    let mut page_msgs = Vec::new();
    let mut group_msgs = Vec::new();
    let mut conv_clear_unreads: Vec<Value> = Vec::new();

    for src in &sources {
        for key in [
            "msgs",
            "userMsgs",
            "lastMsgs",
            "ttlMsgs",
            "ephemeralMsgs",
        ] {
            if let Some(v) = src.get(key) {
                collect_keyed_or_array_msgs(v, false, &mut msgs, &mut group_msgs);
            }
        }
        if let Some(v) = src.get("pageMsgs") {
            collect_keyed_or_array_msgs(v, false, &mut page_msgs, &mut group_msgs);
        }
        for key in [
            "groupMsgs",
            "groupLastMsgs",
            "groupTtlMsgs",
            "groupEphemeralMsgs",
        ] {
            if let Some(v) = src.get(key) {
                collect_keyed_or_array_msgs(v, true, &mut msgs, &mut group_msgs);
            }
        }
        if let Some(convers_val) = src.get("convers") {
            for conv in extract_message_array_flex(convers_val) {
                if !conv.is_object() {
                    continue;
                }
                let is_group = json_bool(conv.get("isGroup").or_else(|| conv.get("is_group")))
                    .unwrap_or_else(|| {
                        !text(&conv["groupId"]).is_empty()
                            || !text(&conv["grid"]).is_empty()
                            || text(&conv["type"]).eq_ignore_ascii_case("group")
                    });
                let mut dest_id = String::new();
                for k in [
                    "destId",
                    "dest_id",
                    "groupId",
                    "group_id",
                    "grid",
                    "threadId",
                    "thread_id",
                    "id",
                    "uid",
                ] {
                    let v = text(&conv[k]);
                    if !v.is_empty() && v != "0" {
                        dest_id = v;
                        break;
                    }
                }
                let conv_ttl = json_i64(
                    conv.get("ttl")
                        .or_else(|| conv.get("msgTtl"))
                        .or_else(|| conv.get("autoDeleteTime")),
                )
                .filter(|&t| t > 0);
                if !dest_id.is_empty() {
                    let read_ts = json_i64(
                        conv.get("lastReadTs")
                            .or_else(|| conv.get("readTs"))
                            .or_else(|| conv.get("lastSeenTs")),
                    )
                    .filter(|&t| t > 0);
                    let read_msg_id = ["lastReadMsgId", "lastSeenMsgId"]
                        .iter()
                        .map(|k| text(&conv[k]))
                        .find(|v| !v.is_empty() && v != "0");
                    if read_ts.is_some() || read_msg_id.is_some() {
                        let cu_id = if is_group {
                            strip_group_prefix(&dest_id).to_owned()
                        } else {
                            dest_id.clone()
                        };
                        let mut cu = serde_json::Map::new();
                        cu.insert("idTo".to_owned(), json!(cu_id));
                        cu.insert("isGroup".to_owned(), json!(if is_group { 1 } else { 0 }));
                        cu.insert("type".to_owned(), json!(0));
                        if let Some(t) = read_ts {
                            cu.insert("ts".to_owned(), json!(t));
                        }
                        if let Some(mid) = read_msg_id {
                            cu.insert("lastMsgId".to_owned(), json!(mid));
                        }
                        conv_clear_unreads.push(Value::Object(cu));
                    }
                }
                if let Some(raw_msg) = conv.get("lastMsg").or_else(|| conv.get("msg")) {
                    let parsed_msg = parse_json_str(raw_msg);
                    if let Value::Object(mut m) = parsed_msg {
                        if is_group
                            && text(&m.get("idTo").cloned().unwrap_or(Value::Null)).is_empty()
                            && !dest_id.is_empty()
                        {
                            m.insert("idTo".to_owned(), json!(dest_id));
                        }
                        if let Some(t) = conv_ttl
                            && !m.contains_key("ttl")
                            && !m.contains_key("msgTtl")
                        {
                            m.insert("ttl".to_owned(), json!(t));
                        }
                        if is_group {
                            group_msgs.push(Value::Object(m));
                        } else {
                            msgs.push(Value::Object(m));
                        }
                    }
                }
            }
        }
    }

    let mut out = serde_json::Map::new();
    out.insert("msgs".to_owned(), Value::Array(msgs));
    out.insert("pageMsgs".to_owned(), Value::Array(page_msgs));
    out.insert("groupMsgs".to_owned(), Value::Array(group_msgs));
    for key in [
        "statusMap",
        "clearUnreads",
        "clearUnreadInfo",
        "seenMsgs",
        "groupSeenMsgs",
        "controls",
        "_ws_cmd",
        "_ws_sub",
    ] {
        if let Some(v) = root
            .get(key)
            .filter(|v| !v.is_null())
            .or_else(|| {
                nested
                    .as_ref()
                    .and_then(|n| n.get(key))
                    .filter(|v| !v.is_null())
            })
        {
            out.insert(key.to_owned(), v.clone());
        }
    }
    if !conv_clear_unreads.is_empty() {
        match out.get_mut("clearUnreads") {
            Some(Value::Array(arr)) => {
                arr.extend(conv_clear_unreads);
            }
            Some(existing) => {
                let parsed = parse_json_str(existing);
                match parsed {
                    Value::Array(mut arr) => {
                        arr.extend(conv_clear_unreads);
                        *existing = Value::Array(arr);
                    }
                    Value::Object(_) => {
                        let mut arr = Vec::with_capacity(1 + conv_clear_unreads.len());
                        arr.push(parsed);
                        arr.extend(conv_clear_unreads);
                        *existing = Value::Array(arr);
                    }
                    _ => {
                        *existing = Value::Array(conv_clear_unreads);
                    }
                }
            }
            None => {
                out.insert("clearUnreads".to_owned(), Value::Array(conv_clear_unreads));
            }
        }
    }
    Some(Value::Object(out))
}

fn normalize_lp_payload(data: Value) -> Value {
    normalize_last_msgs_payload(data.clone()).unwrap_or(data)
}

async fn fetch_autodelete_threads(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
) -> Vec<(String, Option<bool>, i64)> {
    let hosts = convers_service_hosts(session);
    let body = json!({ "imei": session.device_id });
    let Ok((dec, _)) = convers_get_across_hosts(
        endpoints,
        http,
        session,
        identity,
        &hosts,
        "/api/conv/autodelete/getConvers",
        &body,
        Duration::from_secs(15),
    )
    .await
    else {
        return Vec::new();
    };
    let node = unwrap_nested_json_data(&dec);
    let mut items = Vec::new();
    if node.is_array() {
        items.extend(extract_message_array_flex(&node));
    } else if node.get("destId").is_some() || node.get("dest_id").is_some() {
        items.push(node.clone());
    }
    for src in [&node, &dec] {
        for key in ["convers", "items", "list", "threads"] {
            if let Some(v) = src.get(key) {
                items.extend(extract_message_array_flex(v));
            }
        }
    }
    if items.is_empty() && node.is_object() {
        items.extend(extract_message_array_flex(&node));
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for item in items {
        if !item.is_object() {
            continue;
        }
        let mut dest_id = String::new();
        for k in [
            "destId",
            "dest_id",
            "threadId",
            "thread_id",
            "groupId",
            "group_id",
            "grid",
            "uid",
            "id",
        ] {
            let v = text(&item[k]);
            if !v.is_empty() && v != "0" {
                dest_id = v;
                break;
            }
        }
        if dest_id.is_empty() {
            continue;
        }
        let is_group_opt = json_bool(item.get("isGroup").or_else(|| item.get("is_group")))
            .or_else(|| {
                let t = text(&item["type"]).to_ascii_lowercase();
                if t == "group" {
                    Some(true)
                } else if t == "user" {
                    Some(false)
                } else if !text(&item["groupId"]).is_empty() || !text(&item["grid"]).is_empty() {
                    Some(true)
                } else {
                    None
                }
            });
        let ttl = json_i64(
            item.get("ttl")
                .or_else(|| item.get("msgTtl"))
                .or_else(|| item.get("autoDeleteTime")),
        )
        .unwrap_or(0);
        if seen.insert((dest_id.clone(), is_group_opt)) {
            out.push((dest_id, is_group_opt, ttl));
        }
    }
    out
}

async fn drain_lp_pass(
    mut cursor: Cursor,
    msg_urls: &[String],
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    ingress: &Ingress,
    cancel_flag: &AtomicBool,
    valid: &AtomicBool,
    added: &mut usize,
    enriched: &mut usize,
    ttl_added: &mut usize,
    pages: &mut usize,
    threads: &mut HashSet<(String, String)>,
    _read_points: &mut usize,
) -> usize {
    let mut local_pages = 0usize;
    for idx in 0..10 {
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
        let normalized = normalize_lp_payload(data);
        let batch_ttl = count_ttl_in_batch(&normalized);
        // lp_chat là HÀNG ĐỢI TIN TRỰC TIẾP (cùng hàng đợi bộ nhận chính đọc) — phải đi đúng đường nhận tin thường (handle_from): phát SSE «message»,
        // webhook HA, thu hồi/xoá, cuộc gọi, chủ đề; KHÔNG đẩy mốc đọc như nhập lịch sử (soát 29/11: tin đến lúc offline bị coi đã đọc, HA không nhận webhook).
        let batch_threads: Vec<(String, String)> = crate::ingress::messages(&normalized, ingress.own_uid())
            .iter()
            .map(|m| (text(&m["thread_type"]), text(&m["thread_id"])))
            .filter(|(k, t)| !k.is_empty() && !t.is_empty())
            .collect();
        if let Ok((fresh, enr)) = ingress.handle_from_with_stats(normalized, "phone_sync_lp").await.map(|s| (s.messages, s.enriched)) {
            *added += fresh;
            *enriched += enr;
            *ttl_added += batch_ttl.min(fresh);
            if fresh > 0 || enr > 0 {
                threads.extend(batch_threads);
            }
        }
        local_pages += 1;
        *pages += 1;
        if more == 0 && !has_reset {
            break;
        }
    }
    local_pages
}

async fn drain_lp_chat(
    dir: &Path,
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    ingress: &Ingress,
    cancel_flag: &AtomicBool,
    valid: &AtomicBool,
) -> (usize, usize, HashSet<(String, String)>, usize) {
    let mut added = 0usize;
    let mut enriched = 0usize;
    let mut ttl_added = 0usize;
    let mut pages = 0usize;
    let mut threads = HashSet::new();
    let mut read_points = 0usize;

    let (msg_urls, _) = session.poll(Channel::Msg);
    if msg_urls.is_empty() {
        return (0, 0, threads, 0);
    }
    let dir_buf = dir.to_path_buf();
    let uid_str = session.uid_text();
    let saved_cursor = tokio::task::spawn_blocking(move || {
        CursorStore::open(&dir_buf).load(Channel::Msg, &uid_str)
    })
    .await
    .unwrap_or_default();

    if saved_cursor != Cursor::default() {
        let got = drain_lp_pass(
            saved_cursor,
            &msg_urls,
            endpoints,
            http,
            session,
            identity,
            ingress,
            cancel_flag,
            valid,
            &mut added,
            &mut enriched,
            &mut ttl_added,
            &mut pages,
            &mut threads,
            &mut read_points,
        )
        .await;
        if got == 0 && !cancel_flag.load(Ordering::Acquire) && valid.load(Ordering::Acquire) {
            let _ = drain_lp_pass(
                Cursor::default(),
                &msg_urls,
                endpoints,
                http,
                session,
                identity,
                ingress,
                cancel_flag,
                valid,
                &mut added,
                &mut enriched,
                &mut ttl_added,
                &mut pages,
                &mut threads,
                &mut read_points,
            )
            .await;
        }
    } else {
        let _ = drain_lp_pass(
            Cursor::default(),
            &msg_urls,
            endpoints,
            http,
            session,
            identity,
            ingress,
            cancel_flag,
            valid,
            &mut added,
            &mut enriched,
            &mut ttl_added,
            &mut pages,
            &mut threads,
            &mut read_points,
        )
        .await;
    }
    log_sync(
        &session.uid_text(),
        "pha_may_chu_lp",
        &format!("them={added} lam_giau={enriched} ttl_them={ttl_added} pages={pages}"),
    );
    (added, enriched, threads, read_points)
}

const CONVERS_PC_HOST: &str = "https://tt-convers-wpa.chat.zalo.me";

fn convers_service_hosts(session: &Session) -> Vec<String> {
    let mut out = vec![CONVERS_PC_HOST.to_owned()];
    for key in ["convers", "convers_api", "conversation"] {
        for raw in session.service_urls(key) {
            let norm = normalize_host(&raw);
            if !norm.is_empty() && !out.contains(&norm) {
                out.push(norm);
            }
        }
    }
    out
}

fn safe_host_label(raw: &str) -> &str {
    let label = host_label(raw);
    if label.is_empty() { "-" } else { label }
}

async fn convers_get_across_hosts(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    hosts: &[String],
    path: &str,
    body: &Value,
    timeout: Duration,
) -> Result<(Value, String), (String, String)> {
    let mut last_err = ("khong_co_host_convers".to_owned(), String::new());
    for host in hosts {
        match encrypted_get_detailed(endpoints, http, session, identity, host, path, body, timeout)
            .await
        {
            Ok(val) => return Ok((val, host.clone())),
            Err(err) => {
                let retryable = is_retryable_cloud_host_err(&err);
                last_err = (err, host.clone());
                if !retryable {
                    break;
                }
            }
        }
    }
    Err(last_err)
}

async fn fetch_last_msgs_chunk(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    hosts: &[String],
    chunk: &[String],
) -> Result<(Value, String), (String, String)> {
    let mut map = serde_json::Map::new();
    for id in chunk {
        let clean = strip_group_prefix(id);
        let key = if is_group_prefixed_id(id) {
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
    convers_get_across_hosts(
        endpoints,
        http,
        session,
        identity,
        hosts,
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
    ad_threads: &[(String, Option<bool>, i64)],
    cancel_flag: &AtomicBool,
    valid: &AtomicBool,
) -> (usize, usize, HashSet<(String, String)>, usize) {
    let hosts = convers_service_hosts(session);
    let mut added = 0usize;
    let mut enriched = 0usize;
    let mut ttl_added = 0usize;
    let mut threads = HashSet::new();
    let mut read_points = 0usize;
    let mut err_count = 0usize;
    let mut last_err: Option<(String, String)> = None;

    if !contacts.book().ready() {
        let _ = contacts.get(false).await;
    }

    match fetch_last_msgs_chunk(endpoints, http, session, identity, &hosts, &[]).await {
        Ok((data, _)) => {
            if let Some(normalized) = normalize_last_msgs_payload(data) {
                let batch_ttl = count_ttl_in_batch(&normalized);
                if let Ok(stats) = ingress.ingest_server_history(normalized).await {
                    added += stats.added;
                    enriched += stats.enriched;
                    ttl_added += batch_ttl.min(stats.added);
                    threads.extend(stats.threads);
                    read_points += stats.read_points;
                }
            }
        }
        Err(e) => {
            err_count += 1;
            last_err = Some(e);
        }
    }

    let mut known_ids: Vec<String> = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut known_user_threads = HashSet::new();
    let mut known_group_threads = HashSet::new();
    let s2m = session.send2me_id().trim();
    if !s2m.is_empty() {
        known_user_threads.insert(s2m.to_owned());
        if seen_ids.insert(s2m.to_owned()) {
            known_ids.push(s2m.to_owned());
        }
    }
    let store_for_threads = ingress.store.clone();
    if let Ok(Ok(db_threads)) = tokio::task::spawn_blocking(move || store_for_threads.threads()).await {
        for t in db_threads {
            let tid = text(&t["thread_id"]);
            if tid.is_empty() {
                continue;
            }
            let key = if t["thread_type"] == "group" {
                let clean = strip_group_prefix(&tid).to_owned();
                known_group_threads.insert(clean.clone());
                format!("group_{clean}")
            } else {
                known_user_threads.insert(tid.clone());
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
            let clean = strip_group_prefix(&gid).to_owned();
            known_group_threads.insert(clean.clone());
            let key = format!("group_{clean}");
            if seen_ids.insert(key.clone()) {
                known_ids.push(key);
            }
        }
    }
    if let Some(fids) = book.friend_ids() {
        for fid in fids {
            if !fid.is_empty() {
                known_user_threads.insert(fid.clone());
                if seen_ids.insert(fid.clone()) {
                    known_ids.push(fid);
                }
            }
        }
    }
    let s2m_book = book.send2me_id();
    let s2m_book = s2m_book.trim();
    if !s2m_book.is_empty() {
        known_user_threads.insert(s2m_book.to_owned());
        if seen_ids.insert(s2m_book.to_owned()) {
            known_ids.push(s2m_book.to_owned());
        }
    }

    let ad_count = ad_threads.len();
    for (dest_id, is_group_opt, _ttl) in ad_threads {
        let clean = strip_group_prefix(dest_id).to_owned();
        if clean.is_empty() {
            continue;
        }
        match *is_group_opt {
            Some(true) => {
                let key = format!("group_{clean}");
                if seen_ids.insert(key.clone()) {
                    known_ids.push(key);
                }
            }
            Some(false) => {
                if seen_ids.insert(clean.clone()) {
                    known_ids.push(clean);
                }
            }
            None => {
                if book.has_group(&clean) || known_group_threads.contains(&clean) {
                    let key = format!("group_{clean}");
                    if seen_ids.insert(key.clone()) {
                        known_ids.push(key);
                    }
                } else if known_user_threads.contains(&clean) {
                    if seen_ids.insert(clean.clone()) {
                        known_ids.push(clean);
                    }
                } else {
                    if seen_ids.insert(clean.clone()) {
                        known_ids.push(clean.clone());
                    }
                    let gkey = format!("group_{clean}");
                    if seen_ids.insert(gkey.clone()) {
                        known_ids.push(gkey);
                    }
                }
            }
        }
    }

    for chunk in known_ids.chunks(25) {
        if cancel_flag.load(Ordering::Acquire) || !valid.load(Ordering::Acquire) {
            break;
        }
        match fetch_last_msgs_chunk(endpoints, http, session, identity, &hosts, chunk).await {
            Ok((data, _)) => {
                if let Some(normalized) = normalize_last_msgs_payload(data) {
                    let batch_ttl = count_ttl_in_batch(&normalized);
                    if let Ok(stats) = ingress.ingest_server_history(normalized).await {
                        added += stats.added;
                        enriched += stats.enriched;
                        ttl_added += batch_ttl.min(stats.added);
                        threads.extend(stats.threads);
                        read_points += stats.read_points;
                    }
                }
            }
            Err(e) => {
                err_count += 1;
                last_err = Some(e);
            }
        }
    }

    let mut summary_log = format!(
        "them={added} lam_giau={enriched} ttl_them={ttl_added} autodelete={ad_count} known={}",
        known_ids.len()
    );
    if let Some((ref err, ref failed_host)) = last_err {
        summary_log.push_str(&format!(
            " err_chunks={err_count} host={} loi={err}",
            safe_host_label(failed_host)
        ));
    }
    log_sync(&session.uid_text(), "pha_may_chu_last_msgs", &summary_log);
    (added, enriched, threads, read_points)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ReadStateSyncSummary {
    pub threads: usize,
    pub requests: usize,
    pub markers: usize,
    pub decreased: usize,
}

fn format_last_msgs_target_ids(unread: &[(String, String)]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (thread_type, tid) in unread {
        if tid.is_empty() {
            continue;
        }
        let formatted = if thread_type == "group" {
            let clean = strip_group_prefix(tid);
            if clean.is_empty() {
                continue;
            }
            format!("group_{clean}")
        } else {
            tid.clone()
        };
        if seen.insert(formatted.clone()) {
            out.push(formatted);
        }
    }
    out
}

fn is_fatal_read_sync_error(err: &str) -> bool {
    err.starts_with("http:")
        || err.starts_with("http_status:401")
        || err.starts_with("http_status:403")
        || err.starts_with("khoa_ma_hoa_loi")
        || err.starts_with("url_khong_hop_le")
}

fn collect_sample_keys(data: &Value) -> Vec<String> {
    let Some(obj) = data
        .get("data")
        .and_then(Value::as_object)
        .or_else(|| data.as_object())
    else {
        return Vec::new();
    };
    let mut keys: Vec<String> = obj.keys().cloned().collect();
    keys.sort();
    keys.truncate(12);
    keys
}

/// Gọi `get-last-msgs` cho một nhóm hội thoại và chỉ cập nhật mốc đã đọc qua `Ingress`.
#[allow(clippy::too_many_arguments)]
async fn apply_read_state_chunk(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    hosts: &[String],
    chunk: &[String],
    ingress: &Ingress,
    summary: &mut ReadStateSyncSummary,
    sample_keys: &mut Vec<String>,
    last_error: &mut Option<(String, String)>,
) -> Result<bool, ()> {
    summary.requests += 1;
    match fetch_last_msgs_chunk(endpoints, http, session, identity, hosts, chunk).await {
        Ok((data, _)) => {
            if sample_keys.is_empty() {
                *sample_keys = collect_sample_keys(&data);
            }
            if let Some(normalized) = normalize_last_msgs_payload(data) {
                match ingress.apply_last_msgs_read_state(&normalized).await {
                    Ok((m, d)) => {
                        summary.markers += m;
                        summary.decreased += d;
                    }
                    Err(_) => {
                        eprintln!(
                            "[bu_da_doc] nguon=get-last-msgs hoi_thoai={} giam={} loi=luu_tru",
                            summary.threads, summary.decreased
                        );
                        return Err(());
                    }
                }
            }
            Ok(true)
        }
        Err((err, failed_host)) => {
            let fatal = is_fatal_read_sync_error(&err);
            *last_error = Some((err, failed_host));
            Ok(!fatal)
        }
    }
}

/// Truy vấn `GET /api/preloadconvers/get-last-msgs` CHỈ cho các hội thoại có `unread > 0`
/// trong SQLite, áp dụng mốc đã đọc một cách đơn điệu qua `Ingress::apply_last_msgs_read_state`
/// mà không chèn tin nhắn hay bắn webhook.
pub async fn sync_read_state_via_last_msgs(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    ingress: &Arc<Ingress>,
    valid: &Arc<AtomicBool>,
) -> ReadStateSyncSummary {
    if !valid.load(Ordering::Acquire) || session.encryption_key().is_empty() {
        return ReadStateSyncSummary::default();
    }

    let mut summary = ReadStateSyncSummary::default();
    let store_q = ingress.store.clone();
    let initial_unread = match tokio::task::spawn_blocking(move || store_q.unread_threads()).await {
        Ok(Ok(rows)) => rows,
        _ => {
            eprintln!("[bu_da_doc] nguon=get-last-msgs hoi_thoai=0 giam=0 loi=luu_tru");
            return summary;
        }
    };
    summary.threads = initial_unread.len();
    if initial_unread.is_empty() {
        eprintln!("[bu_da_doc] nguon=get-last-msgs hoi_thoai=0 giam=0");
        return summary;
    }

    let hosts = convers_service_hosts(session);
    let mut last_error: Option<(String, String)> = None;
    let mut sample_keys: Vec<String> = Vec::new();

    match apply_read_state_chunk(
        endpoints,
        http,
        session,
        identity,
        &hosts,
        &[],
        ingress,
        &mut summary,
        &mut sample_keys,
        &mut last_error,
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => {
            let (err, failed_host) = last_error
                .as_ref()
                .map(|(e, h)| (e.as_str(), safe_host_label(h)))
                .unwrap_or(("", "-"));
            eprintln!(
                "[bu_da_doc] nguon=get-last-msgs hoi_thoai={} giam={} host={failed_host} loi={err}",
                summary.threads, summary.decreased,
            );
            return summary;
        }
        Err(()) => return summary,
    }

    if valid.load(Ordering::Acquire) {
        let store_q = ingress.store.clone();
        let remaining = match tokio::task::spawn_blocking(move || store_q.unread_threads()).await {
            Ok(Ok(rows)) => rows,
            _ => {
                eprintln!(
                    "[bu_da_doc] nguon=get-last-msgs hoi_thoai={} giam={} loi=luu_tru",
                    summary.threads, summary.decreased
                );
                return summary;
            }
        };
        let target_ids = format_last_msgs_target_ids(&remaining);
        for chunk in target_ids.chunks(25) {
            if !valid.load(Ordering::Acquire) {
                break;
            }
            match apply_read_state_chunk(
                endpoints,
                http,
                session,
                identity,
                &hosts,
                chunk,
                ingress,
                &mut summary,
                &mut sample_keys,
                &mut last_error,
            )
            .await
            {
                Ok(true) => {}
                Ok(false) => break,
                Err(()) => return summary,
            }
        }
    }

    if summary.markers == 0 && summary.decreased == 0 {
        if let Some((err, failed_host)) = last_error {
            eprintln!(
                "[bu_da_doc] nguon=get-last-msgs hoi_thoai={} giam=0 host={} loi={err}",
                summary.threads,
                safe_host_label(&failed_host),
            );
        } else if !sample_keys.is_empty() {
            eprintln!(
                "[bu_da_doc] nguon=get-last-msgs hoi_thoai={} giam=0 moc=0 khoa={sample_keys:?}",
                summary.threads
            );
        } else {
            eprintln!(
                "[bu_da_doc] nguon=get-last-msgs hoi_thoai={} giam=0 moc=0",
                summary.threads
            );
        }
    } else {
        eprintln!(
            "[bu_da_doc] nguon=get-last-msgs hoi_thoai={} giam={} moc={}",
            summary.threads, summary.decreased, summary.markers
        );
    }
    summary
}

const CLOUD_GROUP_FALLBACK_HOST: &str = "https://tt-group-cm.chat.zalo.me";

fn cloud_service_hosts(session: &Session) -> Vec<String> {
    let mut out = Vec::new();
    for key in ["group_cloud_message", "cloud_msg"] {
        for raw in session.service_urls(key) {
            let norm = normalize_host(&raw);
            if !norm.is_empty() && !out.contains(&norm) {
                out.push(norm);
            }
        }
    }
    let fallback = CLOUD_GROUP_FALLBACK_HOST.to_owned();
    if !out.contains(&fallback) {
        out.push(fallback);
    }
    out
}

fn host_label(raw: &str) -> &str {
    let rest = raw.split("://").nth(1).unwrap_or(raw);
    rest.split('/').next().unwrap_or(rest)
}

fn is_retryable_cloud_host_err(err: &str) -> bool {
    matches!(
        err,
        "http_status:502"
            | "http_status:503"
            | "http_status:504"
            | "http_status:404"
            | "http:timeout"
            | "http:dns"
            | "http:connect"
            | "http:tls"
            | "http:body"
            | "http:request"
            | "http:network"
            | "http:loi_ket_noi_zalo"
            | "http:het_thoi_gian_cho_http"
    )
}

async fn cloud_get_across_hosts(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    hosts: &[String],
    path: &str,
    body: &Value,
) -> Result<(Value, String), (String, String)> {
    let mut last_err = ("khong_co_host_cloud".to_owned(), String::new());
    for host in hosts {
        match encrypted_get_detailed_with_query(
            endpoints,
            http,
            session,
            identity,
            host,
            path,
            body,
            &[("nretry", "0")],
            Duration::from_secs(20),
        )
        .await
        {
            Ok(val) => return Ok((val, host.clone())),
            Err(err) => {
                let retryable = is_retryable_cloud_host_err(&err);
                last_err = (err, host.clone());
                if !retryable {
                    break;
                }
            }
        }
    }
    Err(last_err)
}

async fn fetch_cloud_page(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    hosts: &[String],
    clean_id: &str,
    global_msg_id: &str,
    is_old: bool,
    is_send2me: bool,
) -> Result<Value, (String, String)> {
    let mut map = serde_json::Map::new();
    map.insert("groupId".into(), json!(clean_id));
    map.insert(
        "globalMsgId".into(),
        json!(if global_msg_id.is_empty() || global_msg_id == "0" {
            "0"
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
    cloud_get_across_hosts(
        endpoints,
        http,
        session,
        identity,
        hosts,
        ep,
        &Value::Object(map),
    )
    .await
    .map(|(val, _)| val)
}

async fn fetch_multi_group_cloud(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    hosts: &[String],
    group_ids: &[&str],
) -> Result<Value, (String, String)> {
    let body = json!({
        "groupIds": group_ids,
    });
    cloud_get_across_hosts(
        endpoints,
        http,
        session,
        identity,
        hosts,
        "/api/cm/mget",
        &body,
    )
    .await
    .map(|(val, _)| val)
}

async fn fetch_cloud_jump(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    hosts: &[String],
    clean_id: &str,
    global_msg_id: &str,
) -> Result<Value, (String, String)> {
    let body = json!({
        "groupId": clean_id,
        "globalMsgId": global_msg_id,
        "count": 20,
        "msgJump": 1,
        "msgIds": [],
        "imei": session.device_id,
        "src": 3,
    });
    cloud_get_across_hosts(
        endpoints,
        http,
        session,
        identity,
        hosts,
        "/api/cm/rgetv2",
        &body,
    )
    .await
    .map(|(val, _)| val)
}

fn collect_batch_msg_ids(batch: &Value, thread_id: &str, seen: &mut HashSet<(String, String)>) {
    for key in ["msgs", "pageMsgs", "groupMsgs"] {
        if let Some(arr) = batch.get(key).and_then(Value::as_array) {
            for item in arr {
                for id_key in ["msgId", "globalMsgId", "msgID"] {
                    let s = text(&item[id_key]);
                    if !s.is_empty() && s != "0" {
                        seen.insert((thread_id.to_owned(), s));
                    }
                }
            }
        }
    }
}

async fn enrich_poor_messages(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    ingress: &Ingress,
    cancel_flag: &AtomicBool,
    valid: &AtomicBool,
) -> (usize, usize, HashSet<(String, String)>) {
    let store_for_poor = ingress.store.clone();
    let poor = tokio::task::spawn_blocking(move || store_for_poor.find_poor_group_messages(200, 3))
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    if poor.is_empty() {
        return (0, 0, HashSet::new());
    }

    let hosts = cloud_service_hosts(session);
    let mut added = 0usize;
    let mut enriched = 0usize;
    let mut threads = HashSet::new();
    let mut total_calls = 0usize;
    let mut per_group_calls: HashMap<String, usize> = HashMap::new();
    let mut seen_jump: HashSet<(String, String)> = HashSet::new();
    let mut resolved_ids: HashSet<(String, String)> = HashSet::new();

    for item in &poor {
        if cancel_flag.load(Ordering::Acquire) || !valid.load(Ordering::Acquire) {
            break;
        }
        if total_calls >= 30 {
            break;
        }
        if item.thread_type != "group" {
            continue;
        }
        let clean_id = strip_group_prefix(&item.thread_id).to_owned();
        if clean_id.is_empty() {
            continue;
        }
        let g_count = per_group_calls.get(&clean_id).copied().unwrap_or(0);
        if g_count >= 3 {
            continue;
        }
        let target_id = if !item.global_msg_id.is_empty()
            && item.global_msg_id != "0"
            && item.global_msg_id.bytes().all(|b| b.is_ascii_digit())
        {
            item.global_msg_id.clone()
        } else if !item.msg_id.is_empty()
            && item.msg_id != "0"
            && item.msg_id.bytes().all(|b| b.is_ascii_digit())
        {
            item.msg_id.clone()
        } else {
            continue;
        };
        if resolved_ids.contains(&(clean_id.clone(), target_id.clone()))
            || (!item.msg_id.is_empty()
                && resolved_ids.contains(&(clean_id.clone(), item.msg_id.clone())))
            || !seen_jump.insert((clean_id.clone(), target_id.clone()))
        {
            continue;
        }

        total_calls += 1;
        *per_group_calls.entry(clean_id.clone()).or_insert(0) += 1;
        match fetch_cloud_jump(
            endpoints,
            http,
            session,
            identity,
            &hosts,
            &clean_id,
            &target_id,
        )
        .await
        {
            Ok(resp) => {
                let batch = normalize_cloud_batch_for(&resp, true, &clean_id, false);
                collect_batch_msg_ids(&batch, &clean_id, &mut resolved_ids);
                if let Ok(stats) = ingress.ingest_server_history(batch).await {
                    added += stats.added;
                    enriched += stats.enriched;
                    threads.extend(stats.threads);
                }
            }
            Err((err, failed_host)) => {
                log_sync(
                    &session.uid_text(),
                    "pha_may_chu_lam_giau_loi",
                    &format!(
                        "thread={clean_id} msg={target_id} host={} loi={err}",
                        host_label(&failed_host)
                    ),
                );
            }
        }
    }

    log_sync(
        &session.uid_text(),
        "pha_may_chu_lam_giau",
        &format!(
            "ngheo={} goi={} them={added} lam_giau={enriched}",
            poor.len(),
            total_calls
        ),
    );
    (added, enriched, threads)
}

async fn sync_cloud_and_groups(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    session: &Session,
    identity: (i64, i64),
    ingress: &Ingress,
    contacts: &Contacts,
    ad_threads: &[(String, Option<bool>, i64)],
    cancel_flag: &AtomicBool,
    valid: &AtomicBool,
) -> (usize, usize, HashSet<(String, String)>, usize) {
    let hosts = cloud_service_hosts(session);
    let mut added = 0usize;
    let mut enriched = 0usize;
    let mut threads = HashSet::new();
    let mut read_points = 0usize;

    // (clean_id, is_group, is_send2me)
    let mut targets: Vec<(String, bool, bool)> = Vec::new();
    let mut seen = HashSet::new();
    let s2m_sess = session.send2me_id().trim().to_owned();
    let s2m_book = contacts.book().send2me_id();
    let s2m = if !s2m_sess.is_empty() {
        s2m_sess
    } else {
        s2m_book.trim().to_owned()
    };
    if !s2m.is_empty() && seen.insert((false, s2m.clone())) {
        targets.push((s2m.clone(), false, true));
    }
    let store_for_threads = ingress.store.clone();
    if let Ok(Ok(db_threads)) = tokio::task::spawn_blocking(move || store_for_threads.threads()).await {
        for t in db_threads {
            if t["thread_type"] == "group" {
                let clean = strip_group_prefix(&text(&t["thread_id"])).to_owned();
                if !clean.is_empty() && seen.insert((true, clean.clone())) {
                    targets.push((clean, true, false));
                }
            } else if t["thread_type"] == "user"
                && (t["is_oa"] == true || t["is_bot"] == true)
            {
                let clean = text(&t["thread_id"]);
                if !clean.is_empty() && seen.insert((false, clean.clone())) {
                    targets.push((clean, false, true));
                }
            }
        }
    }
    if !contacts.book().ready() {
        let _ = contacts.get(false).await;
    }
    let book = contacts.book();
    if let Some(gids) = book.group_ids() {
        for gid in gids {
            let clean = strip_group_prefix(&gid).to_owned();
            if !clean.is_empty() && seen.insert((true, clean.clone())) {
                targets.push((clean, true, false));
            }
        }
    }
    for (id, meta) in book.special_contacts() {
        if (meta.is_oa || meta.is_bot) && !id.is_empty() && seen.insert((false, id.clone())) {
            targets.push((id, false, true));
        }
    }
    for (dest_id, is_group_opt, _ttl) in ad_threads {
        let clean = strip_group_prefix(dest_id).to_owned();
        if clean.is_empty() {
            continue;
        }
        let is_group = (*is_group_opt).unwrap_or_else(|| book.has_group(&clean));
        if is_group && seen.insert((true, clean.clone())) {
            targets.push((clean, true, false));
        }
    }
    let targets_len = targets.len();

    for (clean_id, is_group, is_send2me) in targets {
        if cancel_flag.load(Ordering::Acquire) || !valid.load(Ordering::Acquire) {
            break;
        }
        let resp = match fetch_cloud_page(
            endpoints,
            http,
            session,
            identity,
            &hosts,
            &clean_id,
            "0",
            false,
            is_send2me,
        )
        .await
        {
            Ok(resp) => resp,
            Err((err, failed_host)) => {
                if is_group && is_retryable_cloud_host_err(&err) {
                    match fetch_multi_group_cloud(
                        endpoints,
                        http,
                        session,
                        identity,
                        &hosts,
                        &[clean_id.as_str()],
                    )
                    .await
                    {
                        Ok(mget_resp) => {
                            let batch = normalize_cloud_batch_for(&mget_resp, true, &clean_id, false);
                            if let Ok(stats) = ingress.ingest_server_history(batch).await {
                                added += stats.added;
                                enriched += stats.enriched;
                                threads.extend(stats.threads);
                                read_points += stats.read_points;
                            }
                            continue;
                        }
                        Err((merr, mhost)) => {
                            log_sync(
                                &session.uid_text(),
                                "pha_may_chu_cloud_loi",
                                &format!(
                                    "thread={clean_id} group={is_group} host={} loi={err} mget_host={} mget_loi={merr}",
                                    host_label(&failed_host),
                                    host_label(&mhost)
                                ),
                            );
                            continue;
                        }
                    }
                }
                log_sync(
                    &session.uid_text(),
                    "pha_may_chu_cloud_loi",
                    &format!(
                        "thread={clean_id} group={is_group} host={} loi={err}",
                        host_label(&failed_host)
                    ),
                );
                continue;
            }
        };
        let batch = normalize_cloud_batch_for(
            &resp,
            is_group,
            &clean_id,
            is_send2me && clean_id != s2m,
        );
        if let Ok(stats) = ingress.ingest_server_history(batch).await {
            added += stats.added;
            enriched += stats.enriched;
            threads.extend(stats.threads);
            read_points += stats.read_points;
        }
        let (has_more, is_old, last_msg_id) = parse_cloud_page_meta(&resp);
        if has_more
            && let Some(cursor_id) = last_msg_id
            && !cancel_flag.load(Ordering::Acquire)
            && valid.load(Ordering::Acquire)
        {
            match fetch_cloud_page(
                endpoints,
                http,
                session,
                identity,
                &hosts,
                &clean_id,
                &cursor_id,
                is_old,
                is_send2me,
            )
            .await
            {
                Ok(old_resp) => {
                    let old_batch = normalize_cloud_batch_for(
                        &old_resp,
                        is_group,
                        &clean_id,
                        is_send2me && clean_id != s2m,
                    );
                    if let Ok(stats) = ingress.ingest_server_history(old_batch).await {
                        added += stats.added;
                        enriched += stats.enriched;
                        threads.extend(stats.threads);
                        read_points += stats.read_points;
                    }
                }
                Err((err, failed_host)) => {
                    log_sync(
                        &session.uid_text(),
                        "pha_may_chu_cloud_loi",
                        &format!(
                            "thread={clean_id} group={is_group} cursor={cursor_id} host={} loi={err}",
                            host_label(&failed_host)
                        ),
                    );
                }
            }
        }
    }

    log_sync(
        &session.uid_text(),
        "pha_may_chu_cloud",
        &format!("them={added} lam_giau={enriched} targets={targets_len}"),
    );
    (added, enriched, threads, read_points)
}

// ---------------------------------------------------------------------------
// PhoneSync State Machine & Orchestrator
// ---------------------------------------------------------------------------

enum PendingBatch {
    Backup {
        url: String,
        file_name: String,
        encrypted_key: String,
        from_seq_id: Option<i64>,
        is_full_transfer: Option<bool>,
    },
    V2 {
        url: String,
        sync_id: String,
        is_last: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingImportFile {
    name: String,
    is_group: bool,
    thread_id: String,
    rel_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingImportManifest {
    version: u32,
    own: String,
    own_uin: String,
    created_at: i64,
    file_name: String,
    from_seq_id: i64,
    is_full_transfer: bool,
    uin_to_uid: HashMap<String, String>,
    files: Vec<PendingImportFile>,
}

#[derive(Debug, Default, Clone, Copy)]
struct ImportTimings {
    sqlite_read_us: u64,
    ingest_us: u64,
    parse_us: u64,
    enrich_us: u64,
    dedup_us: u64,
    insert_us: u64,
    trim_us: u64,
    mark_read_us: u64,
    rows_read: u64,
    rows_added: u64,
    rows_enriched: u64,
    rows_dup: u64,
    dbs_total: usize,
    dbs_skipped: usize,
    dbs_imported: usize,
}

fn remove_pending_manifest_dirs_for_own(base_dir: &Path, own: &str) {
    let tam_dir = base_dir.join("tam-dong-bo");
    let Ok(rd) = std::fs::read_dir(&tam_dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let manifest_path = path.join("manifest.json");
        if let Ok(bytes) = std::fs::read(&manifest_path)
            && let Ok(manifest) = serde_json::from_slice::<PendingImportManifest>(&bytes)
            && manifest.own == own
        {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
    let _ = std::fs::remove_dir(&tam_dir);
}

#[derive(Clone, Copy)]
struct SyncTimeouts {
    confirm: Duration,
    confirm_max: Duration,
    idle: Duration,
    max_wait: Duration,
    error_grace: Duration,
    server_phase_fresh: Duration,
}

#[derive(Debug, Default, Clone, Copy, Serialize)]
struct SyncPhaseTimings {
    cho_xac_nhan_ms: u64,
    cho_dien_thoai_ms: u64,
    tai_ms: u64,
    giai_ma_ms: u64,
    znoise_ms: u64,
    nhap_ms: u64,
    pha_may_chu_ms: u64,
    pha_may_chu_luot: u64,
    pha_may_chu_bo_qua: u64,
    rsa_ms: u64,
    tong_ms: u64,
    rss_truoc_kb: Option<u64>,
    rss_sau_nhap_kb: Option<u64>,
    rss_sau_tra_kb: Option<u64>,
}

struct SyncState {
    stage: &'static str,
    detail: String,
    progress: f64,
    added_messages: usize,
    enriched_messages: usize,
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
    phone_activity_seq: u64,
    non_fatal_error_seq: u64,
    server_signal_gen: u64,
    last_server_phase_at: Option<std::time::Instant>,
    last_server_phase_signal_gen: u64,
    last_server_phase_cursor: Option<Cursor>,
    phase_timings: SyncPhaseTimings,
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
            enriched_messages: 0,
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
            phone_activity_seq: 0,
            non_fatal_error_seq: 0,
            server_signal_gen: 0,
            last_server_phase_at: None,
            last_server_phase_signal_gen: 0,
            last_server_phase_cursor: None,
            phase_timings: SyncPhaseTimings::default(),
            seen_urls: HashSet::new(),
            pending_batches: VecDeque::new(),
        }
    }

    /// Ghi nhận khoá gói mới; false nếu đã thấy HOẶC hàng chờ/tập khoá đã chạm trần (gói bị bỏ).
    fn admit_batch(&mut self, key: String) -> bool {
        if self.pending_batches.len() >= MAX_PENDING_BATCHES || self.seen_urls.len() >= MAX_SEEN_URLS {
            return false;
        }
        self.seen_urls.insert(key)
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
            "enriched_messages": self.enriched_messages,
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
            "timings": serde_json::to_value(self.phase_timings).unwrap_or(Value::Null),
        })
    }
}

#[derive(Debug, Default, Clone)]
pub struct CloudSyncSummary {
    pub added: usize,
    pub enriched: usize,
    pub fetched: usize,
    pub has_more: bool,
    pub last_msg_id: Option<String>,
    pub error: Option<String>,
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
    ws_outbound: Arc<Mutex<Option<mpsc::Sender<Vec<u8>>>>>,
    state: Mutex<SyncState>,
    notify: Notify,
    cancel_flag: AtomicBool,
    user_cancelled: AtomicBool,
    resume_lock: tokio::sync::Mutex<()>,
    worker: Mutex<Option<JoinHandle<()>>>,
    /// Task «bù tin thiếu» (request_thread_catchup) còn sống; shutdown() huỷ hết, trần MAX_CATCHUP_TASKS.
    catchup_tasks: Mutex<Vec<JoinHandle<()>>>,
    /// Task nhập lại gói dở dang lúc khởi động (spawn_resume_if_pending); shutdown() huỷ.
    resume_worker: Mutex<Option<JoinHandle<()>>>,
    timeouts: Mutex<SyncTimeouts>,
    qr_wait_timeout: Mutex<Duration>,
    catchup_recent: Arc<Mutex<HashMap<(String, String), (std::time::Instant, Option<String>)>>>,
    catchup_sem: Arc<Semaphore>,
    /// Gọi khi một lượt đồng bộ nhập xong tin: chạy lại «bù đã đọc» để mốc đã đọc trên điện thoại (kể cả mốc chỉ có msg_id, trước đó chưa có tin
    /// trong kho để tra thời điểm) áp lên tin vừa nhập (chủ máy 29/11: «nếu điện thoại đọc rồi là đọc chứ»).
    on_done: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl PhoneSync {
    pub fn set_on_done(&self, callback: Arc<dyn Fn() + Send + Sync>) {
        *self.on_done.lock().unwrap() = Some(callback);
    }

    pub fn new(
        dir: PathBuf,
        session: Session,
        endpoints: ZaloEndpoints,
        http: Arc<ZaloHttp>,
        identity: (i64, i64),
        ingress: Arc<Ingress>,
        contacts: Arc<Contacts>,
        valid: Arc<AtomicBool>,
        ws_outbound: Arc<Mutex<Option<mpsc::Sender<Vec<u8>>>>>,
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
            user_cancelled: AtomicBool::new(false),
            resume_lock: tokio::sync::Mutex::new(()),
            worker: Mutex::new(None),
            catchup_tasks: Mutex::new(Vec::new()),
            resume_worker: Mutex::new(None),
            timeouts: Mutex::new(SyncTimeouts {
                confirm: Duration::from_secs(90),
                confirm_max: Duration::from_secs(270),
                idle: Duration::from_secs(360),
                max_wait: Duration::from_secs(900),
                error_grace: Duration::from_secs(30),
                server_phase_fresh: Duration::from_secs(120),
            }),
            qr_wait_timeout: Mutex::new(Duration::from_secs(10)),
            catchup_recent: Arc::new(Mutex::new(HashMap::new())),
            catchup_sem: Arc::new(Semaphore::new(4)),
            on_done: Mutex::new(None),
        }
    }

    #[cfg(test)]
    pub fn set_timeouts_for_test(&self, confirm: Duration, finish: Duration) {
        let mut t = self.timeouts.lock().unwrap();
        t.confirm = confirm;
        t.confirm_max = confirm.saturating_mul(3);
        t.idle = finish;
        t.max_wait = finish.saturating_mul(4);
        t.error_grace = (finish / 3).max(Duration::from_millis(20)).min(finish);
    }

    #[cfg(test)]
    pub fn set_signal_timeouts_for_test(
        &self,
        confirm: Duration,
        idle: Duration,
        max_wait: Duration,
        error_grace: Duration,
        server_phase_fresh: Duration,
    ) {
        *self.timeouts.lock().unwrap() = SyncTimeouts {
            confirm,
            confirm_max: confirm.saturating_mul(3),
            idle,
            max_wait,
            error_grace,
            server_phase_fresh,
        };
    }

    #[cfg(test)]
    pub fn set_qr_wait_timeout_for_test(&self, wait: Duration) {
        *self.qr_wait_timeout.lock().unwrap() = wait;
    }

    pub fn status(&self) -> Value {
        self.state.lock().unwrap().to_json()
    }

    pub fn request_thread_catchup(
        self: &Arc<Self>,
        kind: String,
        thread_id: String,
        missing_msg_id: Option<String>,
    ) {
        if !self.valid.load(Ordering::Acquire) {
            return;
        }
        let clean_id = if kind == "group" {
            strip_group_prefix(thread_id.trim()).to_owned()
        } else {
            thread_id.trim().to_owned()
        };
        if clean_id.is_empty() || clean_id == "0" {
            return;
        }
        {
            let mut tasks = self.catchup_tasks.lock().unwrap();
            tasks.retain(|task| !task.is_finished());
            if tasks.len() >= MAX_CATCHUP_TASKS {
                return;
            }
        }
        {
            let now = std::time::Instant::now();
            let mut recent = self.catchup_recent.lock().unwrap();
            recent.retain(|_, (at, _)| now.duration_since(*at) < Duration::from_secs(60));
            if recent.len() >= 512
                && let Some(oldest_key) = recent
                    .iter()
                    .min_by_key(|(_, (at, _))| *at)
                    .map(|(k, _)| k.clone())
            {
                recent.remove(&oldest_key);
            }
            let key = (kind.clone(), clean_id.clone());
            if let Some((prev_at, prev_mid)) = recent.get(&key) {
                let elapsed = now.duration_since(*prev_at);
                if elapsed < Duration::from_secs(2)
                    || (missing_msg_id.is_some()
                        && *prev_mid == missing_msg_id
                        && elapsed < Duration::from_secs(15))
                {
                    return;
                }
            }
            recent.insert(key, (now, missing_msg_id.clone()));
        }

        let this = Arc::clone(self);
        let task = tokio::spawn(async move {
            let Ok(_permit) = Arc::clone(&this.catchup_sem).acquire_owned().await else {
                return;
            };
            if !this.valid.load(Ordering::Acquire) {
                return;
            }
            let mut total_added = 0usize;
            let mut total_enriched = 0usize;
            let hosts = cloud_service_hosts(&this.session);
            let conv_hosts = convers_service_hosts(&this.session);

            if kind == "group" {
                let mut fetched_ok = false;
                if let Ok(resp) = fetch_cloud_page(
                    &this.endpoints,
                    &this.http,
                    &this.session,
                    this.identity,
                    &hosts,
                    &clean_id,
                    "0",
                    false,
                    false,
                )
                .await
                {
                    let batch = normalize_cloud_batch_for(&resp, true, &clean_id, false);
                    if let Ok(stats) = this.ingress.ingest_server_history(batch).await {
                        total_added += stats.added;
                        total_enriched += stats.enriched;
                        fetched_ok = true;
                    }
                }
                if (!fetched_ok || (total_added == 0 && total_enriched == 0))
                    && this.valid.load(Ordering::Acquire)
                {
                    let chunk = [format!("group_{clean_id}")];
                    if let Ok((data, _)) = fetch_last_msgs_chunk(
                        &this.endpoints,
                        &this.http,
                        &this.session,
                        this.identity,
                        &conv_hosts,
                        &chunk,
                    )
                    .await
                        && let Some(normalized) = normalize_last_msgs_payload(data)
                        && let Ok(stats) = this.ingress.ingest_server_history(normalized).await
                    {
                        total_added += stats.added;
                        total_enriched += stats.enriched;
                    }
                }
            } else {
                let chunk = [clean_id.clone()];
                if let Ok((data, _)) = fetch_last_msgs_chunk(
                    &this.endpoints,
                    &this.http,
                    &this.session,
                    this.identity,
                    &conv_hosts,
                    &chunk,
                )
                .await
                    && let Some(normalized) = normalize_last_msgs_payload(data)
                    && let Ok(stats) = this.ingress.ingest_server_history(normalized).await
                {
                    total_added += stats.added;
                    total_enriched += stats.enriched;
                }
                let s2m_sess = this.session.send2me_id().trim().to_owned();
                let book = this.contacts.book();
                let s2m_book = book.send2me_id();
                let is_s2m = (!s2m_sess.is_empty() && clean_id == s2m_sess)
                    || (!s2m_book.trim().is_empty() && clean_id == s2m_book.trim());
                let is_special = book
                    .special_contacts()
                    .into_iter()
                    .any(|(id, m)| id == clean_id && (m.is_oa || m.is_bot));
                if (is_s2m || is_special)
                    && this.valid.load(Ordering::Acquire)
                    && let Ok(resp) = fetch_cloud_page(
                        &this.endpoints,
                        &this.http,
                        &this.session,
                        this.identity,
                        &hosts,
                        &clean_id,
                        "0",
                        false,
                        true,
                    )
                    .await
                {
                    let batch =
                        normalize_cloud_batch_for(&resp, false, &clean_id, is_special && !is_s2m);
                    if let Ok(stats) = this.ingress.ingest_server_history(batch).await {
                        total_added += stats.added;
                        total_enriched += stats.enriched;
                    }
                }
            }

            if (total_added > 0 || total_enriched > 0) && this.valid.load(Ordering::Acquire) {
                if total_added > 0
                    && let Some(ref mid) = missing_msg_id
                    && !mid.is_empty()
                    && mid != "0"
                    && this.valid.load(Ordering::Acquire)
                {
                    let store_r = this.ingress.store.clone();
                    let k_r = kind.clone();
                    let t_r = clean_id.clone();
                    let mid_r = mid.clone();
                    if let Ok(Ok((true, remaining))) = tokio::task::spawn_blocking(move || {
                        store_r.mark_read_up_to(&k_r, &t_r, None, Some(&mid_r))
                    })
                    .await
                    {
                        this.ingress.events.publish_for(
                            &this.session.uid_text(),
                            json!({
                                "type": "mark_seen",
                                "thread_type": kind,
                                "thread_id": clean_id,
                                "unread": remaining,
                                "at": auth::now(),
                            }),
                        );
                    }
                }
                let store_q = this.ingress.store.clone();
                let k_q = kind.clone();
                let t_q = clean_id.clone();
                let hist = tokio::task::spawn_blocking(move || store_q.history(&k_q, &t_q, 5, 0, None))
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .map(|(msgs, _)| msgs)
                    .unwrap_or_default();
                let picked = if let Some(ref mid) = missing_msg_id {
                    hist.iter()
                        .find(|m| {
                            text(&m["id"]) == *mid
                                || text(&m["global_msg_id"]) == *mid
                                || text(&m["client_id"]) == *mid
                        })
                        .cloned()
                } else if total_added <= 1 {
                    hist.into_iter().last()
                } else {
                    None
                };
                let picked_is_none = picked.is_none();
                if let Some(msg) = picked {
                    let contact_status = this.ingress.contact_status(&kind, &clean_id);
                    let stranger = contact_status == "stranger";
                    this.ingress.events.publish_for(
                        &this.session.uid_text(),
                        json!({
                            "type": "message",
                            "thread_type": kind,
                            "thread_id": clean_id,
                            "msg": msg,
                            "stranger": stranger,
                            "contact_status": contact_status,
                            "received_at": auth::now(),
                        }),
                    );
                }
                if total_added > 1 || picked_is_none {
                    this.ingress.events.publish_for(
                        &this.session.uid_text(),
                        json!({
                            "type": "history_imported",
                            "added": total_added,
                            "enriched": total_enriched,
                            "thread_type": kind,
                            "thread_id": clean_id,
                            "source": "catchup",
                            "at": auth::now(),
                        }),
                    );
                }
            }
        });
        self.catchup_tasks.lock().unwrap().push(task);
    }

    pub async fn sync_cloud_thread(
        &self,
        thread_id: &str,
        is_group: bool,
        is_oa_or_cloud: bool,
        before_global_msg_id: Option<&str>,
        max_pages: usize,
    ) -> CloudSyncSummary {
        let trimmed = thread_id.trim();
        let clean_id = if is_group {
            strip_group_prefix(trimmed)
        } else {
            trimmed
        }
        .to_owned();
        if clean_id.is_empty() {
            return CloudSyncSummary::default();
        }
        let hosts = cloud_service_hosts(&self.session);
        let s2m_session = self.session.send2me_id().trim();
        let s2m_book = self.contacts.book().send2me_id();
        let is_s2m = !is_group
            && ((!s2m_session.is_empty() && clean_id == s2m_session)
                || (!s2m_book.trim().is_empty() && clean_id == s2m_book.trim()));
        let mut cursor = before_global_msg_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("0")
            .to_owned();
        let mut is_old = cursor != "0";
        let mut summary = CloudSyncSummary::default();

        for _ in 0..max_pages.clamp(1, 10) {
            if !self.valid.load(Ordering::Acquire) {
                break;
            }
            let resp = match fetch_cloud_page(
                &self.endpoints,
                &self.http,
                &self.session,
                self.identity,
                &hosts,
                &clean_id,
                &cursor,
                is_old,
                is_oa_or_cloud || is_s2m,
            )
            .await
            {
                Ok(resp) => resp,
                Err((e, _)) => {
                    summary.error = Some(e);
                    break;
                }
            };
            let batch =
                normalize_cloud_batch_for(&resp, is_group, &clean_id, is_oa_or_cloud && !is_s2m);
            for key in ["msgs", "pageMsgs", "groupMsgs"] {
                if let Some(arr) = batch.get(key).and_then(Value::as_array) {
                    summary.fetched += arr.len();
                }
            }
            if let Ok(stats) = self.ingress.ingest_server_history(batch).await {
                summary.added += stats.added;
                summary.enriched += stats.enriched;
            }
            let (has_more, _is_old, next_cursor) = parse_cloud_page_meta(&resp);
            summary.has_more = has_more;
            summary.last_msg_id = next_cursor.clone();
            if !has_more || next_cursor.is_none() || next_cursor.as_deref() == Some(cursor.as_str())
            {
                break;
            }
            cursor = next_cursor.unwrap();
            is_old = true;
        }

        summary
    }

    pub fn start(self: &Arc<Self>) -> Result<Value, &'static str> {
        self.start_internal("thu_cong", false, false)
    }

    pub fn start_full(self: &Arc<Self>) -> Result<Value, &'static str> {
        self.start_internal("thu_cong_day_du", false, true)
    }

    fn start_internal(
        self: &Arc<Self>,
        source: &'static str,
        server_only: bool,
        force_full: bool,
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
            st.enriched_messages = 0;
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
            st.non_fatal_error_seq = 0;
            st.phase_timings = SyncPhaseTimings::default();
            if force_full {
                st.last_server_phase_at = None;
            }
            if !has_queued {
                st.seen_urls.clear();
                st.last_backup = None;
            }
            // temp_key là khoá MỘT LẦN điện thoại cấp ngay sau quét QR (transfer_after_login). Đo 28/11 11:43: đồng bộ tay gửi lại temp_key cũ
            // ⇒ điện thoại trả transfer_error ngay lập tức; đồng bộ tay không temp_key (tài khoản chính sáng 28/11) chạy được 12.504 tin.
            if source == "thu_cong" || source == "thu_cong_day_du" {
                st.temp_key.clear();
                st.last_dispatched_temp_key.clear();
            }
            log_sync(
                &own,
                "bat_dau",
                &format!(
                    "nguon={source} chi_may_chu={server_only} day_du={force_full} co_temp_key={} goi_cho={}",
                    !st.temp_key.is_empty(),
                    st.pending_batches.len()
                ),
            );
            (st.to_json(), was_auto)
        };
        if let Some(handle) = self.worker.lock().unwrap().take() {
            handle.abort();
        }
        self.cancel_flag.store(false, Ordering::Release);
        self.user_cancelled.store(false, Ordering::Release);
        if was_auto_qr_pending {
            self.notify.notify_waiters();
        }
        let this = self.clone();
        let handle = tokio::spawn(async move {
            this.run_sync(server_only, force_full).await;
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
        if let Some(handle) = self.worker.lock().unwrap().take() {
            handle.abort();
        }
        self.cancel_flag.store(false, Ordering::Release);
        self.user_cancelled.store(false, Ordering::Release);
        let this = self.clone();
        let handle = tokio::spawn(async move {
            this.run_retry_backup(url, file_name, encrypted_key).await;
        });
        *self.worker.lock().unwrap() = Some(handle);
        Ok(snapshot)
    }

    async fn run_retry_backup(self: Arc<Self>, url: String, file_name: String, encrypted_key: String) {
        let own = self.session.uid_text();
        let started = std::time::Instant::now();
        let mut phase_timings = SyncPhaseTimings {
            rss_truoc_kb: crate::store::process_rss_kib(),
            ..SyncPhaseTimings::default()
        };
        let dir = self.dir.clone();
        let rsa_started = std::time::Instant::now();
        let rsa = match tokio::task::spawn_blocking(move || load_or_create_rsa_identity(&dir)).await {
            Ok(Ok(id)) => {
                phase_timings.rsa_ms = rsa_started.elapsed().as_millis() as u64;
                id
            }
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
        let mut total_enriched = 0usize;
        let mut all_threads = HashSet::new();
        match self
            .process_backup_batch(
                &rsa,
                &pub_key_b64,
                &url,
                &file_name,
                &encrypted_key,
                &own,
                None,
                None,
                &mut phase_timings,
            )
            .await
        {
            Ok((b_added, b_enriched, b_threads)) => {
                log_sync(
                    &own,
                    "tai_backup",
                    &format!("ok=true them={b_added} lam_giau={b_enriched} hoi_thoai={}", b_threads.len()),
                );
                total_added += b_added;
                total_enriched += b_enriched;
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
        let (srv_added, srv_enriched, srv_threads) = self.maybe_run_server_and_cloud_phases(&mut phase_timings).await;
        total_added += srv_added;
        total_enriched += srv_enriched;
        all_threads.extend(srv_threads);
        if total_added > 0 || total_enriched > 0 {
            self.ingress.events.publish_for(
                &own,
                json!({ "type": "history_imported", "added": total_added, "enriched": total_enriched, "at": auth::now() }),
            );
        }
        let thread_count = all_threads.len();
        drop(all_threads);
        let store_rel = self.ingress.store.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = store_rel.release_memory();
        })
        .await;
        phase_timings.rss_sau_tra_kb = crate::store::process_rss_kib();
        phase_timings.tong_ms = started.elapsed().as_millis() as u64;
        {
            let mut st = self.state.lock().unwrap();
            st.added_messages = total_added;
            st.enriched_messages = total_enriched;
            st.synced_threads = thread_count;
            st.stage = "done";
            st.progress = 100.0;
            st.detail = if total_enriched > 0 {
                format!("Đồng bộ xong +{total_added} tin nhắn, làm giàu {total_enriched} tin ({thread_count} hội thoại)")
            } else {
                format!("Đồng bộ xong +{total_added} tin nhắn ({thread_count} hội thoại)")
            };
            st.phase_timings = phase_timings;
            st.busy = false;
            st.updated_at = auth::now();
        }
        log_sync(
            &own,
            "xong",
            &format!("them={total_added} lam_giau={total_enriched} hoi_thoai={thread_count}"),
        );
        if total_added > 0 {
            let callback = self.on_done.lock().unwrap().clone();
            if let Some(callback) = callback {
                callback();
            }
        }
    }

    pub fn cancel(self: &Arc<Self>) -> Value {
        self.user_cancelled.store(true, Ordering::Release);
        self.cancel_flag.store(true, Ordering::Release);
        if let Some(handle) = self.worker.lock().unwrap().take() {
            handle.abort();
        }
        let dir_rm = self.dir.clone();
        let own = self.session.uid_text();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn_blocking(move || remove_pending_manifest_dirs_for_own(&dir_rm, &own));
        } else {
            remove_pending_manifest_dirs_for_own(&dir_rm, &own);
        }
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
        if let Some(handle) = self.resume_worker.lock().unwrap().take() {
            handle.abort();
        }
        for task in self.catchup_tasks.lock().unwrap().drain(..) {
            task.abort();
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
                        let _ = this.start_internal("sau_qr", false, false);
                        return;
                    }
                }
                if tokio::time::Instant::now() >= deadline {
                    {
                        let mut st = this.state.lock().unwrap();
                        st.auto_qr_pending = false;
                    }
                    log_sync(&own, "hen_sau_qr_het_gio", "co_temp_key=false");
                    let _ = this.start_internal("sau_qr_may_chu", true, false);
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
        let own = self.session.uid_text();
        let has_server_activity = payload_has_non_phone_sync_activity(data);
        let (events, err_structures) = extract_mobile_sync_controls_detailed(data);
        for s in &err_structures {
            log_sync(
                &own,
                "transfer_error_cau_truc",
                &format!(
                    "nguon={src} act_type={} ma_loi={:?} co_sync_id={} batch_type={:?} is_last={:?} tien_do={:?} co_url={} khoa={:?} ket_thuc={}",
                    sanitize_ctrl_token(&s.act_type),
                    s.err_code,
                    s.has_sync_id,
                    s.batch_type,
                    s.is_last,
                    s.progress,
                    s.has_url,
                    s.keys,
                    s.err_code != Some(0) && (s.is_last.unwrap_or(false) || s.batch_type == Some(2))
                ),
            );
        }
        if events.is_empty() {
            if has_server_activity {
                let mut st = self.state.lock().unwrap();
                st.server_signal_gen = st.server_signal_gen.wrapping_add(1);
            }
            let unhandled = inspect_unhandled_sync_controls(data);
            if !unhandled.is_empty() {
                log_sync(
                    &own,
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
            if has_server_activity {
                st.server_signal_gen = st.server_signal_gen.wrapping_add(1);
            }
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
                        st.phone_activity_seq = st.phone_activity_seq.wrapping_add(1);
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
                        st.phone_activity_seq = st.phone_activity_seq.wrapping_add(1);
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
                        st.phone_activity_seq = st.phone_activity_seq.wrapping_add(1);
                        st.push_event("busy_restoring");
                        names.push("busy_restoring");
                        should_notify = true;
                    }
                    MobileSyncControlEvent::BackupReady {
                        url,
                        file_name,
                        encrypted_key,
                        from_seq_id,
                        is_full_transfer,
                        ..
                    } => {
                        st.confirmed = true;
                        st.last_backup = Some((url.clone(), file_name.clone(), encrypted_key.clone()));
                        names.push("syncmsg_info");
                        if st.admit_batch(url.clone()) {
                            st.pending_batches.push_back(PendingBatch::Backup {
                                url,
                                file_name,
                                encrypted_key,
                                from_seq_id,
                                is_full_transfer,
                            });
                            st.phone_activity_seq = st.phone_activity_seq.wrapping_add(1);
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
                        if st.admit_batch(dedup_key) {
                            st.pending_batches.push_back(PendingBatch::V2 {
                                url,
                                sync_id,
                                is_last,
                            });
                            st.phone_activity_seq = st.phone_activity_seq.wrapping_add(1);
                            st.push_event("upload_batch");
                            should_notify = true;
                        }
                    }
                    MobileSyncControlEvent::SyncV2EmptyDone { .. } => {
                        st.confirmed = true;
                        st.v2_done = true;
                        st.phone_activity_seq = st.phone_activity_seq.wrapping_add(1);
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
                        err,
                        message,
                        is_last,
                        ..
                    } => {
                        if err == 0 {
                            st.phone_activity_seq = st.phone_activity_seq.wrapping_add(1);
                            st.push_event("transfer_done_ok");
                            names.push("transfer_error_ok");
                            should_notify = true;
                        } else {
                            st.last_error = message;
                            if is_last {
                                st.fatal_error = true;
                            } else {
                                st.non_fatal_error_seq = st.non_fatal_error_seq.wrapping_add(1);
                            }
                            st.push_event("transfer_error");
                            names.push("transfer_error");
                            should_notify = true;
                        }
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
            &own,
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
            let _ = self.start_internal("transfer_after_login", false, false);
        } else if trigger_drain
            && self.valid.load(Ordering::Acquire)
            && !self.cancel_flag.load(Ordering::Acquire)
        {
            let _ = self.start_internal("goi_cho_muon", true, false);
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
            st.enriched_messages = 0;
            st.last_error.clear();
            st.started_at = Some(now);
            st.updated_at = now;
            st.files.clear();
            st.schema.clear();
        }
        if let Some(handle) = self.worker.lock().unwrap().take() {
            handle.abort();
        }
        self.cancel_flag.store(false, Ordering::Release);
        self.user_cancelled.store(false, Ordering::Release);

        let own = self.session.uid_text();
        let own_uin = self.session.uin_text();
        let started = std::time::Instant::now();
        let mut phase_timings = SyncPhaseTimings {
            rss_truoc_kb: crate::store::process_rss_kib(),
            ..SyncPhaseTimings::default()
        };
        log_sync(&own, "nhap_cuc_bo", "bat_dau=true");
        let mut total_added = 0usize;
        let mut total_enriched = 0usize;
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
                if name.ends_with(".db") {
                    let stem = name.trim_end_matches(".db");
                    let (is_group, tid) = if let Some(g) = stem.strip_prefix("group_") {
                        (true, g.to_owned())
                    } else {
                        (false, stem.to_owned())
                    };
                    let path_reader = path.clone();
                    let tid_owned = tid.clone();
                    let own_owned = own.clone();
                    let own_uin_owned = own_uin.clone();
                    let (tx, mut rx) = mpsc::channel::<Value>(1);
                    let t_nhap = std::time::Instant::now();
                    let reader_handle = tokio::task::spawn_blocking(move || {
                        let conn = Connection::open(&path_reader)
                            .map_err(|_| "khong_mo_duoc_db_sqlite")?;
                        let _ = conn.execute_batch("PRAGMA cache_size = -4000; PRAGMA temp_store = FILE;");
                        sqlite_import_conn_chunks(
                            &conn,
                            is_group,
                            &tid_owned,
                            &own_owned,
                            &own_uin_owned,
                            None,
                            SQLITE_IMPORT_CHUNK,
                            |chunk| tx.blocking_send(chunk).map_err(|_| "huy_nhap_sqlite"),
                        )
                    });
                    while let Some(batch) = rx.recv().await {
                        if self.cancel_flag.load(Ordering::Acquire) {
                            break;
                        }
                        if let Ok(stats) = self.ingress.ingest_history(batch).await {
                            total_added += stats.added;
                            total_enriched += stats.enriched;
                            all_threads.extend(stats.threads);
                        }
                    }
                    drop(rx);
                    if let Ok(Ok(schema_map)) = reader_handle.await {
                        let mut st = self.state.lock().unwrap();
                        st.files.push(name.clone());
                        st.schema.insert(name, Value::Object(schema_map));
                    }
                    phase_timings.nhap_ms += t_nhap.elapsed().as_millis() as u64;
                }
            }
        }

        let (srv_added, srv_enriched, srv_threads) = self.maybe_run_server_and_cloud_phases(&mut phase_timings).await;
        total_added += srv_added;
        total_enriched += srv_enriched;
        all_threads.extend(srv_threads);

        if total_added > 0 || total_enriched > 0 {
            self.ingress.events.publish_for(
                &own,
                json!({
                    "type": "history_imported",
                    "added": total_added,
                    "enriched": total_enriched,
                    "at": auth::now(),
                }),
            );
        }

        let thread_count = all_threads.len();
        drop(all_threads);
        let store_rel = self.ingress.store.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = store_rel.release_memory();
        })
        .await;
        phase_timings.rss_sau_tra_kb = crate::store::process_rss_kib();
        phase_timings.tong_ms = started.elapsed().as_millis() as u64;

        let snapshot = {
            let mut st = self.state.lock().unwrap();
            let cancelled = self.cancel_flag.load(Ordering::Acquire);
            st.added_messages = total_added;
            st.enriched_messages = total_enriched;
            st.synced_threads = thread_count;
            st.busy = false;
            st.import_stage = if cancelled { "cancelled" } else { "done" };
            st.import_detail = if cancelled {
                "Đã huỷ nhập lịch sử".to_owned()
            } else if total_enriched > 0 {
                format!("Đã nhập +{total_added} tin nhắn, làm giàu {total_enriched} tin ({thread_count} hội thoại)")
            } else {
                format!("Đã nhập +{total_added} tin nhắn ({thread_count} hội thoại)")
            };
            st.stage = if cancelled { "cancelled" } else { "done" };
            st.progress = 100.0;
            st.detail = st.import_detail.clone();
            st.phase_timings = phase_timings;
            st.updated_at = auth::now();
            log_sync(
                &own,
                "nhap_cuc_bo",
                &format!(
                    "them={total_added} lam_giau={total_enriched} hoi_thoai={thread_count} huy={cancelled}"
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
        total_enriched: &mut usize,
        all_threads: &mut HashSet<(String, String)>,
        phase_timings: &mut SyncPhaseTimings,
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
                    from_seq_id,
                    is_full_transfer,
                } => {
                    match self
                        .process_backup_batch(
                            rsa,
                            pub_key_b64,
                            &url,
                            &file_name,
                            &encrypted_key,
                            own,
                            from_seq_id,
                            is_full_transfer,
                            phase_timings,
                        )
                        .await
                    {
                        Ok((b_added, b_enriched, b_threads)) => {
                            log_sync(
                                own,
                                "tai_backup",
                                &format!("ok=true them={b_added} lam_giau={b_enriched} hoi_thoai={}", b_threads.len()),
                            );
                            *total_added += b_added;
                            *total_enriched += b_enriched;
                            all_threads.extend(b_threads);
                            self.state.lock().unwrap().last_error.clear();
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
                    match self.process_v2_batch(&url, own, phase_timings).await {
                        Ok((v_added, v_enriched, v_threads)) => {
                            log_sync(
                                own,
                                "tai_v2",
                                &format!(
                                    "ok=true them={v_added} lam_giau={v_enriched} hoi_thoai={} cuoi={is_last}",
                                    v_threads.len()
                                ),
                            );
                            *total_added += v_added;
                            *total_enriched += v_enriched;
                            all_threads.extend(v_threads);
                            self.state.lock().unwrap().last_error.clear();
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

    async fn run_sync(self: Arc<Self>, mut server_only: bool, force_full: bool) {
        let own = self.session.uid_text();
        let started = std::time::Instant::now();
        let timeouts = *self.timeouts.lock().unwrap();
        let mut phase_timings = SyncPhaseTimings {
            rss_truoc_kb: crate::store::process_rss_kib(),
            ..SyncPhaseTimings::default()
        };

        let rsa_started = std::time::Instant::now();
        let rsa_res = {
            let dir = self.dir.clone();
            tokio::task::spawn_blocking(move || load_or_create_rsa_identity(&dir)).await
        };
        let rsa = match rsa_res {
            Ok(Ok(id)) => {
                phase_timings.rsa_ms = rsa_started.elapsed().as_millis() as u64;
                log_sync(
                    &own,
                    "rsa",
                    &format!("ok=true ms={}", phase_timings.rsa_ms),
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
        let mut total_enriched = 0usize;
        let mut all_threads = HashSet::new();
        let mut extra_phone_rounds: u8 = 0;

        if force_full {
            let store_reset = self.ingress.store.clone();
            let _ = tokio::task::spawn_blocking(move || store_reset.reset_sync_checkpoint()).await;
        }
        let resume_started = std::time::Instant::now();
        if let Ok((r_added, r_enriched, r_threads)) = self.resume_pending_imports().await {
            total_added += r_added;
            total_enriched += r_enriched;
            all_threads.extend(r_threads);
        }
        phase_timings.nhap_ms += resume_started.elapsed().as_millis() as u64;
        if self.cancel_flag.load(Ordering::Acquire) || !self.valid.load(Ordering::Acquire) {
            self.finish_cancelled();
            return;
        }

        let store_cp = self.ingress.store.clone();
        let checkpoint = tokio::task::spawn_blocking(move || {
            store_cp.get_sync_checkpoint().unwrap_or_default()
        })
        .await
        .unwrap_or_default();
        let (from_seq_id, min_seq_id) = if checkpoint.full_completed && checkpoint.last_seq_id > 0 {
            (checkpoint.last_seq_id.saturating_sub(60_000), 0i64)
        } else {
            (0i64, 0i64)
        };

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
                            &mut total_enriched,
                            &mut all_threads,
                            &mut phase_timings,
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
                    &format!(
                        "co_temp_key={} thu_lai=false from_seq_id={from_seq_id} min_seq_id={min_seq_id}",
                        !sent_temp_key.is_empty()
                    ),
                );
                let req_res = request_phone_sync_from(
                    &self.endpoints,
                    &self.http,
                    &self.session,
                    self.identity,
                    &pub_key_b64,
                    &sent_temp_key,
                    from_seq_id,
                    min_seq_id,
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
                    let confirm_max_deadline =
                        tokio::time::Instant::now() + timeouts.confirm_max;
                    let mut confirm_deadline =
                        (tokio::time::Instant::now() + timeouts.confirm).min(confirm_max_deadline);
                    let mut last_act_seq = self.state.lock().unwrap().phone_activity_seq;
                    let mut outcome = "het_gio";
                    loop {
                        let notified = self.notify.notified();
                        tokio::pin!(notified);
                        notified.as_mut().enable();
                        let (cancelled, confirmed, rejected, fatal, has_batch, new_temp_key, act_seq) = {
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
                                st.phone_activity_seq,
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
                            log_sync(
                                &own,
                                "gui_lai_pull_mobile",
                                &format!("ly_do=co_temp_key_moi from_seq_id={from_seq_id} min_seq_id={min_seq_id}"),
                            );
                            match request_phone_sync_from(
                                &self.endpoints,
                                &self.http,
                                &self.session,
                                self.identity,
                                &pub_key_b64,
                                &sent_temp_key,
                                from_seq_id,
                                min_seq_id,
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
                            confirm_deadline =
                                (tokio::time::Instant::now() + timeouts.confirm).min(confirm_max_deadline);
                            continue;
                        }
                        let now_inst = tokio::time::Instant::now();
                        if act_seq != last_act_seq {
                            last_act_seq = act_seq;
                            confirm_deadline =
                                (now_inst + timeouts.confirm).min(confirm_max_deadline);
                        }
                        if now_inst >= confirm_deadline {
                            outcome = "het_gio";
                            break;
                        }
                        tokio::select! {
                            _ = &mut notified => {}
                            _ = tokio::time::sleep_until(confirm_deadline) => {}
                        }
                    }
                    let wait_ms = wait_started.elapsed().as_millis() as u64;
                    phase_timings.cho_xac_nhan_ms += wait_ms;
                    log_sync(
                        &own,
                        "cho_xac_nhan",
                        &format!("ket_qua={outcome} ms={wait_ms}"),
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
                            let (mut last_act_seq, mut last_err_seq) = {
                                let st = self.state.lock().unwrap();
                                (st.phone_activity_seq, st.non_fatal_error_seq)
                            };
                            let now_start = tokio::time::Instant::now();
                            let max_deadline = now_start + timeouts.max_wait;
                            let mut idle_deadline = (now_start + timeouts.idle).min(max_deadline);
                            let mut error_grace_deadline: Option<tokio::time::Instant> = None;
                            let mut extensions: u64 = 0;
                            let mut backup_done = false;
                            let mut batch_outcome = "het_gio_im_lang";
                            loop {
                                if self
                                    .drain_queued_batches_once(
                                        &rsa,
                                        &pub_key_b64,
                                        &own,
                                        &mut total_added,
                                        &mut total_enriched,
                                        &mut all_threads,
                                        &mut phase_timings,
                                    )
                                    .await
                                {
                                    backup_done = true;
                                    error_grace_deadline = None;
                                }

                                let notified = self.notify.notified();
                                tokio::pin!(notified);
                                notified.as_mut().enable();
                                let (cancelled_now, done_now, fatal_now, has_more_batches, act_seq, err_seq) = {
                                    let st = self.state.lock().unwrap();
                                    let c = self.cancel_flag.load(Ordering::Acquire)
                                        || !self.valid.load(Ordering::Acquire);
                                    (
                                        c,
                                        backup_done || st.v2_done,
                                        st.fatal_error,
                                        !st.pending_batches.is_empty(),
                                        st.phone_activity_seq,
                                        st.non_fatal_error_seq,
                                    )
                                };
                                if has_more_batches && !cancelled_now {
                                    continue;
                                }
                                if cancelled_now {
                                    batch_outcome = "huy";
                                    break;
                                }
                                if done_now {
                                    batch_outcome = "xong";
                                    break;
                                }
                                if fatal_now {
                                    batch_outcome = "loi_cuoi";
                                    break;
                                }
                                let now_inst = tokio::time::Instant::now();
                                if act_seq != last_act_seq {
                                    last_act_seq = act_seq;
                                    idle_deadline = (now_inst + timeouts.idle).min(max_deadline);
                                    extensions += 1;
                                    error_grace_deadline = None;
                                }
                                if err_seq != last_err_seq {
                                    last_err_seq = err_seq;
                                    if error_grace_deadline.is_none() {
                                        error_grace_deadline =
                                            Some((now_inst + timeouts.error_grace).min(max_deadline));
                                    }
                                }
                                if error_grace_deadline.is_some_and(|g| now_inst >= g) {
                                    batch_outcome = "loi_sau_an_han";
                                    break;
                                }
                                if now_inst >= max_deadline {
                                    batch_outcome = "het_tran";
                                    break;
                                }
                                if now_inst >= idle_deadline {
                                    batch_outcome = "het_gio_im_lang";
                                    break;
                                }
                                let next_wake = error_grace_deadline.map_or_else(
                                    || idle_deadline.min(max_deadline),
                                    |g| idle_deadline.min(max_deadline).min(g),
                                );
                                let wait_tick = std::time::Instant::now();
                                tokio::select! {
                                    _ = &mut notified => {}
                                    _ = tokio::time::sleep_until(next_wake) => {}
                                }
                                phase_timings.cho_dien_thoai_ms +=
                                    wait_tick.elapsed().as_millis() as u64;
                            }
                            log_sync(
                                &own,
                                "cho_goi",
                                &format!(
                                    "ket_qua={batch_outcome} ms={} cho_dt_ms={} gia_han={extensions}",
                                    finish_started.elapsed().as_millis(),
                                    phase_timings.cho_dien_thoai_ms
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

            let (srv_added, srv_enriched, srv_threads) = self
                .maybe_run_server_and_cloud_phases(&mut phase_timings)
                .await;
            total_added += srv_added;
            total_enriched += srv_enriched;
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

        if total_added > 0 || total_enriched > 0 {
            self.ingress.events.publish_for(
                &own,
                json!({
                    "type": "history_imported",
                    "added": total_added,
                    "enriched": total_enriched,
                    "at": auth::now(),
                }),
            );
        }

        let thread_count = all_threads.len();
        drop(all_threads);
        let store_rel = self.ingress.store.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = store_rel.release_memory();
        })
        .await;
        phase_timings.rss_sau_tra_kb = crate::store::process_rss_kib();
        phase_timings.tong_ms = started.elapsed().as_millis() as u64;

        {
            let mut st = self.state.lock().unwrap();
            st.added_messages = total_added;
            st.enriched_messages = total_enriched;
            st.synced_threads = thread_count;
            st.stage = "done";
            st.progress = 100.0;
            st.detail = if total_enriched > 0 {
                format!("Đồng bộ xong +{total_added} tin nhắn, làm giàu {total_enriched} tin ({thread_count} hội thoại)")
            } else {
                format!("Đồng bộ xong +{total_added} tin nhắn ({thread_count} hội thoại)")
            };
            st.pending_batches.shrink_to_fit();
            st.phase_timings = phase_timings;
            st.busy = false;
            st.updated_at = auth::now();
        }
        log_sync(
            &own,
            "tong_ket_giai_doan",
            &format!(
                "tong_ms={} rsa_ms={} cho_xn_ms={} cho_dt_ms={} tai_ms={} giai_ma_ms={} znoise_ms={} nhap_ms={} pha_mc_ms={} pha_mc_luot={} pha_mc_bo_qua={} rss_truoc_kb={:?} rss_sau_nhap_kb={:?} rss_sau_tra_kb={:?}",
                phase_timings.tong_ms,
                phase_timings.rsa_ms,
                phase_timings.cho_xac_nhan_ms,
                phase_timings.cho_dien_thoai_ms,
                phase_timings.tai_ms,
                phase_timings.giai_ma_ms,
                phase_timings.znoise_ms,
                phase_timings.nhap_ms,
                phase_timings.pha_may_chu_ms,
                phase_timings.pha_may_chu_luot,
                phase_timings.pha_may_chu_bo_qua,
                phase_timings.rss_truoc_kb,
                phase_timings.rss_sau_nhap_kb,
                phase_timings.rss_sau_tra_kb,
            ),
        );
        log_sync(
            &own,
            "xong",
            &format!(
                "them={total_added} lam_giau={total_enriched} hoi_thoai={thread_count} ms={}",
                phase_timings.tong_ms
            ),
        );
        if total_added > 0 {
            let callback = self.on_done.lock().unwrap().clone();
            if let Some(callback) = callback {
                callback();
            }
        }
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

    async fn maybe_run_server_and_cloud_phases(
        &self,
        timings: &mut SyncPhaseTimings,
    ) -> (usize, usize, HashSet<(String, String)>) {
        let dir_buf = self.dir.clone();
        let uid_str = self.session.uid_text();
        let current_cursor = tokio::task::spawn_blocking(move || {
            CursorStore::open(&dir_buf).load(Channel::Msg, &uid_str)
        })
        .await
        .unwrap_or_default();
        let fresh_window = self.timeouts.lock().unwrap().server_phase_fresh;
        let skip_elapsed = {
            let st = self.state.lock().unwrap();
            st.last_server_phase_at.and_then(|at| {
                let elapsed = at.elapsed();
                (elapsed < fresh_window
                    && st.server_signal_gen == st.last_server_phase_signal_gen
                    && st.last_server_phase_cursor.as_ref() == Some(&current_cursor))
                .then_some(elapsed)
            })
        };
        if let Some(elapsed) = skip_elapsed {
            timings.pha_may_chu_bo_qua += 1;
            log_sync(
                &self.session.uid_text(),
                "pha_may_chu_bo_qua",
                &format!(
                    "ly_do=vua_xong_khong_tin_moi cach_ms={}",
                    elapsed.as_millis()
                ),
            );
            return (0, 0, HashSet::new());
        }
        let started = std::time::Instant::now();
        let res = self.run_server_and_cloud_phases().await;
        timings.pha_may_chu_ms += started.elapsed().as_millis() as u64;
        timings.pha_may_chu_luot += 1;
        res
    }

    async fn run_server_and_cloud_phases(&self) -> (usize, usize, HashSet<(String, String)>) {
        let signal_gen_start = self.state.lock().unwrap().server_signal_gen;
        let mut total_added = 0usize;
        let mut total_enriched = 0usize;
        let mut all_threads = HashSet::new();

        {
            let mut st = self.state.lock().unwrap();
            st.stage = "draining_queues";
            st.detail = "Đang nhận hàng đợi tin nhắn từ máy chủ Zalo…".to_owned();
            st.progress = st.progress.max(50.0);
            st.updated_at = auth::now();
        }
        let (lp_added, lp_enriched, lp_threads, _) = drain_lp_chat(
            &self.dir,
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
        total_enriched += lp_enriched;
        all_threads.extend(lp_threads);

        if self.cancel_flag.load(Ordering::Acquire) || !self.valid.load(Ordering::Acquire) {
            return (total_added, total_enriched, all_threads);
        }

        let ad_threads =
            fetch_autodelete_threads(&self.endpoints, &self.http, &self.session, self.identity)
                .await;

        if self.cancel_flag.load(Ordering::Acquire) || !self.valid.load(Ordering::Acquire) {
            return (total_added, total_enriched, all_threads);
        }

        {
            let mut st = self.state.lock().unwrap();
            st.stage = "syncing_previews";
            st.detail = "Đang đồng bộ tin nhắn cuối các hội thoại 1-1 & nhóm…".to_owned();
            st.progress = st.progress.max(65.0);
            st.updated_at = auth::now();
        }
        let (lm_added, lm_enriched, lm_threads, _) = sync_last_msgs(
            &self.endpoints,
            &self.http,
            &self.session,
            self.identity,
            &self.ingress,
            &self.contacts,
            &ad_threads,
            &self.cancel_flag,
            &self.valid,
        )
        .await;
        total_added += lm_added;
        total_enriched += lm_enriched;
        all_threads.extend(lm_threads);

        if self.cancel_flag.load(Ordering::Acquire) || !self.valid.load(Ordering::Acquire) {
            return (total_added, total_enriched, all_threads);
        }

        {
            let mut st = self.state.lock().unwrap();
            st.stage = "syncing_cloud";
            st.detail = "Đang đồng bộ lịch sử Cloud & nhóm…".to_owned();
            st.progress = st.progress.max(85.0);
            st.updated_at = auth::now();
        }
        let (cm_added, cm_enriched, cm_threads, _) = sync_cloud_and_groups(
            &self.endpoints,
            &self.http,
            &self.session,
            self.identity,
            &self.ingress,
            &self.contacts,
            &ad_threads,
            &self.cancel_flag,
            &self.valid,
        )
        .await;
        total_added += cm_added;
        total_enriched += cm_enriched;
        all_threads.extend(cm_threads);

        if !self.cancel_flag.load(Ordering::Acquire) && self.valid.load(Ordering::Acquire) {
            let (jump_added, jump_enriched, jump_threads) = enrich_poor_messages(
                &self.endpoints,
                &self.http,
                &self.session,
                self.identity,
                &self.ingress,
                &self.cancel_flag,
                &self.valid,
            )
            .await;
            total_added += jump_added;
            total_enriched += jump_enriched;
            all_threads.extend(jump_threads);
        }

        if !self.cancel_flag.load(Ordering::Acquire) && self.valid.load(Ordering::Acquire) {
            let dir_buf = self.dir.clone();
            let uid_str = self.session.uid_text();
            if let Ok(cursor_after) = tokio::task::spawn_blocking(move || {
                CursorStore::open(&dir_buf).load(Channel::Msg, &uid_str)
            })
            .await
            {
                let mut st = self.state.lock().unwrap();
                st.last_server_phase_at = Some(std::time::Instant::now());
                st.last_server_phase_signal_gen = signal_gen_start;
                st.last_server_phase_cursor = Some(cursor_after);
            }
        }

        log_sync(
            &self.session.uid_text(),
            "pha_may_chu",
            &format!(
                "lp_them={lp_added} lp_lam_giau={lp_enriched} last_msgs_them={lm_added} last_msgs_lam_giau={lm_enriched} cloud_them={cm_added} cloud_lam_giau={cm_enriched}"
            ),
        );

        (total_added, total_enriched, all_threads)
    }

    async fn process_backup_batch(
        &self,
        rsa: &RsaIdentity,
        pub_key_b64: &str,
        url_str: &str,
        file_name: &str,
        encrypted_key: &str,
        own: &str,
        from_seq_id: Option<i64>,
        is_full_transfer: Option<bool>,
        phase_timings: &mut SyncPhaseTimings,
    ) -> Result<(usize, usize, HashSet<(String, String)>), &'static str> {
        let enc_bytes = STANDARD
            .decode(encrypted_key.trim())
            .map_err(|_| "khoa_backup_base64_loi")?;
        let raw_key_moi = rsa.decrypt_pkcs1v15(&enc_bytes)?;
        let url = self
            .endpoints
            .server_url(url_str)
            .map_err(|_| "url_backup_bi_chan")?;

        let work_guard = Arc::new(make_sync_work_dir(&self.dir)?);
        let crypt_path = work_guard.0.join("backup.crypt");
        let decrypted_path = work_guard.0.join("backup.zdb");
        let dbs_dir = work_guard.0.join("dbs");

        let t_tai = std::time::Instant::now();
        let (status, crypt_file_len) = self
            .http
            .get_to_file(
                url,
                &crypt_path,
                Duration::from_secs(60),
                MAX_SYNC_BYTES as u64,
            )
            .await
            .map_err(|_| "loi_tai_goi_backup")?;
        if status != StatusCode::OK {
            return Err("tai_backup_http_loi");
        }
        phase_timings.tai_ms += t_tai.elapsed().as_millis() as u64;
        // Đo 28/11 trên 2 mẫu thật: tệp lần N mã hoá bằng khoá của lần N-1 (md5 pwd của ExtraInfo khớp khoá CŨ, lệch khoá mới) ⇒ giữ lịch sử
        // khoá và chọn khoá theo pwd_md5; không có đuôi ExtraInfo thì dùng khoá vừa nhận như trước.
        let lich_su = self.dir.join("khoa-dong-bo");
        let mut ung_vien: Vec<Vec<u8>> = vec![raw_key_moi.clone()];
        if let Ok(rd) = std::fs::read_dir(&lich_su) {
            let mut ds: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
            ds.sort();
            for p in ds.into_iter().rev() {
                if let Ok(k) = std::fs::read(&p) {
                    if !ung_vien.contains(&k) {
                        ung_vien.push(k);
                    }
                }
            }
        }
        let _ = std::fs::create_dir_all(&lich_su);
        let _ = crate::storage::write_private_atomic(
            &lich_su.join(format!("{:020}.bin", (auth::now() * 1000.0) as u64)),
            &raw_key_moi,
        );
        if let Ok(rd) = std::fs::read_dir(&lich_su) {
            let mut ds: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
            ds.sort();
            let thua = ds.len().saturating_sub(5);
            for p in ds.into_iter().take(thua) {
                let _ = std::fs::remove_file(p);
            }
        }
        let crypt_for_extra = crypt_path.clone();
        let work_for_extra = Arc::clone(&work_guard);
        let extra = tokio::task::spawn_blocking(move || {
            let _keep = work_for_extra;
            zdb_extra_info_file(&crypt_for_extra)
        })
        .await
        .ok()
        .flatten();
        let (ma_hoa_den, md5_mong) = match &extra {
            Some((n, m)) => (*n, m.clone()),
            None => (crypt_file_len, None),
        };
        let raw_key = match &md5_mong {
            Some(m) => ung_vien
                .iter()
                .position(|k| &zdb_pwd_md5(k) == m)
                .map(|i| {
                    log_sync(
                        own,
                        "chon_khoa",
                        &format!("khop=true vi_tri={i} so_ung_vien={}", ung_vien.len()),
                    );
                    ung_vien[i].clone()
                })
                .unwrap_or_else(|| {
                    log_sync(
                        own,
                        "chon_khoa",
                        &format!("khop=false so_ung_vien={}", ung_vien.len()),
                    );
                    raw_key_moi.clone()
                }),
            None => raw_key_moi.clone(),
        };

        let t_giai_ma = std::time::Instant::now();
        let crypt_for_dec = crypt_path.clone();
        let dec_for_dec = decrypted_path.clone();
        let key_for_dec = raw_key.clone();
        let work_for_dec = Arc::clone(&work_guard);
        let valid_magic = tokio::task::spawn_blocking(move || {
            let _keep = work_for_dec;
            decrypt_zdb_file_to_file(&crypt_for_dec, ma_hoa_den, &dec_for_dec, &key_for_dec)
        })
        .await
        .map_err(|_| "giai_ma_zdb_that_bai")??;

        if !valid_magic {
            // Chẩn đoán 28/11: đồng bộ sau QR (tài khoản phụ) báo sai_dinh_dang_zdb4 trong khi đồng bộ tay tài khoản chính chạy.
            // Ghi dạng dữ liệu (không lộ khoá/nội dung): tệp tải về là chữ (trang lỗi) hay nhị phân, kích thước, 8 byte đầu sau giải mã.
            let crypt_diag = crypt_path.clone();
            let dec_diag = decrypted_path.clone();
            let work_diag = Arc::clone(&work_guard);
            let diag_heads = tokio::task::spawn_blocking(move || {
                let _keep = work_diag;
                let crypt_head = read_head_bytes(&crypt_diag, 64);
                let dec_head = read_head_bytes(&dec_diag, 16);
                // 28/11 chủ máy: KHÔNG giữ bản sao lưu/khoá trên đĩa — chỉ ghi vài byte đầu vào nhật ký.
                (crypt_head, dec_head)
            })
            .await
            .unwrap_or_default();
            let (crypt_head, dec_head) = diag_heads;
            let head = |b: &[u8]| b.iter().take(8).map(|x| format!("{x:02x}")).collect::<String>();
            let la_chu = crypt_head
                .iter()
                .all(|b| b.is_ascii_graphic() || b.is_ascii_whitespace());
            log_sync(
                own,
                "tai_backup_chan_doan",
                &format!(
                    "dai={} la_chu={} dau_tai={} dau_giai_ma={} khoa_dai={} ten={}",
                    crypt_file_len,
                    la_chu,
                    head(&crypt_head),
                    head(&dec_head),
                    raw_key.len(),
                    file_name
                ),
            );
            let url_goc = url_str.split(['?', '#']).next().unwrap_or("");
            log_sync(own, "tai_backup_url", &format!("duong_dan={url_goc}"));
            return Err("sai_dinh_dang_zdb4");
        }

        let crypt_for_rm = crypt_path.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = std::fs::remove_file(&crypt_for_rm);
        })
        .await;
        if self.cancel_flag.load(Ordering::Acquire) || !self.valid.load(Ordering::Acquire) {
            return Ok((0, 0, HashSet::new()));
        }

        let dec_for_unpack = decrypted_path.clone();
        let dbs_for_unpack = dbs_dir.clone();
        let work_for_unpack = Arc::clone(&work_guard);
        let unpack_res = tokio::task::spawn_blocking(move || {
            let _keep = work_for_unpack;
            let res = unpack_zdb4_file_to_dir(&dec_for_unpack, &dbs_for_unpack);
            let _ = std::fs::remove_file(&dec_for_unpack);
            res
        })
        .await;
        let files = unpack_res.map_err(|_| "loi_unpack_zdb4")??;
        phase_timings.giai_ma_ms += t_giai_ma.elapsed().as_millis() as u64;
        if self.cancel_flag.load(Ordering::Acquire) || !self.valid.load(Ordering::Acquire) {
            return Ok((0, 0, HashSet::new()));
        }

        let t_znoise = std::time::Instant::now();
        let file_names: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();
        let znoise_res = resolve_znoise_map(
            &self.endpoints,
            &self.http,
            &self.session,
            self.identity,
            &file_names,
        )
        .await;
        phase_timings.znoise_ms += t_znoise.elapsed().as_millis() as u64;
        match &znoise_res {
            Ok(map) => log_sync(own, "znoise", &format!("ok=true anh_xa={}", map.len())),
            Err(err) => log_sync(own, "znoise", &format!("ok=false loi={err}")),
        }
        let fallback_allowed = znoise_res.is_err();
        let id_map = znoise_res.unwrap_or_default();
        if self.cancel_flag.load(Ordering::Acquire) || !self.valid.load(Ordering::Acquire) {
            return Ok((0, 0, HashSet::new()));
        }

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
        drop(file_names);

        let mut mapped_files: Vec<(String, bool, String, PathBuf)> =
            Vec::with_capacity(files.len());
        for (name, db_path) in files {
            let mapped = id_map.get(&name).cloned().or_else(|| {
                let stem = name.trim_end_matches(".db");
                if let Some(rest) = stem
                    .strip_prefix("oa_")
                    .or_else(|| stem.strip_prefix("page_"))
                    .filter(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
                {
                    self.contacts
                        .book()
                        .remember_meta(rest, crate::zalo::contacts::ContactMeta::oa());
                    return Some((false, rest.to_owned()));
                }
                if !fallback_allowed {
                    return None;
                }
                if let Some(g) = stem.strip_prefix("group_") {
                    Some((true, g.to_owned()))
                } else {
                    Some((false, stem.to_owned()))
                }
            });
            if let Some((is_group, thread_id)) = mapped {
                mapped_files.push((name, is_group, thread_id, db_path));
            } else {
                remove_sqlite_file(&db_path);
            }
        }
        drop(id_map);

        if mapped_files.iter().any(|(_, is_g, _, _)| *is_g) {
            let t_znoise_fids = std::time::Instant::now();
            let group_paths: Vec<PathBuf> = mapped_files
                .iter()
                .filter(|(_, is_g, _, _)| *is_g)
                .map(|(_, _, _, p)| p.clone())
                .collect();
            let own_for_scan = own.to_owned();
            let uin_for_scan = own_uin.clone();
            let work_for_scan = Arc::clone(&work_guard);
            let raw_fids = tokio::task::spawn_blocking(move || {
                let _keep = work_for_scan;
                let mut seen = HashSet::new();
                let mut fids = Vec::new();
                for db_path in &group_paths {
                    for fid in
                        collect_sqlite_sender_uins_path(db_path, &own_for_scan, &uin_for_scan)
                    {
                        if seen.insert(fid) {
                            fids.push(fid);
                        }
                    }
                }
                fids
            })
            .await
            .map_err(|_| "loi_quet_sender_nhom")?;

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
            phase_timings.znoise_ms += t_znoise_fids.elapsed().as_millis() as u64;
        }

        if self.user_cancelled.load(Ordering::Acquire)
            || self.cancel_flag.load(Ordering::Acquire)
            || !self.valid.load(Ordering::Acquire)
        {
            return Ok((0, 0, HashSet::new()));
        }

        let run_dir = work_guard.0.clone();
        let manifest_files: Vec<PendingImportFile> = mapped_files
            .into_iter()
            .map(|(name, is_group, thread_id, db_path)| {
                let rel_path = db_path
                    .strip_prefix(&run_dir)
                    .ok()
                    .and_then(|p| {
                        let s = p.to_string_lossy();
                        let ok = safe_manifest_rel_path(&s).is_some();
                        ok.then(|| s.into_owned())
                    })
                    .unwrap_or_else(|| {
                        let fname = Path::new(&name)
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("part.db");
                        format!("dbs/{fname}")
                    });
                PendingImportFile {
                    name,
                    is_group,
                    thread_id,
                    rel_path,
                }
            })
            .collect();
        let manifest = PendingImportManifest {
            version: 1,
            own: own.to_owned(),
            own_uin,
            created_at: auth::now() as i64,
            file_name: file_name.to_owned(),
            from_seq_id: from_seq_id.unwrap_or(0),
            is_full_transfer: is_full_transfer.unwrap_or(false),
            uin_to_uid,
            files: manifest_files,
        };
        let manifest_path = run_dir.join("manifest.json");
        let manifest_bytes =
            serde_json::to_vec(&manifest).map_err(|_| "khong_ma_hoa_manifest")?;
        let manifest_path_w = manifest_path.clone();
        let work_for_manifest = Arc::clone(&work_guard);
        tokio::task::spawn_blocking(move || {
            let _keep = work_for_manifest;
            write_private_atomic(&manifest_path_w, &manifest_bytes)
        })
        .await
        .map_err(|_| "khong_luu_manifest")?
        .map_err(|_| "khong_luu_manifest")?;
        work_guard.disarm();
        drop(work_guard);

        let t_nhap = std::time::Instant::now();
        let mut timings = ImportTimings::default();
        let (added, enriched, threads, completed_all) = {
            let _resume_guard = self.resume_lock.lock().await;
            self.import_from_manifest_dir(&run_dir, &manifest, own, &mut timings)
                .await?
        };
        phase_timings.nhap_ms += t_nhap.elapsed().as_millis() as u64;
        phase_timings.rss_sau_nhap_kb = crate::store::process_rss_kib();
        drop(manifest);
        let store_rel = self.ingress.store.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = store_rel.release_memory();
        })
        .await;

        if completed_all
            && !self.user_cancelled.load(Ordering::Acquire)
            && !self.cancel_flag.load(Ordering::Acquire)
            && self.valid.load(Ordering::Acquire)
        {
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
        }
        Ok((added, enriched, threads))
    }

    async fn import_from_manifest_dir(
        &self,
        run_dir: &Path,
        manifest: &PendingImportManifest,
        own: &str,
        timings: &mut ImportTimings,
    ) -> Result<(usize, usize, HashSet<(String, String)>, bool), &'static str> {
        let import_started = std::time::Instant::now();
        let done_log_path = run_dir.join("done.log");
        let done_read_path = done_log_path.clone();
        let mut done_set: HashSet<String> = tokio::task::spawn_blocking(move || {
            std::fs::read_to_string(&done_read_path)
                .map(|s| {
                    s.lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        })
        .await
        .unwrap_or_default();

        let store_for_init = self.ingress.store.clone();
        let (store_stats, mut checkpoint) = tokio::task::spawn_blocking(move || {
            let stats = store_for_init.thread_stats().unwrap_or_default();
            let cp = store_for_init.get_sync_checkpoint().unwrap_or_default();
            (stats, cp)
        })
        .await
        .unwrap_or_default();

        let mut added = 0usize;
        let mut enriched = 0usize;
        let mut threads: HashSet<(String, String)> = HashSet::new();
        let mut max_seq_ms: i64 = checkpoint.last_seq_id.max(manifest.from_seq_id);
        let uin_map_arc = Arc::new(manifest.uin_to_uid.clone());
        let total_files = manifest.files.len();
        timings.dbs_total += total_files;
        let mut files_since_checkpoint = 0usize;
        let mut completed_all = true;

        for (idx, f) in manifest.files.iter().enumerate() {
            let Some(safe_rel) = safe_manifest_rel_path(&f.rel_path) else {
                completed_all = false;
                continue;
            };
            let db_path = run_dir.join(safe_rel);
            if !db_path.starts_with(run_dir) {
                completed_all = false;
                continue;
            }
            if done_set.contains(&f.name) || done_set.contains(&f.rel_path) {
                continue;
            }
            if self.user_cancelled.load(Ordering::Acquire) {
                let dir_rm = run_dir.to_path_buf();
                let _ =
                    tokio::task::spawn_blocking(move || remove_dir_and_empty_parent(&dir_rm)).await;
                completed_all = false;
                break;
            }
            if self.cancel_flag.load(Ordering::Acquire) || !self.valid.load(Ordering::Acquire) {
                log_sync(
                    own,
                    "tam_dung_giu_tien_trinh",
                    &format!(
                        "con={} da_xong={}",
                        total_files.saturating_sub(idx),
                        done_set.len()
                    ),
                );
                completed_all = false;
                break;
            }

            let db_path_inspect = db_path.clone();
            let (db_exists, summary) = tokio::task::spawn_blocking(move || {
                if !db_path_inspect.exists() {
                    return (false, None);
                }
                let sum = Connection::open(&db_path_inspect).ok().and_then(|conn| {
                    let _ = conn.execute_batch("PRAGMA cache_size = -4000; PRAGMA temp_store = FILE;");
                    inspect_chat_content_summary(&conn)
                });
                (true, sum)
            })
            .await
            .unwrap_or((false, None));
            if !db_exists {
                continue;
            }

            let kind = if f.is_group { "group" } else { "user" };
            let tkey = format!("{kind}:{}", f.thread_id);
            let store_count = store_stats
                .get(&(kind.to_owned(), f.thread_id.clone()))
                .map(|s| s.count)
                .unwrap_or(0);
            let (db_count, db_max_ts_ms) = summary.map(|(c, mx, _)| (c, mx)).unwrap_or((0, 0));

            if db_count == 0
                || (checkpoint.thread_watermarks.get(&tkey) == Some(&(db_count, db_max_ts_ms))
                    && store_count >= db_count)
            {
                timings.dbs_skipped += 1;
                let db_path_rm = db_path;
                let done_log_w = done_log_path.clone();
                let done_entry = f.name.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    remove_sqlite_file(&db_path_rm);
                    if let Ok(mut fh) = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&done_log_w)
                    {
                        let _ = writeln!(fh, "{done_entry}");
                    }
                })
                .await;
                done_set.insert(f.name.clone());
                if total_files > 0 {
                    let pct = 35.0 + 15.0 * ((idx + 1) as f64 / total_files as f64);
                    let mut st = self.state.lock().unwrap();
                    st.progress = st.progress.max(pct);
                }
                continue;
            }

            let min_ts_filter = match checkpoint.thread_watermarks.get(&tkey) {
                Some(&(prev_count, prev_max_ms))
                    if store_count >= prev_count
                        && db_max_ts_ms > prev_max_ms
                        && prev_max_ms > 0 =>
                {
                    Some(prev_max_ms.saturating_sub(60_000))
                }
                _ => None,
            };

            let own_owned = own.to_owned();
            let own_uin_owned = manifest.own_uin.clone();
            let tid_owned = f.thread_id.clone();
            let is_group = f.is_group;
            let uin_map_clone = Arc::clone(&uin_map_arc);
            let db_path_reader = db_path.clone();
            let (tx, mut rx) = mpsc::channel::<Value>(1);
            let reader_handle = tokio::task::spawn_blocking(move || {
                let t0 = std::time::Instant::now();
                let conn =
                    Connection::open(&db_path_reader).map_err(|_| "khong_mo_duoc_db_sqlite")?;
                let _ = conn.execute_batch("PRAGMA cache_size = -4000; PRAGMA temp_store = FILE;");
                let res = sqlite_import_conn_chunks_since(
                    &conn,
                    is_group,
                    &tid_owned,
                    &own_owned,
                    &own_uin_owned,
                    Some(uin_map_clone.as_ref()),
                    SQLITE_IMPORT_CHUNK,
                    min_ts_filter,
                    |chunk| tx.blocking_send(chunk).map_err(|_| "huy_nhap_sqlite"),
                )?;
                Ok::<_, &'static str>((res, t0.elapsed().as_micros() as u64))
            });

            let is_oa_file = !f.is_group && (f.name.starts_with("oa_") || f.name.starts_with("page_"));
            let mut file_added = 0usize;
            let mut file_enriched = 0usize;
            let mut interrupted_mid = false;
            let mut ingest_ok = true;
            while let Some(mut batch) = rx.recv().await {
                if self.user_cancelled.load(Ordering::Acquire)
                    || self.cancel_flag.load(Ordering::Acquire)
                    || !self.valid.load(Ordering::Acquire)
                {
                    interrupted_mid = true;
                    break;
                }
                if is_oa_file
                    && let Some(arr) = batch.get_mut("msgs").and_then(Value::as_array_mut)
                {
                    for item in arr.iter_mut() {
                        if let Some(obj) = item.as_object_mut()
                            && !obj.contains_key("isOA")
                            && !obj.contains_key("is_oa")
                        {
                            obj.insert("isOA".to_owned(), json!(true));
                        }
                    }
                }
                let t_ing = std::time::Instant::now();
                match self.ingress.ingest_history(batch).await {
                    Ok(stats) => {
                        timings.ingest_us += t_ing.elapsed().as_micros() as u64;
                        timings.parse_us += stats.timings.parse_us;
                        timings.enrich_us += stats.timings.enrich_us;
                        timings.dedup_us += stats.timings.dedup_us;
                        timings.insert_us += stats.timings.insert_us;
                        timings.trim_us += stats.timings.trim_us;
                        timings.mark_read_us += stats.timings.mark_read_us;
                        timings.rows_added += stats.added as u64;
                        timings.rows_enriched += stats.enriched as u64;
                        timings.rows_dup += stats.timings.dups as u64;
                        added += stats.added;
                        enriched += stats.enriched;
                        file_added += stats.added;
                        file_enriched += stats.enriched;
                        threads.extend(stats.threads);
                    }
                    Err(_) => {
                        ingest_ok = false;
                        break;
                    }
                }
            }
            drop(rx);
            let reader_res = reader_handle.await;

            if interrupted_mid
                || self.user_cancelled.load(Ordering::Acquire)
                || self.cancel_flag.load(Ordering::Acquire)
                || !self.valid.load(Ordering::Acquire)
            {
                if self.user_cancelled.load(Ordering::Acquire) {
                    let dir_rm = run_dir.to_path_buf();
                    let _ = tokio::task::spawn_blocking(move || {
                        remove_dir_and_empty_parent(&dir_rm)
                    })
                    .await;
                } else {
                    log_sync(
                        own,
                        "tam_dung_giu_tien_trinh",
                        &format!(
                            "con={} da_xong={}",
                            total_files.saturating_sub(idx),
                            done_set.len()
                        ),
                    );
                }
                completed_all = false;
                break;
            }

            if ingest_ok
                && let Ok(Ok(((schema_map, chunk_max_ts_ms, rows_read), sqlite_us))) = reader_res
            {
                timings.sqlite_read_us += sqlite_us;
                timings.rows_read += rows_read;
                timings.dbs_imported += 1;
                let max_plausible_ms = ((auth::now() as i64) + 300) * 1000;
                let eff_max_ts = db_max_ts_ms.max(chunk_max_ts_ms).min(max_plausible_ms);
                if eff_max_ts > max_seq_ms {
                    max_seq_ms = eff_max_ts;
                }
                checkpoint
                    .thread_watermarks
                    .insert(tkey, (db_count, eff_max_ts));
                {
                    let mut st = self.state.lock().unwrap();
                    st.schema.insert(f.name.clone(), Value::Object(schema_map));
                    st.added_messages += file_added;
                    st.enriched_messages += file_enriched;
                    st.synced_threads = st.synced_threads.max(threads.len());
                    if total_files > 0 {
                        let pct = 35.0 + 15.0 * ((idx + 1) as f64 / total_files as f64);
                        st.progress = st.progress.max(pct);
                    }
                    st.updated_at = auth::now();
                }

                let db_path_rm = db_path;
                let done_log_w = done_log_path.clone();
                let done_entry = f.name.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    remove_sqlite_file(&db_path_rm);
                    if let Ok(mut fh) = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&done_log_w)
                    {
                        let _ = writeln!(fh, "{done_entry}");
                    }
                })
                .await;
                done_set.insert(f.name.clone());
                files_since_checkpoint += 1;

                if files_since_checkpoint >= 25 {
                    files_since_checkpoint = 0;
                    let store_cp = self.ingress.store.clone();
                    let cp_clone = checkpoint.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        store_cp.save_sync_checkpoint(&cp_clone)
                    })
                    .await;
                }
            } else {
                completed_all = false;
                log_sync(own, "loi_nhap_db", &format!("tep={}", f.name));
            }
        }

        if self.user_cancelled.load(Ordering::Acquire) {
            completed_all = false;
            let dir_rm = run_dir.to_path_buf();
            let _ = tokio::task::spawn_blocking(move || remove_dir_and_empty_parent(&dir_rm)).await;
        } else if self.cancel_flag.load(Ordering::Acquire) || !self.valid.load(Ordering::Acquire) {
            completed_all = false;
        }

        if completed_all {
            let dir_rm = run_dir.to_path_buf();
            let _ = tokio::task::spawn_blocking(move || remove_dir_and_empty_parent(&dir_rm)).await;
            let max_plausible_ms = ((auth::now() as i64) + 300) * 1000;
            let clamped_seq = max_seq_ms.min(max_plausible_ms);
            if clamped_seq > checkpoint.last_seq_id {
                checkpoint.last_seq_id = clamped_seq;
            }
            checkpoint.last_sync_at = auth::now() as i64;
            checkpoint.full_completed = true;
            let store_cp = self.ingress.store.clone();
            let cp_clone = checkpoint.clone();
            let _ =
                tokio::task::spawn_blocking(move || store_cp.save_sync_checkpoint(&cp_clone)).await;

            let elapsed_s = import_started.elapsed().as_secs_f64().max(0.001);
            let tin_phut = ((timings.rows_read as f64) * 60.0 / elapsed_s).round() as u64;
            log_sync(
                own,
                "thoi_gian_nhap",
                &format!(
                    "sqlite_ms={} ingest_ms={} parse_ms={} enrich_ms={} dedup_ms={} insert_ms={} trim_ms={} mark_read_ms={} rows_read={} rows_added={} rows_enriched={} rows_dup={} dbs_total={} dbs_skipped={} dbs_imported={} tin_phut={}",
                    timings.sqlite_read_us / 1000,
                    timings.ingest_us / 1000,
                    timings.parse_us / 1000,
                    timings.enrich_us / 1000,
                    timings.dedup_us / 1000,
                    timings.insert_us / 1000,
                    timings.trim_us / 1000,
                    timings.mark_read_us / 1000,
                    timings.rows_read,
                    timings.rows_added,
                    timings.rows_enriched,
                    timings.rows_dup,
                    timings.dbs_total,
                    timings.dbs_skipped,
                    timings.dbs_imported,
                    tin_phut,
                ),
            );
        } else if files_since_checkpoint > 0 {
            let store_cp = self.ingress.store.clone();
            let cp_clone = checkpoint.clone();
            let _ =
                tokio::task::spawn_blocking(move || store_cp.save_sync_checkpoint(&cp_clone)).await;
        }

        Ok((added, enriched, threads, completed_all))
    }

    pub async fn resume_pending_imports(
        &self,
    ) -> Result<(usize, usize, HashSet<(String, String)>), &'static str> {
        let _guard = self.resume_lock.lock().await;
        let tam_dir = self.dir.join("tam-dong-bo");
        let own = self.session.uid_text();
        let own_scan = own.clone();
        let now_s = auth::now() as i64;
        let candidates: Vec<(PathBuf, PendingImportManifest)> = tokio::task::spawn_blocking(move || {
            let mut out = Vec::new();
            if !tam_dir.is_dir() {
                return out;
            }
            let Ok(rd) = std::fs::read_dir(&tam_dir) else {
                return out;
            };
            let mut dirs: Vec<PathBuf> = rd
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            dirs.sort();
            for run_dir in dirs {
                let manifest_path = run_dir.join("manifest.json");
                if !manifest_path.exists() {
                    let is_stale = std::fs::metadata(&run_dir)
                        .and_then(|m| m.modified())
                        .and_then(|t| t.elapsed().map_err(|_| std::io::Error::other("clock")))
                        .is_ok_and(|d| d > Duration::from_secs(86_400));
                    if is_stale {
                        remove_dir_and_empty_parent(&run_dir);
                    }
                    continue;
                }
                let Ok(bytes) = std::fs::read(&manifest_path) else {
                    remove_dir_and_empty_parent(&run_dir);
                    continue;
                };
                let Ok(manifest) = serde_json::from_slice::<PendingImportManifest>(&bytes) else {
                    remove_dir_and_empty_parent(&run_dir);
                    continue;
                };
                if manifest.created_at > 0 && now_s - manifest.created_at > 86_400 {
                    remove_dir_and_empty_parent(&run_dir);
                    continue;
                }
                if manifest.own == own_scan {
                    out.push((run_dir, manifest));
                }
            }
            out
        })
        .await
        .unwrap_or_default();

        let mut total_added = 0usize;
        let mut total_enriched = 0usize;
        let mut all_threads = HashSet::new();

        for (run_dir, manifest) in candidates {
            if self.user_cancelled.load(Ordering::Acquire) {
                let dir_rm = run_dir;
                let _ =
                    tokio::task::spawn_blocking(move || remove_dir_and_empty_parent(&dir_rm)).await;
                continue;
            }
            if self.cancel_flag.load(Ordering::Acquire) || !self.valid.load(Ordering::Acquire) {
                break;
            }
            let mut timings = ImportTimings::default();
            let (b_added, b_enriched, b_threads, _) = self
                .import_from_manifest_dir(&run_dir, &manifest, &own, &mut timings)
                .await?;
            total_added += b_added;
            total_enriched += b_enriched;
            all_threads.extend(b_threads);
        }

        Ok((total_added, total_enriched, all_threads))
    }

    pub fn spawn_resume_if_pending(self: &Arc<Self>) {
        let this = self.clone();
        let own = self.session.uid_text();
        let handle = tokio::spawn(async move {
            if !this.valid.load(Ordering::Acquire) || this.cancel_flag.load(Ordering::Acquire) {
                return;
            }
            if let Ok((added, enriched, threads)) = this.resume_pending_imports().await {
                if added > 0 || enriched > 0 {
                    this.ingress.events.publish_for(
                        &own,
                        json!({
                            "type": "history_imported",
                            "added": added,
                            "enriched": enriched,
                            "at": auth::now(),
                        }),
                    );
                }
                if added > 0 || enriched > 0 || !threads.is_empty() {
                    let mut st = this.state.lock().unwrap();
                    st.added_messages += added;
                    st.enriched_messages += enriched;
                    st.synced_threads = st.synced_threads.max(threads.len());
                }
                if added > 0 {
                    let store_rel = this.ingress.store.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        let _ = store_rel.release_memory();
                    })
                    .await;
                }
            }
        });
        let mut slot = self.resume_worker.lock().unwrap();
        if let Some(old) = slot.replace(handle) {
            old.abort();
        }
    }

    async fn process_v2_batch(
        &self,
        url_str: &str,
        own: &str,
        phase_timings: &mut SyncPhaseTimings,
    ) -> Result<(usize, usize, HashSet<(String, String)>), &'static str> {
        let url = self
            .endpoints
            .server_url(url_str)
            .map_err(|_| "url_syncv2_bi_chan")?;
        let t_tai = std::time::Instant::now();
        let (status, bytes) = self
            .http
            .get_bytes(url, Duration::from_secs(60), MAX_SYNC_BYTES)
            .await
            .map_err(|_| "loi_tai_syncv2")?;
        if status != StatusCode::OK {
            return Err("tai_syncv2_http_loi");
        }
        phase_timings.tai_ms += t_tai.elapsed().as_millis() as u64;
        let t_giai_ma = std::time::Instant::now();
        let decompressed = decompress_sync_payload(&bytes);
        drop(bytes);
        let batch = if let Some(parts) = parse_sync_chunk(&decompressed) {
            sync_chunks_to_json_batch_with_uin(parts, own, &self.session.uin_text())
        } else if let Ok(v) = serde_json::from_slice::<Value>(&decompressed)
            && v.is_object()
        {
            v
        } else {
            return Err("khong_phan_tich_duoc_syncv2");
        };
        drop(decompressed);
        phase_timings.giai_ma_ms += t_giai_ma.elapsed().as_millis() as u64;
        let t_nhap = std::time::Instant::now();
        let stats = self
            .ingress
            .ingest_history(batch)
            .await
            .map_err(|_| "khong_luu_duoc_syncv2")?;
        phase_timings.nhap_ms += t_nhap.elapsed().as_millis() as u64;
        Ok((stats.added, stats.enriched, stats.threads))
    }

    pub async fn pull_mobile_direct(
        &self,
        public_key: &str,
        temp_key: &str,
        from_seq_id: i64,
        min_seq_id: i64,
    ) -> Result<Value, String> {
        if !self.valid.load(Ordering::Acquire) {
            return Err("chua_dang_nhap".to_owned());
        }
        request_phone_sync_from(
            &self.endpoints,
            &self.http,
            &self.session,
            self.identity,
            public_key,
            temp_key,
            from_seq_id,
            min_seq_id,
        )
        .await
    }

    pub async fn cancel_pull_mobile_direct(&self, public_key: &str) -> Result<Value, String> {
        if !self.valid.load(Ordering::Acquire) {
            return Err("chua_dang_nhap".to_owned());
        }
        cancel_phone_sync(
            &self.endpoints,
            &self.http,
            &self.session,
            self.identity,
            public_key,
        )
        .await
    }

    pub async fn download_transfer_sync_url(
        &self,
        url_str: &str,
        import: bool,
    ) -> Result<Value, &'static str> {
        if !self.valid.load(Ordering::Acquire) {
            return Err("chua_dang_nhap");
        }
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
        let raw_len = bytes.len();
        let own_uid = self.session.uid_text();
        let own_uin = self.session.uin_text();
        let parsed = tokio::task::spawn_blocking(
            move || -> Result<(usize, usize, Value), &'static str> {
                let decompressed = decompress_sync_payload(&bytes);
                let decompressed_len = decompressed.len();
                drop(bytes);
                if let Some(parts) = parse_sync_chunk(&decompressed) {
                    let partitions = parts.len();
                    let batch = sync_chunks_to_json_batch_with_uin(parts, &own_uid, &own_uin);
                    Ok((decompressed_len, partitions, batch))
                } else if let Ok(v) = serde_json::from_slice::<Value>(&decompressed)
                    && v.is_object()
                {
                    Ok((decompressed_len, 1usize, v))
                } else {
                    Err("khong_phan_tich_duoc_syncv2")
                }
            },
        )
        .await
        .map_err(|_| "khong_phan_tich_duoc_syncv2")??;
        let (decompressed_len, partitions, batch) = parsed;
        if !self.valid.load(Ordering::Acquire) {
            return Err("chua_dang_nhap");
        }
        if import {
            let stats = self
                .ingress
                .ingest_history(batch)
                .await
                .map_err(|_| "khong_luu_duoc_syncv2")?;
            Ok(json!({
                "bytes": raw_len,
                "decompressed_bytes": decompressed_len,
                "partitions": partitions,
                "imported": true,
                "added": stats.added,
                "enriched": stats.enriched,
                "threads": stats.threads.len(),
            }))
        } else {
            Ok(json!({
                "bytes": raw_len,
                "decompressed_bytes": decompressed_len,
                "partitions": partitions,
                "imported": false,
            }))
        }
    }

    pub async fn download_sync_data_url(&self, url_str: &str) -> Result<Value, &'static str> {
        if !self.valid.load(Ordering::Acquire) {
            return Err("chua_dang_nhap");
        }
        let url = self
            .endpoints
            .server_url(url_str)
            .map_err(|_| "url_backup_bi_chan")?;
        let dir = self.dir.clone();
        let work_guard = tokio::task::spawn_blocking(move || make_sync_work_dir(&dir))
            .await
            .map_err(|_| "khong_tao_thu_muc_tam")??;
        let work_guard = Arc::new(work_guard);
        let crypt_path = work_guard.0.join("backup.crypt");
        let res = self
            .http
            .get_to_file(
                url,
                &crypt_path,
                Duration::from_secs(60),
                MAX_SYNC_BYTES as u64,
            )
            .await;
        let (status, crypt_file_len) = match res {
            Ok(v) => v,
            Err(_) => {
                let _ = tokio::task::spawn_blocking(move || drop(work_guard)).await;
                return Err("loi_tai_goi_backup");
            }
        };
        if status != StatusCode::OK {
            let _ = tokio::task::spawn_blocking(move || drop(work_guard)).await;
            return Err("tai_backup_http_loi");
        }
        let crypt_for_extra = crypt_path.clone();
        let extra = tokio::task::spawn_blocking(move || {
            let _keep = work_guard;
            zdb_extra_info_file(&crypt_for_extra)
        })
        .await
        .ok()
        .flatten();
        Ok(json!({
            "bytes": crypt_file_len,
            "has_extra_info": extra.is_some(),
            "encrypted_bytes": extra.map(|(n, _)| n).unwrap_or(crypt_file_len),
        }))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn zdb_extra_info_and_pwd_md5_pick_the_key() {
        // pwd_md5 = md5(HEX HOA của khoá chép vào byte[256] toàn 0) — giá trị tính độc lập bằng Python hashlib.
        let k: Vec<u8> = (0u8..32).collect();
        assert_eq!(super::zdb_pwd_md5(&k), "3ddc0e4ec679e73595356445c5efaed8");
        // đuôi ExtraInfo: 32×00 + TLV(type2 md5, type3 256, type4 0) + u32le(len) + 32×00
        let mut tlv = Vec::new();
        for (ty, v) in [(2u32, b"3DDC0E4EC679E73595356445C5EFAED8".to_vec()), (3, 256u32.to_be_bytes().to_vec()), (4, 0u32.to_be_bytes().to_vec())] {
            tlv.extend_from_slice(&ty.to_be_bytes()); tlv.extend_from_slice(&(v.len() as u32).to_be_bytes()); tlv.extend_from_slice(&v);
        }
        let mut f = vec![7u8; 96];
        f.extend_from_slice(&[0u8; 32]); f.extend_from_slice(&tlv); f.extend_from_slice(&(tlv.len() as u32).to_le_bytes()); f.extend_from_slice(&[0u8; 32]);
        let (n, md5) = super::zdb_extra_info(&f).unwrap();
        assert_eq!(n, 96);
        assert_eq!(md5.as_deref(), Some("3ddc0e4ec679e73595356445c5efaed8"));
        // không có đuôi ⇒ None
        assert!(super::zdb_extra_info(&vec![7u8; 200]).is_none());
    }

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
        http::{HeaderMap, Method, StatusCode as AxumStatusCode, Uri, header},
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
                    from_seq_id: None,
                    is_full_transfer: None,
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

        // Hàng đợi trực tiếp lp_chat (1 tin lp-1) đi đường online (handle_from): đúng 1 SSE «message» + đúng 1 webhook — như lúc app online
        // (soát 29/11: tin đến lúc offline phải tới HA). Sao lưu + danh sách máy chủ: KHÔNG webhook, chỉ một history_imported.
        let ev = tokio::time::timeout(Duration::from_secs(1), sub.next())
            .await
            .unwrap();
        assert_eq!(ev["type"], "message", "{ev}");
        assert_eq!(ev["msg"]["id"], "lp-1", "{ev}");
        let ev = tokio::time::timeout(Duration::from_secs(1), sub.next())
            .await
            .unwrap();
        assert_eq!(ev["type"], "history_imported", "{ev}");
        assert_eq!(ev["added"], 6);
        assert!(tokio::time::timeout(Duration::from_millis(50), sub.next()).await.is_err());
        tokio::time::timeout(Duration::from_secs(3), async {
            while hook_hits.load(Ordering::Relaxed) < 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("tin lp phải bắn webhook");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(hook_hits.load(Ordering::Relaxed), 1, "chỉ tin hàng đợi trực tiếp bắn webhook");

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
                    from_seq_id: None,
                    is_full_transfer: None,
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

    const XZ_MULTI_160K: &[u8] = &[
        0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00, 0x00, 0x04, 0xe6, 0xd6, 0xb4, 0x46, 0x02, 0x00, 0x21, 0x01,
        0x1c, 0x00, 0x00, 0x00, 0x10, 0xcf, 0x58, 0xcc, 0xe2, 0x7f, 0xff, 0x00, 0x9b, 0x5d, 0x00, 0x29,
        0x94, 0x45, 0x9d, 0x60, 0xc8, 0x19, 0xf8, 0x26, 0x64, 0x88, 0x8e, 0x26, 0xfe, 0x31, 0x95, 0xfd,
        0xc9, 0x29, 0x60, 0xbc, 0xb0, 0xf7, 0x9d, 0x8c, 0xa5, 0x97, 0xb3, 0x84, 0x2f, 0xe5, 0x5d, 0x82,
        0x32, 0x58, 0xb5, 0xc2, 0xa4, 0xc4, 0x61, 0x28, 0xfc, 0x86, 0xfd, 0xc9, 0xcb, 0x70, 0xd0, 0x60,
        0x52, 0x8c, 0x8f, 0x5b, 0x8d, 0xe7, 0xbc, 0xaf, 0xed, 0x96, 0xec, 0x77, 0x65, 0x2c, 0x1b, 0x88,
        0x41, 0x02, 0x19, 0x66, 0x6e, 0xa4, 0x26, 0xa4, 0x37, 0x80, 0x73, 0xf3, 0xe6, 0x15, 0x5f, 0x66,
        0xf9, 0xdc, 0x21, 0xcd, 0xec, 0x8f, 0x2c, 0xe1, 0x48, 0x81, 0x7f, 0xb1, 0x66, 0x2e, 0x27, 0x4d,
        0x82, 0x49, 0x9e, 0xdd, 0x3d, 0x32, 0xc7, 0xfd, 0x77, 0x1c, 0x22, 0x33, 0x16, 0x13, 0xb2, 0x42,
        0x50, 0x00, 0xd3, 0x51, 0xad, 0xce, 0x32, 0xbc, 0x4d, 0xfe, 0x36, 0x01, 0x7f, 0xe1, 0x85, 0x40,
        0x3d, 0xa5, 0x20, 0x4f, 0x68, 0x3b, 0xdf, 0xf2, 0x17, 0xba, 0xa7, 0x17, 0x78, 0x9d, 0x8b, 0x07,
        0xed, 0xca, 0x42, 0xda, 0x9b, 0x9f, 0x77, 0x04, 0xff, 0x00, 0x00, 0x00, 0x8c, 0x6f, 0x46, 0xcc,
        0x77, 0xfb, 0x9d, 0x3f, 0x00, 0x01, 0xb7, 0x01, 0x80, 0x80, 0x0a, 0x00, 0x91, 0x9b, 0x79, 0x0f,
        0xb1, 0xc4, 0x67, 0xfb, 0x02, 0x00, 0x00, 0x00, 0x00, 0x04, 0x59, 0x5a,
    ];

    fn make_lcg_bytes(seed: u64, len: usize) -> Vec<u8> {
        let mut s = seed;
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            out.push((s >> 56) as u8);
        }
        out
    }

    fn make_pattern_bytes(pattern: &[u8], total_len: usize) -> Vec<u8> {
        let mut v = Vec::with_capacity(total_len + pattern.len());
        v.extend_from_slice(b"SQLite format 3\0");
        while v.len() < total_len {
            v.extend_from_slice(pattern);
        }
        v.truncate(total_len);
        v
    }

    fn encrypt_zdb_chunks_64k(plain: &[u8], key_32: &[u8], iv: &[u8; 16]) -> Vec<u8> {
        type Aes256CbcEnc = cbc::Encryptor<Aes256>;
        let mut out = Vec::with_capacity(plain.len());
        for chunk in plain.chunks(65536) {
            let rem = chunk.len() % 16;
            let aligned = chunk.len() - rem;
            if aligned > 0 {
                let mut buf = chunk[..aligned].to_vec();
                Aes256CbcEnc::new_from_slices(key_32, iv)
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

    fn build_zdb4_container(minor: u8, entries: &[(&str, &[u8])], payload: &[u8]) -> Vec<u8> {
        let mut plain = Vec::new();
        plain.extend_from_slice(if minor == 1 { b"ZDB4.1" } else { b"ZDB4.0" });
        plain.extend_from_slice(&[0u8; 4]); // placeholder sizeInfo
        plain.extend_from_slice(&[0u8; 4]); // checksum
        plain.extend_from_slice(&(entries.len() as u32).to_be_bytes());
        for (name, data) in entries {
            plain.extend_from_slice(&(name.len() as u32).to_be_bytes());
            plain.extend_from_slice(name.as_bytes());
            if minor == 1 {
                plain.extend_from_slice(&(data.len() as u64).to_le_bytes());
            } else {
                plain.extend_from_slice(&(data.len() as u32).to_be_bytes());
            }
        }
        plain.extend_from_slice(payload);
        let size_info = (plain.len() as u32).to_be_bytes();
        plain[6..10].copy_from_slice(&size_info);
        plain
    }

    #[test]
    fn streaming_zdb4_0_multi_file_over_64k_multiple_aes_blocks_and_extra_info() {
        let root = Fixture::new();
        let d1 = make_lcg_bytes(11, 55_000);
        let d2 = make_lcg_bytes(22, 68_000);
        let d3 = make_lcg_bytes(33, 41_003); // tổng > 164 KiB + đuôi lẻ không chia hết 16
        let mut raw_payload = Vec::with_capacity(d1.len() + d2.len() + d3.len());
        raw_payload.extend_from_slice(&d1);
        raw_payload.extend_from_slice(&d2);
        raw_payload.extend_from_slice(&d3);

        let entries = [("1001.db", d1.as_slice()), ("1002.db", d2.as_slice()), ("group_2003.db", d3.as_slice())];
        let plain = build_zdb4_container(0, &entries, &raw_payload);
        assert!(plain.len() > 3 * 65536 - 40000);
        assert_ne!(plain.len() % 16, 0);

        let raw_key: [u8; 16] = *b"stream-test-k16!";
        let hex_up: String = raw_key.iter().map(|b| format!("{b:02X}")).collect();
        let mut crypt = encrypt_zdb_chunks_64k(&plain, &hex_up.as_bytes()[..32], &[0u8; 16]);
        let crypt_only_len = crypt.len();

        let pwd_md5_upper = zdb_pwd_md5(&raw_key).to_ascii_uppercase();
        let mut tlv = Vec::new();
        tlv.extend_from_slice(&2u32.to_be_bytes());
        tlv.extend_from_slice(&(pwd_md5_upper.len() as u32).to_be_bytes());
        tlv.extend_from_slice(pwd_md5_upper.as_bytes());
        crypt.extend_from_slice(&[0u8; 32]);
        crypt.extend_from_slice(&tlv);
        crypt.extend_from_slice(&(tlv.len() as u32).to_le_bytes());
        crypt.extend_from_slice(&[0u8; 32]);

        let crypt_path = root.0.join("multi.crypt");
        let dec_path = root.0.join("multi.zdb");
        let out_dir = root.0.join("out");
        std::fs::write(&crypt_path, &crypt).unwrap();

        let (head_len, md5_file) = zdb_extra_info_file(&crypt_path).unwrap();
        assert_eq!(head_len, crypt_only_len as u64);
        assert_eq!(md5_file.as_deref(), Some(zdb_pwd_md5(&raw_key).as_str()));
        assert_eq!(zdb_extra_info(&crypt), Some((crypt_only_len, md5_file)));

        assert!(decrypt_zdb_file_to_file(&crypt_path, head_len, &dec_path, &raw_key).unwrap());
        let files = unpack_zdb4_file_to_dir(&dec_path, &out_dir).unwrap();
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].0, "1001.db");
        assert_eq!(files[1].0, "1002.db");
        assert_eq!(files[2].0, "group_2003.db");
        assert_eq!(std::fs::read(&files[0].1).unwrap(), d1);
        assert_eq!(std::fs::read(&files[1].1).unwrap(), d2);
        assert_eq!(std::fs::read(&files[2].1).unwrap(), d3);

        let dec_mem = decrypt_zdb_container(&crypt[..crypt_only_len], &raw_key).unwrap();
        let files_mem = unpack_zdb4(&dec_mem).unwrap();
        assert_eq!(files_mem.len(), 3);
        for (idx, (name, bytes)) in files_mem.iter().enumerate() {
            assert_eq!(name, &files[idx].0);
            assert_eq!(bytes, &std::fs::read(&files[idx].1).unwrap());
        }
    }

    #[test]
    fn streaming_zdb4_0_xz_multi_file_with_trailing_junk_and_yz_boundary() {
        let root = Fixture::new();
        let f1 = make_pattern_bytes(b"AlphaFile1_", 50 * 1024);
        let f2 = make_pattern_bytes(b"BravoFile2_", 70 * 1024);
        let f3 = make_pattern_bytes(b"Charlie3__", 40 * 1024);

        let mut payload = XZ_MULTI_160K.to_vec();
        payload.extend_from_slice(b"\0\0rac-sau-YZ-khong-hop-le");
        let entries = [
            ("101.db", f1.as_slice()),
            ("group_202.db", f2.as_slice()),
            ("../evil/303.db", f3.as_slice()),
        ];
        let plain = build_zdb4_container(0, &entries, &payload);

        let raw_key: [u8; 32] = *b"0123456789ABCDEF0123456789ABCDEF";
        let crypt = encrypt_zdb_chunks_64k(&plain, &raw_key, &[0u8; 16]);
        let crypt_path = root.0.join("xz.crypt");
        let dec_path = root.0.join("xz.zdb");
        let out_dir = root.0.join("xz_out");
        std::fs::write(&crypt_path, &crypt).unwrap();

        assert!(decrypt_zdb_file_to_file(&crypt_path, crypt.len() as u64, &dec_path, &raw_key).unwrap());
        let files = unpack_zdb4_file_to_dir(&dec_path, &out_dir).unwrap();
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].0, "101.db");
        assert_eq!(files[1].0, "group_202.db");
        assert_eq!(files[2].0, "../evil/303.db");
        assert_eq!(files[2].1, out_dir.join("2.db"));
        assert_eq!(std::fs::read(&files[0].1).unwrap(), f1);
        assert_eq!(std::fs::read(&files[1].1).unwrap(), f2);
        assert_eq!(std::fs::read(&files[2].1).unwrap(), f3);

        // Kiểm tra "YZ" nằm đúng ranh giới 65535..65537 từ comp_start trong find_last_yz_in_file
        let boundary_path = root.0.join("yz_boundary.bin");
        let comp_start = 100u64;
        let mut blob = vec![0xAAu8; (comp_start as usize) + 131072];
        blob[(comp_start as usize) + 65535] = b'Y';
        blob[(comp_start as usize) + 65536] = b'Z';
        std::fs::write(&boundary_path, &blob).unwrap();
        let mut bf = std::fs::File::open(&boundary_path).unwrap();
        let pos = find_last_yz_in_file(&mut bf, comp_start, comp_start + 131072).unwrap();
        assert_eq!(pos, comp_start + 65537);
    }

    #[test]
    fn streaming_zdb4_1_u64_le_multi_file_over_64k() {
        let root = Fixture::new();
        let d1 = make_lcg_bytes(101, 40_000);
        let d2 = make_lcg_bytes(202, 50_000);
        let d3 = make_lcg_bytes(303, 35_000);
        let mut raw_payload = Vec::with_capacity(d1.len() + d2.len() + d3.len());
        raw_payload.extend_from_slice(&d1);
        raw_payload.extend_from_slice(&d2);
        raw_payload.extend_from_slice(&d3);

        let entries = [("a.db", d1.as_slice()), ("empty.db", &[]), ("b.db", d3.as_slice())];
        let mut raw_with_empty = Vec::new();
        raw_with_empty.extend_from_slice(&d1);
        raw_with_empty.extend_from_slice(&d3);
        let _ = raw_payload;
        let plain = build_zdb4_container(1, &entries, &raw_with_empty);
        assert!(plain.len() > 65536);

        // Kiểm tra thêm một biến thể 3 tệp > 64 KiB đều có dữ liệu
        let entries3 = [("f1.db", d1.as_slice()), ("f2.db", d2.as_slice()), ("f3.db", d3.as_slice())];
        let mut payload3 = Vec::with_capacity(d1.len() + d2.len() + d3.len());
        payload3.extend_from_slice(&d1);
        payload3.extend_from_slice(&d2);
        payload3.extend_from_slice(&d3);
        let plain3 = build_zdb4_container(1, &entries3, &payload3);

        let k32: Vec<u8> = (0u8..32).map(|i| i.wrapping_mul(17).wrapping_add(5)).collect();
        let hex32: String = k32.iter().map(|b| format!("{b:02X}")).collect();
        let mut iv = [0u8; 16];
        iv.copy_from_slice(&hex32.as_bytes()[32..48]);

        let crypt3 = encrypt_zdb_chunks_64k(&plain3, &hex32.as_bytes()[..32], &iv);
        let crypt_path = root.0.join("v41.crypt");
        let dec_path = root.0.join("v41.zdb");
        let out_dir = root.0.join("v41_out");
        std::fs::write(&crypt_path, &crypt3).unwrap();

        assert!(decrypt_zdb_file_to_file(&crypt_path, crypt3.len() as u64, &dec_path, &k32).unwrap());
        let files = unpack_zdb4_file_to_dir(&dec_path, &out_dir).unwrap();
        assert_eq!(files.len(), 3);
        assert_eq!(std::fs::read(&files[0].1).unwrap(), d1);
        assert_eq!(std::fs::read(&files[1].1).unwrap(), d2);
        assert_eq!(std::fs::read(&files[2].1).unwrap(), d3);

        // Tệp 0 byte giữa chừng trong ZDB4.1
        let dec_empty = root.0.join("v41_empty.zdb");
        let out_empty = root.0.join("v41_empty_out");
        std::fs::write(&dec_empty, &plain).unwrap();
        let files_e = unpack_zdb4_file_to_dir(&dec_empty, &out_empty).unwrap();
        assert_eq!(files_e.len(), 3);
        assert_eq!(std::fs::read(&files_e[0].1).unwrap(), d1);
        assert!(std::fs::read(&files_e[1].1).unwrap().is_empty());
        assert_eq!(std::fs::read(&files_e[2].1).unwrap(), d3);
    }

    #[test]
    fn streaming_zdb4_cleanup_on_success_and_mid_errors() {
        let root = Fixture::new();
        {
            let guard = make_sync_work_dir(&root.0).unwrap();
            let run_path = guard.0.clone();
            assert!(run_path.is_dir());
            assert!(root.0.join("tam-dong-bo").is_dir());
            std::fs::write(run_path.join("temp.dat"), b"abc").unwrap();
            drop(guard);
            assert!(!run_path.exists());
            assert!(!root.0.join("tam-dong-bo").exists());
        }

        // Hai work dir đồng thời: huỷ 1 cái không xoá tam-dong-bo cho tới khi cái thứ 2 drop
        {
            let g1 = make_sync_work_dir(&root.0).unwrap();
            let g2 = make_sync_work_dir(&root.0).unwrap();
            let p1 = g1.0.clone();
            let p2 = g2.0.clone();
            drop(g1);
            assert!(!p1.exists());
            assert!(p2.exists());
            assert!(root.0.join("tam-dong-bo").is_dir());
            drop(g2);
            assert!(!p2.exists());
            assert!(!root.0.join("tam-dong-bo").exists());
        }

        // 1) XZ hỏng giữa chừng -> giai_nen_xz_that_bai, không còn tệp rác
        let mut bad_xz = vec![0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00];
        bad_xz.extend_from_slice(&[0xffu8; 32]);
        bad_xz.extend_from_slice(b"YZ");
        let zdb_bad_xz = build_zdb4_container(0, &[("a.db", &[1u8; 10])], &bad_xz);
        let p_bad_xz = root.0.join("bad_xz.zdb");
        let o_bad_xz = root.0.join("out_bad_xz");
        std::fs::write(&p_bad_xz, &zdb_bad_xz).unwrap();
        assert_eq!(
            unpack_zdb4_file_to_dir(&p_bad_xz, &o_bad_xz),
            Err("giai_nen_xz_that_bai")
        );
        assert_eq!(std::fs::read_dir(&o_bad_xz).unwrap().count(), 0);

        // 2) XZ thiếu chân "YZ" -> thieu_chan_xz
        let no_yz = vec![0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00, 1, 2, 3, 4];
        let zdb_no_yz = build_zdb4_container(0, &[("a.db", &[1u8; 4])], &no_yz);
        let p_no_yz = root.0.join("no_yz.zdb");
        let o_no_yz = root.0.join("out_no_yz");
        std::fs::write(&p_no_yz, &zdb_no_yz).unwrap();
        assert_eq!(
            unpack_zdb4_file_to_dir(&p_no_yz, &o_no_yz),
            Err("thieu_chan_xz")
        );

        // 3) Sai khoá -> decrypt_zdb_file_to_file trả Ok(false), unpack trả sai_dinh_dang_zdb4
        let valid_zdb = build_zdb4_container(0, &[("a.db", &[9u8; 64])], &[9u8; 64]);
        let right_key: [u8; 16] = *b"right-key-123456";
        let wrong_key: [u8; 16] = *b"wrong-key-654321";
        let hex_r: String = right_key.iter().map(|b| format!("{b:02X}")).collect();
        let crypt_ok = encrypt_zdb_chunks_64k(&valid_zdb, &hex_r.as_bytes()[..32], &[0u8; 16]);
        let p_crypt = root.0.join("wrong.crypt");
        let p_dec = root.0.join("wrong.zdb");
        let o_wrong = root.0.join("out_wrong");
        std::fs::write(&p_crypt, &crypt_ok).unwrap();
        assert_eq!(
            decrypt_zdb_file_to_file(&p_crypt, crypt_ok.len() as u64, &p_dec, &wrong_key).unwrap(),
            false
        );
        assert_eq!(
            unpack_zdb4_file_to_dir(&p_dec, &o_wrong),
            Err("sai_dinh_dang_zdb4")
        );

        // 4) Payload cụt giữa tệp thứ 2 -> chỉ trả tệp 1, tệp cắt dở 1.db bị xoá
        let mut trunc_payload = vec![5u8; 100];
        trunc_payload.extend_from_slice(&[6u8; 50]); // tệp 2 cần 200 byte
        let zdb_trunc = build_zdb4_container(
            0,
            &[("ok.db", &[5u8; 100]), ("cut.db", &[6u8; 200])],
            &trunc_payload,
        );
        let p_trunc = root.0.join("trunc.zdb");
        let o_trunc = root.0.join("out_trunc");
        std::fs::write(&p_trunc, &zdb_trunc).unwrap();
        let trunc_files = unpack_zdb4_file_to_dir(&p_trunc, &o_trunc).unwrap();
        assert_eq!(trunc_files.len(), 1);
        assert_eq!(trunc_files[0].0, "ok.db");
        assert_eq!(std::fs::read(&trunc_files[0].1).unwrap(), vec![5u8; 100]);
        assert!(!o_trunc.join("1.db").exists());
    }

    #[test]
    fn sqlite_chunked_import_and_path_sender_scan() {
        let root = Fixture::new();
        let db_path = root.0.join("chunk_test.db");
        let own_uid = "900000000000001393";
        let own_uin = "900000311";

        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE ChatContent (SenderId INTEGER, CliMsgId INTEGER, GlbMsgId INTEGER, MsgStatus INTEGER, MsgType INTEGER, TimeStamp INTEGER, MsgContent TEXT, BinNet BLOB);",
            )
            .unwrap();
            {
                let mut ins = conn
                    .prepare("INSERT INTO ChatContent VALUES (?1, ?2, ?3, 0, 0, ?4, ?5, NULL)")
                    .unwrap();
                for i in 0..1205i64 {
                    let sender: i64 = match i % 5 {
                        0 => 900000311,   // own_uin
                        1 => 443490570,   // peer UIN 1
                        2 => 910000325,   // peer UIN 2
                        3 => 0,           // outgoing 0
                        _ => 123,         // short id (< 5 digits)
                    };
                    let ts = 1_700_000_000_000i64 + i;
                    let text = format!("tin nhan thu {i}");
                    ins.execute(rusqlite::params![sender, i + 1, 5000 + i, ts, text])
                        .unwrap();
                }
            }
            conn.execute_batch("COMMIT;").unwrap();
        }

        let mut uins = collect_sqlite_sender_uins_path(&db_path, own_uid, own_uin);
        uins.sort_unstable();
        assert_eq!(uins, vec![443490570, 910000325]);

        let mut sender_map = HashMap::new();
        sender_map.insert("910000325".to_owned(), "999888777666555444".to_owned());

        let conn = Connection::open(&db_path).unwrap();
        let mut chunk_lengths = Vec::new();
        let mut all_chunk_msgs = Vec::new();
        let schema_chunks = sqlite_import_conn_chunks(
            &conn,
            true,
            "grp-1",
            own_uid,
            own_uin,
            Some(&sender_map),
            500,
            |chunk| {
                let arr = chunk["groupMsgs"].as_array().unwrap().clone();
                chunk_lengths.push(arr.len());
                all_chunk_msgs.extend(arr);
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(chunk_lengths, vec![500, 500, 205]);
        assert_eq!(all_chunk_msgs.len(), 1205);

        let db_bytes = std::fs::read(&db_path).unwrap();
        let (full_batch, full_schema) =
            import_sqlite_db_bytes(&db_bytes, true, "grp-1", own_uid, own_uin, Some(&sender_map))
                .unwrap();
        assert_eq!(schema_chunks, full_schema);
        assert_eq!(all_chunk_msgs, *full_batch["groupMsgs"].as_array().unwrap());
    }

    fn write_test_chat_db(path: &Path, rows: &[(i64, i64, i64, i64, &str)]) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE ChatContent (SenderId INTEGER, CliMsgId INTEGER, GlbMsgId INTEGER, MsgStatus INTEGER, MsgType INTEGER, TimeStamp INTEGER, MsgContent TEXT, BinNet BLOB);",
        )
        .unwrap();
        {
            let mut ins = conn
                .prepare("INSERT INTO ChatContent VALUES (?1, ?2, ?3, 0, 0, ?4, ?5, NULL)")
                .unwrap();
            for (sender, cli_id, glb_id, ts, text) in rows {
                ins.execute(rusqlite::params![sender, cli_id, glb_id, ts, text])
                    .unwrap();
            }
        }
        conn.execute_batch("COMMIT;").unwrap();
    }

    #[tokio::test]
    async fn sync_checkpoint_saves_loads_and_sends_from_seq_id_in_pull_mobile_msg() {
        let evs = extract_mobile_sync_controls(&json!({
            "controls": [{
                "content": {
                    "act_type": "syncmsgmb",
                    "act": "syncmsg_info",
                    "data": "{\"url\":\"https://f.zalo.me/inc.crypt\",\"file_name\":\"inc.zdb\",\"encrypted_key\":\"ek==\",\"checksum\":\"cs\",\"fromSeqId\":1700000060000,\"isFullTransfer\":\"false\"}"
                }
            }]
        }));
        assert_eq!(
            evs,
            vec![MobileSyncControlEvent::BackupReady {
                url: "https://f.zalo.me/inc.crypt".into(),
                file_name: "inc.zdb".into(),
                encrypted_key: "ek==".into(),
                checksum: "cs".into(),
                from_seq_id: Some(1_700_000_060_000),
                is_full_transfer: Some(false),
            }]
        );

        let pulled_params: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let pulled_clone = pulled_params.clone();
        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/api/message/pull_mobile_msg",
                    get(move |uri: Uri| {
                        let pulled = pulled_clone.clone();
                        async move {
                            if let Some(body) = reqwest::Url::parse(&format!("http://localhost{uri}"))
                                .ok()
                                .and_then(|u| {
                                    u.query_pairs()
                                        .find(|(k, _)| k == "params")
                                        .map(|(_, v)| v.into_owned())
                                })
                                .and_then(|enc| crypto::postlogin(&json!({"data": enc}), KEY).ok())
                            {
                                pulled.lock().unwrap().push(body);
                            }
                            Json(json!({"error_code": 0, "data": {}}))
                        }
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
                    "/api/conv/autodelete/getConvers",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": {"convers": []}});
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
                )
                .route(
                    "/api/social/friend/getfriends",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": []});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                )
                .route(
                    "/api/group/getlg/v4",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": {"gridVerMap": {}}});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                ),
        )
        .await;

        let root = Fixture::new();
        let store = Arc::new(Store::open(&root.0, "1000").unwrap());
        let mut watermarks = HashMap::new();
        watermarks.insert("user:u1".to_owned(), (5u64, 1_700_000_120_000i64));
        let cp = crate::store::SyncCheckpoint {
            last_seq_id: 1_700_000_120_000,
            last_sync_at: 1_700_000_120,
            full_completed: true,
            thread_watermarks: watermarks,
        };
        store.save_sync_checkpoint(&cp).unwrap();
        assert_eq!(store.get_sync_checkpoint().unwrap(), cp);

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
        ps.set_timeouts_for_test(Duration::from_millis(60), Duration::from_millis(60));
        ps.start().unwrap();

        tokio::time::timeout(Duration::from_secs(3), async {
            while ps.status()["busy"] == true {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let captured = pulled_params.lock().unwrap();
        assert!(!captured.is_empty(), "pull_mobile_msg must be called");
        assert_eq!(
            captured[0]["from_seq_id"].as_i64(),
            Some(1_700_000_060_000)
        );
        assert_eq!(captured[0]["min_seq_id"].as_i64(), Some(0));
    }

    #[tokio::test]
    async fn pc_fast_skip_skips_unchanged_dbs_and_only_reads_new_rows() {
        let root = Fixture::new();
        let store = Arc::new(Store::open(&root.0, "1000").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Arc::new(Ingress::new(store.clone(), hub, hooks, "1000".into()));

        // Pre-populate u1 (3 msgs) and u2 (2 older msgs)
        for i in 1..=3i64 {
            store
                .record(
                    "user",
                    "u1",
                    &json!({
                        "id": format!("u1-m{i}"),
                        "client_id": format!("{i}"),
                        "sender_id": "u1",
                        "text": format!("u1 cu {i}"),
                        "time": 1_700_000_090 + i,
                        "is_self": false,
                    }),
                )
                .unwrap();
        }
        for i in 1..=2i64 {
            store
                .record(
                    "user",
                    "u2",
                    &json!({
                        "id": format!("u2-m{i}"),
                        "client_id": format!("{i}"),
                        "sender_id": "u2",
                        "text": format!("u2 cu {i}"),
                        "time": 1_700_000_100 + i * 5,
                        "is_self": false,
                    }),
                )
                .unwrap();
        }

        let mut watermarks = HashMap::new();
        watermarks.insert("user:u1".to_owned(), (3u64, 1_700_000_100_000i64));
        watermarks.insert("user:u2".to_owned(), (2u64, 1_700_000_110_000i64));
        store
            .save_sync_checkpoint(&crate::store::SyncCheckpoint {
                last_seq_id: 1_700_000_110_000,
                last_sync_at: 1_700_000_110,
                full_completed: true,
                thread_watermarks: watermarks,
            })
            .unwrap();

        let run_dir = root.0.join("tam-dong-bo").join("run-fast-skip");
        let db1 = run_dir.join("dbs").join("111.db");
        let db2 = run_dir.join("dbs").join("222.db");
        write_test_chat_db(
            &db1,
            &[
                (111, 1, 1, 1_700_000_091_000, "u1 cu 1"),
                (111, 2, 2, 1_700_000_095_000, "u1 cu 2"),
                (111, 3, 3, 1_700_000_100_000, "u1 cu 3"),
            ],
        );
        // u2 has 2 old rows (below 1_700_000_110_000 - 60_000 = 1_700_000_050_000) + 2 new rows
        write_test_chat_db(
            &db2,
            &[
                (222, 1, 101, 1_700_000_010_000, "u2 rat cu 1"),
                (222, 2, 102, 1_700_000_020_000, "u2 rat cu 2"),
                (222, 3, 103, 1_700_000_290_000, "u2 moi 3"),
                (222, 4, 104, 1_700_000_300_000, "u2 moi 4"),
            ],
        );

        let manifest = PendingImportManifest {
            version: 1,
            own: "1000".into(),
            own_uin: "".into(),
            created_at: auth::now() as i64,
            file_name: "b.zdb".into(),
            from_seq_id: 0,
            is_full_transfer: false,
            uin_to_uid: HashMap::new(),
            files: vec![
                PendingImportFile {
                    name: "111.db".into(),
                    is_group: false,
                    thread_id: "u1".into(),
                    rel_path: "dbs/111.db".into(),
                },
                PendingImportFile {
                    name: "222.db".into(),
                    is_group: false,
                    thread_id: "u2".into(),
                    rel_path: "dbs/222.db".into(),
                },
            ],
        };

        let fake = FakeZalo::spawn(Router::new()).await;
        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let session: Session = serde_json::from_value(json!({
            "uid": "1000",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "dev-1",
        }))
        .unwrap();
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

        let mut timings = ImportTimings::default();
        let (added, _enriched, threads, completed_all) = ps
            .import_from_manifest_dir(&run_dir, &manifest, "1000", &mut timings)
            .await
            .unwrap();

        assert!(completed_all);
        assert_eq!(timings.dbs_total, 2);
        assert_eq!(timings.dbs_skipped, 1);
        assert_eq!(timings.dbs_imported, 1);
        assert_eq!(timings.rows_read, 2);
        assert_eq!(added, 2);
        assert!(threads.contains(&("user".to_owned(), "u2".to_owned())));
        assert!(!run_dir.exists());

        let (u2_msgs, _) = store.history("user", "u2", 20, 0, None).unwrap();
        assert_eq!(u2_msgs.len(), 4);
        let cp_after = store.get_sync_checkpoint().unwrap();
        assert_eq!(
            cp_after.thread_watermarks.get("user:u2"),
            Some(&(4u64, 1_700_000_300_000i64))
        );
        assert_eq!(cp_after.last_seq_id, 1_700_000_300_000);
    }

    #[tokio::test]
    async fn resumable_import_continues_after_session_shutdown_without_reimporting_done_dbs() {
        let root = Fixture::new();
        let run_dir = root.0.join("tam-dong-bo").join("run-resume-test");
        std::fs::create_dir_all(run_dir.join("dbs")).unwrap();

        write_test_chat_db(
            &run_dir.join("dbs").join("a.db"),
            &[(10, 1, 1, 1_700_000_010_000, "tin da xong")],
        );
        write_test_chat_db(
            &run_dir.join("dbs").join("b.db"),
            &[
                (20, 2, 2, 1_700_000_020_000, "tin can bu 1"),
                (20, 3, 3, 1_700_000_030_000, "tin can bu 2"),
            ],
        );
        std::fs::write(run_dir.join("done.log"), "a.db\n").unwrap();

        let manifest = PendingImportManifest {
            version: 1,
            own: "1000".into(),
            own_uin: "".into(),
            created_at: auth::now() as i64,
            file_name: "r.zdb".into(),
            from_seq_id: 0,
            is_full_transfer: true,
            uin_to_uid: HashMap::new(),
            files: vec![
                PendingImportFile {
                    name: "a.db".into(),
                    is_group: false,
                    thread_id: "ua".into(),
                    rel_path: "dbs/a.db".into(),
                },
                PendingImportFile {
                    name: "b.db".into(),
                    is_group: false,
                    thread_id: "ub".into(),
                    rel_path: "dbs/b.db".into(),
                },
            ],
        };
        std::fs::write(
            run_dir.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();

        let fake = FakeZalo::spawn(Router::new()).await;
        let make_ps = |valid_flag: bool| {
            let endpoints = ZaloEndpoints::loopback(fake.addr);
            let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
            let session: Session = serde_json::from_value(json!({
                "uid": "1000",
                "zpw_sek": "fake-cookie",
                "zpw_enk": KEY,
                "device_id": "dev-1",
            }))
            .unwrap();
            let store = Arc::new(Store::open(&root.0, "1000").unwrap());
            let hub = Arc::new(EventHub::default());
            let sub = hub.subscribe(None).unwrap();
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
                Arc::new(AtomicBool::new(valid_flag)),
                Arc::new(Mutex::new(None)),
            ));
            (ps, store, sub)
        };

        // Shutdown interrupts without deleting run_dir or b.db
        let (ps1, _store1, _sub1) = make_ps(true);
        ps1.shutdown();
        let mut t1 = ImportTimings::default();
        let (added1, _, _, completed1) = ps1
            .import_from_manifest_dir(&run_dir, &manifest, "1000", &mut t1)
            .await
            .unwrap();
        assert!(!completed1);
        assert_eq!(added1, 0);
        assert!(run_dir.join("manifest.json").exists());
        assert!(run_dir.join("dbs").join("b.db").exists());

        // New PhoneSync after restart/re-login resumes via spawn_resume_if_pending
        let (ps2, store2, sub2) = make_ps(true);
        ps2.spawn_resume_if_pending();

        let ev = tokio::time::timeout(Duration::from_secs(3), sub2.next())
            .await
            .unwrap();
        assert_eq!(ev["type"], "history_imported");
        assert_eq!(ev["added"], 2);

        tokio::time::timeout(Duration::from_secs(2), async {
            while run_dir.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let (ua_msgs, _) = store2.history("user", "ua", 10, 0, None).unwrap();
        assert!(ua_msgs.is_empty(), "a.db in done.log must not be re-imported");
        let (ub_msgs, _) = store2.history("user", "ub", 10, 0, None).unwrap();
        assert_eq!(ub_msgs.len(), 2);
        assert!(store2.get_sync_checkpoint().unwrap().full_completed);
    }

    #[tokio::test]
    async fn pha_may_chu_ingests_ttl_messages_via_lp_autodelete_and_last_msgs() {
        let lp_calls = Arc::new(AtomicUsize::new(0));
        let lp_calls_c = lp_calls.clone();
        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/lp_chat/",
                    get(move || {
                        let c = lp_calls_c.clone();
                        async move {
                            let n = c.fetch_add(1, Ordering::Relaxed);
                            let data = if n == 0 {
                                json!({
                                    "error_code": 0,
                                    "data": {
                                        "more": 0,
                                        "lastActionId": "50",
                                        "msgs": [{
                                            "msgId": "lp-ttl-1",
                                            "uidFrom": "peer-lp-ttl",
                                            "idTo": "1000",
                                            "content": "tin tu huy lp",
                                            "ts": 1_700_000_400_000_i64,
                                            "ttl": 30000
                                        }],
                                        "ttlMsgs": [{
                                            "msgId": "lp-ttl-2",
                                            "uidFrom": "peer-lp-ttl",
                                            "idTo": "1000",
                                            "content": "tin ttlMsgs lp",
                                            "ts": 1_700_000_405_000_i64,
                                            "msgTtl": 60000
                                        }]
                                    }
                                })
                            } else {
                                json!({"error_code": 0, "data": {"more": 0, "msgs": []}})
                            };
                            Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                        }
                    }),
                )
                .route(
                    "/api/social/friend/getfriends",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": []});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                )
                .route(
                    "/api/group/getlg/v4",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": {"gridVerMap": {}}});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                )
                .route(
                    "/api/conv/autodelete/getConvers",
                    get(|| async {
                        let data = json!({
                            "error_code": 0,
                            "data": {
                                "convers": [
                                    {"destId": "peer-ad-1", "isGroup": 0, "ttl": 86400},
                                    {"destId": "grp-ad-1", "isGroup": 1, "ttl": 3600}
                                ]
                            }
                        });
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                )
                .route(
                    "/api/preloadconvers/get-last-msgs",
                    get(|uri: Uri| async move {
                        let req_map = reqwest::Url::parse(&format!("http://localhost{uri}"))
                            .ok()
                            .and_then(|u| {
                                u.query_pairs()
                                    .find(|(k, _)| k == "params")
                                    .map(|(_, v)| v.into_owned())
                            })
                            .and_then(|enc| crypto::postlogin(&json!({"data": enc}), KEY).ok())
                            .and_then(|b| {
                                b.get("threadIdLocalMsgId")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned)
                            })
                            .unwrap_or_default();
                        let data = if req_map.contains("peer-ad-1_0")
                            && req_map.contains("grp-ad-1_1")
                        {
                            json!({
                                "error_code": 0,
                                "data": {
                                    "lastMsgs": {
                                        "peer-ad-1_0": {
                                            "msgId": "lm-ad-1",
                                            "uidFrom": "peer-ad-1",
                                            "idTo": "1000",
                                            "content": "tin autodelete 1-1",
                                            "ts": 1_700_000_410_000_i64,
                                            "ttl": 86400
                                        }
                                    },
                                    "groupTtlMsgs": [{
                                        "msgId": "lm-grp-ad-1",
                                        "uidFrom": "member-1",
                                        "idTo": "grp-ad-1",
                                        "content": "tin autodelete nhom",
                                        "ts": 1_700_000_415_000_i64,
                                        "ttl": 3600
                                    }]
                                }
                            })
                        } else {
                            json!({"error_code": 0, "data": {"msgs": []}})
                        };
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

        let root = Fixture::new();
        let store = Arc::new(Store::open(&root.0, "1000").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Arc::new(Ingress::new(store.clone(), hub, hooks, "1000".into()));
        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let session: Session = serde_json::from_value(json!({
            "uid": "1000",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "dev-1",
            "poll_msg_urls": [format!("http://{}/lp_chat", fake.addr)]
        }))
        .unwrap();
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

        let (added, _enriched, _threads) = ps.run_server_and_cloud_phases().await;
        assert_eq!(added, 4);

        let (lp_msgs, _) = store.history_with_options("user", "peer-lp-ttl", 10, 0, None, true).unwrap();
        assert_eq!(lp_msgs.len(), 2);
        assert!(lp_msgs.iter().any(|m| m["id"] == "lp-ttl-1" && m["ttl"] == 30000));
        assert!(lp_msgs.iter().any(|m| m["id"] == "lp-ttl-2" && m["ttl"] == 60000));

        let (ad_user_msgs, _) = store.history_with_options("user", "peer-ad-1", 10, 0, None, true).unwrap();
        assert_eq!(ad_user_msgs.len(), 1);
        assert_eq!(ad_user_msgs[0]["ttl"], 86400);

        let (ad_grp_msgs, _) = store.history_with_options("group", "grp-ad-1", 10, 0, None, true).unwrap();
        assert_eq!(ad_grp_msgs.len(), 1);
        assert_eq!(ad_grp_msgs[0]["ttl"], 3600);
    }

    #[tokio::test]
    async fn signal_wait_survives_b129_transfer_error_syncmsg_info_transfer_error_and_extends_on_progress() {
        // 1) Unit checks for parse_sync_control_item_detailed (snake_case + camelCase + err==0)
        let snake = json!({
            "content": {
                "act_type": "syncmsgmb",
                "act": "transfer_error",
                "data": serde_json::to_string(&json!({
                    "error_code": 502,
                    "error_message": "NOI_DUNG_LOI_BI_MAT",
                    "sync_id": "sid-snake-1",
                    "is_last": 0,
                    "batch_type": 1,
                    "progress": 42
                })).unwrap()
            }
        });
        let (_, _, ev_snake, st_snake) = parse_sync_control_item_detailed(&snake);
        assert_eq!(
            ev_snake,
            Some(MobileSyncControlEvent::SyncV2Error {
                sync_id: "sid-snake-1".into(),
                err: 502,
                message: "NOI_DUNG_LOI_BI_MAT".into(),
                is_last: false,
            })
        );
        let st_snake = st_snake.unwrap();
        assert_eq!(st_snake.act_type, "syncmsgmb");
        assert_eq!(st_snake.err_code, Some(502));
        assert!(st_snake.has_sync_id);
        assert_eq!(st_snake.batch_type, Some(1));
        assert_eq!(st_snake.is_last, Some(false));
        assert_eq!(st_snake.progress, Some(42));
        assert!(!st_snake.has_url);
        assert!(st_snake.keys.contains(&"error_code".to_owned()));
        assert!(st_snake.keys.contains(&"error_message".to_owned()));
        assert!(st_snake.keys.contains(&"sync_id".to_owned()));
        assert!(!st_snake.keys.iter().any(|k| k.contains("NOI_DUNG_LOI_BI_MAT") || k.contains("sid-snake-1")));

        let camel_ok = json!({
            "content": {
                "actType": "transfer_sync2",
                "act": "transfer_error",
                "data": serde_json::to_string(&json!({
                    "errorCode": 0,
                    "errorMessage": "Transfer message success",
                    "syncId": "sid-camel-2",
                    "isLast": true,
                    "batchType": 2,
                    "url": "https://secret.zalo.me/file.zdb"
                })).unwrap()
            }
        });
        let (_, _, ev_camel, st_camel) = parse_sync_control_item_detailed(&camel_ok);
        assert_eq!(
            ev_camel,
            Some(MobileSyncControlEvent::SyncV2Error {
                sync_id: "sid-camel-2".into(),
                err: 0,
                message: "Transfer message success".into(),
                is_last: false,
            })
        );
        let st_camel = st_camel.unwrap();
        assert_eq!(st_camel.err_code, Some(0));
        assert!(st_camel.has_sync_id);
        assert_eq!(st_camel.batch_type, Some(2));
        assert_eq!(st_camel.is_last, Some(true));
        assert!(st_camel.has_url);
        assert!(st_camel.keys.contains(&"errorCode".to_owned()));
        assert!(st_camel.keys.contains(&"errorMessage".to_owned()));
        assert!(st_camel.keys.contains(&"url".to_owned()));
        assert!(!st_camel.keys.iter().any(|k| k.contains("secret") || k.contains("Transfer")));

        // 2) End-to-end b129 sequence with real encrypted ZDB4.0 container
        let root = Fixture::new();
        let rsa_pre = load_or_create_rsa_identity(&root.0).unwrap();
        let raw_aes_key: [u8; 16] = *b"zalo-b129-key123";
        let src_db = root.0.join("src_b129.db");
        write_test_chat_db(
            &src_db,
            &[(2001, 21, 7001, 1_700_000_010_000, "tin b129 tu backup")],
        );
        let db_bytes = std::fs::read(&src_db).unwrap();
        let _ = std::fs::remove_file(&src_db);
        let plain_zdb = build_zdb4_container(0, &[("901.db", db_bytes.as_slice())], &db_bytes);
        let hex_key: String = raw_aes_key.iter().map(|b| format!("{b:02X}")).collect();
        let crypt_zdb = encrypt_zdb_chunks_64k(&plain_zdb, &hex_key.as_bytes()[..32], &[0u8; 16]);
        let enc_key_b64 = STANDARD.encode(rsa_pre.encrypt_pkcs1v15_for_test(&raw_aes_key));

        let pull_hits = Arc::new(AtomicUsize::new(0));
        let ph = pull_hits.clone();
        let zdb_clone = crypt_zdb.clone();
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
                    get(|| async { Json(json!({"error_code": 0, "data": {}})) }),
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
                    "/backup_b129.zdb.crypt",
                    get(move || {
                        let zdb = zdb_clone.clone();
                        async move { zdb }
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
                    "/api/conv/autodelete/getConvers",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": {"convers": []}});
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
                )
                .route(
                    "/api/social/friend/getfriends",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": []});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                )
                .route(
                    "/api/group/getlg/v4",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": {"gridVerMap": {}}});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                ),
        )
        .await;

        let make_ps = |r: &Fixture| {
            let endpoints = ZaloEndpoints::loopback(fake.addr);
            let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
            let session: Session = serde_json::from_value(json!({
                "uid": "1000",
                "zpw_sek": "fake-cookie",
                "zpw_enk": KEY,
                "device_id": "dev-1",
                "poll_msg_urls": [format!("http://{}/lp_chat", fake.addr)]
            }))
            .unwrap();
            let store = Arc::new(Store::open(&r.0, "1000").unwrap());
            let hub = Arc::new(EventHub::default());
            let hooks = Webhooks::open(&r.0, &json!({}));
            let ingress = Arc::new(Ingress::new(store, hub, hooks, "1000".into()));
            let contacts = Arc::new(Contacts::new(
                http.clone(),
                endpoints.clone(),
                session.clone(),
                (24, 697),
            ));
            Arc::new(PhoneSync::new(
                r.0.clone(),
                session,
                endpoints,
                http,
                (24, 697),
                ingress,
                contacts,
                Arc::new(AtomicBool::new(true)),
                Arc::new(Mutex::new(None)),
            ))
        };

        let ps = make_ps(&root);
        ps.set_signal_timeouts_for_test(
            Duration::from_millis(500),
            Duration::from_millis(200),
            Duration::from_millis(1500),
            Duration::from_millis(150),
            Duration::from_secs(120),
        );
        ps.start().unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while pull_hits.load(Ordering::Relaxed) < 1 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();

        ps.handle_control_batch(&json!({
            "_ws_cmd": 601,
            "controls": [{"content": {"act_type": "syncmsgmb", "act": "user_confirm", "data": "{\"user_action\":1}"}}]
        }));
        tokio::time::sleep(Duration::from_millis(110)).await;
        ps.handle_control_batch(&json!({
            "_ws_cmd": 601,
            "controls": [{"content": {"act_type": "syncmsgmb", "act": "user_confirm", "data": "{\"user_action\":2}"}}]
        }));
        tokio::time::sleep(Duration::from_millis(110)).await;
        assert_eq!(
            ps.status()["busy"],
            true,
            "user_confirm(2) must extend cho_goi beyond initial idle timeout"
        );

        ps.handle_control_batch(&json!({
            "_ws_cmd": 601,
            "controls": [{"content": {"act_type": "syncmsgmb", "act": "transfer_error", "data": "{\"errorCode\":502,\"errorMessage\":\"transient\"}"}}]
        }));
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(ps.status()["busy"], true);

        let backup_url = format!("http://{}/backup_b129.zdb.crypt", fake.addr);
        ps.handle_control_batch(&json!({
            "_ws_cmd": 601,
            "controls": [{"content": {"act_type": "syncmsgmb", "act": "syncmsg_info", "data": json!({
                "url": backup_url,
                "file_name": "901.db",
                "encrypted_key": enc_key_b64
            }).to_string()}}]
        }));
        ps.handle_control_batch(&json!({
            "_ws_cmd": 601,
            "controls": [{"content": {"act_type": "syncmsgmb", "act": "transfer_error", "data": "{\"errorCode\":0,\"errorMessage\":\"Transfer message success\"}"}}]
        }));

        tokio::time::timeout(Duration::from_secs(3), async {
            while ps.status()["busy"] == true {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let st_done = ps.status();
        assert_eq!(st_done["stage"], "done", "{st_done}");
        assert!(st_done["added_messages"].as_u64().unwrap() >= 1, "{st_done}");
        assert_eq!(st_done["last_error"], "", "{st_done}");
        assert!(
            st_done["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e == "transfer_done_ok"),
            "{st_done}"
        );

        // 3) Terminal transfer_error (isLast: 1, errorCode: 1105) exits cho_goi quickly (< idle)
        let root_term = Fixture::new();
        let ps_term = make_ps(&root_term);
        ps_term.set_signal_timeouts_for_test(
            Duration::from_millis(500),
            Duration::from_millis(2000),
            Duration::from_millis(4000),
            Duration::from_millis(400),
            Duration::from_secs(120),
        );
        let hits_before_term = pull_hits.load(Ordering::Relaxed);
        ps_term.start().unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while pull_hits.load(Ordering::Relaxed) == hits_before_term {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        ps_term.handle_control_batch(&json!({
            "_ws_cmd": 601,
            "controls": [{"content": {"act_type": "syncmsgmb", "act": "user_confirm", "data": "{\"user_action\":1}"}}]
        }));
        tokio::time::sleep(Duration::from_millis(20)).await;
        let t_term = std::time::Instant::now();
        ps_term.handle_control_batch(&json!({
            "_ws_cmd": 601,
            "controls": [{"content": {"act_type": "syncmsgmb", "act": "transfer_error", "data": "{\"errorCode\":1105,\"isLast\":1,\"errorMessage\":\"disk full\"}"}}]
        }));
        tokio::time::timeout(Duration::from_secs(2), async {
            while ps_term.status()["busy"] == true {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            t_term.elapsed() < Duration::from_millis(1000),
            "terminal error must exit cho_goi quickly (< idle), took {:?}",
            t_term.elapsed()
        );
        assert_eq!(ps_term.status()["last_error"], "disk full");

        // 4) Non-terminal transfer_error (errorCode: 9) with NO syncmsg_info exits after error_grace (< idle)
        let root_grace = Fixture::new();
        let ps_grace = make_ps(&root_grace);
        ps_grace.set_signal_timeouts_for_test(
            Duration::from_millis(500),
            Duration::from_millis(2000),
            Duration::from_millis(4000),
            Duration::from_millis(80),
            Duration::from_secs(120),
        );
        let hits_before_grace = pull_hits.load(Ordering::Relaxed);
        ps_grace.start().unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while pull_hits.load(Ordering::Relaxed) == hits_before_grace {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        ps_grace.handle_control_batch(&json!({
            "_ws_cmd": 601,
            "controls": [{"content": {"act_type": "syncmsgmb", "act": "user_confirm", "data": "{\"user_action\":1}"}}]
        }));
        tokio::time::sleep(Duration::from_millis(20)).await;
        let t_grace = std::time::Instant::now();
        ps_grace.handle_control_batch(&json!({
            "_ws_cmd": 601,
            "controls": [{"content": {"act_type": "syncmsgmb", "act": "transfer_error", "data": "{\"errorCode\":9,\"errorMessage\":\"grace err\"}"}}]
        }));
        tokio::time::timeout(Duration::from_secs(2), async {
            while ps_grace.status()["busy"] == true {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            t_grace.elapsed() < Duration::from_millis(1000),
            "non-terminal error without batch must exit after error_grace (< idle), took {:?}",
            t_grace.elapsed()
        );
        assert_eq!(ps_grace.status()["last_error"], "grace err");
    }

    #[tokio::test]
    async fn pha_may_chu_skips_redundant_second_pass_unless_new_server_signal_arrives_and_keeps_ttl() {
        let lp_hits = Arc::new(AtomicUsize::new(0));
        let ad_hits = Arc::new(AtomicUsize::new(0));
        let lm_hits = Arc::new(AtomicUsize::new(0));
        let cm_hits = Arc::new(AtomicUsize::new(0));
        let v2_bytes = build_v2_batch_bytes("peer-late-skip", "v2-skip-1", "tin muon bo qua mc");

        let lp_c = lp_hits.clone();
        let ad_c = ad_hits.clone();
        let lm_c = lm_hits.clone();
        let cm_c = cm_hits.clone();
        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/api/message/pull_mobile_msg",
                    get(|| async { Json(json!({"error_code": 0, "data": {}})) }),
                )
                .route(
                    "/v2late_skip.bin",
                    get(move || {
                        let b = v2_bytes.clone();
                        async move { b }
                    }),
                )
                .route(
                    "/lp_chat/",
                    get(move || {
                        let c = lp_c.clone();
                        async move {
                            let n = c.fetch_add(1, Ordering::Relaxed);
                            let data = if n == 0 {
                                json!({
                                    "error_code": 0,
                                    "data": {
                                        "more": 0,
                                        "msgs": [{
                                            "msgId": "lp-ttl-skip-1",
                                            "uidFrom": "peer-ttl-skip",
                                            "idTo": "1000",
                                            "content": "tin ttl 1",
                                            "ts": 1_700_000_400_000_i64,
                                            "ttl": 30000
                                        }]
                                    }
                                })
                            } else {
                                json!({"error_code": 0, "data": {"more": 0, "msgs": []}})
                            };
                            Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                        }
                    }),
                )
                .route(
                    "/api/conv/autodelete/getConvers",
                    get(move || {
                        let c = ad_c.clone();
                        async move {
                            c.fetch_add(1, Ordering::Relaxed);
                            let data = json!({
                                "error_code": 0,
                                "data": {"convers": [{"destId": "peer-ttl-skip", "isGroup": 0, "ttl": 30000}]}
                            });
                            Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                        }
                    }),
                )
                .route(
                    "/api/preloadconvers/get-last-msgs",
                    get(move || {
                        let c = lm_c.clone();
                        async move {
                            c.fetch_add(1, Ordering::Relaxed);
                            let data = json!({"error_code": 0, "data": {"msgs": []}});
                            Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                        }
                    }),
                )
                .route(
                    "/api/cm/getrecentv2",
                    get(move || {
                        let c = cm_c.clone();
                        async move {
                            c.fetch_add(1, Ordering::Relaxed);
                            let data = json!({"error_code": 0, "data": {"msgs": [], "hasMore": 0}});
                            Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                        }
                    }),
                )
                .route(
                    "/api/social/friend/getfriends",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": []});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                )
                .route(
                    "/api/group/getlg/v4",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": {"gridVerMap": {}}});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                ),
        )
        .await;

        let root = Fixture::new();
        let store = Arc::new(Store::open(&root.0, "1000").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Arc::new(Ingress::new(store.clone(), hub, hooks, "1000".into()));
        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let session: Session = serde_json::from_value(json!({
            "uid": "1000",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "dev-1",
            "send2me_id": "s2m-1000",
            "poll_msg_urls": [format!("http://{}/lp_chat", fake.addr)]
        }))
        .unwrap();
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
        ps.set_signal_timeouts_for_test(
            Duration::from_millis(50),
            Duration::from_millis(50),
            Duration::from_millis(200),
            Duration::from_millis(25),
            Duration::from_secs(60),
        );

        // Run sync #1 (no backup): pha_may_chu runs once, ingests TTL message, ad_hits == 1
        ps.start().unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while ps.status()["busy"] == true {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        assert_eq!(lp_hits.load(Ordering::Relaxed), 1);
        assert_eq!(ad_hits.load(Ordering::Relaxed), 1);
        assert!(lm_hits.load(Ordering::Relaxed) >= 1);
        assert!(cm_hits.load(Ordering::Relaxed) >= 1);
        let (ttl_msgs, _) = store.history_with_options("user", "peer-ttl-skip", 10, 0, None, true).unwrap();
        assert_eq!(ttl_msgs.len(), 1);
        assert_eq!(ttl_msgs[0]["ttl"], 30000);

        // Late upload_batch -> drained & imported, AND pha_may_chu #2 is SKIPPED
        let late_url = format!("http://{}/v2late_skip.bin", fake.addr);
        ps.handle_control_batch(&json!({
            "_ws_cmd": 603,
            "controls": [{
                "content": {
                    "act_type": "transfer_sync2",
                    "act": "upload_batch",
                    "data": json!({"syncId":"s-skip","err":0,"msgUrl":late_url,"isLast":1}).to_string()
                }
            }]
        }));
        tokio::time::timeout(Duration::from_secs(3), async {
            while ps.status()["busy"] == true {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let threads = store.threads().unwrap();
        assert!(
            threads.iter().any(|t| t["thread_id"] == "peer-late-skip"),
            "late upload_batch must be imported: {threads:?}"
        );
        assert_eq!(lp_hits.load(Ordering::Relaxed), 1);
        assert_eq!(ad_hits.load(Ordering::Relaxed), 1);
        let st_skip = ps.status();
        assert!(
            st_skip["timings"]["pha_may_chu_bo_qua"].as_u64().unwrap_or(0) >= 1,
            "{st_skip}"
        );

        // New server message arrives -> start() runs pha_may_chu again
        ps.handle_control_batch(&json!({
            "msgs": [{
                "msgId": "new-srv-1",
                "uidFrom": "peer-x",
                "idTo": "1000",
                "content": "tin moi",
                "ts": 1_700_000_500_000_i64
            }]
        }));
        ps.start().unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while ps.status()["busy"] == true {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        assert!(lp_hits.load(Ordering::Relaxed) >= 2);
        assert_eq!(ad_hits.load(Ordering::Relaxed), 2);
        let st_resync = ps.status();
        assert_eq!(st_resync["timings"]["pha_may_chu_luot"], 1, "{st_resync}");
        assert_eq!(st_resync["timings"]["pha_may_chu_bo_qua"], 0, "{st_resync}");
    }

    #[test]
    fn sqlite_rich_media_sticker_poll_call_theme_ttl_and_local_only_roundtrip_via_ingress() {
        let root = Fixture::new();
        let db_path = root.0.join("rich_media.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE ChatContent (
                SenderId INTEGER,
                CliMsgId INTEGER,
                GlbMsgId INTEGER,
                MsgStatus INTEGER,
                MsgType INTEGER,
                TimeStamp INTEGER,
                MsgContent TEXT,
                BinNet BLOB,
                ExtInfo TEXT,
                PropertyExt TEXT,
                Ttl INTEGER,
                DName TEXT,
                LocalPath TEXT
            );",
        )
        .unwrap();

        // 1. Photo with href, thumb, width/height/hd, bare placeholder "[Hình ảnh]"
        let photo_bin = serde_json::to_vec(&json!({
            "href": "https://f1.zdn.vn/photo/ori1.jpg",
            "thumb": "https://f1.zdn.vn/photo/th1.jpg",
            "width": 1080,
            "height": 1920,
            "hd": 1
        }))
        .unwrap();
        conn.execute(
            "INSERT INTO ChatContent VALUES (2001, 1, 9001, 0, 3, 1700000001000, '[Hình ảnh]', ?1, NULL, NULL, 0, 'Ban A', NULL)",
            rusqlite::params![photo_bin.as_slice()],
        )
        .unwrap();

        // 2. Photo with explicit description in gzipped BinNet + "[Hình ảnh] duma muse tren may"
        let mut gz_photo = GzEncoder::new(Vec::new(), Compression::fast());
        gz_photo
            .write_all(
                serde_json::to_vec(&json!({
                    "oriUrl": "https://f1.zdn.vn/photo/ori2.jpg",
                    "thumbUrl": "https://f1.zdn.vn/photo/th2.jpg",
                    "description": "duma muse tren may"
                }))
                .unwrap()
                .as_slice(),
            )
            .unwrap();
        let gz_photo_bytes = gz_photo.finish().unwrap();
        conn.execute(
            "INSERT INTO ChatContent VALUES (2001, 2, 9002, 0, 3, 1700000002000, '[Hình ảnh] duma muse tren may', ?1, NULL, NULL, 0, NULL, NULL)",
            rusqlite::params![gz_photo_bytes.as_slice()],
        )
        .unwrap();

        // 3. Photo with caption only in MsgContent ("[Hình ảnh] chup chieu nay") and binary-framed BinNet
        let mut framed_photo = vec![0x08u8, 0x01, 0x12, 0x03, 0xaa, 0xbb, 0xcc];
        framed_photo.extend_from_slice(
            br#"{"normalUrl":"https://f1.zdn.vn/photo/ori3.jpg","thumbUrl":"https://f1.zdn.vn/photo/th3.jpg","width":800,"height":600}"#,
        );
        framed_photo.extend_from_slice(&[0x00, 0xfe, 0xff]);
        conn.execute(
            "INSERT INTO ChatContent VALUES (2001, 3, 9003, 0, 4, 1700000003000, '[Hình ảnh] chup chieu nay', ?1, NULL, NULL, 0, NULL, NULL)",
            rusqlite::params![framed_photo.as_slice()],
        )
        .unwrap();

        // 4. Video (MsgType=19) via protobuf BinNet with params JSON
        let mut vid_att = Vec::new();
        encode_pb_bytes(6, b"https://f1.zdn.vn/video/v1.mp4", &mut vid_att);
        encode_pb_bytes(7, b"https://f1.zdn.vn/video/v1_th.jpg", &mut vid_att);
        encode_pb_bytes(
            4,
            br#"{"duration":42,"video_width":1280,"video_height":720,"fileSize":5242880}"#,
            &mut vid_att,
        );
        let mut vid_meta = Vec::new();
        encode_pb_bytes(1, &vid_att, &mut vid_meta);
        conn.execute(
            "INSERT INTO ChatContent VALUES (2001, 4, 9004, 0, 19, 1700000004000, '[Video]', ?1, NULL, NULL, 0, NULL, NULL)",
            rusqlite::params![vid_meta.as_slice()],
        )
        .unwrap();

        // 5. File (MsgType=22)
        let file_bin = serde_json::to_vec(&json!({
            "href": "https://f1.zdn.vn/file/bao-cao.pdf",
            "title": "bao-cao.pdf",
            "fileExt": "pdf",
            "fileSize": 102400,
            "checksum": "abc123md5"
        }))
        .unwrap();
        conn.execute(
            "INSERT INTO ChatContent VALUES (2001, 5, 9005, 0, 22, 1700000005000, '[Tập tin]', ?1, NULL, NULL, 0, NULL, NULL)",
            rusqlite::params![file_bin.as_slice()],
        )
        .unwrap();

        // 6. Sticker (MsgType=10)
        let sticker_bin = serde_json::to_vec(&json!({
            "catId": 10555,
            "id": 778899,
            "type": 2,
            "stickerWebpUrl": "https://zalo-api.zadn.vn/api/emoticon/sticker/webp/778899.webp"
        }))
        .unwrap();
        conn.execute(
            "INSERT INTO ChatContent VALUES (2001, 6, 9006, 0, 10, 1700000006000, '[Sticker]', ?1, NULL, NULL, 0, NULL, NULL)",
            rusqlite::params![sticker_bin.as_slice()],
        )
        .unwrap();

        // 7. Local-only photo (no HTTP URL, only phone local path)
        conn.execute(
            "INSERT INTO ChatContent VALUES (2001, 7, 9007, 0, 3, 1700000007000, '[Hình ảnh] anh offline', NULL, NULL, NULL, 0, NULL, '/storage/emulated/0/DCIM/a.jpg')",
            [],
        )
        .unwrap();

        // 8. Poll (MsgType=26)
        let poll_bin = serde_json::to_vec(&json!({
            "params": {
                "pollId": "98765",
                "question": "Trưa nay ăn gì?",
                "dName": "An",
                "msg": { "vi": "%1$s tạo cuộc bình chọn mới: %2$s" }
            }
        }))
        .unwrap();
        conn.execute(
            "INSERT INTO ChatContent VALUES (2001, 8, 9008, 0, 26, 1700000008000, '', ?1, NULL, NULL, 0, 'An', NULL)",
            rusqlite::params![poll_bin.as_slice()],
        )
        .unwrap();

        // 9. Call record (MsgType=12 + recommened.calltime)
        let call_bin = serde_json::to_vec(&json!({
            "action": "recommened.calltime",
            "title": "sendBubbleMessage",
            "params": {
                "callId": "call-99",
                "duration": 75,
                "isCaller": true
            }
        }))
        .unwrap();
        conn.execute(
            "INSERT INTO ChatContent VALUES (2001, 9, 9009, 0, 12, 1700000009000, 'sendBubbleMessage', ?1, NULL, NULL, 0, NULL, NULL)",
            rusqlite::params![call_bin.as_slice()],
        )
        .unwrap();

        // 10. Theme (MsgType=29) + TTL > 0
        let theme_json = json!({
            "id": "theme-1",
            "title": "Biển xanh",
            "data": {
                "actionBarColor": 123456,
                "backgroundUrl": "https://res-zalo.zadn.vn/theme/bg1.jpg"
            }
        })
        .to_string();
        conn.execute(
            "INSERT INTO ChatContent VALUES (2001, 10, 9010, 0, 29, 1700000010000, ?1, NULL, ?2, ?3, 86400, NULL, NULL)",
            rusqlite::params![theme_json, r#"{"src":"phone"}"#, r#"{"effect":"fade"}"#],
        )
        .unwrap();

        drop(conn);
        let db_bytes = std::fs::read(&db_path).unwrap();
        let (batch, schema) =
            import_sqlite_db_bytes(&db_bytes, false, "peer-uid-rich", "1000", "", None).unwrap();
        assert_eq!(schema["ChatContent"]["rows"], 10);
        assert!(schema["ChatContent"]["columns"].as_array().unwrap().len() == 13);

        let raw_msgs = batch["msgs"].as_array().unwrap();
        assert_eq!(raw_msgs.len(), 10);
        assert_eq!(raw_msgs[0]["msgType"], "chat.photo");
        assert_eq!(raw_msgs[0]["dName"], "Ban A");
        assert_eq!(raw_msgs[1]["content"]["description"], "duma muse tren may");
        assert_eq!(raw_msgs[2]["content"]["description"], "chup chieu nay");
        assert_eq!(raw_msgs[6]["msgType"], "chat.photo");
        assert_eq!(raw_msgs[6]["localOnly"], true);
        assert!(raw_msgs[6]["content"].as_str().is_some());
        assert_eq!(raw_msgs[8]["msgType"], "chat.recommended");
        assert_eq!(raw_msgs[9]["msgType"], "chat.sync.theme");
        assert_eq!(raw_msgs[9]["ttl"], 86400);
        assert_eq!(raw_msgs[9]["extraData"]["src"], "phone");
        assert_eq!(raw_msgs[9]["propertyExt"]["effect"], "fade");

        let parsed = crate::ingress::messages(&batch, "1000");
        assert_eq!(parsed.len(), 10);

        // 1. Photo 1
        assert_eq!(parsed[0]["kind"], "photo");
        assert_eq!(parsed[0]["file_url"], "https://f1.zdn.vn/photo/ori1.jpg");
        assert_eq!(parsed[0]["thumb_url"], "https://f1.zdn.vn/photo/th1.jpg");
        assert_ne!(parsed[0]["text"], "[Hình ảnh]");

        // 2. Photo 2 with caption
        assert_eq!(parsed[1]["kind"], "photo");
        assert_eq!(parsed[1]["file_url"], "https://f1.zdn.vn/photo/ori2.jpg");
        assert_eq!(parsed[1]["thumb_url"], "https://f1.zdn.vn/photo/th2.jpg");
        assert_eq!(parsed[1]["text"], "duma muse tren may");

        // 3. Photo 3 with caption recovered from MsgContent
        assert_eq!(parsed[2]["kind"], "photo");
        assert_eq!(parsed[2]["file_url"], "https://f1.zdn.vn/photo/ori3.jpg");
        assert_eq!(parsed[2]["text"], "chup chieu nay");

        // 4. Video
        assert_eq!(parsed[3]["kind"], "video");
        assert_eq!(parsed[3]["file_url"], "https://f1.zdn.vn/video/v1.mp4");
        assert_eq!(parsed[3]["thumb_url"], "https://f1.zdn.vn/video/v1_th.jpg");
        assert_eq!(parsed[3]["file_size"], 5242880);

        // 5. File
        assert_eq!(parsed[4]["kind"], "file");
        assert_eq!(parsed[4]["file_name"], "bao-cao.pdf");
        assert_eq!(parsed[4]["file_url"], "https://f1.zdn.vn/file/bao-cao.pdf");
        assert_eq!(parsed[4]["file_size"], 102400);
        assert_eq!(parsed[4]["file_ext"], "pdf");
        assert_eq!(parsed[4]["file_checksum"], "abc123md5");

        // 6. Sticker
        assert_eq!(parsed[5]["kind"], "sticker");
        assert_eq!(parsed[5]["sticker"]["id"], "778899");
        assert_eq!(parsed[5]["sticker"]["cat_id"], "10555");
        assert_eq!(
            parsed[5]["sticker"]["webp_url"],
            "https://zalo-api.zadn.vn/api/emoticon/sticker/webp/778899.webp"
        );

        // 7. Local-only photo
        assert_eq!(parsed[6]["kind"], "photo");
        assert!(parsed[6]["file_url"].is_null());
        assert!(parsed[6]["thumb_url"].is_null());
        assert_eq!(parsed[6]["local_only"], true);

        // 8. Poll
        assert_eq!(parsed[7]["kind"], "system");
        assert_eq!(parsed[7]["poll_id"], "98765");
        assert_eq!(parsed[7]["poll_question"], "Trưa nay ăn gì?");

        // 9. Call record
        assert_eq!(parsed[8]["kind"], "system");
        assert_eq!(parsed[8]["call_record"]["call_id"], "call-99");
        assert_eq!(parsed[8]["call_record"]["duration"], 75);
        assert_eq!(parsed[8]["call_record"]["is_caller"], true);

        // 10. Theme + TTL
        assert_eq!(parsed[9]["kind"], "system");
        assert_eq!(
            parsed[9]["theme"]["background_url"],
            "https://res-zalo.zadn.vn/theme/bg1.jpg"
        );
        assert_eq!(parsed[9]["ttl"], 86400);
    }

    #[test]
    fn sqlite_and_proto_mentions_and_quotes_map_uids_and_rich_fields() {
        let root = Fixture::new();
        let db_path = root.0.join("group_mentions_quotes.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE ChatContent (
                SenderId INTEGER,
                CliMsgId INTEGER,
                GlbMsgId INTEGER,
                MsgStatus INTEGER,
                MsgType INTEGER,
                TimeStamp INTEGER,
                MsgContent TEXT,
                BinNet BLOB,
                Mention TEXT,
                Quote TEXT
            );",
        )
        .unwrap();

        let mentions_json = json!([
            { "uid": "910000325", "pos": 0, "len": 6, "type": 0 },
            { "uid": "900000311", "pos": 7, "len": 4, "type": 0 },
            { "uid": "-1", "pos": 12, "len": 4, "type": 1 }
        ])
        .to_string();
        let text_quote_json = json!({
            "ownerId": "910000325",
            "fromD": "Ban B",
            "cliMsgId": "501",
            "globalMsgId": "88001",
            "msg": "Tin nhắn gốc",
            "ts": 1700000000000u64,
            "ttl": 3600
        })
        .to_string();
        conn.execute(
            "INSERT INTO ChatContent VALUES (910000325, 601, 99001, 0, 0, 1700000010000, '@BanB @Toi @All hop nhe', NULL, ?1, ?2)",
            rusqlite::params![mentions_json, text_quote_json],
        )
        .unwrap();

        // Photo quote (cliMsgType=32) with attach JSON inside BinNet
        let photo_quote_bin = serde_json::to_vec(&json!({
            "quote": {
                "ownerId": "910000326",
                "fromD": "Ban C",
                "cliMsgId": "502",
                "globalMsgId": "88002",
                "msg": "",
                "cliMsgType": 32,
                "attach": "{\"thumbUrl\":\"https://f1.zdn.vn/quote/th_q.jpg\",\"oriUrl\":\"https://f1.zdn.vn/quote/ori_q.jpg\"}"
            }
        }))
        .unwrap();
        conn.execute(
            "INSERT INTO ChatContent VALUES (900000311, 602, 99002, 0, 0, 1700000020000, 'dep qua', ?1, NULL, NULL)",
            rusqlite::params![photo_quote_bin.as_slice()],
        )
        .unwrap();
        drop(conn);

        let own_uid = "900000000000001393";
        let own_uin = "900000311";
        let uins = collect_sqlite_sender_uins_path(&db_path, own_uid, own_uin);
        assert!(uins.contains(&910000325));
        assert!(uins.contains(&910000326));
        assert!(!uins.contains(&900000311));

        let mut sender_map = HashMap::new();
        sender_map.insert("910000325".to_owned(), "uid-ban-b".to_owned());
        sender_map.insert("910000326".to_owned(), "uid-ban-c".to_owned());

        let db_bytes = std::fs::read(&db_path).unwrap();
        let (batch, _) =
            import_sqlite_db_bytes(&db_bytes, true, "grp-rich-1", own_uid, own_uin, Some(&sender_map))
                .unwrap();

        let parsed = crate::ingress::messages(&batch, own_uid);
        assert_eq!(parsed.len(), 2);

        // Message 1: mentions mapped + text quote mapped
        let m0 = &parsed[0];
        let mentions = m0["mentions"].as_array().unwrap();
        assert_eq!(mentions.len(), 3);
        assert_eq!(mentions[0], json!({ "uid": "uid-ban-b", "pos": 0, "len": 6, "type": 0 }));
        assert_eq!(mentions[1], json!({ "uid": own_uid, "pos": 7, "len": 4, "type": 0 }));
        assert_eq!(mentions[2], json!({ "uid": "-1", "pos": 12, "len": 4, "type": 1 }));
        assert_eq!(m0["reply_to"]["owner"], "uid-ban-b");
        assert_eq!(m0["reply_to"]["text"], "Tin nhắn gốc");
        assert_eq!(m0["reply_to"]["global_msg_id"], "88001");
        assert_eq!(m0["reply_to"]["client_id"], "501");

        // Message 2: photo quote (cliMsgType=32)
        let m1 = &parsed[1];
        assert_eq!(m1["reply_to"]["owner"], "uid-ban-c");
        assert_eq!(m1["reply_to"]["attach_kind"], "photo");
        assert_eq!(m1["reply_to"]["thumb"], "https://f1.zdn.vn/quote/th_q.jpg");

        // Also test extended protobuf quote + embedded metadata JSON
        let mut q_pb = Vec::new();
        encode_pb_varint(1, 1_700_000_001_000, &mut q_pb);
        encode_pb_bytes(2, b"uid-ban-b", &mut q_pb);
        encode_pb_varint(3, 32, &mut q_pb);
        encode_pb_bytes(4, b"Ban B", &mut q_pb);
        encode_pb_varint(5, 505, &mut q_pb);
        encode_pb_bytes(6, b"88005", &mut q_pb);
        encode_pb_bytes(7, b"anh pb", &mut q_pb);
        encode_pb_bytes(8, br#"{"thumbUrl":"https://f1.zdn.vn/pb/q.jpg"}"#, &mut q_pb);
        encode_pb_varint(9, 1800, &mut q_pb);

        let mut meta_pb = Vec::new();
        encode_pb_bytes(4, &q_pb, &mut meta_pb);
        encode_pb_bytes(
            9,
            br#"{"mentions":[{"uid":"-1","pos":0,"len":4,"type":1}],"ttl":7200,"dName":"Ban B"}"#,
            &mut meta_pb,
        );
        let mut msg_pb = Vec::new();
        encode_pb_bytes(1, b"uid-ban-b", &mut msg_pb);
        encode_pb_varint(2, 701, &mut msg_pb);
        encode_pb_varint(4, 0, &mut msg_pb);
        encode_pb_varint(5, 1_700_000_030_000, &mut msg_pb);
        encode_pb_bytes(6, b"99005", &mut msg_pb);
        encode_pb_bytes(7, b"@All xem anh", &mut msg_pb);
        encode_pb_bytes(8, &meta_pb, &mut msg_pb);

        let mut part_pb = Vec::new();
        encode_pb_bytes(1, b"group/grp-pb-1", &mut part_pb);
        encode_pb_bytes(2, &msg_pb, &mut part_pb);
        let mut chunk_pb = Vec::new();
        encode_pb_bytes(2, &part_pb, &mut chunk_pb);

        let parts = parse_sync_chunk(&chunk_pb).unwrap();
        let pb_batch = sync_chunks_to_json_batch_with_uin(parts, own_uid, own_uin);
        let pb_parsed = crate::ingress::messages(&pb_batch, own_uid);
        assert_eq!(pb_parsed.len(), 1);
        assert_eq!(pb_parsed[0]["ttl"], 7200);
        assert_eq!(pb_parsed[0]["sender_name"], "Ban B");
        assert_eq!(pb_parsed[0]["mentions"][0]["uid"], "-1");
        assert_eq!(pb_parsed[0]["mentions"][0]["type"], 1);
        assert_eq!(pb_parsed[0]["reply_to"]["attach_kind"], "photo");
        assert_eq!(pb_parsed[0]["reply_to"]["thumb"], "https://f1.zdn.vn/pb/q.jpg");
    }

    #[tokio::test]
    async fn end_to_end_enrichment_upgrades_poor_rows_without_duplicating_history() {
        let root = Fixture::new();
        let store = Arc::new(Store::open(&root.0, "1000").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Arc::new(Ingress::new(store.clone(), hub, hooks, "1000".into()));

        // Seed poor rows (no file_url/thumb_url/mentions/reply_to, placeholder text)
        let poor_batch = json!({
            "msgs": [
                {
                    "msgId": "80001",
                    "cliMsgId": "101",
                    "globalMsgId": "80001",
                    "uidFrom": "peer-enrich",
                    "idTo": "1000",
                    "msgType": "webchat",
                    "content": "[Hình ảnh]",
                    "ts": 1_700_000_010_000_i64
                },
                {
                    "msgId": "80002",
                    "cliMsgId": "102",
                    "globalMsgId": "80002",
                    "uidFrom": "peer-enrich",
                    "idTo": "1000",
                    "msgType": "webchat",
                    "content": "@Minh tra loi ne",
                    "ts": 1_700_000_020_000_i64
                }
            ]
        });
        let init_stats = ingress.ingest_history(poor_batch).await.unwrap();
        assert_eq!(init_stats.added, 2);
        let (before_hist, _) = store.history("user", "peer-enrich", 20, 0, None).unwrap();
        assert_eq!(before_hist.len(), 2);
        assert!(before_hist[0]["file_url"].is_null());

        // Rich SQLite .db with same msgId 80001
        let db_path = root.0.join("enrich.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE ChatContent (SenderId INTEGER, CliMsgId INTEGER, GlbMsgId INTEGER, MsgStatus INTEGER, MsgType INTEGER, TimeStamp INTEGER, MsgContent TEXT, BinNet BLOB);",
        )
        .unwrap();
        let rich_photo_bin = serde_json::to_vec(&json!({
            "href": "https://f1.zdn.vn/enrich/p1.jpg",
            "thumb": "https://f1.zdn.vn/enrich/p1_th.jpg",
            "description": "anh da lam giau"
        }))
        .unwrap();
        conn.execute(
            "INSERT INTO ChatContent VALUES (2001, 101, 80001, 0, 3, 1700000010000, '[Hình ảnh] anh da lam giau', ?1)",
            rusqlite::params![rich_photo_bin.as_slice()],
        )
        .unwrap();
        drop(conn);
        let db_bytes = std::fs::read(&db_path).unwrap();
        let (rich_db_batch, _) =
            import_sqlite_db_bytes(&db_bytes, false, "peer-enrich", "1000", "", None).unwrap();

        let db_stats = ingress.ingest_history(rich_db_batch).await.unwrap();
        assert_eq!(db_stats.added, 0);
        assert!(db_stats.enriched >= 1);

        // Rich get-last-msgs batch with same msgId 80002 (adds mentions + quote)
        let rich_lm_batch = json!({
            "msgs": [{
                "msgId": "80002",
                "cliMsgId": "102",
                "globalMsgId": "80002",
                "uidFrom": "peer-enrich",
                "idTo": "1000",
                "msgType": "webchat",
                "content": "@Minh tra loi ne",
                "ts": 1_700_000_020_000_i64,
                "mentions": [{ "uid": "1000", "pos": 0, "len": 5, "type": 0 }],
                "quote": {
                    "ownerId": "1000",
                    "globalMsgId": "79999",
                    "cliMsgId": "99",
                    "msg": "cau hoi cu"
                }
            }]
        });
        let lm_stats = ingress.ingest_history(rich_lm_batch).await.unwrap();
        assert_eq!(lm_stats.added, 0);
        assert!(lm_stats.enriched >= 1);

        let (after_hist, _) = store.history("user", "peer-enrich", 20, 0, None).unwrap();
        assert_eq!(after_hist.len(), before_hist.len());

        let m1 = after_hist.iter().find(|m| m["id"] == "80001").unwrap();
        assert_eq!(m1["kind"], "photo");
        assert_eq!(m1["file_url"], "https://f1.zdn.vn/enrich/p1.jpg");
        assert_eq!(m1["thumb_url"], "https://f1.zdn.vn/enrich/p1_th.jpg");
        assert_eq!(m1["text"], "anh da lam giau");

        let m2 = after_hist.iter().find(|m| m["id"] == "80002").unwrap();
        assert_eq!(m2["mentions"][0]["uid"], "1000");
        assert_eq!(m2["reply_to"]["owner"], "1000");
        assert_eq!(m2["reply_to"]["text"], "cau hoi cu");
    }

    #[tokio::test]
    async fn start_full_resets_sync_checkpoint_and_sends_from_seq_id_zero() {
        let pulled_params: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let pulled_clone = pulled_params.clone();
        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/api/message/pull_mobile_msg",
                    get(move |uri: Uri| {
                        let pulled = pulled_clone.clone();
                        async move {
                            if let Some(body) = reqwest::Url::parse(&format!("http://localhost{uri}"))
                                .ok()
                                .and_then(|u| {
                                    u.query_pairs()
                                        .find(|(k, _)| k == "params")
                                        .map(|(_, v)| v.into_owned())
                                })
                                .and_then(|enc| crypto::postlogin(&json!({"data": enc}), KEY).ok())
                            {
                                pulled.lock().unwrap().push(body);
                            }
                            Json(json!({"error_code": 0, "data": {}}))
                        }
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
                    "/api/conv/autodelete/getConvers",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": {"convers": []}});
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
                )
                .route(
                    "/api/social/friend/getfriends",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": []});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                )
                .route(
                    "/api/group/getlg/v4",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": {"gridVerMap": {}}});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                ),
        )
        .await;

        let root = Fixture::new();
        let store = Arc::new(Store::open(&root.0, "1000").unwrap());
        let mut watermarks = HashMap::new();
        watermarks.insert("user:u1".to_owned(), (5u64, 1_700_000_120_000i64));
        store
            .save_sync_checkpoint(&crate::store::SyncCheckpoint {
                last_seq_id: 1_700_000_120_000,
                last_sync_at: 1_700_000_120,
                full_completed: true,
                thread_watermarks: watermarks,
            })
            .unwrap();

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
        ps.set_timeouts_for_test(Duration::from_millis(60), Duration::from_millis(60));
        ps.start_full().unwrap();

        tokio::time::timeout(Duration::from_secs(3), async {
            while ps.status()["busy"] == true {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let captured = pulled_params.lock().unwrap();
        assert!(!captured.is_empty(), "pull_mobile_msg must be called");
        assert_eq!(captured[0]["from_seq_id"].as_i64(), Some(0));
        assert_eq!(captured[0]["min_seq_id"].as_i64(), Some(0));
        assert_eq!(store.get_sync_checkpoint().unwrap().last_seq_id, 0);
    }

    #[test]
    fn ocr_regressions_empty_field1_fallback_file_link_compressed_mention_and_v2_local_only() {
        // 1. parse_bytes_sources falls back to parse_proto_attach when field 1 in metadata is empty (0x0a 0x00)
        let mut raw_att = vec![0x0a, 0x00];
        encode_pb_bytes(6, b"https://f1.zdn.vn/pb_fallback.jpg", &mut raw_att);
        let mut proto_atts = Vec::new();
        let mut proto_meta = ParsedProtoMetadata::default();
        let mut json_objs = Vec::new();
        let mut json_arrays = Vec::new();
        parse_bytes_sources(
            &raw_att,
            &mut proto_atts,
            &mut proto_meta,
            &mut json_objs,
            &mut json_arrays,
        );
        assert_eq!(proto_atts.len(), 1);
        assert_eq!(
            proto_atts[0].href.as_deref(),
            Some("https://f1.zdn.vn/pb_fallback.jpg")
        );

        // 2. share.file (22) keeps title from MsgContent, chat.link (12) keeps msg/href, Mention gzip + nested params UINs
        let root = Fixture::new();
        let db_path = root.0.join("ocr_fix.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE ChatContent (
                SenderId INTEGER,
                CliMsgId INTEGER,
                GlbMsgId INTEGER,
                MsgStatus INTEGER,
                MsgType INTEGER,
                TimeStamp INTEGER,
                MsgContent TEXT,
                BinNet BLOB,
                Mention BLOB
            );",
        )
        .unwrap();

        let file_bin = serde_json::to_vec(&json!({
            "href": "https://f1.zdn.vn/doc/plan.pdf",
            "fileSize": 4096
        }))
        .unwrap();
        conn.execute(
            "INSERT INTO ChatContent VALUES (2001, 1, 9101, 0, 22, 1700000001000, '[Tập tin] ke_hoach.pdf', ?1, NULL)",
            rusqlite::params![file_bin.as_slice()],
        )
        .unwrap();

        let link_bin = serde_json::to_vec(&json!({
            "thumb": "https://f1.zdn.vn/link/th.jpg",
            "params": "{\"nested\":{\"uid\":\"910000999\"},\"data\":{\"mentions\":[{\"uid\":\"910000888\",\"pos\":0,\"len\":3}]}}"
        }))
        .unwrap();
        conn.execute(
            "INSERT INTO ChatContent VALUES (2001, 2, 9102, 0, 12, 1700000002000, 'https://example.com/bai-viet', ?1, NULL)",
            rusqlite::params![link_bin.as_slice()],
        )
        .unwrap();

        let mut gz_mention = GzEncoder::new(Vec::new(), Compression::fast());
        gz_mention
            .write_all(br#"[{"uid":"910000777","pos":0,"len":5,"type":0}]"#)
            .unwrap();
        let gz_mention_bytes = gz_mention.finish().unwrap();
        conn.execute(
            "INSERT INTO ChatContent VALUES (2001, 3, 9103, 0, 0, 1700000003000, '@Ban7 chao', NULL, ?1)",
            rusqlite::params![gz_mention_bytes.as_slice()],
        )
        .unwrap();
        drop(conn);

        let uins = collect_sqlite_sender_uins_path(&db_path, "own-uid", "900000311");
        assert!(uins.contains(&910000777));
        assert!(uins.contains(&910000888));

        let mut sender_map = HashMap::new();
        sender_map.insert("910000777".to_owned(), "uid-777".to_owned());
        let db_bytes = std::fs::read(&db_path).unwrap();
        let (batch, _) =
            import_sqlite_db_bytes(&db_bytes, true, "grp-ocr", "own-uid", "900000311", Some(&sender_map))
                .unwrap();
        let grp_msgs = batch["groupMsgs"].as_array().unwrap();
        assert_eq!(grp_msgs[0]["msgType"], "share.file");
        assert_eq!(grp_msgs[0]["content"]["title"], "ke_hoach.pdf");
        assert_eq!(grp_msgs[1]["msgType"], "chat.link");
        assert_eq!(grp_msgs[1]["content"]["msg"], "https://example.com/bai-viet");
        assert_eq!(grp_msgs[1]["content"]["href"], "https://example.com/bai-viet");
        assert_eq!(grp_msgs[2]["mentions"][0]["uid"], "uid-777");

        // 3. Sync V2 media without HTTP URL sets localOnly: true
        let parts = vec![ParsedProtoPartition {
            id: "oneone/peer-v2-local".into(),
            messages: vec![ParsedProtoMsg {
                sender_id: "peer-v2-local".into(),
                client_id: 801,
                msg_type: 3,
                timestamp: 1_700_000_050_000,
                global_id: "v2-local-1".into(),
                content: "[Hình ảnh]".into(),
                attaches: vec![ParsedProtoAttach {
                    href: Some("/storage/emulated/0/DCIM/local.jpg".into()),
                    ..Default::default()
                }],
                ..ParsedProtoMsg::default()
            }],
        }];
        let v2_batch = sync_chunks_to_json_batch_with_uin(parts, "own-uid", "");
        let v2_msg = &v2_batch["msgs"][0];
        assert_eq!(v2_msg["msgType"], "chat.photo");
        assert_eq!(v2_msg["localOnly"], true);
        assert!(v2_msg["content"].get("href").is_none());
    }

    #[test]
    fn normalize_cloud_batch_for_backfills_id_to_and_tags_oa_and_page_msgs() {
        let resp = json!({
            "msgs": [
                {"msgId": "c1", "uidFrom": "1000", "content": "cloud note"},
                {"msgId": "c2", "uidFrom": "1000", "idTo": "0", "content": "zero idTo"}
            ],
            "pageMsgs": [
                {"msgId": "p1", "uidFrom": "oa-1", "content": "oa msg"},
                {"msgId": "p2", "uidFrom": "oa-1", "idTo": "1000", "isOA": 0, "content": "keep explicit"}
            ]
        });

        let cloud = super::normalize_cloud_batch_for(&resp, false, "2000123", false);
        assert_eq!(cloud["msgs"][0]["idTo"], "2000123");
        assert!(cloud["msgs"][0].get("isOA").is_none());
        assert_eq!(cloud["msgs"][1]["idTo"], "2000123");
        assert_eq!(cloud["pageMsgs"][0]["idTo"], "2000123");
        assert_eq!(cloud["pageMsgs"][0]["isOA"], true);
        assert_eq!(cloud["pageMsgs"][1]["idTo"], "1000");
        assert_eq!(cloud["pageMsgs"][1]["isOA"], 0);

        let oa = super::normalize_cloud_batch_for(&resp, false, "3000456", true);
        assert_eq!(oa["msgs"][0]["idTo"], "3000456");
        assert_eq!(oa["msgs"][0]["isOA"], true);
    }

    #[tokio::test]
    async fn sync_cloud_thread_paginates_dedups_and_stops_on_repeated_cursor() {
        let recent_calls = Arc::new(AtomicUsize::new(0));
        let old_calls = Arc::new(AtomicUsize::new(0));
        let rc = recent_calls.clone();
        let oc = old_calls.clone();
        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/api/cm/getrecentv2",
                    get(move |uri: Uri| {
                        let rc = rc.clone();
                        async move {
                            rc.fetch_add(1, Ordering::Relaxed);
                            let req_body = reqwest::Url::parse(&format!("http://localhost{uri}"))
                                .ok()
                                .and_then(|u| {
                                    u.query_pairs()
                                        .find(|(k, _)| k == "params")
                                        .map(|(_, v)| v.into_owned())
                                })
                                .and_then(|enc| crypto::postlogin(&json!({"data": enc}), KEY).ok())
                                .unwrap_or(Value::Null);
                            assert_eq!(req_body["groupId"], "2000999");
                            assert_eq!(req_body["isOA"], 1);
                            assert_eq!(req_body["src"], 1);
                            let data = json!({
                                "error_code": 0,
                                "data": {
                                    "msgs": [
                                        {
                                            "msgId": "cm-1",
                                            "globalMsgId": "500",
                                            "uidFrom": "1000",
                                            "idTo": "0",
                                            "content": "cloud 1",
                                            "ts": 1_700_000_500_000_i64
                                        },
                                        {
                                            "msgId": "cm-2",
                                            "globalMsgId": "400",
                                            "uidFrom": "1000",
                                            "content": "cloud 2",
                                            "ts": 1_700_000_400_000_i64
                                        }
                                    ],
                                    "hasMore": 1,
                                    "isOld": 1,
                                    "lastMsgId": "400"
                                }
                            });
                            Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                        }
                    }),
                )
                .route(
                    "/api/cm/getoldv2",
                    get(move |uri: Uri| {
                        let oc = oc.clone();
                        async move {
                            oc.fetch_add(1, Ordering::Relaxed);
                            let req_body = reqwest::Url::parse(&format!("http://localhost{uri}"))
                                .ok()
                                .and_then(|u| {
                                    u.query_pairs()
                                        .find(|(k, _)| k == "params")
                                        .map(|(_, v)| v.into_owned())
                                })
                                .and_then(|enc| crypto::postlogin(&json!({"data": enc}), KEY).ok())
                                .unwrap_or(Value::Null);
                            assert_eq!(req_body["groupId"], "2000999");
                            assert_eq!(req_body["globalMsgId"], "400");
                            assert_eq!(req_body["isOA"], 1);
                            assert_eq!(req_body["src"], 3);
                            let data = json!({
                                "error_code": 0,
                                "data": {
                                    "msgs": [
                                        {
                                            "msgId": "cm-2",
                                            "globalMsgId": "400",
                                            "uidFrom": "1000",
                                            "content": "cloud 2",
                                            "ts": 1_700_000_400_000_i64
                                        },
                                        {
                                            "msgId": "cm-3",
                                            "globalMsgId": "300",
                                            "uidFrom": "1000",
                                            "content": "cloud 3",
                                            "ts": 1_700_000_300_000_i64
                                        }
                                    ],
                                    "hasMore": 1,
                                    "isOld": 1,
                                    "lastMsgId": "400"
                                }
                            });
                            Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                        }
                    }),
                ),
        )
        .await;

        let root = Fixture::new();
        let store = Arc::new(Store::open(&root.0, "1000").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Arc::new(Ingress::new(store.clone(), hub, hooks, "1000".into()));
        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let session: Session = serde_json::from_value(json!({
            "uid": "1000",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "dev-1",
            "send2me_id": "2000999"
        }))
        .unwrap();
        let contacts = Arc::new(Contacts::new(
            http.clone(),
            endpoints.clone(),
            session.clone(),
            (24, 697),
        ));
        contacts.book().set_send2me_id("2000999");
        ingress.set_contacts(contacts.book());
        ingress.set_send2me_id("2000999");
        let ps = PhoneSync::new(
            root.0.clone(),
            session,
            endpoints,
            http,
            (24, 697),
            ingress,
            contacts,
            Arc::new(AtomicBool::new(true)),
            Arc::new(Mutex::new(None)),
        );

        let summary = ps.sync_cloud_thread("2000999", false, true, None, 5).await;
        assert_eq!(recent_calls.load(Ordering::Relaxed), 1);
        assert_eq!(old_calls.load(Ordering::Relaxed), 1);
        assert_eq!(summary.fetched, 4);
        assert_eq!(summary.added, 3);
        assert!(summary.error.is_none());
        assert!(summary.has_more);
        assert_eq!(summary.last_msg_id.as_deref(), Some("400"));

        let (msgs, _) = store.history("user", "2000999", 10, 0, None).unwrap();
        assert_eq!(msgs.len(), 3);
    }

    #[tokio::test]
    async fn sync_read_state_via_last_msgs_clears_unread_without_rewinding_or_adding_messages() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_srv = calls.clone();
        let fake = FakeZalo::spawn(Router::new().route(
            "/api/preloadconvers/get-last-msgs",
            get(move |uri: Uri| {
                let calls_srv = calls_srv.clone();
                async move {
                    let idx = calls_srv.fetch_add(1, Ordering::Relaxed);
                    let url = reqwest::Url::parse(&format!("http://fake.invalid{uri}")).unwrap();
                    let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
                    let req_body =
                        crypto::postlogin(&json!({"data": query["params"]}), KEY).unwrap();
                    let raw_map = req_body["threadIdLocalMsgId"].as_str().unwrap();
                    let req_map: Value = serde_json::from_str(raw_map).unwrap();
                    let data = if idx == 0 {
                        assert_eq!(raw_map, "{}");
                        json!({
                            "error_code": 0,
                            "data": {
                                "statusMap": {
                                    "clearUnreads": [
                                        {"idTo": "peer-1", "isGroup": 0, "lastMsgId": "u2", "ts": 1700000020000_i64, "type": 0},
                                        {"idTo": "peer-keep", "isGroup": 0, "lastMsgId": "k1", "ts": 1700000010000_i64, "type": 0},
                                        {"idTo": "peer-keep", "isGroup": 0, "lastMsgId": "sub-1", "ts": 1700000099000_i64, "type": 2, "sct": 1},
                                        {"idTo": "7953696368991176113", "isGroup": 1, "lastMsgId": "0", "ts": 1700000090000_i64, "type": 0}
                                    ]
                                },
                                "msgs": [
                                    {"msgId": "sr-1", "uidFrom": "1000", "idTo": "peer-self-reply", "content": "ok", "ts": 1700000025000_i64},
                                    {"msgId": "m-ignored", "uidFrom": "peer-1", "idTo": "1000", "content": "khong luu", "ts": 1700000090000_i64}
                                ]
                            }
                        })
                    } else if idx == 1 {
                        let obj = req_map.as_object().unwrap();
                        assert!(obj.contains_key("7953696368991176113_1"), "keys={obj:?}");
                        assert!(obj.contains_key("peer-keep_0"), "keys={obj:?}");
                        assert!(!obj.contains_key("peer-1_0"), "keys={obj:?}");
                        assert!(!obj.contains_key("peer-self-reply_0"), "keys={obj:?}");
                        json!({
                            "error_code": 0,
                            "data": {
                                "statusMap": {
                                    "clearUnreads": [
                                        {"idTo": "7953696368991176113", "isGroup": 1, "lastMsgId": "g2", "ts": 1700000040000_i64, "type": 0}
                                    ]
                                }
                            }
                        })
                    } else {
                        panic!("khong duoc goi them get-last-msgs (idx={idx})");
                    };
                    Json(json!({
                        "error_code": 0,
                        "data": crypto::session_encrypt(KEY, &data).unwrap()
                    }))
                }
            }),
        ))
        .await;

        let root = Fixture::new();
        let store = Arc::new(Store::open(&root.0, "1000").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Arc::new(Ingress::new(store.clone(), hub.clone(), hooks, "1000".into()));

        ingress
            .handle(json!({
                "msgs": [
                    {"msgId": "u1", "uidFrom": "peer-1", "idTo": "1000", "content": "tin u1", "ts": 1700000010000_i64},
                    {"msgId": "u2", "uidFrom": "peer-1", "idTo": "1000", "content": "tin u2", "ts": 1700000020000_i64},
                    {"msgId": "sr-in", "uidFrom": "peer-self-reply", "idTo": "1000", "content": "hoi", "ts": 1700000015000_i64},
                    {"msgId": "k1", "uidFrom": "peer-keep", "idTo": "1000", "content": "k1", "ts": 1700000010000_i64},
                    {"msgId": "k2", "uidFrom": "peer-keep", "idTo": "1000", "content": "k2", "ts": 1700000050000_i64}
                ],
                "groupMsgs": [
                    {"msgId": "g1", "uidFrom": "9991", "idTo": "7953696368991176113", "content": "g1", "ts": 1700000030000_i64},
                    {"msgId": "g2", "uidFrom": "9992", "idTo": "7953696368991176113", "content": "g2", "ts": 1700000040000_i64}
                ]
            }))
            .await
            .unwrap();
        store
            .mark_read_up_to("user", "peer-keep", Some(1700000030.0), None)
            .unwrap();

        let sub = hub.subscribe(None).unwrap();

        let mut cursor = Cursor::default();
        cursor.update(&json!({"lastActionId": "999000"}));
        CursorStore::open(&root.0)
            .save(Channel::Msg, "1000", &cursor)
            .unwrap();
        let cursor_path = root.0.join("sync_cursor.json");
        let cursor_before = std::fs::read(&cursor_path).unwrap();

        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let session: Session = serde_json::from_value(json!({
            "uid": "1000",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "dev-1"
        }))
        .unwrap();
        let valid = Arc::new(AtomicBool::new(true));

        let summary =
            sync_read_state_via_last_msgs(&endpoints, &http, &session, (24, 697), &ingress, &valid)
                .await;
        assert_eq!(summary.threads, 4);
        assert_eq!(summary.requests, 2);
        assert_eq!(summary.decreased, 3);

        let unread_of = |tid: &str| {
            store
                .threads()
                .unwrap()
                .into_iter()
                .find(|t| t["thread_id"] == tid)
                .unwrap()["unread"]
                .as_u64()
                .unwrap()
        };
        assert_eq!(unread_of("peer-1"), 0);
        assert_eq!(unread_of("peer-self-reply"), 0);
        assert_eq!(unread_of("7953696368991176113"), 0);
        assert_eq!(unread_of("peer-keep"), 1);

        store
            .record(
                "user",
                "peer-keep",
                &json!({"id":"k-mid","sender_id":"peer-keep","text":"mid","time":1700000020.0,"raw":{"msgId":"k-mid"}}),
            )
            .unwrap();
        assert_eq!(unread_of("peer-keep"), 1);

        let (p1_msgs, _) = store.history("user", "peer-1", 10, 0, None).unwrap();
        assert_eq!(p1_msgs.len(), 2);
        let (psr_msgs, _) = store
            .history("user", "peer-self-reply", 10, 0, None)
            .unwrap();
        assert_eq!(psr_msgs.len(), 1);

        for _ in 0..3 {
            let ev = tokio::time::timeout(Duration::from_secs(1), sub.next())
                .await
                .unwrap();
            assert_eq!(ev["type"], "mark_seen", "{ev}");
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(50), sub.next())
                .await
                .is_err()
        );

        assert_eq!(std::fs::read(&cursor_path).unwrap(), cursor_before);

        store
            .mark_read_up_to("user", "peer-keep", Some(1700000060.0), None)
            .unwrap();
        let summary2 =
            sync_read_state_via_last_msgs(&endpoints, &http, &session, (24, 697), &ingress, &valid)
                .await;
        assert_eq!(summary2, ReadStateSyncSummary::default());
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn cloud_service_hosts_prefers_group_cloud_message_and_uses_chat_zalo_me_fallback() {
        let empty_sess: Session = serde_json::from_value(json!({
            "uid": "1000",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY
        }))
        .unwrap();
        let hosts_empty = super::cloud_service_hosts(&empty_sess);
        assert_eq!(hosts_empty, vec!["https://tt-group-cm.chat.zalo.me".to_owned()]);
        assert!(!hosts_empty.iter().any(|h| h.contains("api.zaloapp.com")));

        let mapped_sess: Session = serde_json::from_value(json!({
            "uid": "1000",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "service_map": {
                "cloud_msg": ["https://legacy-cm.zalo.me"],
                "group_cloud_message": ["https://tt-group-cm.chat.zalo.me", "https://backup-cm.chat.zalo.me"]
            }
        }))
        .unwrap();
        let hosts_mapped = super::cloud_service_hosts(&mapped_sess);
        assert_eq!(
            hosts_mapped,
            vec![
                "https://tt-group-cm.chat.zalo.me".to_owned(),
                "https://backup-cm.chat.zalo.me".to_owned(),
                "https://legacy-cm.zalo.me".to_owned(),
            ]
        );
    }

    #[tokio::test]
    async fn poor_backup_sticker_and_video_enriched_by_cloud_recent_and_jump_without_duplication() {
        let recent_hits = Arc::new(AtomicUsize::new(0));
        let jump_hits = Arc::new(AtomicUsize::new(0));
        let rh = recent_hits.clone();
        let jh = jump_hits.clone();
        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/lp_chat/",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": {"more": 0, "msgs": []}});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                )
                .route(
                    "/api/conv/autodelete/getConvers",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": {"convers": []}});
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
                    "/api/social/friend/getfriends",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": []});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                )
                .route(
                    "/api/group/getlg/v4",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": {"gridVerMap": {"888001": "1"}}});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                )
                .route(
                    "/api/group/getmg-v2",
                    post(|| async {
                        let data = json!({"error_code": 0, "data": {"gridInfoMap": {"888001": {"name": "Kinh Bắc Smarthome"}}}});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                )
                .route(
                    "/api/cm/getrecentv2",
                    get(move |uri: Uri| {
                        let rh = rh.clone();
                        async move {
                            rh.fetch_add(1, Ordering::Relaxed);
                            let parsed_url = reqwest::Url::parse(&format!("http://localhost{uri}")).unwrap();
                            let nretry = parsed_url
                                .query_pairs()
                                .find(|(k, _)| k == "nretry")
                                .map(|(_, v)| v.into_owned());
                            assert_eq!(nretry.as_deref(), Some("0"));
                            let req_body = parsed_url
                                .query_pairs()
                                .find(|(k, _)| k == "params")
                                .map(|(_, v)| v.into_owned())
                                .and_then(|enc| crypto::postlogin(&json!({"data": enc}), KEY).ok())
                                .unwrap_or(Value::Null);
                            assert_eq!(req_body["globalMsgId"], "0");
                            let group_msgs = if req_body["groupId"] == "888001" {
                                json!([
                                    {
                                        "msgId": "8541484097930",
                                        "globalMsgId": "8541484097930",
                                        "uidFrom": "2002",
                                        "idTo": "888001",
                                        "msgType": "chat.sticker",
                                        "content": {"catId": 11786, "id": 43528, "type": 3},
                                        "ts": 1_795_932_343_000_i64
                                    },
                                    {
                                        "msgId": "8541484099999",
                                        "globalMsgId": "8541484099999",
                                        "uidFrom": "1000",
                                        "idTo": "888001",
                                        "msgType": "chat.video.msg",
                                        "content": {
                                            "href": "https://f51.zdn.vn/vid.mp4",
                                            "thumb": "https://f51.zdn.vn/th.jpg",
                                            "params": "{\"fileSize\":14680064}"
                                        },
                                        "ts": 1_795_937_880_000_i64
                                    }
                                ])
                            } else {
                                json!([])
                            };
                            let data = json!({
                                "error_code": 0,
                                "data": {"groupMsgs": group_msgs, "hasMore": 0}
                            });
                            Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                        }
                    }),
                )
                .route(
                    "/api/cm/rgetv2",
                    get(move |uri: Uri| {
                        let jh = jh.clone();
                        async move {
                            jh.fetch_add(1, Ordering::Relaxed);
                            let parsed_url = reqwest::Url::parse(&format!("http://localhost{uri}")).unwrap();
                            let nretry = parsed_url
                                .query_pairs()
                                .find(|(k, _)| k == "nretry")
                                .map(|(_, v)| v.into_owned());
                            assert_eq!(nretry.as_deref(), Some("0"));
                            let req_body = parsed_url
                                .query_pairs()
                                .find(|(k, _)| k == "params")
                                .map(|(_, v)| v.into_owned())
                                .and_then(|enc| crypto::postlogin(&json!({"data": enc}), KEY).ok())
                                .unwrap_or(Value::Null);
                            assert_eq!(req_body["groupId"], "888001");
                            assert_eq!(req_body["globalMsgId"], "8541484000100");
                            assert_eq!(req_body["msgJump"], 1);
                            let data = json!({
                                "error_code": 0,
                                "data": {
                                    "groupMsgs": [{
                                        "msgId": "8541484000100",
                                        "globalMsgId": "8541484000100",
                                        "uidFrom": "2003",
                                        "idTo": "888001",
                                        "msgType": "chat.sticker",
                                        "content": {"catId": 12000, "id": 99887, "type": 1},
                                        "ts": 1_795_800_000_000_i64
                                    }]
                                }
                            });
                            Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                        }
                    }),
                ),
        )
        .await;

        let root = Fixture::new();
        let store = Arc::new(Store::open(&root.0, "1000").unwrap());
        let poor_sticker_recent = json!({
            "id": "8541484097930",
            "global_msg_id": "8541484097930",
            "sender_id": "2002",
            "kind": "sticker",
            "text": "[Sticker]",
            "sticker": Value::Null,
            "time": 1_795_932_343.0_f64,
            "thread_type": "group",
            "thread_id": "888001",
            "raw": {
                "msgId": "8541484097930",
                "globalMsgId": "8541484097930",
                "uidFrom": "2002",
                "idTo": "888001",
                "msgType": "chat.sticker",
                "content": "[Sticker]"
            }
        });
        let poor_video = json!({
            "id": "8541484099999",
            "global_msg_id": "8541484099999",
            "sender_id": "1000",
            "kind": "video",
            "text": "content://media/external/video/media/16648",
            "file_name": "content://media/external/video/media/16648",
            "local_only": true,
            "time": 1_795_937_880.0_f64,
            "thread_type": "group",
            "thread_id": "888001",
            "raw": {
                "msgId": "8541484099999",
                "globalMsgId": "8541484099999",
                "uidFrom": "1000",
                "idTo": "888001",
                "msgType": "chat.video.msg",
                "content": "[Video]"
            }
        });
        let poor_sticker_old = json!({
            "id": "8541484000100",
            "global_msg_id": "8541484000100",
            "sender_id": "2003",
            "kind": "sticker",
            "text": "[Sticker]",
            "sticker": Value::Null,
            "time": 1_795_800_000.0_f64,
            "thread_type": "group",
            "thread_id": "888001",
            "raw": {
                "msgId": "8541484000100",
                "globalMsgId": "8541484000100",
                "uidFrom": "2003",
                "idTo": "888001",
                "msgType": "chat.sticker",
                "content": "[Sticker]"
            }
        });
        assert!(store.record("group", "888001", &poor_sticker_recent).unwrap());
        assert!(store.record("group", "888001", &poor_video).unwrap());
        assert!(store.record("group", "888001", &poor_sticker_old).unwrap());
        assert_eq!(store.find_poor_messages(50).unwrap().len(), 3);

        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Arc::new(Ingress::new(store.clone(), hub, hooks, "1000".into()));
        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let session: Session = serde_json::from_value(json!({
            "uid": "1000",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "dev-1",
            "poll_msg_urls": [format!("http://{}/lp_chat", fake.addr)],
            "service_map": {"group_cloud_message": [format!("http://{}", fake.addr)]}
        }))
        .unwrap();
        let contacts = Arc::new(Contacts::new(
            http.clone(),
            endpoints.clone(),
            session.clone(),
            (24, 697),
        ));
        let ps = PhoneSync::new(
            root.0.clone(),
            session,
            endpoints,
            http,
            (24, 697),
            ingress,
            contacts,
            Arc::new(AtomicBool::new(true)),
            Arc::new(Mutex::new(None)),
        );

        let (added, enriched, _) = ps.run_server_and_cloud_phases().await;
        assert_eq!(added, 0);
        assert_eq!(enriched, 3);
        assert!(recent_hits.load(Ordering::Relaxed) >= 1);
        assert_eq!(jump_hits.load(Ordering::Relaxed), 1);

        let (msgs, _) = store.history("group", "888001", 20, 0, None).unwrap();
        assert_eq!(msgs.len(), 3, "làm giàu không được nhân đôi bản ghi");
        let s1 = msgs.iter().find(|m| m["id"] == "8541484097930").unwrap();
        assert_eq!(s1["sticker"]["cat_id"], "11786");
        assert_eq!(s1["sticker"]["id"], "43528");
        let s2 = msgs.iter().find(|m| m["id"] == "8541484000100").unwrap();
        assert_eq!(s2["sticker"]["cat_id"], "12000");
        assert_eq!(s2["sticker"]["id"], "99887");
        let vid = msgs.iter().find(|m| m["id"] == "8541484099999").unwrap();
        assert_eq!(vid["file_url"], "https://f51.zdn.vn/vid.mp4");
        assert_eq!(vid["thumb_url"], "https://f51.zdn.vn/th.jpg");
        assert!(vid.get("local_only").is_none());
        assert!(!vid["text"].as_str().unwrap_or("").contains("content://"));
        assert!(!vid["file_name"].as_str().unwrap_or("").contains("content://"));
        assert!(store.find_poor_messages(50).unwrap().is_empty());
    }

    #[tokio::test]
    async fn clear_unreads_missing_msg_triggers_catchup_for_self_sent_video() {
        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/api/preloadconvers/get-last-msgs",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": {"msgs": []}});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                )
                .route(
                    "/api/cm/getrecentv2",
                    get(|uri: Uri| async move {
                        let parsed_url = reqwest::Url::parse(&format!("http://localhost{uri}")).unwrap();
                        let req_body = parsed_url
                            .query_pairs()
                            .find(|(k, _)| k == "params")
                            .map(|(_, v)| v.into_owned())
                            .and_then(|enc| crypto::postlogin(&json!({"data": enc}), KEY).ok())
                            .unwrap_or(Value::Null);
                        let group_msgs = if req_body["groupId"] == "888002" {
                            json!([{
                                "msgId": "vid-self-613",
                                "globalMsgId": "vid-self-613",
                                "uidFrom": "1000",
                                "idTo": "888002",
                                "msgType": "chat.video.msg",
                                "content": {
                                    "href": "https://f51.zdn.vn/self.mp4",
                                    "thumb": "https://f51.zdn.vn/self_t.jpg",
                                    "params": "{\"fileSize\":14680064}"
                                },
                                "ts": 1_795_937_880_000_i64
                            }])
                        } else {
                            json!([])
                        };
                        let data = json!({
                            "error_code": 0,
                            "data": {"groupMsgs": group_msgs, "hasMore": 0}
                        });
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                ),
        )
        .await;

        let root = Fixture::new();
        let store = Arc::new(Store::open(&root.0, "1000").unwrap());
        let hub = Arc::new(EventHub::default());
        let sub = hub.subscribe(None).unwrap();
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Arc::new(Ingress::new(store.clone(), hub, hooks, "1000".into()));
        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let session: Session = serde_json::from_value(json!({
            "uid": "1000",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "dev-1",
            "service_map": {"group_cloud_message": [format!("http://{}", fake.addr)]}
        }))
        .unwrap();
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
            ingress.clone(),
            contacts,
            Arc::new(AtomicBool::new(true)),
            Arc::new(Mutex::new(None)),
        ));
        let ps_weak = Arc::downgrade(&ps);
        ingress.set_missing_msg_catchup(Arc::new(move |kind, thread_id, msg_id| {
            if let Some(p) = ps_weak.upgrade() {
                p.request_thread_catchup(kind, thread_id, msg_id);
            }
        }));

        let cmd613 = json!({
            "_ws_cmd": 613,
            "clearUnreads": [{
                "idTo": "888002",
                "isGroup": 1,
                "lastMsgId": "vid-self-613",
                "ts": 1_795_937_880_000_i64,
                "type": 0
            }]
        });
        assert_eq!(ingress.handle_from(cmd613, "ws").await.unwrap(), 0);

        let ev = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let item = sub.next().await;
                if item["type"] == "message" {
                    break item;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(ev["thread_type"], "group");
        assert_eq!(ev["thread_id"], "888002");
        assert_eq!(ev["msg"]["id"], "vid-self-613");
        assert_eq!(ev["msg"]["file_url"], "https://f51.zdn.vn/self.mp4");

        let (hist, _) = store.history("group", "888002", 10, 0, None).unwrap();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0]["file_url"], "https://f51.zdn.vn/self.mp4");
        assert_eq!(hist[0]["is_self"], true);
    }

    #[test]
    fn convers_service_hosts_prioritizes_pc_host_over_broken_service_map_entry() {
        let empty_sess: Session = serde_json::from_value(json!({
            "uid": "1000",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY
        }))
        .unwrap();
        assert_eq!(
            super::convers_service_hosts(&empty_sess),
            vec!["https://tt-convers-wpa.chat.zalo.me".to_owned()]
        );

        let broken_sess: Session = serde_json::from_value(json!({
            "uid": "1000",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "service_map": {
                "convers": ["https://convers-wpa.api.zalo.me"],
                "conversation": ["https://tt-convers-wpa.zalo.me"]
            }
        }))
        .unwrap();
        assert_eq!(
            super::convers_service_hosts(&broken_sess),
            vec![
                "https://tt-convers-wpa.chat.zalo.me".to_owned(),
                "https://convers-wpa.api.zalo.me".to_owned(),
                "https://tt-convers-wpa.zalo.me".to_owned(),
            ]
        );

        let dedup_sess: Session = serde_json::from_value(json!({
            "uid": "1000",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "service_map": {
                "convers": ["https://tt-convers-wpa.chat.zalo.me", "https://convers-wpa.api.zalo.me"],
                "conversation": ["https://tt-convers-wpa.chat.zalo.me"]
            }
        }))
        .unwrap();
        assert_eq!(
            super::convers_service_hosts(&dedup_sess),
            vec![
                "https://tt-convers-wpa.chat.zalo.me".to_owned(),
                "https://convers-wpa.api.zalo.me".to_owned(),
            ]
        );
    }

    #[tokio::test]
    async fn read_state_and_server_phase_send_identical_get_last_msgs_request_and_report_error_kinds()
    {
        #[derive(Debug, Clone, PartialEq, Eq)]
        struct CapturedReq {
            method: String,
            path: String,
            zpw_ver: String,
            zpw_type: String,
            body: Value,
            user_agent: String,
            origin: String,
            cookie: String,
        }

        let captured = Arc::new(Mutex::new(Vec::<CapturedReq>::new()));
        let captured_srv = captured.clone();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let live = FakeZalo::spawn(
            Router::new()
                .route(
                    "/api/preloadconvers/get-last-msgs",
                    get(move |method: Method, headers: HeaderMap, uri: Uri| {
                        let captured_srv = captured_srv.clone();
                        let hits_srv = hits_srv.clone();
                        async move {
                            let idx = hits_srv.fetch_add(1, Ordering::Relaxed);
                            let url =
                                reqwest::Url::parse(&format!("http://fake.invalid{uri}")).unwrap();
                            let query: HashMap<String, String> =
                                url.query_pairs().into_owned().collect();
                            let body =
                                crypto::postlogin(&json!({"data": query["params"]}), KEY).unwrap();
                            let hdr = |name: axum::http::header::HeaderName| {
                                headers
                                    .get(name)
                                    .and_then(|v| v.to_str().ok())
                                    .unwrap_or("")
                                    .to_owned()
                            };
                            captured_srv.lock().unwrap().push(CapturedReq {
                                method: method.as_str().to_owned(),
                                path: uri.path().to_owned(),
                                zpw_ver: query.get("zpw_ver").cloned().unwrap_or_default(),
                                zpw_type: query.get("zpw_type").cloned().unwrap_or_default(),
                                body,
                                user_agent: hdr(header::USER_AGENT),
                                origin: hdr(header::ORIGIN),
                                cookie: hdr(header::COOKIE),
                            });
                            let data = if idx == 0 {
                                json!({
                                    "error_code": 0,
                                    "data": {
                                        "statusMap": {
                                            "clearUnreads": [
                                                {"idTo": "peer-1", "isGroup": 0, "lastMsgId": "u1", "ts": 1700000010000_i64, "type": 0}
                                            ]
                                        }
                                    }
                                })
                            } else {
                                json!({"error_code": 0, "data": {"msgs": []}})
                            };
                            Json(json!({
                                "error_code": 0,
                                "data": crypto::session_encrypt(KEY, &data).unwrap()
                            }))
                        }
                    }),
                )
                .route(
                    "/api/social/friend/getfriends",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": []});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                )
                .route(
                    "/api/group/getlg/v4",
                    get(|| async {
                        let data = json!({"error_code": 0, "data": {"version": 1, "gridVerMap": {}}});
                        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &data).unwrap()}))
                    }),
                ),
        )
        .await;

        let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = dead_listener.local_addr().unwrap();
        drop(dead_listener);

        let endpoints = ZaloEndpoints::loopback_multi(live.addr, &[dead_addr]);
        let mut http = ZaloHttp::new(endpoints.clone(), "ZaloPC-win32-24v697").unwrap();
        http.session_cookie("zpw_sek", "fake-cookie").unwrap();
        let http = Arc::new(http);

        let session: Session = serde_json::from_value(json!({
            "uid": "1000",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "dev-1",
            "client": "pc",
            "service_map": {"conversation": [format!("http://{dead_addr}")]}
        }))
        .unwrap();

        let root = Fixture::new();
        let store = Arc::new(Store::open(&root.0, "1000").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Arc::new(Ingress::new(store.clone(), hub, hooks, "1000".into()));
        ingress
            .handle(json!({
                "msgs": [
                    {"msgId": "u1", "uidFrom": "peer-1", "idTo": "1000", "content": "tin u1", "ts": 1700000010000_i64}
                ]
            }))
            .await
            .unwrap();

        let valid = Arc::new(AtomicBool::new(true));
        let summary =
            sync_read_state_via_last_msgs(&endpoints, &http, &session, (24, 697), &ingress, &valid)
                .await;
        assert_eq!(summary.decreased, 1);

        let contacts = Arc::new(Contacts::new(
            http.clone(),
            endpoints.clone(),
            session.clone(),
            (24, 697),
        ));
        let cancel_flag = AtomicBool::new(false);
        let _ = sync_last_msgs(
            &endpoints,
            &http,
            &session,
            (24, 697),
            &ingress,
            &contacts,
            &[],
            &cancel_flag,
            &valid,
        )
        .await;

        let reqs = captured.lock().unwrap().clone();
        assert!(reqs.len() >= 2, "reqs={reqs:?}");
        assert_eq!(reqs[0], reqs[1]);
        assert_eq!(reqs[0].method, "GET");
        assert_eq!(reqs[0].path, "/api/preloadconvers/get-last-msgs");
        assert_eq!(reqs[0].zpw_ver, "697");
        assert_eq!(reqs[0].zpw_type, "24");
        assert_eq!(
            reqs[0].body,
            json!({"threadIdLocalMsgId": "{}", "imei": "dev-1"})
        );
        assert_eq!(reqs[0].user_agent, "ZaloPC-win32-24v697");
        assert_eq!(reqs[0].origin, "https://chat.zalo.me");
        assert_eq!(reqs[0].cookie, "zpw_sek=fake-cookie");

        let fallback_hosts = [format!("http://{dead_addr}"), format!("http://{}", live.addr)];
        let (_, used_host) = super::fetch_last_msgs_chunk(
            &endpoints,
            &http,
            &session,
            (24, 697),
            &fallback_hosts,
            &[],
        )
        .await
        .unwrap();
        assert_eq!(used_host, format!("http://{}", live.addr));

        let (err, failed_host) = super::fetch_last_msgs_chunk(
            &endpoints,
            &http,
            &session,
            (24, 697),
            &[format!("http://{dead_addr}")],
            &[],
        )
        .await
        .unwrap_err();
        assert_eq!(err, "http:connect");
        assert_eq!(super::host_label(&failed_host), dead_addr.to_string());
        assert!(!err.contains("fake-cookie"));
        assert!(!err.contains("params="));

        let bad_gw = FakeZalo::spawn(Router::new().route(
            "/api/preloadconvers/get-last-msgs",
            get(|| async { AxumStatusCode::BAD_GATEWAY }),
        ))
        .await;
        let bad_gw_ep = ZaloEndpoints::loopback(bad_gw.addr);
        let mut bad_gw_http = ZaloHttp::new(bad_gw_ep.clone(), "ZaloPC-win32-24v697").unwrap();
        bad_gw_http.session_cookie("zpw_sek", "fake-cookie").unwrap();
        let (err, _) = super::fetch_last_msgs_chunk(
            &bad_gw_ep,
            &bad_gw_http,
            &session,
            (24, 697),
            &[format!("http://{}", bad_gw.addr)],
            &[],
        )
        .await
        .unwrap_err();
        assert_eq!(err, "http_status:502");

        let slow = FakeZalo::spawn(Router::new().route(
            "/api/preloadconvers/get-last-msgs",
            get(|| async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                Json(json!({"error_code": 0, "data": ""}))
            }),
        ))
        .await;
        let slow_ep = ZaloEndpoints::loopback(slow.addr);
        let mut slow_http = ZaloHttp::new(slow_ep.clone(), "ZaloPC-win32-24v697").unwrap();
        slow_http.session_cookie("zpw_sek", "fake-cookie").unwrap();
        let (err, _) = super::convers_get_across_hosts(
            &slow_ep,
            &slow_http,
            &session,
            (24, 697),
            &[format!("http://{}", slow.addr)],
            "/api/preloadconvers/get-last-msgs",
            &json!({}),
            Duration::from_millis(30),
        )
        .await
        .unwrap_err();
        assert_eq!(err, "http:timeout");
    }

    #[test]
    fn ws_outbound_queue_is_bounded_and_drops_when_full() {
        let (tx, mut rx) = mpsc::channel::<Vec<u8>>(2);
        let slot = Arc::new(Mutex::new(Some(tx)));
        assert!(send_ws_sync_ack_delete(&slot, "a", SYNC_DISPOSE_USER_CANCEL));
        assert!(send_ws_sync_ack_delete(&slot, "b", SYNC_DISPOSE_USER_CANCEL));
        assert!(!send_ws_sync_ack_delete(&slot, "c", SYNC_DISPOSE_USER_CANCEL), "hàng đợi đầy phải bỏ khung, không phình RAM");
        assert!(rx.try_recv().is_ok());
        assert!(send_ws_sync_ack_delete(&slot, "d", SYNC_DISPOSE_USER_CANCEL), "có chỗ trống lại thì gửi được");
    }

    #[test]
    fn pending_batches_and_seen_urls_have_a_ceiling() {
        let mut st = SyncState::new();
        for i in 0..(MAX_PENDING_BATCHES + 50) {
            let url = format!("https://f.zalo.me/b{i}");
            if st.admit_batch(url.clone()) {
                st.pending_batches.push_back(PendingBatch::V2 { url, sync_id: "s".to_owned(), is_last: false });
            }
        }
        assert_eq!(st.pending_batches.len(), MAX_PENDING_BATCHES);
        assert!(st.seen_urls.len() <= MAX_SEEN_URLS);
        assert!(!st.admit_batch("https://f.zalo.me/b0".to_owned()), "khoá đã thấy vẫn bị từ chối");
        st.pending_batches.pop_front();
        assert!(st.admit_batch("https://f.zalo.me/moi".to_owned()), "xả bớt hàng chờ thì nhận lại được");
    }

    /// Nhiều yêu cầu «bù tin thiếu» khác hội thoại: số task đợi bị chặn ở MAX_CATCHUP_TASKS; shutdown() huỷ hết và Arc<PhoneSync> trở về 1.
    #[tokio::test]
    async fn catchup_tasks_are_capped_and_aborted_on_shutdown() {
        let root = Fixture::new();
        let fake = FakeZalo::spawn(Router::new()).await;
        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let session: Session = serde_json::from_value(json!({
            "uid": "1000", "zpw_sek": "fake-cookie", "zpw_enk": KEY, "device_id": "dev-1", "client": "pc"
        }))
        .unwrap();
        let store = Arc::new(Store::open(&root.0, "1000").unwrap());
        let ingress = Arc::new(Ingress::new(store, Arc::new(EventHub::default()), Webhooks::open(&root.0, &json!({})), "1000".into()));
        let contacts = Arc::new(Contacts::new(http.clone(), endpoints.clone(), session.clone(), (24, 697)));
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
        let held = ps.catchup_sem.clone().acquire_many_owned(4).await.unwrap();
        for i in 0..200 {
            ps.request_thread_catchup("user".to_owned(), format!("peer-{i}"), None);
        }
        assert_eq!(ps.catchup_tasks.lock().unwrap().len(), MAX_CATCHUP_TASKS);
        assert!(Arc::strong_count(&ps) > 1);
        ps.shutdown();
        assert!(ps.catchup_tasks.lock().unwrap().is_empty());
        drop(held);
        tokio::time::timeout(Duration::from_secs(3), async {
            while Arc::strong_count(&ps) > 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("task bù tin thiếu bị huỷ phải nhả Arc<PhoneSync>");
    }
}
