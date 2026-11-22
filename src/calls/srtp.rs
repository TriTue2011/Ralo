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
pub struct Srtp {
    key:Vec<u8>, auth:Vec<u8>, salt:Vec<u8>, send_roc:u32, send_last:Option<u16>,
    highest:Option<u64>, replay:u64,
}
impl Srtp {
    pub fn new(material:&[u8])->Option<Self> {
        if material.len()!=30{return None;}
        Some(Self {key:derive(material,0,16),auth:derive(material,1,20),salt:derive(material,2,14),
            send_roc:0,send_last:None,highest:None,replay:0})
    }
    fn iv(&self,ssrc:u32,roc:u32,seq:u16)->[u8;16] {
        let mut iv=[0;16];iv[..14].copy_from_slice(&self.salt);
        for (i,b) in ssrc.to_be_bytes().iter().enumerate(){iv[4+i]^=b;}
        for (i,b) in roc.to_be_bytes().iter().enumerate(){iv[8+i]^=b;}
        iv[12]^=(seq>>8) as u8;iv[13]^=seq as u8;iv
    }
    fn tag(&self,p:&[u8],roc:u32)->Vec<u8>{
        let mut mac=<Hmac<Sha1> as Mac>::new_from_slice(&self.auth).unwrap();mac.update(p);mac.update(&roc.to_be_bytes());mac.finalize().into_bytes()[..10].to_vec()
    }
    fn crypt(&self,p:&[u8],n:usize,roc:u32)->Vec<u8>{
        let seq=u16::from_be_bytes([p[2],p[3]]);let ssrc=u32::from_be_bytes(p[8..12].try_into().unwrap());
        let k=stream(&self.key,self.iv(ssrc,roc,seq),p.len()-n);let mut out=p[..n].to_vec();
        out.extend(p[n..].iter().zip(k).map(|(a,b)|a^b));out
    }
    pub fn protect(&mut self,p:&[u8])->Option<Vec<u8>> {
        let n=rtp_header(p)?;let seq=u16::from_be_bytes([p[2],p[3]]);
        if self.send_last.is_some_and(|last|seq<last && last-seq>0x8000){self.send_roc=self.send_roc.wrapping_add(1);}
        self.send_last=Some(seq);let mut out=self.crypt(p,n,self.send_roc);out.extend(self.tag(&out,self.send_roc));Some(out)
    }
    pub fn unprotect(&mut self,p:&[u8])->Option<Vec<u8>> {
        if p.len()<22{return None;}
        let (body,tag)=p.split_at(p.len()-10);let n=rtp_header(body)?;
        let seq=u16::from_be_bytes([p[2],p[3]]);let mut roc=self.highest.map(|h|(h>>16) as u32).unwrap_or(0);
        if let Some(high)=self.highest {let last=high as u16;
            if last<0x8000 && i32::from(seq)-i32::from(last)>0x8000 {roc=roc.wrapping_sub(1);}
            else if last>=0x8000 && i32::from(last)-0x8000>i32::from(seq){roc=roc.wrapping_add(1);}
        }
        if !bool::from(self.tag(body,roc).ct_eq(tag)){return None;}
        let index=(u64::from(roc)<<16)|u64::from(seq);
        if let Some(high)=self.highest {
            if index<=high {let delta=high-index;if delta>=64 || self.replay&(1<<delta)!=0{return None;}self.replay|=1<<delta;}
            else {let d=index-high;self.replay=if d>=64{1}else{(self.replay<<d)|1};self.highest=Some(index);}
        }else{self.highest=Some(index);self.replay=1;}
        Some(self.crypt(body,n,roc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
