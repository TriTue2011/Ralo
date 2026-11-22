//! Transport-wide feedback shared by the authenticated audio and video streams.
use std::collections::BTreeMap;

const REPORT_LIMIT:i64=400;
const WINDOW:i64=2000;

pub fn sequence(rtp:&[u8])->Option<u16> {
    let header=super::wire::rtp_header(rtp)?;
    if rtp[0]&16==0{return None;}
    let start=12+4*usize::from(rtp[0]&15);
    if rtp.get(start..start+2)!=Some(&[0xbe,0xde]){return None;}
    let mut ext=&rtp[start+4..header];
    while let Some((&id,rest))=ext.split_first() {
        if id==0 {ext=rest;continue;}
        if id>>4==15 {return None;}
        let len=usize::from(id&15)+1;
        let (value,remaining)=rest.split_at_checked(len)?;
        if id==0x51{return Some(u16::from_be_bytes([value[0],value[1]]));}
        ext=remaining;
    }
    None
}

#[derive(Default)]
pub struct Recorder {
    arrivals:BTreeMap<i64,i64>,
    next:Option<i64>,
    top:Option<i64>,
    count:u8,
}

impl Recorder {
    pub fn add(&mut self,seq:u16,quarter_ms:i64) {
        let id=self.top.map_or(i64::from(seq),|top|top+i64::from(seq.wrapping_sub(top as u16) as i16));
        let next=*self.next.get_or_insert(id);
        if id<next{return;}
        if id-next>=WINDOW {
            let begin=id-WINDOW+1;
            self.arrivals=self.arrivals.split_off(&begin);
            self.next=Some(begin);
        }
        self.top=Some(self.top.map_or(id,|top|top.max(id)));
        self.arrivals.entry(id).or_insert(quarter_ms);
    }

    pub fn build(&mut self,own:u32,peer:u32)->Vec<Vec<u8>> {
        let mut packets=Vec::new();
        while let Some((base,top))=self.next.zip(self.top).filter(|(base,top)|base<=top) {
            let end=top.min(base+REPORT_LIMIT-1);
            if let Some((_,&first))=self.arrivals.range(base..=end).next() {
                let reference=first.div_euclid(256);
                let mut prev=reference*256;
                let mut symbols=Vec::new();
                let mut deltas=Vec::new();
                for seq in base..=end {
                    let Some(q)=self.arrivals.remove(&seq) else{symbols.push(0u16);continue;};
                    let d=q-prev;
                    prev=q;
                    if let Ok(small)=u8::try_from(d) {symbols.push(1);deltas.push(small);}
                    else {symbols.push(2);deltas.extend((d.clamp(-32768,32767) as i16).to_be_bytes());}
                }
                let mut packet=vec![0x8f,205,0,0];
                packet.extend(own.to_be_bytes());
                packet.extend(peer.to_be_bytes());
                packet.extend((base as u16).to_be_bytes());
                packet.extend((symbols.len() as u16).to_be_bytes());
                packet.extend(&(reference as u32).to_be_bytes()[1..]);
                packet.push(self.count);
                self.count=self.count.wrapping_add(1);
                let mut slice=symbols.as_slice();
                while let Some(&symbol)=slice.first() {
                    let run=slice.iter().take_while(|&&s|s==symbol).count();
                    let (chunk,n)=if run>=8 {((symbol<<13)|run as u16,run)}
                    else {(slice.iter().take(7).enumerate().fold(0xc000,|chunk,(i,s)|chunk|(s<<(12-i*2))),slice.len().min(7))};
                    packet.extend(chunk.to_be_bytes());
                    slice=&slice[n..];
                }
                packet.extend(deltas);
                packet.resize(packet.len().next_multiple_of(4),0);
                let words=(packet.len()/4-1) as u16;
                packet[2..4].copy_from_slice(&words.to_be_bytes());
                packets.push(packet);
            }
            self.next=Some(end+1);
        }
        packets
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_byte_deltas_and_wrap_match_python() {
        let mut rec=Recorder::default();
        for (seq,at) in [(65534,256),(1,600),(65535,610)] {rec.add(seq,at);}
        let packets=rec.build(0x11111111,0x22222222);
        assert_eq!(packets.len(),1);
        let hex:String=packets[0].iter().map(|b|format!("{b:02x}")).collect();
        assert_eq!(hex,include_str!("../../tests/contract/m11-twcc-vector.txt").trim());
        assert!(rec.build(1,2).is_empty());
    }
}
