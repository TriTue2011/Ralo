use std::{borrow::Cow, fmt::{self, Write}};

use aes::{Aes128, Aes192, Aes256};
use base64::{engine::general_purpose::{STANDARD, STANDARD_NO_PAD}, Engine as _};
use cbc::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use md5::{Digest, Md5};
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde::{ser::SerializeMap, Serializer};
use serde_json::Value;

const IV: [u8; 16] = [0; 16];
const QUERY_ESCAPES: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Random,
    KeyLength,
    Outer(Option<i64>),
    Inner(Option<i64>),
    Decrypt,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Random => f.write_str("khong_lay_duoc_ngau_nhien"),
            Self::KeyLength => f.write_str("khoa_ma_hoa_tham_so_khong_hop_le"),
            Self::Outer(Some(code)) => write!(f, "outer error_code={code}"),
            Self::Inner(Some(code)) => write!(f, "inner error_code={code}"),
            Self::Outer(None) | Self::Inner(None) => f.write_str("error_code_khong_hop_le"),
            Self::Decrypt => f.write_str("khong_giai_ma_duoc_phan_hoi"),
        }
    }
}

pub struct Envelope {
    pub query: String,
    // Chi song trong request nay; khong dua vao query hay Debug.
    response_key: Option<[u8; 32]>,
}

pub fn md5_hex(text: &str) -> String {
    format!("{:x}", Md5::digest(text.as_bytes()))
}

fn upper_hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(hex, "{byte:02X}").unwrap();
    }
    hex
}

pub(crate) fn encrypt_with_iv(key: &[u8], iv: &[u8; 16], plain: &[u8]) -> Result<Vec<u8>, Error> {
    macro_rules! cbc {
        ($aes:ty) => {
            cbc::Encryptor::<$aes>::new_from_slices(key, iv)
                .map_err(|_| Error::KeyLength)?
                .encrypt_padded_vec_mut::<Pkcs7>(plain)
        };
    }
    Ok(match key.len() {
        16 => cbc!(Aes128),
        24 => cbc!(Aes192),
        32 => cbc!(Aes256),
        _ => return Err(Error::KeyLength),
    })
}

pub(crate) fn encrypt(key: &[u8], plain: &[u8]) -> Result<Vec<u8>, Error> {
    encrypt_with_iv(key, &IV, plain)
}

pub(crate) fn decrypt_with_iv<'a>(
    key: &[u8],
    iv: &[u8],
    buf: &'a mut [u8],
) -> Result<&'a [u8], Error> {
    macro_rules! decrypt {
        ($aes:ty) => {
            cbc::Decryptor::<$aes>::new_from_slices(key, iv)
                .map_err(|_| Error::KeyLength)?
                .decrypt_padded_mut::<Pkcs7>(buf)
                .map_err(|_| Error::Decrypt)?
        };
    }
    Ok(match key.len() {
        16 => decrypt!(Aes128),
        24 => decrypt!(Aes192),
        32 => decrypt!(Aes256),
        _ => return Err(Error::KeyLength),
    })
}

fn decode_base64_flex(raw: &str) -> Result<Vec<u8>, base64::DecodeError> {
    let trimmed = raw.trim();
    STANDARD.decode(trimmed).or_else(|_| STANDARD_NO_PAD.decode(trimmed))
}

fn decode_flex_aes_key(raw: &str) -> Result<Vec<u8>, Error> {
    let trimmed = raw.trim();
    // Ưu tiên khoá Base64 16/32 byte trước; giữ nhánh ASCII 16/32 byte trước Base64 24 byte
    // vì chuỗi ASCII 32 ký tự cũng hợp lệ khi giải Base64 thành 24 byte.
    if let Ok(decoded) = decode_base64_flex(trimmed)
        && matches!(decoded.len(), 16 | 32)
    {
        return Ok(decoded);
    }
    if matches!(trimmed.len(), 16 | 32) {
        return Ok(trimmed.as_bytes().to_vec());
    }
    if let Ok(decoded) = decode_base64_flex(trimmed)
        && decoded.len() == 24
    {
        return Ok(decoded);
    }
    if trimmed.len() == 24 {
        return Ok(trimmed.as_bytes().to_vec());
    }
    Err(Error::KeyLength)
}

pub(crate) fn session_encrypt_bytes(encoded_key: &str, plain: &[u8]) -> Result<String, Error> {
    let key = STANDARD.decode(encoded_key).map_err(|_| Error::KeyLength)?;
    Ok(STANDARD.encode(encrypt(&key, plain)?))
}

pub fn session_encrypt(encoded_key: &str, value: &Value) -> Result<String, Error> {
    let json_bytes = serde_json::to_vec(value).map_err(|_| Error::Decrypt)?;
    session_encrypt_bytes(encoded_key, &json_bytes)
}

pub(crate) fn encrypt_cloud_with_key(raw_key: &str, value: &Value) -> Result<String, Error> {
    let key = decode_flex_aes_key(raw_key)?;
    let plain = serde_json::to_vec(value).map_err(|_| Error::Decrypt)?;
    let mut iv = [0u8; 16];
    getrandom::fill(&mut iv).map_err(|_| Error::Random)?;
    let cipher = encrypt_with_iv(&key, &iv, &plain)?;
    let mut out = Vec::with_capacity(16 + cipher.len());
    out.extend_from_slice(&iv);
    out.extend_from_slice(&cipher);
    Ok(STANDARD.encode(&out))
}

fn postlogin_with_key_bytes(payload: &Value, key: &[u8]) -> Result<Value, Error> {
    if let Some(code) = payload.get("error_code") {
        if code.as_i64() != Some(0) { return Err(Error::Outer(code.as_i64())); }
    }
    let Some(encoded) = payload["data"].as_str() else {
        let data = &payload["data"];
        if let Some(code) = data.get("error_code") {
            if code.as_i64() != Some(0) { return Err(Error::Inner(code.as_i64())); }
        }
        return Ok(data.clone());
    };
    if encoded.is_empty() { return Ok(Value::Null); }
    let mut bytes = STANDARD.decode(encoded).map_err(|_| Error::Decrypt)?;
    let plain = decrypt_with_iv(key, &IV, &mut bytes)?;
    let inner: Value = serde_json::from_slice(plain).map_err(|_| Error::Decrypt)?;
    if let Some(code) = inner.get("error_code") {
        if code.as_i64() != Some(0) { return Err(Error::Inner(code.as_i64())); }
        Ok(inner["data"].clone())
    } else { Ok(inner) }
}

pub fn postlogin(payload: &Value, encoded_key: &str) -> Result<Value, Error> {
    let key = STANDARD.decode(encoded_key).map_err(|_| Error::KeyLength)?;
    postlogin_with_key_bytes(payload, &key)
}

pub(crate) fn decrypt_cloud_with_key(payload: &Value, raw_key: &str) -> Result<Value, Error> {
    if let Some(code) = payload.get("error_code") {
        // Lớp `N` của Zalo PC coi outer error_code 0 và -904 là thành công (`S={0:!0,[-904]:!0}`).
        if !matches!(code.as_i64(), Some(0 | -904)) {
            return Err(Error::Outer(code.as_i64()));
        }
    }
    let Some(encoded) = payload["data"].as_str() else {
        let data = &payload["data"];
        if let Some(code) = data.get("error_code") {
            if code.as_i64() != Some(0) {
                return Err(Error::Inner(code.as_i64()));
            }
        }
        return Ok(data.clone());
    };
    let trimmed = encoded.trim();
    if trimmed.is_empty() {
        return Ok(Value::Null);
    }
    let key = decode_flex_aes_key(raw_key)?;
    let mut bytes = decode_base64_flex(trimmed).map_err(|_| Error::Decrypt)?;
    if bytes.len() < 32 {
        return Err(Error::Decrypt);
    }
    let (iv, cipher) = bytes.split_at_mut(16);
    let plain = decrypt_with_iv(&key, iv, cipher)?;
    let mut inner: Value = serde_json::from_slice(plain).map_err(|_| Error::Decrypt)?;
    let parsed = inner
        .as_str()
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .filter(|v| v.is_object() || v.is_array());
    if let Some(unwrapped) = parsed {
        inner = unwrapped;
    }
    if let Some(code) = inner.get("error_code") {
        if code.as_i64() != Some(0) {
            return Err(Error::Inner(code.as_i64()));
        }
        if let Some(data) = inner.get("data") {
            return Ok(data.clone());
        }
    }
    Ok(inner)
}

fn request_json(params: &[(&str, Value)]) -> Vec<u8> {
    // Khong dua qua Map: phai giu thu tu JSON cua Python truoc khi ma hoa.
    let mut bytes = Vec::new();
    let mut encoder = serde_json::Serializer::new(&mut bytes);
    let mut map = encoder.serialize_map(Some(params.len())).unwrap();
    for (name, value) in params {
        map.serialize_entry(name, value).unwrap();
    }
    map.end().unwrap();
    bytes
}

fn uid_repr(uid: &Value) -> String {
    let Some(uid) = uid.as_str() else { return uid.to_string(); };
    let quote = if uid.contains('\'') && !uid.contains('"') { '"' } else { '\'' };
    let mut out = String::from(quote);
    for ch in uid.chars() {
        match ch {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch == '\\' || ch == quote => { out.push('\\'); out.push(ch); }
            ch if ch.is_ascii_control() => write!(out, "\\x{:02x}", ch as u8).unwrap(),
            ch => out.push(ch),
        }
    }
    out.push(quote);
    out
}

fn signed_query(api: &str, params: &[(&str, Value)], (kind, version): (i64, i64)) -> String {
    let mut fields: Vec<_> = params.iter().map(|(name, value)| {
        let text = match value {
            Value::String(s) => s.clone(),
            // reqqr sends logged_uids as a Python list representation in plaintext mode.
            Value::Array(uids) => format!("[{}]", uids.iter().map(uid_repr).collect::<Vec<_>>().join(", ")),
            v => v.to_string(),
        };
        (*name, text)
    }).collect();
    fields.extend([("type", kind.to_string()), ("client_version", version.to_string())]);
    let mut ordered: Vec<_> = fields.iter().collect();
    ordered.sort_unstable_by_key(|(name, _)| *name);
    let mut input = format!("zsecure{api}"); // Hang giao thuc Python, khong phai khoa.
    for (_, value) in ordered {
        input.push_str(value);
    }
    fields.push(("signkey", md5_hex(&input)));
    fields.into_iter().map(|(name, value)| {
        let encoded = utf8_percent_encode(&value, QUERY_ESCAPES).to_string().replace("%20", "+");
        format!("{name}={encoded}")
    }).collect::<Vec<_>>().join("&")
}

fn encrypted_envelope(api: &str, params: &[(&str, Value)], identity: (i64, i64),
                      key: &[u8], device_stamp: &str, ext: &str) -> Result<Envelope, Error> {
    let zcid = upper_hex(&encrypt(key, device_stamp.as_bytes())?);
    let digest = md5_hex(ext).to_ascii_uppercase();
    let even = zcid.bytes().step_by(2).take(12);
    let odd_from_end = zcid.bytes().rev().step_by(2).take(12);
    let mut response_key = [0; 32];
    for (byte, digit) in response_key.iter_mut().zip(digest.bytes().step_by(2).take(8).chain(even).chain(odd_from_end)) {
        *byte = digit;
    }
    let params = STANDARD.encode(encrypt(&response_key, &request_json(params))?);
    let query = signed_query(api, &[
        ("zcid", zcid.into()), ("zcid_ext", ext.into()), ("enc_ver", "v2".into()), ("params", params.into()),
    ], identity);
    Ok(Envelope { query, response_key: Some(response_key) })
}

pub fn envelope(api: &str, params: &[(&str, Value)], identity: (i64, i64),
                cipher: Option<(&[u8], &str, u64)>) -> Result<Envelope, Error> {
    let Some((key, device_id, now_ms)) = cipher else {
        return Ok(Envelope { query: signed_query(api, params, identity), response_key: None });
    };
    let mut random = [0; 13];
    getrandom::fill(&mut random).map_err(|_| Error::Random)?;
    let length = 6 + usize::from(random[0] % 7);
    let ext: String = random[1..=length].iter().map(|&n| char::from(b"0123456789abcdef"[(n & 15) as usize])).collect();
    encrypted_envelope(api, params, identity, key, &format!("{},{device_id},{now_ms}", identity.0), &ext)
}

impl Envelope {
    pub fn data(&self, payload: &Value) -> Result<Value, Error> {
        let data = &payload["data"];
        let (Some(key), Some(encoded)) = (&self.response_key, data.as_str()) else { return Ok(data.clone()); };
        let decoded_b64: Cow<'_, str> = if encoded.contains('%') {
            percent_decode_str(encoded).decode_utf8().map_err(|_| Error::Decrypt)?
        } else {
            Cow::Borrowed(encoded)
        };
        let mut bytes = STANDARD.decode(decoded_b64.as_ref()).map_err(|_| Error::Decrypt)?;
        let plain = cbc::Decryptor::<Aes256>::new(key.into(), (&IV).into())
            .decrypt_padded_mut::<Pkcs7>(&mut bytes).map_err(|_| Error::Decrypt)?;
        let inner: Value = serde_json::from_slice(plain).map_err(|_| Error::Decrypt)?;
        if let Some(code) = inner.get("error_code") {
            let code = code.as_i64();
            if code != Some(0) { return Err(Error::Inner(code)); }
            return Ok(inner["data"].clone());
        }
        Ok(inner)
    }

    pub fn decode(&self, payload: &Value) -> Result<Value, Error> {
        let code = payload["error_code"].as_i64();
        if code != Some(0) { return Err(Error::Outer(code)); }
        self.data(payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Fixture gia: Python json/hashlib/urllib.parse + openssl enc -aes-256-cbc (IV 0, PKCS7).
    const KEY: &[u8] = b"0123456789abcdef0123456789abcdef";

    fn vector_params() -> [(&'static str, Value); 7] {
        [("language", "vi".into()), ("client_time", 1700000000.into()), ("imei", "imei-thu".into()),
         ("computer_name", "Máy +~* /".into()), ("logged_uids", json!([123, "456"])),
         ("self_g", 0.into()), ("qr_form", 0.into())]
    }

    #[test]
    fn python_openssl_vector_before_encryption_and_after_urlencode() {
        let params = vector_params();
        assert_eq!(request_json(&params), r#"{"language":"vi","client_time":1700000000,"imei":"imei-thu","computer_name":"Máy +~* /","logged_uids":[123,"456"],"self_g":0,"qr_form":0}"#.as_bytes());
        let plain = envelope("reqqr", &params, (30, 695), None).unwrap();
        assert_eq!(plain.query, concat!(
            "language=vi&client_time=1700000000&imei=imei-thu&computer_name=M%C3%A1y+%2B~%2A+%2F",
            "&logged_uids=%5B123%2C+%27456%27%5D&self_g=0&qr_form=0&type=30&client_version=695&signkey=7739000ba40f12e99c1b26d0b6765495"));
        let v2 = encrypted_envelope("reqqr", &params, (30, 695), KEY, "30,imei-thu,1700000000123", "a07e93c511").unwrap();
        assert_eq!(v2.query, concat!(
            "zcid=938739EBBF3F7E27884B1C4785E440B9E27B564406340D9EA7C3A441255EFEEC&zcid_ext=a07e93c511&enc_ver=v2",
            "&params=25iz%2B5Va0CdrjrROcd7nVXCbqiTNQ5Z5F3JiAwXtPNAZHNupyxaX1c1PYm4KgK7F7mLezohpAAdFjXrkNde96U0MEdjzELiZy08%2BPlJBs1d3YekYyWF89ykSvOE77yFrTMn55HeRxtB8BO7CWc6ObFfv6LSCaum3LTJ6hJpkv8aZc7UYun5g4Isni1WCElFs",
            "&type=30&client_version=695&signkey=e3119d4c861d7953c5896ce1663721fc"));
    }

    #[test]
    fn openssl_response_distinguishes_outer_inner_and_cipher_errors() {
        let v2 = encrypted_envelope("reqqr", &vector_params(), (30, 695), KEY, "30,imei-thu,1700000000123", "a07e93c511").unwrap();
        let plain = "yv3O9IMFjrQ68g30NOa13/R7Pfw5Qmo1IYq0ANi+0HM=";
        let nested = "/kA1L4V22Q4ARKeWguDoFl8fEdREm3aM6/KvDF937LhPJ52iAwXAADCFTEvq550g";
        let denied = "fPhNOM3zuCDcVEZpr/VhSwQh/8aD+/0sUr52/wSJQfmuOOTU71ebWdlJe97E7j0nxARSmgbPmPJxl9NGsyr8Cw==";
        assert_eq!(v2.decode(&json!({"error_code":0,"data":plain})), Ok(json!({"base64_qr":"fake-png"})));
        assert_eq!(v2.decode(&json!({"error_code":0,"data":nested})), Ok(json!({"uid":"fixture"})));
        assert_eq!(v2.decode(&json!({"error_code":0,"data":denied})), Err(Error::Inner(Some(114))));
        assert_eq!(v2.decode(&json!({"error_code":19000,"data":denied})), Err(Error::Outer(Some(19000))));
        assert_eq!(v2.decode(&json!({"error_code":0,"data":"%%"})), Err(Error::Decrypt));
    }

    #[test]
    fn envelope_decodes_percent_encoded_base64_data() {
        let v2 = encrypted_envelope("reqqr", &vector_params(), (30, 695), KEY, "30,imei-thu,1700000000123", "a07e93c511").unwrap();
        let percent_encoded_plain = "yv3O9IMFjrQ68g30NOa13%2FR7Pfw5Qmo1IYq0ANi%2B0HM%3D";
        assert_eq!(
            v2.decode(&json!({"error_code":0,"data":percent_encoded_plain})),
            Ok(json!({"base64_qr":"fake-png"}))
        );
        assert_eq!(v2.decode(&json!({"error_code":0,"data":"%%"})), Err(Error::Decrypt));
        assert_eq!(v2.decode(&json!({"error_code":0,"data":"%FF"})), Err(Error::Decrypt));
    }

    #[test]
    fn empty_bytes_encryption_differs_from_json_empty_string_and_flex_keys_round_trip() {
        let key16_b64 = "MDEyMzQ1Njc4OWFiY2RlZg==";
        let empty_raw = session_encrypt_bytes(key16_b64, b"").unwrap();
        let empty_json = session_encrypt(key16_b64, &json!("")).unwrap();
        assert_ne!(empty_raw, empty_json);

        let key_bytes = STANDARD.decode(key16_b64).unwrap();
        let mut cipher = STANDARD.decode(&empty_raw).unwrap();
        let plain = cbc::Decryptor::<Aes128>::new_from_slices(&key_bytes, &IV)
            .unwrap()
            .decrypt_padded_mut::<Pkcs7>(&mut cipher)
            .unwrap();
        assert!(plain.is_empty());

        let key32_b64 = STANDARD.encode(KEY);
        let key32_ascii = std::str::from_utf8(KEY).unwrap();
        for flex_key in [key16_b64, &key32_b64, key32_ascii] {
            let sample = json!({"hello": "zcloud", "count": 2});
            let enc = encrypt_cloud_with_key(flex_key, &sample).unwrap();
            let enc2 = encrypt_cloud_with_key(flex_key, &sample).unwrap();
            assert!(STANDARD.decode(&enc).unwrap().len() >= 32);
            assert_ne!(enc, enc2);
            let decoded = decrypt_cloud_with_key(
                &json!({"error_code": 0, "data": enc}),
                flex_key,
            )
            .unwrap();
            assert_eq!(decoded, sample);
        }
        assert_eq!(decode_flex_aes_key("short"), Err(Error::KeyLength));
    }

    #[test]
    fn cloud_98ys_prepended_iv_roundtrip_and_edges() {
        let key16_b64 = "MDEyMzQ1Njc4OWFiY2RlZg==";
        let key32_b64 = STANDARD.encode(KEY);
        let iv = [0xA5u8; 16];
        let pack = |raw_key: &str, inner: &Value| -> String {
            let key = decode_flex_aes_key(raw_key).unwrap();
            let plain = serde_json::to_vec(inner).unwrap();
            let cipher = encrypt_with_iv(&key, &iv, &plain).unwrap();
            let mut out = Vec::with_capacity(16 + cipher.len());
            out.extend_from_slice(&iv);
            out.extend_from_slice(&cipher);
            STANDARD.encode(&out)
        };

        let flat = json!({"plan": 0, "quota": 536870912});
        for key in [key16_b64, key32_b64.as_str()] {
            let pc_payload = pack(key, &flat);
            assert_eq!(
                decrypt_cloud_with_key(&json!({"error_code": 0, "data": &pc_payload}), key),
                Ok(flat.clone())
            );
            assert_eq!(
                postlogin(&json!({"error_code": 0, "data": &pc_payload}), key),
                Err(Error::Decrypt)
            );
        }

        assert_eq!(
            decrypt_cloud_with_key(&json!({"error_code": 0, "data": "AAAA"}), key16_b64),
            Err(Error::Decrypt)
        );
        assert_eq!(
            decrypt_cloud_with_key(&json!({"error_code": 0, "data": ""}), key16_b64),
            Ok(Value::Null)
        );
        assert_eq!(
            decrypt_cloud_with_key(&json!({"error_code": 0, "data": null}), key16_b64),
            Ok(Value::Null)
        );
        assert_eq!(
            decrypt_cloud_with_key(&json!({"error_code": -205, "data": ""}), key16_b64),
            Err(Error::Outer(Some(-205)))
        );

        let inner_err = pack(key16_b64, &json!({"error_code": 40001, "data": null}));
        assert_eq!(
            decrypt_cloud_with_key(&json!({"error_code": 0, "data": inner_err}), key16_b64),
            Err(Error::Inner(Some(40001)))
        );

        let flat_zero = json!({"error_code": 0, "plan": 1});
        let flat_zero_enc = pack(key16_b64, &flat_zero);
        assert_eq!(
            decrypt_cloud_with_key(&json!({"error_code": 0, "data": flat_zero_enc}), key16_b64),
            Ok(flat_zero)
        );

        let double_encoded = pack(
            key16_b64,
            &Value::String("{\"auto_backup\":true}".to_owned()),
        );
        assert_eq!(
            decrypt_cloud_with_key(&json!({"error_code": 0, "data": double_encoded}), key16_b64),
            Ok(json!({"auto_backup": true}))
        );
    }

    #[test]
    fn cloud_outer_minus_904_accepted_by_cloud_only() {
        let key16_b64 = "MDEyMzQ1Njc4OWFiY2RlZg==";
        let flat = json!({"plan": 0, "quota": 536870912});
        let pc_payload = encrypt_cloud_with_key(key16_b64, &flat).unwrap();
        assert_eq!(
            decrypt_cloud_with_key(&json!({"error_code": -904, "data": &pc_payload}), key16_b64),
            Ok(flat)
        );
        assert_eq!(
            decrypt_cloud_with_key(&json!({"error_code": -904, "data": ""}), key16_b64),
            Ok(Value::Null)
        );
        assert_eq!(
            decrypt_cloud_with_key(&json!({"error_code": -904, "data": null}), key16_b64),
            Ok(Value::Null)
        );
        let inner_err = encrypt_cloud_with_key(
            key16_b64,
            &json!({"error_code": 40001, "data": null}),
        )
        .unwrap();
        assert_eq!(
            decrypt_cloud_with_key(&json!({"error_code": -904, "data": &inner_err}), key16_b64),
            Err(Error::Inner(Some(40001)))
        );
        assert_eq!(
            postlogin(&json!({"error_code": -904, "data": ""}), key16_b64),
            Err(Error::Outer(Some(-904)))
        );
    }

    #[test]
    fn postlogin_rejects_business_code_in_unencrypted_data() {
        // Oracle: loi ngoai (error_code phong bi) + loi long trong data (khong ma hoa).
        let key = "MDEyMzQ1Njc4OWFiY2RlZg==";
        assert_eq!(postlogin(&json!({"error_code":19000,"data":{"x":1}}), key), Err(Error::Outer(Some(19000))));
        assert_eq!(postlogin(&json!({"error_code":0,"data":{"error_code":-9,"x":1}}), key), Err(Error::Inner(Some(-9))));
        assert_eq!(postlogin(&json!({"error_code":0,"data":{"error_code":114}}), key), Err(Error::Inner(Some(114))));
        assert_eq!(postlogin(&json!({"error_code":0,"data":{"ok":true,"x":1}}), key), Ok(json!({"ok":true,"x":1})));
        assert_eq!(postlogin(&json!({"error_code":0,"data":{"error_code":0,"x":1}}), key), Ok(json!({"error_code":0,"x":1})));
        assert_eq!(postlogin(&json!({"error_code":0,"data":42}), key), Ok(json!(42)));
    }
}
