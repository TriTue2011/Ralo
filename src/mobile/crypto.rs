//! Native iOS 261002 cryptographic primitives, ZCID codecs, ChatElement framing, and SocketCrypto (ProV21).

use std::{
    collections::BTreeMap,
    io::{Read as _, Write as _},
};

use aes::{
    Aes128, Aes256,
    cipher::{BlockDecrypt, KeyInit, generic_array::GenericArray},
};
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit as _},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use cbc::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use flate2::{
    Compression, Crc,
    read::{GzDecoder, ZlibDecoder},
    write::GzEncoder,
};
use md5::{Digest as _, Md5};
use serde_json::Value;
use subtle::ConstantTimeEq as _;

use crate::mobile::{
    constants::*,
    login::MobileError,
    x25519::{x25519, x25519_public_key},
};

pub const DEFAULT_MAX_DECOMPRESS_BYTES: usize = 4 * 1024 * 1024;
const ZERO_IV: [u8; 16] = [0_u8; 16];

pub fn hex_upper(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len() * 2);
    for b in data {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02X}");
    }
    s
}

pub fn hex_lower(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len() * 2);
    for b in data {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

pub fn is_hex(s: &str) -> bool {
    let trimmed = s.trim();
    !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn unhex(s: &str) -> Result<Vec<u8>, MobileError> {
    let trimmed = s.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() % 2 != 0 {
        return Err(MobileError::Crypto(format!("odd hex length ({})", bytes.len())));
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let pair = std::str::from_utf8(chunk)
            .map_err(|_| MobileError::Crypto("non-UTF8 hex character".into()))?;
        let val = u8::from_str_radix(pair, 16)
            .map_err(|_| MobileError::Crypto("invalid hex digit".into()))?;
        out.push(val);
    }
    Ok(out)
}

pub fn md5_hex(data: &[u8]) -> String {
    let digest = Md5::digest(data);
    hex_lower(&digest)
}

pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = Crc::new();
    crc.update(data);
    crc.sum()
}

fn read_bounded<R: std::io::Read>(mut reader: R, max_bytes: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0_u8; 8192];
    loop {
        let n = reader.read(&mut buf).ok()?;
        if n == 0 {
            return Some(out);
        }
        if out.len().saturating_add(n) > max_bytes {
            return None;
        }
        out.extend_from_slice(&buf[..n]);
    }
}

pub fn gunzip_or_inflate(data: &[u8], max_bytes: usize) -> Option<Vec<u8>> {
    if data.len() < 2 || max_bytes == 0 {
        return None;
    }
    let b0 = data[0];
    let b1 = data[1];
    let is_gzip = b0 == 0x1F && b1 == 0x8B;
    let is_zlib = b0 == 0x78 && (((b0 as u16) << 8) | (b1 as u16)) % 31 == 0;
    if is_gzip {
        read_bounded(GzDecoder::new(data), max_bytes)
    } else if is_zlib {
        read_bounded(ZlibDecoder::new(data), max_bytes)
    } else {
        None
    }
}

pub fn gzip_compress(data: &[u8]) -> Option<Vec<u8>> {
    if data.is_empty() {
        return Some(Vec::new());
    }
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).ok()?;
    encoder.finish().ok()
}

pub fn aes_cbc_encrypt(key: &[u8], iv: &[u8; 16], plaintext: &[u8]) -> Result<Vec<u8>, MobileError> {
    match key.len() {
        16 => {
            let enc = cbc::Encryptor::<Aes128>::new_from_slices(key, iv)
                .map_err(|_| MobileError::Crypto("invalid AES-128-CBC key/iv".into()))?;
            Ok(enc.encrypt_padded_vec_mut::<Pkcs7>(plaintext))
        }
        32 => {
            let enc = cbc::Encryptor::<Aes256>::new_from_slices(key, iv)
                .map_err(|_| MobileError::Crypto("invalid AES-256-CBC key/iv".into()))?;
            Ok(enc.encrypt_padded_vec_mut::<Pkcs7>(plaintext))
        }
        n => Err(MobileError::Crypto(format!("unsupported AES key length {n}"))),
    }
}

pub fn aes_cbc_decrypt(key: &[u8], iv: &[u8; 16], ciphertext: &[u8]) -> Result<Vec<u8>, MobileError> {
    if ciphertext.is_empty() || ciphertext.len() % 16 != 0 {
        return Err(MobileError::Crypto("AES-CBC ciphertext must be non-empty 16-byte multiple".into()));
    }
    match key.len() {
        16 => {
            let dec = cbc::Decryptor::<Aes128>::new_from_slices(key, iv)
                .map_err(|_| MobileError::Crypto("invalid AES-128-CBC key/iv".into()))?;
            dec.decrypt_padded_vec_mut::<Pkcs7>(ciphertext)
                .map_err(|_| MobileError::Crypto("AES-128-CBC PKCS7 decrypt failed".into()))
        }
        32 => {
            let dec = cbc::Decryptor::<Aes256>::new_from_slices(key, iv)
                .map_err(|_| MobileError::Crypto("invalid AES-256-CBC key/iv".into()))?;
            dec.decrypt_padded_vec_mut::<Pkcs7>(ciphertext)
                .map_err(|_| MobileError::Crypto("AES-256-CBC PKCS7 decrypt failed".into()))
        }
        n => Err(MobileError::Crypto(format!("unsupported AES key length {n}"))),
    }
}

fn aes_256_cbc_decrypt_unpadded(key: &[u8], iv: &[u8; 16], ciphertext: &[u8]) -> Result<Vec<u8>, MobileError> {
    if ciphertext.is_empty() || ciphertext.len() % 16 != 0 {
        return Err(MobileError::Crypto("unpadded AES-CBC input must be 16-byte aligned".into()));
    }
    let cipher = Aes256::new_from_slice(key)
        .map_err(|_| MobileError::Crypto("invalid AES-256 key".into()))?;
    let mut out = Vec::with_capacity(ciphertext.len());
    let mut prev = *iv;
    for chunk in ciphertext.chunks_exact(16) {
        let mut block = GenericArray::clone_from_slice(chunk);
        cipher.decrypt_block(&mut block);
        for i in 0..16 {
            out.push(block[i] ^ prev[i]);
        }
        prev.copy_from_slice(chunk);
    }
    Ok(out)
}

fn aes_128_ecb_decrypt_pkcs7(key: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, MobileError> {
    if ciphertext.is_empty() || ciphertext.len() % 16 != 0 {
        return Err(MobileError::Crypto("AES-ECB ciphertext must be non-empty 16-byte multiple".into()));
    }
    let cipher = Aes128::new_from_slice(key)
        .map_err(|_| MobileError::Crypto("invalid AES-128-ECB key".into()))?;
    let mut out = Vec::with_capacity(ciphertext.len());
    for chunk in ciphertext.chunks_exact(16) {
        let mut block = GenericArray::clone_from_slice(chunk);
        cipher.decrypt_block(&mut block);
        out.extend_from_slice(&block);
    }
    let pad = *out.last().unwrap_or(&0) as usize;
    if pad == 0 || pad > 16 || pad > out.len() {
        return Err(MobileError::Crypto("invalid PKCS7 padding".into()));
    }
    if !out[out.len() - pad..].iter().all(|&b| b as usize == pad) {
        return Err(MobileError::Crypto("invalid PKCS7 padding bytes".into()));
    }
    out.truncate(out.len() - pad);
    Ok(out)
}

pub fn platform_string(short_model: &str, os_version: &str, jailbroken: bool) -> String {
    let clean_model = short_model.replace(',', "_");
    let clean_model = clean_model.trim();
    let model = if clean_model.is_empty() { DEFAULT_SHORT_MODEL } else { clean_model };
    let clean_os = os_version.replace(',', ".");
    let clean_os = clean_os.trim();
    let os = if clean_os.is_empty() { DEFAULT_IOS_VERSION } else { clean_os };
    format!("{model}_@{os}_@{}", if jailbroken { "JB" } else { "NJ" })
}

pub fn generate_zcid(idfa: &str, platform: &str, timestamp_ms: i64) -> Result<String, MobileError> {
    let clean_idfa = idfa.replace(',', "");
    let clean_idfa = clean_idfa.trim();
    let clean_platform = platform.replace(',', "_");
    let clean_platform = clean_platform.trim();
    let pt = format!("{clean_idfa},{clean_platform},{timestamp_ms}");
    let ct = aes_cbc_encrypt(DEFAULT_IDENTITY_CIPHER_KEY.as_bytes(), &ZERO_IV, pt.as_bytes())?;
    Ok(format!("1_{}", hex_upper(&ct)))
}

pub fn extract_zcid_identity(zcid: &str) -> (String, String) {
    let fallback_platform = platform_string(DEFAULT_SHORT_MODEL, DEFAULT_IOS_VERSION, false);
    let stripped = zcid.strip_prefix("1_").unwrap_or(zcid);
    if stripped.len() < 32 {
        return (DEFAULT_IDFA.to_owned(), fallback_platform);
    }
    let Ok(ct) = unhex(stripped) else {
        return (DEFAULT_IDFA.to_owned(), fallback_platform);
    };
    if ct.is_empty() || ct.len() % 16 != 0 {
        return (DEFAULT_IDFA.to_owned(), fallback_platform);
    }
    let key = DEFAULT_IDENTITY_CIPHER_KEY.as_bytes();
    let plain = aes_cbc_decrypt(key, &ZERO_IV, &ct)
        .or_else(|_| aes_256_cbc_decrypt_unpadded(key, &ZERO_IV, &ct));
    let Ok(mut plain) = plain else {
        return (DEFAULT_IDFA.to_owned(), fallback_platform);
    };
    while plain.last().is_some_and(|&b| b <= 0x20) {
        plain.pop();
    }
    let Ok(raw) = String::from_utf8(plain) else {
        return (DEFAULT_IDFA.to_owned(), fallback_platform);
    };
    let mut parts = raw.split(',');
    let imei = parts.next().unwrap_or("").trim();
    let platform = parts.next().unwrap_or("").trim();
    if imei.is_empty() || platform.is_empty() {
        (DEFAULT_IDFA.to_owned(), fallback_platform)
    } else {
        (imei.to_owned(), platform.to_owned())
    }
}

/// Derives the 32-byte ASCII parameter key from `zcid`: 16 even chars forward + 16 odd chars reversed from the tail.
pub fn param_key_from_zcid(zcid: &str) -> Result<[u8; 32], MobileError> {
    let stripped = zcid.strip_prefix("1_").unwrap_or(zcid);
    let bytes = stripped.as_bytes();
    if bytes.len() < 32 {
        return Err(MobileError::Crypto(format!("zcid too short ({})", bytes.len())));
    }
    let mut key = [0_u8; 32];
    let mut idx = 0_usize;
    for (i, &b) in bytes.iter().enumerate() {
        if i % 2 == 0 {
            key[idx] = b;
            idx += 1;
            if idx == 16 {
                break;
            }
        }
    }
    if idx != 16 {
        return Err(MobileError::Crypto("derived paramKey even half != 16".into()));
    }
    for (i, &b) in bytes.iter().enumerate().rev() {
        if i % 2 == 1 {
            key[idx] = b;
            idx += 1;
            if idx == 32 {
                break;
            }
        }
    }
    if idx != 32 {
        return Err(MobileError::Crypto("derived paramKey odd half != 16".into()));
    }
    Ok(key)
}

pub fn encrypt_zcid_params(inner: &Value, zcid: &str) -> Result<String, MobileError> {
    let json = serde_json::to_vec(inner)
        .map_err(|e| MobileError::Crypto(format!("json serialize failed: {e}")))?;
    let key = param_key_from_zcid(zcid)?;
    let ct = aes_cbc_encrypt(&key, &ZERO_IV, &json)?;
    Ok(hex_lower(&ct))
}

pub fn decrypt_zcid_params(hex_blob: &str, zcid: &str) -> Result<Value, MobileError> {
    let ct = unhex(hex_blob)?;
    let key = param_key_from_zcid(zcid)?;
    let pt = aes_cbc_decrypt(&key, &ZERO_IV, &ct)?;
    let raw = gunzip_or_inflate(&pt, DEFAULT_MAX_DECOMPRESS_BYTES).unwrap_or(pt);
    let val: Value = serde_json::from_slice(&raw)
        .map_err(|e| MobileError::Crypto(format!("decrypted zcid json parse failed: {e}")))?;
    if val.is_object() || val.is_array() {
        Ok(val)
    } else {
        Err(MobileError::Crypto("decrypted zcid payload is neither JSON object nor array".into()))
    }
}

pub fn decrypt_zcid_prefix_cbc_or_ecb(hex_blob: &str, zcid: &str) -> Result<Value, MobileError> {
    let ct = unhex(hex_blob)?;
    let stripped = zcid.strip_prefix("1_").unwrap_or(zcid);
    let candidates = [zcid.as_bytes(), stripped.as_bytes()];
    for candidate in candidates {
        if candidate.len() < 16 {
            continue;
        }
        let key = &candidate[..16];
        if let Ok(pt) = aes_cbc_decrypt(key, &ZERO_IV, &ct) {
            let raw = gunzip_or_inflate(&pt, DEFAULT_MAX_DECOMPRESS_BYTES).unwrap_or(pt);
            if let Ok(val) = serde_json::from_slice::<Value>(&raw) {
                if val.is_object() || val.is_array() {
                    return Ok(val);
                }
            }
        }
        if let Ok(pt) = aes_128_ecb_decrypt_pkcs7(key, &ct) {
            let raw = gunzip_or_inflate(&pt, DEFAULT_MAX_DECOMPRESS_BYTES).unwrap_or(pt);
            if let Ok(val) = serde_json::from_slice::<Value>(&raw) {
                if val.is_object() || val.is_array() {
                    return Ok(val);
                }
            }
        }
    }
    Err(MobileError::Crypto("unable to decrypt zcid prefix payload".into()))
}

pub fn make_signature(params: &BTreeMap<String, String>, api_secret: &str) -> String {
    let mut pairs: Vec<(&str, &str)> = params
        .iter()
        .filter(|(k, _)| k.as_str() != "sig")
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    pairs.sort_by(|(a, _), (b, _)| {
        a.to_ascii_lowercase()
            .cmp(&b.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    let mut concat = String::new();
    for (k, v) in pairs {
        concat.push_str(k);
        concat.push('=');
        concat.push_str(v);
    }
    concat.push_str(api_secret);
    md5_hex(concat.as_bytes())
}

pub fn encrypt_phone_bound_value(value: &str, phone: &str, prefix: &str) -> Result<String, MobileError> {
    let seed = format!("{prefix}{}", phone.to_lowercase());
    let digest = md5_hex(seed.as_bytes());
    let key = &digest.as_bytes()[5..21];
    let ct = aes_cbc_encrypt(key, &ZERO_IV, value.as_bytes())?;
    Ok(hex_upper(&ct))
}

pub fn xor_cyclic(data: &[u8], key: &[u8]) -> Vec<u8> {
    if key.is_empty() {
        return data.to_vec();
    }
    let klen = key.len();
    data.iter()
        .enumerate()
        .map(|(i, &b)| b ^ key[i % klen])
        .collect()
}

pub fn encrypt_http_data(payload: &[u8], src_id: i32, frame_size: u32, key_data: &[u8]) -> Vec<u8> {
    let k1 = xor_cyclic(key_data, &frame_size.to_le_bytes());
    let k2 = xor_cyclic(&k1, &src_id.to_le_bytes());
    xor_cyclic(payload, &k2)
}

pub fn derive_authen_v3_aes_key(timestamp_sec: u32, aes_private_id: i64) -> [u8; 32] {
    let mut key = [0_u8; 32];
    key[0..4].copy_from_slice(&timestamp_sec.to_be_bytes());
    key[4..12].copy_from_slice(&(aes_private_id as u64).to_be_bytes());
    key[12..28].copy_from_slice(&AUTHEN_V3_AES_STATIC16);
    key[28..32].copy_from_slice(&AUTHEN_V3_AES_TAIL4);
    key
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatElementFrame {
    pub frame_size: u32,
    pub version: i8,
    pub checksum: u32,
    pub need_ack: u8,
    pub msg_type: i8,
    pub seq_id: i32,
    pub src_id: i32,
    pub src_type: i8,
    pub cmd: i16,
    pub sub_cmd: i8,
    pub des_id: i32,
    pub des_type: i8,
    pub global_msg_id: i64,
    pub ret_code: i32,
    pub body_data: Vec<u8>,
    pub decoded_body_data: Vec<u8>,
}

pub fn pack_chat_element_frame(
    body_data: &[u8],
    src_id: i32,
    src_type: i8,
    msg_type: i8,
    cmd: i16,
    sub_cmd: i8,
    seq_id: i32,
    need_ack: u8,
    des_id: i32,
    des_type: i8,
    global_msg_id: i64,
    ret_code: i32,
    version: i8,
    socket_key: &[u8],
) -> Vec<u8> {
    let hdr_len: usize = if msg_type == 2 {
        36
    } else if msg_type == 3 || msg_type == 4 {
        27
    } else {
        23
    };
    let frame_size = (hdr_len + body_data.len()) as u32;
    let norm_ack: i64 = if need_ack != 0 { 1 } else { 0 };
    let mut base_sum = norm_ack
        + (msg_type as i64)
        + (seq_id as i64)
        + (src_id as i64)
        + (src_type as i64)
        + (cmd as i64)
        + (sub_cmd as i64);
    if msg_type == 2 {
        base_sum = base_sum
            .wrapping_add(des_id as i64)
            .wrapping_add(des_type as i64)
            .wrapping_add(global_msg_id);
    } else if msg_type == 3 || msg_type == 4 {
        base_sum = base_sum.wrapping_add(ret_code as i64);
    }
    let checksum = (base_sum as u32) ^ CHECKSUM_MAGIC;

    let mut out = Vec::with_capacity(frame_size as usize);
    out.extend_from_slice(&frame_size.to_le_bytes());
    out.push(version as u8);
    out.extend_from_slice(&checksum.to_le_bytes());
    out.push(need_ack);
    out.push(msg_type as u8);
    out.extend_from_slice(&seq_id.to_le_bytes());
    out.extend_from_slice(&src_id.to_le_bytes());
    out.push(src_type as u8);
    out.extend_from_slice(&cmd.to_le_bytes());
    out.push(sub_cmd as u8);
    if msg_type == 2 {
        out.extend_from_slice(&des_id.to_le_bytes());
        out.push(des_type as u8);
        out.extend_from_slice(&global_msg_id.to_le_bytes());
    } else if msg_type == 3 || msg_type == 4 {
        out.extend_from_slice(&ret_code.to_le_bytes());
    }
    if !body_data.is_empty() {
        if version == 1 {
            out.extend_from_slice(body_data);
        } else {
            let enc = encrypt_http_data(body_data, src_id, frame_size, socket_key);
            out.extend_from_slice(&enc);
        }
    }
    out
}

pub fn unpack_chat_element_frame(raw: &[u8], socket_key: &[u8]) -> Result<ChatElementFrame, MobileError> {
    if raw.len() < 23 {
        return Err(MobileError::Crypto(format!("ChatElement frame too short ({} < 23)", raw.len())));
    }
    let frame_size = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
    if frame_size as usize != raw.len() {
        return Err(MobileError::Crypto(format!(
            "ChatElement frameSize mismatch ({frame_size} != {})",
            raw.len()
        )));
    }
    let version = raw[4] as i8;
    let checksum = u32::from_le_bytes([raw[5], raw[6], raw[7], raw[8]]);
    let need_ack = raw[9];
    let msg_type = raw[10] as i8;
    let seq_id = i32::from_le_bytes([raw[11], raw[12], raw[13], raw[14]]);
    let src_id = i32::from_le_bytes([raw[15], raw[16], raw[17], raw[18]]);
    let src_type = raw[19] as i8;
    let cmd = i16::from_le_bytes([raw[20], raw[21]]);
    let sub_cmd = raw[22] as i8;

    let mut des_id: i32 = 0;
    let mut des_type: i8 = 0;
    let mut global_msg_id: i64 = 0;
    let mut ret_code: i32 = 0;
    let mut hdr_len: usize = 23;

    if msg_type == 2 {
        if raw.len() < 36 {
            return Err(MobileError::Crypto("msgType=2 ChatElement frame too short (< 36)".into()));
        }
        des_id = i32::from_le_bytes([raw[23], raw[24], raw[25], raw[26]]);
        des_type = raw[27] as i8;
        global_msg_id = i64::from_le_bytes([
            raw[28], raw[29], raw[30], raw[31], raw[32], raw[33], raw[34], raw[35],
        ]);
        hdr_len = 36;
    } else if msg_type == 3 || msg_type == 4 {
        if raw.len() < 27 {
            return Err(MobileError::Crypto(format!("msgType={msg_type} ChatElement frame too short (< 27)")));
        }
        ret_code = i32::from_le_bytes([raw[23], raw[24], raw[25], raw[26]]);
        des_id = ret_code;
        hdr_len = 27;
    }

    let norm_ack: i64 = if need_ack != 0 { 1 } else { 0 };
    let mut base_sum = norm_ack
        + (msg_type as i64)
        + (seq_id as i64)
        + (src_id as i64)
        + (src_type as i64)
        + (cmd as i64)
        + (sub_cmd as i64);
    if msg_type == 2 {
        base_sum = base_sum
            .wrapping_add(des_id as i64)
            .wrapping_add(des_type as i64)
            .wrapping_add(global_msg_id);
    } else if msg_type == 3 || msg_type == 4 {
        base_sum = base_sum.wrapping_add(ret_code as i64);
    }
    let expected_csum = (base_sum as u32) ^ CHECKSUM_MAGIC;
    if checksum != expected_csum {
        return Err(MobileError::Crypto("ChatElement checksum mismatch".into()));
    }

    let enc_body = &raw[hdr_len..];
    let body_data = if enc_body.is_empty() || version == 1 {
        enc_body.to_vec()
    } else {
        encrypt_http_data(enc_body, src_id, frame_size, socket_key)
    };
    let decoded_body_data = if !body_data.is_empty() && msg_type != 4 {
        gunzip_or_inflate(&body_data, DEFAULT_MAX_DECOMPRESS_BYTES).unwrap_or_else(|| body_data.clone())
    } else {
        body_data.clone()
    };

    Ok(ChatElementFrame {
        frame_size,
        version,
        checksum,
        need_ack,
        msg_type,
        seq_id,
        src_id,
        src_type,
        cmd,
        sub_cmd,
        des_id,
        des_type,
        global_msg_id,
        ret_code,
        body_data,
        decoded_body_data,
    })
}

/// Builds `cmd=1, subCmd=5` `AUTHEN` ChatElement payload bytes for `UXChatSocket` (`0x7d0`).
pub fn pack_socket_authen_frame(
    src_id: i32,
    session_key: &str,
    device_model: &str,
    imei: &str,
    seq_id: i32,
) -> Vec<u8> {
    let sk = session_key.as_bytes();
    let model = device_model.as_bytes();
    let imei_b = imei.as_bytes();
    let mut body = Vec::with_capacity(24 + model.len() + imei_b.len() + sk.len());
    body.push(CLIENT_TYPE_IOS);
    body.extend_from_slice(&0_u32.to_le_bytes()); // nonce
    body.extend_from_slice(&0_u16.to_le_bytes()); // networkType
    body.extend_from_slice(&(CLIENT_VERSION_IOS as u32).to_le_bytes());
    body.push(1_u8); // flag4 (subCmd >= 4)
    body.extend_from_slice(&(model.len() as u16).to_le_bytes());
    body.extend_from_slice(model);
    body.extend_from_slice(&(imei_b.len() as u16).to_le_bytes());
    body.extend_from_slice(imei_b);
    body.extend_from_slice(&0_u16.to_le_bytes());
    body.extend_from_slice(&0_u32.to_le_bytes());
    body.extend_from_slice(&(sk.len() as u16).to_le_bytes());
    body.extend_from_slice(sk);

    pack_chat_element_frame(
        &body,
        src_id,
        3,
        1,
        1,
        5,
        seq_id,
        1,
        src_id,
        3,
        0,
        0,
        CHAT_ELEMENT_VERSION,
        SOCKET_KEY_DATA,
    )
}

/// Builds `cmd=2, subCmd=2` Heartbeat Ping ChatElement payload bytes (29B -> 57B sealed `0x04`).
pub fn pack_socket_heartbeat_frame(src_id: i32, counter: u32, seq_id: i32) -> Vec<u8> {
    let mut body = Vec::with_capacity(6);
    body.push(0x01);
    body.push(0x02);
    body.extend_from_slice(&counter.to_le_bytes());
    pack_chat_element_frame(
        &body,
        src_id,
        3,
        1,
        2,
        2,
        seq_id,
        1,
        src_id,
        3,
        0,
        0,
        CHAT_ELEMENT_VERSION,
        SOCKET_KEY_DATA,
    )
}

#[derive(Clone)]
pub struct SocketCrypto {
    key_set_id: String,
    current_key: [u8; 32],
    previous_key: Option<[u8; 32]>,
    client_private_key: [u8; 32],
    client_public_key: [u8; 32],
}

impl std::fmt::Debug for SocketCrypto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SocketCrypto")
            .field("key_set_id", &self.key_set_id)
            .field("has_previous_key", &self.previous_key.is_some())
            .finish()
    }
}

impl SocketCrypto {
    pub fn new(key_set_id: &str, key_set_value_b64: &str) -> Result<Self, MobileError> {
        let mut priv_key = [0_u8; 32];
        getrandom::fill(&mut priv_key)
            .map_err(|_| MobileError::Crypto("getrandom failed for X25519 key".into()))?;
        Self::with_ephemeral_key(key_set_id, key_set_value_b64, priv_key)
    }

    pub fn with_ephemeral_key(
        key_set_id: &str,
        key_set_value_b64: &str,
        client_private_key: [u8; 32],
    ) -> Result<Self, MobileError> {
        let clean_id = key_set_id.trim();
        if clean_id.is_empty() || clean_id.len() > 255 {
            return Err(MobileError::InvalidArgument("Socket keySetId must be 1..255 UTF-8 bytes".into()));
        }
        let decoded = STANDARD
            .decode(key_set_value_b64.trim())
            .map_err(|_| MobileError::Crypto("Socket keySetValue invalid base64".into()))?;
        let current_key: [u8; 32] = decoded
            .try_into()
            .map_err(|_| MobileError::Crypto("Socket keySetValue must decode to 32 bytes".into()))?;
        let client_public_key = x25519_public_key(client_private_key);
        Ok(Self {
            key_set_id: clean_id.to_owned(),
            current_key,
            previous_key: None,
            client_private_key,
            client_public_key,
        })
    }

    pub fn key_set_id(&self) -> &str {
        &self.key_set_id
    }

    pub fn client_public_key(&self) -> [u8; 32] {
        self.client_public_key
    }

    pub fn rotate_key_set(&mut self, key_set_id: &str, key_set_value_b64: &str) -> Result<(), MobileError> {
        let clean_id = key_set_id.trim();
        if clean_id.is_empty() || clean_id.len() > 255 {
            return Err(MobileError::InvalidArgument("Socket keySetId must be 1..255 UTF-8 bytes".into()));
        }
        let decoded = STANDARD
            .decode(key_set_value_b64.trim())
            .map_err(|_| MobileError::Crypto("Socket keySetValue invalid base64".into()))?;
        let new_key: [u8; 32] = decoded
            .try_into()
            .map_err(|_| MobileError::Crypto("Socket keySetValue must decode to 32 bytes".into()))?;
        self.previous_key = Some(self.current_key);
        self.key_set_id = clean_id.to_owned();
        self.current_key = new_key;
        Ok(())
    }

    pub fn seal_authen_frame(
        &self,
        chat_element_payload: &[u8],
        server_pub_key_b64: &str,
    ) -> Result<Vec<u8>, MobileError> {
        let mut inner_nonce = [0_u8; 12];
        let mut outer_nonce = [0_u8; 12];
        getrandom::fill(&mut inner_nonce)
            .and_then(|_| getrandom::fill(&mut outer_nonce))
            .map_err(|_| MobileError::Crypto("getrandom failed for AUTHEN nonces".into()))?;
        self.seal_authen_frame_with_ephemeral(
            chat_element_payload,
            server_pub_key_b64,
            inner_nonce,
            outer_nonce,
        )
    }

    pub fn seal_authen_frame_with_ephemeral(
        &self,
        chat_element_payload: &[u8],
        server_pub_key_b64: &str,
        inner_nonce: [u8; 12],
        outer_nonce: [u8; 12],
    ) -> Result<Vec<u8>, MobileError> {
        if chat_element_payload.len() < 23 {
            return Err(MobileError::Crypto("AUTHEN ChatElement too short".into()));
        }
        let ce_frame_size = u32::from_le_bytes([
            chat_element_payload[0],
            chat_element_payload[1],
            chat_element_payload[2],
            chat_element_payload[3],
        ]);
        if ce_frame_size as usize != chat_element_payload.len() {
            return Err(MobileError::Crypto("AUTHEN ChatElement frameSize mismatch".into()));
        }
        let ce_version = chat_element_payload[4];
        if ce_version != 1 && ce_version != 2 {
            return Err(MobileError::Crypto(format!("Unsupported ChatElement version {ce_version}")));
        }

        let srv_pub_vec = STANDARD
            .decode(server_pub_key_b64.trim())
            .map_err(|_| MobileError::Crypto("SocketEntity.pubKey invalid base64".into()))?;
        let srv_pub: [u8; 32] = srv_pub_vec
            .try_into()
            .map_err(|_| MobileError::Crypto("SocketEntity.pubKey must decode to 32 bytes".into()))?;
        let outer_key = x25519(self.client_private_key, srv_pub);
        if bool::from(outer_key.ct_eq(&[0_u8; 32])) {
            return Err(MobileError::Crypto("X25519 shared secret is all-zero".into()));
        }

        let ce_body_from_5 = &chat_element_payload[5..];
        let inner_cipher = Aes256Gcm::new_from_slice(&self.current_key)
            .map_err(|_| MobileError::Crypto("invalid inner GCM key".into()))?;
        let inner_ct_tag = inner_cipher
            .encrypt(Nonce::from_slice(&inner_nonce), ce_body_from_5)
            .map_err(|_| MobileError::Crypto("AUTHEN inner GCM seal failed".into()))?;

        let ks_id_bytes = self.key_set_id.as_bytes();
        let mut plain_outer = Vec::with_capacity(inner_ct_tag.len() + 12 + ks_id_bytes.len() + 1);
        plain_outer.extend_from_slice(&inner_ct_tag);
        plain_outer.extend_from_slice(&inner_nonce);
        plain_outer.extend_from_slice(ks_id_bytes);
        plain_outer.push(ks_id_bytes.len() as u8);

        let outer_cipher = Aes256Gcm::new_from_slice(&outer_key)
            .map_err(|_| MobileError::Crypto("invalid outer GCM key".into()))?;
        let outer_ct_tag = outer_cipher
            .encrypt(Nonce::from_slice(&outer_nonce), plain_outer.as_slice())
            .map_err(|_| MobileError::Crypto("AUTHEN outer GCM seal failed".into()))?;

        let wire_type = ce_version.wrapping_add(2).wrapping_add(4);
        let total_wire_len = (5 + outer_ct_tag.len() + 12 + 32 + 32) as u32;
        let mut out = Vec::with_capacity(total_wire_len as usize);
        out.extend_from_slice(&total_wire_len.to_le_bytes());
        out.push(wire_type);
        out.extend_from_slice(&outer_ct_tag);
        out.extend_from_slice(&outer_nonce);
        out.extend_from_slice(&self.client_public_key);
        out.extend_from_slice(&srv_pub);
        Ok(out)
    }

    pub fn seal_data_frame(&self, chat_element_payload: &[u8]) -> Result<Vec<u8>, MobileError> {
        let mut nonce = [0_u8; 12];
        getrandom::fill(&mut nonce)
            .map_err(|_| MobileError::Crypto("getrandom failed for data frame nonce".into()))?;
        self.seal_data_frame_with_nonce(chat_element_payload, nonce)
    }

    pub fn seal_data_frame_with_nonce(
        &self,
        chat_element_payload: &[u8],
        nonce12: [u8; 12],
    ) -> Result<Vec<u8>, MobileError> {
        if chat_element_payload.len() < 23 {
            return Err(MobileError::Crypto("ChatElement too short".into()));
        }
        let ce_frame_size = u32::from_le_bytes([
            chat_element_payload[0],
            chat_element_payload[1],
            chat_element_payload[2],
            chat_element_payload[3],
        ]);
        if ce_frame_size as usize != chat_element_payload.len() {
            return Err(MobileError::Crypto("ChatElement frameSize mismatch".into()));
        }
        let ce_version = chat_element_payload[4];
        if ce_version != 1 && ce_version != 2 {
            return Err(MobileError::Crypto(format!("Unsupported ChatElement version {ce_version}")));
        }

        let ce_body_from_5 = &chat_element_payload[5..];
        let cipher = Aes256Gcm::new_from_slice(&self.current_key)
            .map_err(|_| MobileError::Crypto("invalid GCM key".into()))?;
        let ct_tag = cipher
            .encrypt(Nonce::from_slice(&nonce12), ce_body_from_5)
            .map_err(|_| MobileError::Crypto("AES-256-GCM seal failed".into()))?;

        let wire_type = ce_version.wrapping_add(2);
        let total_wire_len = (5 + ct_tag.len() + 12) as u32;
        let mut out = Vec::with_capacity(total_wire_len as usize);
        out.extend_from_slice(&total_wire_len.to_le_bytes());
        out.push(wire_type);
        out.extend_from_slice(&ct_tag);
        out.extend_from_slice(&nonce12);
        Ok(out)
    }

    pub fn open_data_frame(&self, wire_frame: &[u8]) -> Result<Vec<u8>, MobileError> {
        if wire_frame.len() < 51 {
            return Err(MobileError::Crypto(format!(
                "Encrypted socket frame too short ({} < 51)",
                wire_frame.len()
            )));
        }
        let total_wire_len = u32::from_le_bytes([wire_frame[0], wire_frame[1], wire_frame[2], wire_frame[3]]);
        if total_wire_len as usize != wire_frame.len() {
            return Err(MobileError::Crypto("Encrypted socket frame length mismatch".into()));
        }
        let wire_type = wire_frame[4];
        if wire_type != 3 && wire_type != 4 {
            return Err(MobileError::Crypto(format!("Unsupported inbound wireType {wire_type}")));
        }
        let nonce_start = wire_frame.len() - 12;
        let ct_and_tag = &wire_frame[5..nonce_start];
        let nonce = Nonce::from_slice(&wire_frame[nonce_start..]);

        let cipher = Aes256Gcm::new_from_slice(&self.current_key)
            .map_err(|_| MobileError::Crypto("invalid GCM key".into()))?;
        let plaintext = match cipher.decrypt(nonce, ct_and_tag) {
            Ok(pt) => pt,
            Err(_) => {
                let Some(old_key) = self.previous_key else {
                    return Err(MobileError::Crypto(format!(
                        "AES-256-GCM authentication failed (wireType={wire_type})"
                    )));
                };
                let old_cipher = Aes256Gcm::new_from_slice(&old_key)
                    .map_err(|_| MobileError::Crypto("invalid old GCM key".into()))?;
                old_cipher.decrypt(nonce, ct_and_tag).map_err(|_| {
                    MobileError::Crypto(format!(
                        "AES-256-GCM authentication failed on current and previous key (wireType={wire_type})"
                    ))
                })?
            }
        };

        let ce_frame_size = (wire_frame.len() - 28) as u32;
        let ce_version = wire_type - 2;
        let mut reconstructed = Vec::with_capacity(ce_frame_size as usize);
        reconstructed.extend_from_slice(&ce_frame_size.to_le_bytes());
        reconstructed.push(ce_version);
        reconstructed.extend_from_slice(&plaintext);
        Ok(reconstructed)
    }

    /// Mở khung trả lời AUTHEN. Máy chủ trả wireType 3/4 (khoá keySet, như khung dữ liệu)
    /// hoặc wireType 5/6 = ceVersion+4, mã hoá AES-256-GCM bằng khoá X25519 giữa khoá tạm
    /// của client và pubKey của endpoint (đo thật 13/12/2026: AUTHEN bị từ chối retCode=-67
    /// về dạng wireType 6, 55 byte, nonce 12 byte ở cuối). ZolaKit chưa có nhánh này.
    pub fn open_authen_response(
        &self,
        wire_frame: &[u8],
        server_pub_key_b64: &str,
    ) -> Result<Vec<u8>, MobileError> {
        let wire_type = *wire_frame
            .get(4)
            .ok_or_else(|| MobileError::Crypto("AUTHEN response too short".into()))?;
        if wire_type != 5 && wire_type != 6 {
            return self.open_data_frame(wire_frame);
        }
        if wire_frame.len() < 5 + 16 + 12 + 18 {
            return Err(MobileError::Crypto("AUTHEN response (outer key) too short".into()));
        }
        let total_wire_len = u32::from_le_bytes([wire_frame[0], wire_frame[1], wire_frame[2], wire_frame[3]]);
        if total_wire_len as usize != wire_frame.len() {
            return Err(MobileError::Crypto("AUTHEN response length mismatch".into()));
        }
        let srv_pub: [u8; 32] = STANDARD
            .decode(server_pub_key_b64.trim())
            .ok()
            .and_then(|v| v.try_into().ok())
            .ok_or_else(|| MobileError::Crypto("SocketEntity.pubKey must decode to 32 bytes".into()))?;
        let outer_key = x25519(self.client_private_key, srv_pub);
        let nonce_start = wire_frame.len() - 12;
        let plaintext = Aes256Gcm::new_from_slice(&outer_key)
            .map_err(|_| MobileError::Crypto("invalid outer GCM key".into()))?
            .decrypt(Nonce::from_slice(&wire_frame[nonce_start..]), &wire_frame[5..nonce_start])
            .map_err(|_| {
                MobileError::Crypto(format!("AUTHEN response outer GCM open failed (wireType={wire_type})"))
            })?;
        let ce_frame_size = (5 + plaintext.len()) as u32;
        let mut reconstructed = Vec::with_capacity(ce_frame_size as usize);
        reconstructed.extend_from_slice(&ce_frame_size.to_le_bytes());
        reconstructed.push(wire_type - 4);
        reconstructed.extend_from_slice(&plaintext);
        Ok(reconstructed)
    }

    #[cfg(test)]
    pub fn open_authen_frame<F>(
        wire_frame: &[u8],
        server_private_key: [u8; 32],
        resolve_key_set: F,
    ) -> Result<(Vec<u8>, String, [u8; 32]), MobileError>
    where
        F: FnOnce(&str) -> Option<[u8; 32]>,
    {
        if wire_frame.len() < 145 {
            return Err(MobileError::Crypto("Encrypted AUTHEN frame too short".into()));
        }
        let total_len = u32::from_le_bytes([wire_frame[0], wire_frame[1], wire_frame[2], wire_frame[3]]);
        if total_len as usize != wire_frame.len() {
            return Err(MobileError::Crypto("Encrypted AUTHEN length mismatch".into()));
        }
        let wire_type = wire_frame[4];
        if wire_type != 7 && wire_type != 8 {
            return Err(MobileError::Crypto("Unsupported AUTHEN wireType".into()));
        }
        let srv_echo_start = wire_frame.len() - 32;
        let eph_pub_start = srv_echo_start - 32;
        let outer_nonce_start = eph_pub_start - 12;

        let srv_pub_expected = x25519_public_key(server_private_key);
        if &wire_frame[srv_echo_start..] != srv_pub_expected.as_slice() {
            return Err(MobileError::Crypto("AUTHEN serverPubKey echo mismatch".into()));
        }
        let client_eph_pub: [u8; 32] = wire_frame[eph_pub_start..srv_echo_start]
            .try_into()
            .unwrap();
        let outer_key = x25519(server_private_key, client_eph_pub);
        let outer_cipher = Aes256Gcm::new_from_slice(&outer_key).unwrap();
        let plain_outer = outer_cipher
            .decrypt(
                Nonce::from_slice(&wire_frame[outer_nonce_start..eph_pub_start]),
                &wire_frame[5..outer_nonce_start],
            )
            .map_err(|_| MobileError::Crypto("AUTHEN outer GCM open failed".into()))?;

        let ks_len = *plain_outer.last().unwrap_or(&0) as usize;
        if ks_len == 0 || plain_outer.len() < 18 + 28 + ks_len + 1 {
            return Err(MobileError::Crypto("Invalid keySetId trailer length".into()));
        }
        let ks_id_start = plain_outer.len() - 1 - ks_len;
        let ks_id = std::str::from_utf8(&plain_outer[ks_id_start..plain_outer.len() - 1])
            .map_err(|_| MobileError::Crypto("Non-UTF8 keySetId".into()))?
            .to_owned();
        let inner_key = resolve_key_set(&ks_id).ok_or(MobileError::Server {
            code: ERR_INVALID_SESSION_KEY,
            message: "Unknown keySetId".into(),
        })?;
        let inner_nonce_start = ks_id_start - 12;
        let inner_cipher = Aes256Gcm::new_from_slice(&inner_key).unwrap();
        let ce_body_from_5 = inner_cipher
            .decrypt(
                Nonce::from_slice(&plain_outer[inner_nonce_start..ks_id_start]),
                &plain_outer[..inner_nonce_start],
            )
            .map_err(|_| MobileError::Crypto("AUTHEN inner GCM open failed".into()))?;

        let ce_version = wire_type - 6;
        let ce_frame_size = (5 + ce_body_from_5.len()) as u32;
        let mut reconstructed = Vec::with_capacity(ce_frame_size as usize);
        reconstructed.extend_from_slice(&ce_frame_size.to_le_bytes());
        reconstructed.push(ce_version);
        reconstructed.extend_from_slice(&ce_body_from_5);
        Ok((reconstructed, ks_id, client_eph_pub))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn zcid_golden_vector_and_param_key_roundtrip() {
        let expected_zcid = "1_166DBF93CC1D91B465795984762712B0AA167703FF97280D3055408744E639F4F1408DC182A12753B9D08FC854AC79697DBCB304DA0B41582329736B39A00D2C0A80B69183E713FA16E48BF31233647D";
        let platform = platform_string("iP16Pro", "26.3.1", false);
        let generated = generate_zcid(DEFAULT_IDFA, &platform, 1_700_000_000_000).unwrap();
        assert_eq!(generated, expected_zcid);

        let (imei, extracted_platform) = extract_zcid_identity(&generated);
        assert_eq!(imei, DEFAULT_IDFA);
        assert_eq!(extracted_platform, platform);

        let pkey = param_key_from_zcid(&generated).unwrap();
        assert_eq!(pkey.len(), 32);
        // 16 even chars from start + 16 odd chars from end of stripped hex
        assert_eq!(&pkey[..16], b"16B9C19B6758721B");
        assert_eq!(&pkey[16..], b"D4323B46A373160A");

        let payload = json!({"phone_num": "+84912345678", "call_id": "1700000000000"});
        let enc = encrypt_zcid_params(&payload, &generated).unwrap();
        let dec = decrypt_zcid_params(&enc, &generated).unwrap();
        assert_eq!(dec, payload);
    }

    #[test]
    fn signature_and_phone_bound_encryption() {
        let mut params = BTreeMap::new();
        params.insert("api_key".into(), DEFAULT_API_KEY.into());
        params.insert("data".into(), "deadbeef".into());
        params.insert("encryptParams".into(), "1".into());
        params.insert("sig".into(), "ignored".into());
        let sig = make_signature(&params, DEFAULT_API_SECRET);
        let expected_concat = format!(
            "api_key={DEFAULT_API_KEY}data=deadbeefencryptParams=1{DEFAULT_API_SECRET}"
        );
        assert_eq!(sig, md5_hex(expected_concat.as_bytes()));

        let enc_pw = encrypt_phone_bound_value("MyPass123", "+84912345678", PASSWORD_KEY_PREFIX).unwrap();
        assert!(enc_pw.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase()));
        assert!(!enc_pw.is_empty());
    }

    #[test]
    fn chat_element_frame_pack_unpack_all_msg_types() {
        // msgType = 1 (23B header)
        let f1 = pack_chat_element_frame(b"hello", 100_000_101, 3, 1, 10, 1, 7, 1, 0, 0, 0, 0, 2, SOCKET_KEY_DATA);
        assert_eq!(f1.len(), 23 + 5);
        let u1 = unpack_chat_element_frame(&f1, SOCKET_KEY_DATA).unwrap();
        assert_eq!(u1.msg_type, 1);
        assert_eq!(u1.decoded_body_data, b"hello");

        // msgType = 2 (36B header)
        let f2 = pack_chat_element_frame(b"msg2", 100_000_101, 2, 2, 113, 1, 8, 1, 204_278_670, 3, 1_793_167_535_592, 0, 2, SOCKET_KEY_DATA);
        assert_eq!(f2.len(), 36 + 4);
        let u2 = unpack_chat_element_frame(&f2, SOCKET_KEY_DATA).unwrap();
        assert_eq!(u2.msg_type, 2);
        assert_eq!(u2.des_id, 204_278_670);
        assert_eq!(u2.global_msg_id, 1_793_167_535_592);
        assert_eq!(u2.decoded_body_data, b"msg2");

        // msgType = 3 (27B header + gzip auto-inflate)
        let gz = gzip_compress(br#"{"ok":true}"#).unwrap();
        let f3 = pack_chat_element_frame(&gz, 100_000_101, 3, 3, 1230, 6, 9, 0, 0, 0, 0, 0, 2, SOCKET_KEY_DATA);
        assert_eq!(f3.len(), 27 + gz.len());
        let u3 = unpack_chat_element_frame(&f3, SOCKET_KEY_DATA).unwrap();
        assert_eq!(u3.msg_type, 3);
        assert_eq!(u3.decoded_body_data, br#"{"ok":true}"#);

        // msgType = 4 (27B header, NO auto-inflate)
        let f4 = pack_chat_element_frame(&gz, 100_000_101, 3, 4, 1230, 6, 9, 0, 0, 0, 0, -5, 2, SOCKET_KEY_DATA);
        assert_eq!(f4.len(), 27 + gz.len());
        let u4 = unpack_chat_element_frame(&f4, SOCKET_KEY_DATA).unwrap();
        assert_eq!(u4.msg_type, 4);
        assert_eq!(u4.ret_code, -5);
        assert_eq!(u4.decoded_body_data, gz);
    }

    #[test]
    fn socket_crypto_wire_lengths_and_key_rotation() {
        let sk61 = format!("p-5E.100000101.a1.{}", "K".repeat(43));
        assert_eq!(sk61.len(), 61);

        let srv_priv = [0x33_u8; 32];
        let srv_pub_b64 = STANDARD.encode(x25519_public_key(srv_priv));
        let stale_key = [0x10_u8; 32];
        let fresh_key = [0x50_u8; 32];
        let ks_id16 = "m8Qp2Vx9Lz4Rn7Tw";

        let mut crypto = SocketCrypto::with_ephemeral_key(
            ks_id16,
            &STANDARD.encode(fresh_key),
            [0x21_u8; 32],
        )
        .unwrap();

        // 295B mac37 vector
        let authen_295 = pack_socket_authen_frame(
            100_000_101,
            &sk61,
            "iP14_@18.7_@NJ",
            DEFAULT_IDFA,
            1,
        );
        assert_eq!(authen_295.len(), 158);
        let wire_295 = crypto
            .seal_authen_frame_with_ephemeral(&authen_295, &srv_pub_b64, [1_u8; 12], [2_u8; 12])
            .unwrap();
        assert_eq!(wire_295.len(), 295);
        assert_eq!(wire_295[4], 0x08);

        // 300B aead1 vector
        let authen_300 = pack_socket_authen_frame(
            100_000_101,
            &sk61,
            "iP16Pro_@26.3.1_@NJ",
            DEFAULT_IDFA,
            1,
        );
        assert_eq!(authen_300.len(), 163);
        let wire_300 = crypto
            .seal_authen_frame_with_ephemeral(&authen_300, &srv_pub_b64, [3_u8; 12], [4_u8; 12])
            .unwrap();
        assert_eq!(wire_300.len(), 300);
        assert_eq!(wire_300[4], 0x08);

        let (opened_ce, opened_ks, opened_eph) = SocketCrypto::open_authen_frame(
            &wire_300,
            srv_priv,
            |id| if id == ks_id16 { Some(fresh_key) } else { None },
        )
        .unwrap();
        assert_eq!(opened_ks, ks_id16);
        assert_eq!(opened_eph, crypto.client_public_key());
        let unpacked_authen = unpack_chat_element_frame(&opened_ce, SOCKET_KEY_DATA).unwrap();
        assert_eq!(unpacked_authen.cmd, 1);
        assert_eq!(unpacked_authen.sub_cmd, 5);
        assert!(unpacked_authen.body_data.ends_with(sk61.as_bytes()));

        // 57B heartbeat 0x04 vector
        let ping = pack_socket_heartbeat_frame(100_000_101, 77, 2);
        assert_eq!(ping.len(), 29);
        let wire_ping = crypto.seal_data_frame(&ping).unwrap();
        assert_eq!(wire_ping.len(), 57);
        assert_eq!(wire_ping[4], 0x04);

        // Key rotation fallback: seal with old key, rotate to stale_key, open should still succeed via previous_key
        crypto
            .rotate_key_set("ks_next_key_0002", &STANDARD.encode(stale_key))
            .unwrap();
        let opened_old_ping = crypto.open_data_frame(&wire_ping).unwrap();
        assert_eq!(opened_old_ping, ping);

        // Tampered tag rejection
        let mut tampered = wire_ping.clone();
        tampered[20] ^= 0xFF;
        assert!(crypto.open_data_frame(&tampered).is_err());
    }
}
