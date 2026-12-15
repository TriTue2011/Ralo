# Chuyển thoại → video trên phiên PC

## Kết luận đối chiếu

Chưa đủ bằng chứng để ghép lệnh nâng cấp mobile vào phiên PC. Rust đã có API,
UI và state machine nâng cấp; không cần tạo lại những phần này. Chưa chứng minh
được control relay PC đang dùng sẽ mở thương lượng video hai chiều như 416/3
mobile. Đợt này chỉ đối chiếu mã và chạy fixture UI; chưa thử cuộc gọi thật,
không gửi gói mới, không đăng nhập mobile bằng tài khoản chính.

Nguồn định hướng: `docs/RALO-CHE-DO-DIEN-THOAI.md:28`. Các nguồn Swift dưới đây
thuộc `tham-khao/zolakit/Sources/ZolaKit/Call/` (chỉ đọc, không đưa vào thay đổi).
Mã SDK là bằng chứng về cách SDK triển khai, không phải chứng nhận tương thích
máy chủ hoặc kết quả cuộc gọi thật trong Rust.

## Wire và vận chuyển

| Thành phần | Mobile SDK | Rust PC hiện tại |
|---|---|---|
| Xin chuyển video | `ZolaClient+VoipCall.swift:959`, `:998`: dựng lại ZRTP 416/sub=3 trên socket VoIP đang hoạt động; giữ callId, sessionId, RTP/RTCP từ context | `src/calls/service.rs:2824`: `ensure_pc_session`, cuộc gọi answered, gửi `MediaTransport::send_control` code 2; không gửi 416/3 tại đường upgrade này |
| Trường thương lượng | `ZolaClient+VoipCall.swift:941`: extendData đặt `callType=1`, `sP2P=0`, `supportHevcDecode=0`, `video.codec=[{name:h264,payload:97}]`, giữ các trường khác khi JSON hợp lệ | `src/calls/wire.rs:86`: request code 2, JSON `{"reason":"HomeApp"}`; không có khối thương lượng codec/endpoint tương đương trong request này |
| Body 416 | `ZolaCrypto+Voip.swift:220`: partnerId/callId i32 LE; codec, RTP, RTCP, session dạng u16-length + UTF-8; hai u16 zero; externData u16-length + UTF-8; source i32; envelope ChatElement cmd=416, sub=2 voice/3 video (`:264`) | `src/zalo/chat.rs:110`: signaling PC dùng HTTP `/api/voicecall/{path}`; không có ánh xạ 416/3 mobile được chứng minh ở API đó |
| Camera 421 | `ZolaCrypto+Voip.swift:504`: partnerId, callId, status i32 LE (1 on/0 off), u16 zero, reason i32; `ZolaClient+VoipCall.swift:988` ghi rõ cần ghép thương lượng 416/3 | `src/calls/wire.rs:201`: peerUid, callId, flag u32 LE, lenJSON u16 LE, JSON, code u32 LE. Camera PC code 7/8; request/accept/reject code 2/10/11 (`:86`) |
| Relay forward | Mobile có ZRTC init 11/12 (`ZolaCrypto+Voip.swift:687`), nhưng 416/3 được gửi trên socket signaling, không được builder nhét vào UDP relay | `src/calls/wire.rs:271`: bọc payload 421 trong UDP kind 32, SSRC, session 4 byte, code và length. Worker gửi tới relay RTP đang chọn (`src/calls/udp.rs:1725`), lặp tối đa ba lần |
| Nhận chuyển video | `ZolaVoipSocket.swift:464`: cmd 412 → `partnerCameraChanged(on=true, reason=0)`; `:1727` đặt `activeIsVideo=true` | `src/calls/service.rs:786`: `audiotovideo`/`requestaudio2video` được ánh xạ theo reason/status vào request/accept/reject; ACK mapping 412 ở `:218` |

Hai body 421 có hình dạng giống nhau khi JSON rỗng, nhưng ý nghĩa trường cuối
khác: mobile là reason, PC là control code. Không thể suy request 2/accept 10/
reject 11 của PC từ camera status/reason mobile. Cùng họ relay và tên forward
không chứng minh cùng envelope ReqForward hoặc cùng đường gửi. Trong đường
upgrade PC đã đọc, gói thực đi qua `relay_control_421`, không qua builder 416.
Không có căn cứ để phát 416/3 thẳng vào UDP kind 32 hay HTTP PC.

SDK có fallback địa chỉ relay/session khi thiếu context (`ZolaClient+VoipCall.swift:1021`);
không sao chép fallback đó vào PC. Muốn thử phải có context thực của cuộc gọi.

## Accept, reject, timeout và camera đã có trong Rust

- API `POST /api/call/upgrade_video` đã đăng ký tại `src/rest.rs:145`.
  Handler `src/rest/call_api.rs:782`, `:805`, `:822` xử lý lần lượt
  `action=request`, `accept`, `reject`, với `call_id`; dùng phiên PC đã chọn
  (`:660`). Thành công gửi control chỉ có nghĩa đã xếp hàng
  (`src/calls/udp.rs:685`), chưa phải peer đồng ý hay đã có video.
- Request đi: `src/calls/service.rs:2824` giữ trạng thái pending, chặn request
  trùng, hoàn tác nếu gửi thất bại; mặc định 30 giây (`:346`). Accept 10 chỉ
  hoàn tất request đi đang pending (`:2659`), chuyển call_type video, mở nhận
  video và gọi camera cấu hình sẵn. Reject 11 giữ cuộc gọi thoại (`:2689`).
- Request đến: `src/calls/service.rs:2587` xử lý code 2, phát SSE
  `video_upgrade_request`, chống burst và chạy timer (`:2617`).
  `respond_video_upgrade_for` kiểm pending, hạn và token (`:2960`), gửi 10/11;
  accept chuyển video, mở đường nhận và camera sẵn có (`:2980`).
  Có đường tự chấp thuận theo cờ `auto_video_on_request` và delay (`:1368`); không thể mô tả hệ
  thống hiện tại là luôn đợi người dùng bấm chấp thuận.
- Timeout `src/calls/service.rs:2768`: pending → timeout; hướng đến gửi reject
  11, hướng đi ghi peer_timeout. Không chủ động kết thúc âm thanh ở nhánh này.
- Mobile: builder upgrade gửi 416/3 rồi đánh dấu video ngay (`ZolaClient+VoipCall.swift:1026`).
  Interpreter 412 không triển khai lời mời pending với quyết định accept/reject.
  Không lấy status 0/1/3/6 của trả lời cuộc gọi 402/3 làm đáp án nâng cấp video;
  chưa xác định được accept/reject/timeout riêng cho upgrade từ các đoạn SDK này.

Ghi chú cũ «onoff_camera act "1"»: Rust có **nhận** action `onoff_camera`
(chuẩn hóa thành `onoffcamera`) và đọc `params.type=1/0` tại
`src/calls/service.rs:775`. Fixture `src/calls/signaling_tests.rs:325` xác nhận
action `"1"` đơn lẻ không làm đổi video; `onoff_camera` mới thông báo camera.
Không thấy đường request upgrade hiện tại gửi action chuỗi `"1"`; nó gửi
relay code 2. Do đó ghi chú cũ không đủ làm đặc tả phát gói mới.

UI thoại đã dùng nút camera để request (`static/zalo/call.js:276`, `:408`),
nhận lời mời và gửi accept/reject (`:441`); cửa sổ video cũng có phản hồi
(`static/zalo/call-video.js:1142`). Camera/media sẵn có có thể tái dùng sau khi
xác minh signaling, không cần thêm nút hoặc endpoint trùng.

## Phép đo để quyết định triển khai tiếp

1. Giữ tài khoản chính ở PC. Dùng người bên kia trên app với tài khoản khác,
   thiết lập cuộc gọi thoại PC đã answered. Ghi call_id, tài khoản PC được chọn,
   chiều gọi, phiên bản hai app và thời điểm thao tác. Không chuyển phiên chính
   sang mobile; không giải TLS, Frida hay mitm.
2. Kiểm tra trace đang bật qua `GET /api/calltrace` đã xác thực; lấy baseline
   và `GET /api/calltrace/{id}` trước/sau khi bên kia bấm chuyển video.
   API hiện có tại `src/rest/call_api.rs:1046`. Thu các stage video_signal,
   video_upgrade, ControlSent, video_rx/tx, decode và biến đổi trạng thái UI.
   Ghi riêng từng nhánh người dùng PC accept/reject/không phản hồi quá 30 giây.
3. Đảo chiều: nút camera PC gửi request; bên kia accept/reject/để timeout.
   Thử cuộc gọi PC đi lẫn PC đến; đo âm thanh có liên tục không, video có
   frames thực hai chiều không. Thêm bấm đồng thời, gói trùng, accept muộn,
   tắt/bật camera, kết thúc khi pending, đổi tài khoản UI khi pending.
4. Trace phải phân biệt cmd/sub và transport của yêu cầu, câu trả lời, ACK;
   dạng trường/độ dài của callId, session, relay, codec; thứ tự camera/control/
   media. Trace tổng hợp hiện tại có thể không đủ: nếu không lộ trường cần
   đối chiếu, bổ sung chẩn đoán có che dữ liệu tại ranh giới serializer/parser
   do Ralo sở hữu rồi đo lại; không khẳng định lấy đủ wire từ log có sẵn.
   Không lưu cookie, token, khóa SRTP, UID, endpoint thật vào fixture/commit.
5. Chỉ thêm adapter/thương lượng khi xác định được envelope PC và cách máy chủ
   chấp thuận/đổi video. Fixture cần lấy từ mẫu đo đã ẩn dữ liệu, có expect
   request/accept/reject/timeout/collision, giữ audio và khóa account/call.
   Không dùng fixture tự dựng từ giả định 416/3 = relay control để nghiệm thu.

Fixture Rust sẵn có: wire roundtrip/truncation (`src/calls/wire.rs:1069`),
incoming request/decision (`src/calls/signaling_tests.rs:1691`), reject/timeout
(`:1751`), accept muộn (`:1853`), token quyết định (`:1887`), mở/reset đường
nhận (`:3313`). Đây là kiểm hành vi nội bộ, chưa chứng minh tương thích Zalo.
Không chạy chúng bằng cargo trong đợt này theo yêu cầu.

## Docker, add-on, macOS và Home Assistant

Không đổi gói chạy vì chưa thêm protocol. Khi đủ mẫu: dùng chung Rust API/media
và static UI; Docker đã copy src/static (`Dockerfile:18`), add-on dùng loader
(`addon/zalo-rs/config.yaml:14`); kiểm lại binary chứa UI đúng phiên bản,
ingress giữ account, camera HA/URL và UDP relay. macOS dùng camera/mic có quyền
trong `deploy/macos/Info.plist:29`, kiểm thiết bị native và camera browser.
Không cần đưa Swift SDK vào Docker. Chưa dựng Docker/add-on/macOS hoặc thử
phần cứng trong đợt này; fixture Node không thay thế các kiểm tra đó.

Đề xuất cho kho zalo_call làm sau: service `ralo.call_upgrade_video` với
`account`, `call_id` bắt buộc và `action=request|accept|reject` (mặc định
request), `reason` tùy chọn cho reject. Chuyển tới API hiện có với account
được chốt theo cuộc gọi; từ chối sai account/cuộc đã kết thúc/hết pending.
Theo dõi SSE `video_upgrade_request`/`video_upgrade_response` và trạng thái
pending/accepted/rejected/timeout; HTTP 200 request không được báo là video
hai chiều thành công. Không triển khai service HA trong worktree này.
