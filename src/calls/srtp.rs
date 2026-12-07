//! RFC 3711 AES-CM/HMAC-SHA1-80, matching Python srtp_pure (not GCM).
use aes::{Aes128, cipher::{BlockEncrypt,KeyInit,generic_array::GenericArray}};
use hmac::{Hmac,Mac};
use sha1::Sha1;
use subtle::ConstantTimeEq;
use super::wire::rtp_header;

fn stream(key:&[u8], iv:[u8;16], n:usize)->Vec<u8> {
    let cipher=Aes128::new_from_slice(key).unwrap();let mut counter=u128::from_be_bytes(iv);let mut out=Vec::with_capacity(n+16);
    while out.len()<n {let mut block=GenericArray::clone_from_slice(&counter.to_be_bytes());cipher.encrypt_block(&mut block);out.extend_from_slice(&block);counter=counter.wrapping_add(1);}
    out.truncate(n);out
}
fn derive(material:&[u8], label:u8,n:usize)->Vec<u8>{
    let mut iv=[0;16];iv[..14].copy_from_slice(&material[16..]);iv[7]^=label;stream(&material[..16],iv,n)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SrtpFailKind {
    Short,
    Header,
    RocUnderflow,
    AuthTag,
    Replay,
}

impl SrtpFailKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Short => "short",
            Self::Header => "hdr",
            Self::RocUnderflow => "roc",
            Self::AuthTag => "tag",
            Self::Replay => "replay",
        }
    }
}

#[derive(Clone)]
pub struct Srtp {
    key:Vec<u8>, auth:Vec<u8>, salt:Vec<u8>, tag_len:usize, send_roc:u32, send_last:Option<u16>,
    highest:Option<u64>, replay:u64,
}
impl Srtp {
    pub fn with_tag_len(material:&[u8], tag_len:usize)->Option<Self> {
        if material.len()!=30 || !matches!(tag_len, 4 | 10) {return None;}
        Some(Self {key:derive(material,0,16),auth:derive(material,1,20),salt:derive(material,2,14),
            tag_len,send_roc:0,send_last:None,highest:None,replay:0})
    }
    pub fn new(material:&[u8])->Option<Self> {
        Self::with_tag_len(material, 10)
    }
    pub(crate) fn rekey_sender(&mut self, receiver: &Self) {
        self.key.clone_from(&receiver.key);
        self.auth.clone_from(&receiver.auth);
        self.salt.clone_from(&receiver.salt);
        self.tag_len = receiver.tag_len;
    }
    pub(crate) fn reset_rx(&mut self) {
        self.highest = None;
        self.replay = 0;
    }
    fn iv(&self,ssrc:u32,roc:u32,seq:u16)->[u8;16] {
        let mut iv=[0;16];iv[..14].copy_from_slice(&self.salt);
        for (i,b) in ssrc.to_be_bytes().iter().enumerate(){iv[4+i]^=b;}
        for (i,b) in roc.to_be_bytes().iter().enumerate(){iv[8+i]^=b;}
        iv[12]^=(seq>>8) as u8;iv[13]^=seq as u8;iv
    }
    fn tag_with_len(&self,p:&[u8],roc:u32,tag_len:usize)->Vec<u8>{
        let mut mac=<Hmac<Sha1> as Mac>::new_from_slice(&self.auth).unwrap();mac.update(p);mac.update(&roc.to_be_bytes());mac.finalize().into_bytes()[..tag_len].to_vec()
    }
    fn tag(&self,p:&[u8],roc:u32)->Vec<u8>{
        self.tag_with_len(p, roc, self.tag_len)
    }
    fn crypt(&self,p:&[u8],n:usize,roc:u32)->Vec<u8>{
        let seq=u16::from_be_bytes([p[2],p[3]]);let ssrc=u32::from_be_bytes(p[8..12].try_into().unwrap());
        let k=stream(&self.key,self.iv(ssrc,roc,seq),p.len()-n);let mut out=p[..n].to_vec();
        out.extend(p[n..].iter().zip(k).map(|(a,b)|a^b));out
    }
    fn guess_roc(&self, seq: u16) -> Option<u32> {
        let mut roc = self.highest.map(|h| (h >> 16) as u32).unwrap_or(0);
        if let Some(high) = self.highest {
            let last = high as u16;
            if last < 0x8000 && i32::from(seq) - i32::from(last) > 0x8000 {
                if roc == 0 {
                    return None;
                }
                roc -= 1;
            } else if last >= 0x8000 && i32::from(last) - 0x8000 > i32::from(seq) {
                roc = roc.wrapping_add(1);
            }
        }
        Some(roc)
    }
    pub fn protect(&mut self,p:&[u8])->Option<Vec<u8>> {
        let n=rtp_header(p)?;let seq=u16::from_be_bytes([p[2],p[3]]);
        if self.send_last.is_some_and(|last|seq<last && last-seq>0x8000){self.send_roc=self.send_roc.wrapping_add(1);}
        self.send_last=Some(seq);let mut out=self.crypt(p,n,self.send_roc);out.extend(self.tag(&out,self.send_roc));Some(out)
    }
    pub fn unprotect(&mut self,p:&[u8])->Option<Vec<u8>> {
        if p.len()<12+self.tag_len{return None;}
        let (body,tag)=p.split_at(p.len()-self.tag_len);let n=rtp_header(body)?;
        let seq=u16::from_be_bytes([p[2],p[3]]);
        let roc=self.guess_roc(seq)?;
        if !bool::from(self.tag(body,roc).ct_eq(tag)){return None;}
        let index=(u64::from(roc)<<16)|u64::from(seq);
        if let Some(high)=self.highest {
            if index<=high {let delta=high-index;if delta>=64 || self.replay&(1<<delta)!=0{return None;}self.replay|=1<<delta;}
            else {let d=index-high;self.replay=if d>=64{1}else{(self.replay<<d)|1};self.highest=Some(index);}
        }else{self.highest=Some(index);self.replay=1;}
        Some(self.crypt(body,n,roc))
    }
    pub(crate) fn diagnose_fail(&self, p: &[u8]) -> SrtpFailKind {
        if p.len() < 12 + self.tag_len {
            return SrtpFailKind::Short;
        }
        let (body, tag) = p.split_at(p.len() - self.tag_len);
        if rtp_header(body).is_none() {
            return SrtpFailKind::Header;
        }
        let seq = u16::from_be_bytes([p[2], p[3]]);
        let Some(roc) = self.guess_roc(seq) else {
            return SrtpFailKind::RocUnderflow;
        };
        if !bool::from(self.tag(body, roc).ct_eq(tag)) {
            return SrtpFailKind::AuthTag;
        }
        SrtpFailKind::Replay
    }
    pub(crate) fn matches_tag_len(&self, p: &[u8], tag_len: usize) -> bool {
        if !matches!(tag_len, 4 | 10) || p.len() < 12 + tag_len {
            return false;
        }
        let (body, tag) = p.split_at(p.len() - tag_len);
        if rtp_header(body).is_none() {
            return false;
        }
        let seq = u16::from_be_bytes([p[2], p[3]]);
        let Some(roc) = self.guess_roc(seq) else {
            return false;
        };
        bool::from(self.tag_with_len(body, roc, tag_len).ct_eq(tag))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SESS_EVENT: &str = "ZaloCallerSessionKey0123456789AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    const KEY_EXPLICIT_RAW: &str = "ExplicitMasterKey16Salt14Bytes";
    const KEY_EXPLICIT_B64: &str = "RXhwbGljaXRNYXN0ZXJLZXkxNlNhbHQxNEJ5dGVz";
    const AUDIO_112_PLAIN: &str = "9070000a00000c8022334455bede000151000700480102030405060708090a0b0c0d0e0f";
    const AUDIO_112_ENC: &str = "9070000a00000c8022334455bede0001510007008df1e657f38c60116b8adb46b89ca290084cf8f4707b52a59748";
    const AUDIO_113_PLAIN: &str = "8071000b00000dc022334455f8fffe";
    const AUDIO_113_ENC: &str = "8071000b00000dc022334455fd162cc5dbe776264b76700d40";
    const VIDEO_98_PLAIN: &str = "90e201f400015f9022334455bede000151000800000000016742e01e";
    const VIDEO_98_ENC: &str = "90e201f400015f9022334455bede000151000800e60d0582b5c2742a8eab393502509db69052";
    const EXP_ENC: &str = "9070000a00000c8022334455bede000151000700927675c056bc5f73e970fcd16526e8578d8c396b89b0a4c7c359";
    const AUDIO_32_ENC: &str = "9070000a00000c8022334455bede0001510007008df1e657f38c60116b8adb46b89ca290084cf8f4";
    const UNDERFLOW_ENC: &str = "8070ffdc0000270f223344555f78150d93d535b880c4f3c217";

    fn unhex(s:&str)->Vec<u8>{s.as_bytes().chunks_exact(2).map(|x|u8::from_str_radix(std::str::from_utf8(x).unwrap(),16).unwrap()).collect()}
    #[test]
    fn python_independent_crypto_rollover_reorder_tamper_and_replay(){
        let v:serde_json::Value=serde_json::from_str(include_str!("../../tests/contract/m4b-vectors.json")).unwrap();
        let key=unhex(v["key"].as_str().unwrap());let mut tx=Srtp::new(&key).unwrap();let mut rx=Srtp::new(&key).unwrap();
        let packets=v["srtp"].as_array().unwrap();let mut encs=Vec::new();
        for entry in packets {let plain=unhex(entry["plain"].as_str().unwrap());let enc=unhex(entry["encrypted"].as_str().unwrap());
            assert_eq!(tx.protect(&plain).unwrap(),enc);encs.push((plain,enc));}
        for i in [0,2,1,3] {let (plain,enc)=&encs[i];let mut bad=enc.clone();*bad.last_mut().unwrap()^=1;
            assert!(rx.unprotect(&bad).is_none());assert_eq!(rx.unprotect(enc).unwrap(),*plain);assert!(rx.unprotect(enc).is_none());}
        for n in 0..22{assert!(rx.unprotect(&vec![0;n]).is_none());}
        assert!(Srtp::new(&[0;29]).is_none());
    }

    #[test]
    fn callee_unprotects_python_caller_vectors_from_incoming_session_and_explicit_keys() {
        let alloc_sess = format!("AllocSessionKey012345678901234{}", "B".repeat(124));
        assert_eq!(alloc_sess.len(), 154);
        assert_ne!(alloc_sess, SESS_EVENT);
        let alloc = super::super::relay::allocation(&serde_json::json!({
            "rtpAddress": "8.8.8.8:4200",
            "sessId": alloc_sess,
        })).unwrap();

        let offer = serde_json::json!({
            "serverAddr": [{"rtp": "9.9.9.9:4200", "rtcp": "9.9.9.9:4201"}],
            "session": SESS_EVENT,
            "extendData": {"srtpMode": 1},
        });
        let relay = super::super::relay::incoming(&offer, &alloc);
        let key = relay.srtp_key.unwrap();
        let mut audio_rx = Srtp::new(&key).unwrap();
        assert_eq!(audio_rx.unprotect(&unhex(AUDIO_112_ENC)).unwrap(), unhex(AUDIO_112_PLAIN));
        assert_eq!(audio_rx.unprotect(&unhex(AUDIO_113_ENC)).unwrap(), unhex(AUDIO_113_PLAIN));
        let mut video_rx = Srtp::new(&key).unwrap();
        assert_eq!(video_rx.unprotect(&unhex(VIDEO_98_ENC)).unwrap(), unhex(VIDEO_98_PLAIN));

        let explicit_offers = [
            serde_json::json!({
                "serverAddr": [{"rtp": "9.9.9.9:4200", "rtcp": "9.9.9.9:4201"}],
                "session": SESS_EVENT,
                "zrtcConfig": {"srtpKey": KEY_EXPLICIT_B64},
            }),
            serde_json::json!({
                "serverAddr": [{"rtp": "9.9.9.9:4200", "rtcp": "9.9.9.9:4201"}],
                "session": SESS_EVENT,
                "masterKey": KEY_EXPLICIT_B64,
            }),
            serde_json::json!({
                "serverAddr": [{"rtp": "9.9.9.9:4200", "rtcp": "9.9.9.9:4201"}],
                "session": SESS_EVENT,
                "enc": {"key": KEY_EXPLICIT_B64},
            }),
            serde_json::json!({
                "serverAddr": [{"rtp": "9.9.9.9:4200", "rtcp": "9.9.9.9:4201"}],
                "session": SESS_EVENT,
                "srtpKey": KEY_EXPLICIT_RAW,
            }),
        ];
        for exp_offer in explicit_offers {
            let exp_relay = super::super::relay::incoming(&exp_offer, &alloc);
            let exp_key = exp_relay.srtp_key.unwrap();
            assert_eq!(exp_key.as_slice(), KEY_EXPLICIT_RAW.as_bytes());
            let mut exp_rx = Srtp::new(&exp_key).unwrap();
            assert_eq!(exp_rx.unprotect(&unhex(EXP_ENC)).unwrap(), unhex(AUDIO_112_PLAIN));
        }
    }

    #[test]
    fn hmac_sha1_32_vector_and_tag_len_diagnostics() {
        let key = &SESS_EVENT.as_bytes()[..30];
        let plain = unhex(AUDIO_112_PLAIN);
        let enc32 = unhex(AUDIO_32_ENC);
        let mut rx32 = Srtp::with_tag_len(key, 4).unwrap();
        assert_eq!(rx32.unprotect(&enc32).unwrap(), plain);
        let mut tx32 = Srtp::with_tag_len(key, 4).unwrap();
        assert_eq!(tx32.protect(&plain).unwrap(), enc32);

        let mut rx80 = Srtp::new(key).unwrap();
        assert!(rx80.unprotect(&enc32).is_none());
        assert_eq!(rx80.diagnose_fail(&enc32), SrtpFailKind::AuthTag);
        assert!(rx80.matches_tag_len(&enc32, 4));
        assert!(!rx80.matches_tag_len(&enc32, 10));
    }

    #[test]
    fn roc_underflow_at_zero_is_rejected_without_corrupting_receiver_state() {
        let key = &SESS_EVENT.as_bytes()[..30];
        let mut rx = Srtp::new(key).unwrap();
        assert_eq!(rx.unprotect(&unhex(AUDIO_112_ENC)).unwrap(), unhex(AUDIO_112_PLAIN));
        let underflow = unhex(UNDERFLOW_ENC);
        assert!(rx.unprotect(&underflow).is_none());
        assert_eq!(rx.diagnose_fail(&underflow), SrtpFailKind::RocUnderflow);
        assert_eq!(rx.unprotect(&unhex(AUDIO_113_ENC)).unwrap(), unhex(AUDIO_113_PLAIN));
    }

    #[test]
    fn reset_rx_allows_restarted_sequence_without_disturbing_sender_state() {
        let key = KEY_EXPLICIT_RAW.as_bytes();
        let mut peer_tx = Srtp::new(key).unwrap();
        let mut rx = Srtp::new(key).unwrap();
        let mut tx = Srtp::new(key).unwrap();
        let mut peer_rx = Srtp::new(key).unwrap();

        let p200 = super::super::wire::rtp(200, 180_000, 0x22334455, &[0x65, 1], true, 0);
        let enc200 = peer_tx.protect(&p200).unwrap();
        assert_eq!(rx.unprotect(&enc200).unwrap(), p200);

        for seq in [u16::MAX - 1, u16::MAX, 0u16] {
            let out_plain = super::super::wire::rtp(seq, u32::from(seq), 0x11223344, &[0x65, 2], true, 0);
            let out_enc = tx.protect(&out_plain).unwrap();
            assert_eq!(peer_rx.unprotect(&out_enc).unwrap(), out_plain);
        }
        assert_eq!(tx.unprotect(&enc200).unwrap(), p200);
        tx.reset_rx();

        let mut restarted_tx = Srtp::new(key).unwrap();
        let p1 = super::super::wire::rtp(1, 900, 0x22334455, &[0x65, 3], true, 0);
        let enc1 = restarted_tx.protect(&p1).unwrap();
        assert!(rx.unprotect(&enc1).is_none());
        assert_eq!(rx.diagnose_fail(&enc1), SrtpFailKind::Replay);

        rx.reset_rx();
        assert_eq!(rx.unprotect(&enc1).unwrap(), p1);
        assert!(rx.unprotect(&enc1).is_none());
        assert_eq!(rx.diagnose_fail(&enc1), SrtpFailKind::Replay);

        let out_after = super::super::wire::rtp(1, 900, 0x11223344, &[0x65, 4], true, 0);
        let out_after_enc = tx.protect(&out_after).unwrap();
        assert_eq!(peer_rx.unprotect(&out_after_enc).unwrap(), out_after);
    }
}
