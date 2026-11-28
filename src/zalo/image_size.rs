//! Đọc tối đa 256 KiB đầu ảnh, theo image_size.py; ảnh hỏng trả (0,0).
fn be16(b:&[u8],at:usize)->Option<u16>{let end=at.checked_add(2)?;Some(u16::from_be_bytes(b.get(at..end)?.try_into().ok()?))}
fn le16(b:&[u8],at:usize)->Option<u16>{let end=at.checked_add(2)?;Some(u16::from_le_bytes(b.get(at..end)?.try_into().ok()?))}
fn le32(b:&[u8],at:usize)->Option<u32>{let end=at.checked_add(4)?;Some(u32::from_le_bytes(b.get(at..end)?.try_into().ok()?))}
fn be32(b:&[u8],at:usize)->Option<u32>{let end=at.checked_add(4)?;Some(u32::from_be_bytes(b.get(at..end)?.try_into().ok()?))}
fn orientation(t:&[u8])->Option<u16>{
    let little=t.get(..2)?==b"II";
    let off=if little{le32(t,4)?}else{be32(t,4)?} as usize;
    let count=if little{le16(t,off)?}else{be16(t,off)?};
    for i in 0..count as usize{
        let p=off.checked_add(2)?.checked_add(12usize.checked_mul(i)?)?;
        let tag=if little{le16(t,p)?}else{be16(t,p)?};
        if tag==0x112{
            let val_at=p.checked_add(8)?;
            return if little{le16(t,val_at)}else{be16(t,val_at)};
        }
    }Some(1)
}
pub fn format(b:&[u8])->Option<&'static str>{
    if b.starts_with(b"\xff\xd8\xff"){Some("jpg")}else if b.starts_with(b"\x89PNG\r\n\x1a\n"){Some("png")}
    else if b.starts_with(b"GIF8"){Some("gif")}else if b.starts_with(b"RIFF")&&b.get(8..12)==Some(b"WEBP"){Some("webp")}
    else if b.starts_with(b"BM"){Some("bmp")}else{None}
}
fn measured(b:&[u8])->Option<(u32,u32)>{
    if b.starts_with(b"\xff\xd8"){
        let mut at=2;let mut orient=1;
        while at+4<=b.len(){
            if b[at]!=255{at+=1;continue;}let marker=b[at+1];
            if marker==255{at+=1;continue;}
            if marker==0xd8||marker==1||(0xd0..=0xd7).contains(&marker){at+=2;continue;}
            let length=be16(b,at+2)? as usize;if length<2{return None;}
            if marker==0xe1&&b.get(at+4..at+10)==Some(b"Exif\0\0"){
                orient=b.get(at+10..at+2+length).and_then(orientation).unwrap_or(1);
            }
            if matches!(marker,0xc0..=0xc3|0xc5..=0xc7|0xc9..=0xcb|0xcd..=0xcf){
                let h=be16(b,at+5)? as u32;let w=be16(b,at+7)? as u32;
                return Some(if (5..=8).contains(&orient){(h,w)}else{(w,h)});
            }
            if marker==0xda{break;}at+=2+length;
        }None
    }else if b.starts_with(b"\x89PNG\r\n\x1a\n"){Some((be32(b,16)?,be32(b,20)?))}
    else if b.starts_with(b"GIF87a")||b.starts_with(b"GIF89a"){Some((le16(b,6)? as u32,le16(b,8)? as u32))}
    else if b.starts_with(b"RIFF")&&b.get(8..12)==Some(b"WEBP"){
        match b.get(12..16)?{
            b"VP8 "=>Some(((le16(b,26)?&0x3fff) as u32,(le16(b,28)?&0x3fff) as u32)),
            b"VP8L"=>{let v=le32(b,21)?;Some(((v&0x3fff)+1,((v>>14)&0x3fff)+1))},
            b"VP8X"=>{let w=b.get(24..27)?;let h=b.get(27..30)?;Some((u32::from_le_bytes([w[0],w[1],w[2],0])+1,u32::from_le_bytes([h[0],h[1],h[2],0])+1))},_=>None,
        }
    }else{None}
}
pub fn image_size(b:&[u8])->(u32,u32){measured(&b[..b.len().min(262144)]).filter(|(w,h)|*w>0&&*h>0).unwrap_or((0,0))}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn png_jpeg_exif_webp_and_truncations(){
        let mut png=b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();png.extend(640u32.to_be_bytes());png.extend(360u32.to_be_bytes());assert_eq!(image_size(&png),(640,360));
        let mut jpeg=b"\xff\xd8\xff\xe1\0\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec();
        jpeg.extend(b"\xff\xc0\0\x0b\x08\x01\x68\x02\x80\x01\x01\x11\0");assert_eq!(image_size(&jpeg),(360,640));
        let mut webp=b"RIFF\0\0\0\0WEBPVP8X\0\0\0\0\0\0\0\0".to_vec();webp.extend([0x7f,2,0,0x67,1,0]);assert_eq!(image_size(&webp),(640,360));
        for data in [&png,&jpeg,&webp]{for n in 0..data.len(){let _=image_size(&data[..n]);}}
        assert_eq!(image_size(b"not an image"),(0,0));
    }

    #[test]
    fn malformed_exif_max_u32_offset_does_not_overflow() {
        for endian in [b"II".as_slice(), b"MM".as_slice()] {
            let mut jpeg = b"\xff\xd8\xff\xe1\0\x10Exif\0\0".to_vec();
            jpeg.extend_from_slice(endian);
            jpeg.extend_from_slice(&[0x00, 0x2a]);
            jpeg.extend_from_slice(&[0xff, 0xff, 0xff, 0xff]);
            jpeg.extend_from_slice(b"\xff\xc0\0\x0b\x08\x01\x68\x02\x80\x01\x01\x11\0");
            assert_eq!(image_size(&jpeg), (640, 360));
        }
    }
}
