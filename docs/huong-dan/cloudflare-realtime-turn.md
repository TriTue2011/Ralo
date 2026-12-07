# Cloudflare Realtime — TURN / SFU (cho WebRTC)

Cloudflare Realtime cung cấp hạ tầng **WebRTC**:
- **TURN**: máy chủ trung chuyển giúp cuộc gọi WebRTC **xuyên NAT/tường lửa** (khi hai bên
  không nối trực tiếp được).
- **SFU** (Selective Forwarding Unit): định tuyến media cho **gọi nhóm** nhiều người.

> **Hợp với Ralo không?** **KHÔNG áp được cho cuộc gọi Ralo hiện tại.**
> Ralo gọi qua **relay riêng của Zalo** (giao thức Zalo, SRTP/UDP tới máy chủ Zalo),
> **không phải WebRTC chuẩn** — không dùng ICE/STUN/TURN. Nên TURN của Cloudflare không
> cắm vào được. Mấy vấn đề mất media/relay của Ralo phải sửa trong **mã relay Zalo**
> (việc riêng), không liên quan TURN.
>
> TURN/SFU chỉ hữu ích nếu **sau này làm một tính năng WebRTC riêng** (vd gọi video
> trực tiếp giữa trình duyệt với nhau, không qua Zalo).

## Cách lấy TURN credentials (khi cần cho dự án WebRTC)
1. Dashboard → **Realtime** → **TURN** → **Create** (đặt tên).
2. Nhận **TURN Token ID** + **API Token**.
3. Sinh credentials tạm (username/password) bằng API:
   ```bash
   curl -s https://rtc.live.cloudflare.com/v1/turn/keys/<KEY_ID>/credentials/generate \
     -H "Authorization: Bearer <API_TOKEN>" -H 'Content-Type: application/json' \
     -d '{"ttl": 86400}'
   ```
4. Dùng kết quả làm `iceServers` trong code WebRTC:
   ```js
   const pc = new RTCPeerConnection({ iceServers: [{
     urls: "turn:turn.cloudflare.com:3478",
     username: "<username trả về>", credential: "<credential trả về>"
   }]});
   ```

## SFU (gọi nhóm WebRTC)
Dùng **Realtime SFU** (trước đây gọi là Calls): tạo app → mỗi người publish/subscribe track
qua API. Chỉ cần khi làm **gọi nhóm WebRTC nhiều người** — không áp cho Ralo hiện tại.

## Giới hạn
- TURN tính theo lưu lượng trung chuyển; có hạn mức free rộng cho dùng cá nhân.
- Xem `developers.cloudflare.com/realtime` cho số liệu mới nhất.
