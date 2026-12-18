# Việc: ralo-giao-dien-cuoc-goi-1214 — Màn cuộc gọi sau khi nghe máy «xấu và thô», video giật, chuyển sang video không cho chọn camera, Mic về 0%

Loại việc: lon
Kho: worktree cùng tên, cắt từ bản đang chạy 8095 (`0.2.52-th1214e`). Hộp cát không có cargo; Claude biên dịch/test/chụp. APK: `tham-khao/apk-26-11-02/` (mã Java) và tài nguyên giải mã `/opt/claude-c2a/oc-logs/apk-26-11-02/tainguyen` (layout/dimens/màu/drawable) — LÀM THEO APK, ghi tệp:dòng nguồn cho mỗi thứ làm theo.
QUY TẮC: chế độ ĐT chỉ dùng giao thức app điện thoại; không đổi PC/Web ngoài phạm vi. WebUI phải đạt khổ 348px chữ 18,8px (không tràn ngang, không chữ dựng đứng) VÀ màn rộng. Không gọi lệnh GHI lên máy chủ thật, không push, không restart.
Kết thúc: KET-QUA.md (nguồn APK tệp:dòng, chỗ sửa), HOAN-TAT.md, tự soát OCR. Test node cho phần WebUI, test Rust cho phần máy chủ; test hiện có không hỏng thêm, KHÔNG nới khẳng định.
Kiểm chứng: true

## Chủ máy báo (14/12 20:3x–20:4x, chế độ ĐT, Bot Thử, gọi từ Nguyễn Thử)
1. «Giao diện sau khi nhận cuộc gọi trông xấu và thô quá»: khung bên phải là lưới 6 nút chữ («Mic máy này tắt», «Camera máy này tắt», «Nghe trên máy này tắt», «Mic nhà bật», «Loa nhà bật», «Camera nhà tắt»), thanh Mic/Loa %, «Thiết bị của máy này», nút «Kết thúc» — không giống app Zalo.
2. «Chuyển cam được rồi nhưng không có cam, tại sao không cho chọn cam khi chuyển sang video»: đồng ý yêu cầu bật video ⇒ toast «Không bật được camera: chưa có camera — quy tắc (automation) của người này chưa chọn camera». Phải cho người dùng CHỌN camera ngay lúc đó (camera máy này của trình duyệt hoặc camera nhà/HA), không bắt buộc automation.
3. Ảnh cuộc gọi video 20:41: «Mic 0%» chữ đỏ (trước đó 100%) — kiểm vì sao mic về 0% khi chuyển video / bật camera; người kia có nghe được không.
4. «Video giật lắm» — chủ máy nói rõ (20:5x): «video từ MÁY TÍNH truyền ra ĐIỆN THOẠI giật, vậy xem luôn cả từ CAM ra điện thoại» ⇒ trọng tâm là CHIỀU GỬI: (a) camera trình duyệt ⇒ Ralo ⇒ điện thoại, (b) camera nhà/HA (go2rtc/RTSP) ⇒ Ralo ⇒ điện thoại. Đo cả hai: fps thực gửi, bitrate, độ phân giải, khoảng keyframe, mất gói/NACK/PLI phía điện thoại báo, độ trễ bộ mã hoá (ffmpeg/encoder), CPU; so với cấu hình app Zalo (APK: maxFT, negoVidQual, bitrate H264). Vết thật: `CALLTRACE-video-20h40.txt` (cuộc 1959607865): phía Ralo nhận ~24 fps, decode_errors=0, video_dropped_rx=36, nack_tx=125 — đo xem giật ở khâu hiển thị trình duyệt (khung hình, bộ đệm, canvas/video element, độ trễ SSE/WebSocket hình) hay ở chiều GỬI camera đi (fps, bitrate, độ phân giải, keyframe); sửa theo số đo, ghi số trước/sau.

## Việc cần làm
A. Làm lại màn trong cuộc gọi (thoại + video) theo APK app Zalo: bố cục, nút tròn có biểu tượng (tắt tiếng, loa ngoài, camera, đổi camera, kết thúc), tên + thời gian, hình người kia toàn khung, hình mình góc nhỏ; các nút «nhà» (mic/loa/camera HA) gom vào một bảng phụ gọn (vẫn giữ đủ chức năng). Tìm layout cuộc gọi trong tài nguyên APK (call/voip/zcall…), ghi tệp.
B. Chọn camera khi bật/chuyển video: bảng chọn (camera trình duyệt theo deviceId, camera nhà theo HA) khi đồng ý yêu cầu video hoặc tự bấm chuyển video; nhớ lựa chọn gần nhất.
C. Mic 0% khi chuyển video: tìm gốc, sửa, test.
D. Video giật CHIỀU GỬI (máy tính ⇒ điện thoại, camera nhà ⇒ điện thoại): đo rồi sửa (xem mục 4); ghi số trước/sau cho từng nguồn. Chiều nhận (điện thoại ⇒ Ralo) đo kèm.

## Chủ máy xác nhận 14/12 21:0x
«Điện thoại truyền về app rất tốt» ⇒ CHIỀU NHẬN (điện thoại ⇒ Ralo) KHÔNG cần sửa, không đụng tới. Chỉ sửa CHIỀU GỬI: camera trình duyệt ⇒ điện thoại và camera nhà/HA ⇒ điện thoại.

## Soát lỗi cuộc gọi của Claude (14/12 21:1x, theo ảnh chủ máy + đọc mã) — PHẢI sửa hết trong việc này
1. Tách cửa sổ mất camera máy này: `static/zalo/call.js` (cửa sổ /call) KHÔNG có getUserMedia/khung «Bạn»; chỉ có Mic/Loa/Camera của NHÀ. Camera trình duyệt chỉ chạy ở cửa sổ chính ⇒ tách ra là không thấy hình mình, không bật/tắt được camera máy này. Sửa: cửa sổ tách có đủ khung hình mình + điều khiển máy này (hoặc điều khiển cửa sổ chính qua kênh đã có: BroadcastChannel/postMessage), không chụp camera hai lần.
2. Hai bộ điều khiển khi tách: `app.js` ~11887 chỉ thay phần đầu thẻ cuộc gọi bằng «Đang mở ở cửa sổ riêng — Đưa về đây», lưới nút + Mic/Loa % vẫn còn ⇒ hai nơi điều khiển. Sửa: khi đã tách, thẻ ở cửa sổ chính thu gọn (tên, thời gian, «Đưa về đây», Kết thúc).
3. Khung «Bạn» chỉ hiện camera trình duyệt (`syncSelfVideo` app.js ~10739): khi nguồn gửi là CAMERA NHÀ thì hiện ảnh đại diện + «Camera tắt» dù đang gửi hình ⇒ sai. Sửa: hiện hình đang thực gửi (camera nhà: luồng xem trước / ảnh chụp định kỳ từ máy chủ); nhãn «Bạn» và «Camera tắt» đang đè nhau (CSS) — sửa.
4. Chọn camera khi lên video (mục B), Mic 0% (mục C), giật chiều gửi (mục D) như trên.
5. Kịch bản bắt buộc kiểm (test node cho UI, test Rust cho máy chủ; ghi bảng đạt/không trong KET-QUA.md):
   gọi thoại đến (HA tự nghe / bấm nghe trên Ralo) · gọi video đến · gọi đi thoại/video từ Ralo · bên kia xin chuyển thoại⇒video (đồng ý/từ chối, chọn camera) · Ralo xin chuyển video · tách cửa sổ / đưa về khi đang thoại và đang video · tắt/bật mic, loa, camera máy này và của nhà ở cả hai cửa sổ · Mic/Loa % · kết thúc từ Ralo / từ bên kia / cuộc gọi nhỡ / từ chối · cuộc thứ hai đến khi đang gọi · khổ 348px và màn rộng.

## CHỦ MÁY CHỐT THIẾT KẾ CUỘC GỌI (14/12 21:2x) — thay cho mọi thiết kế trước, BẮT BUỘC
1. LỖI: gọi THOẠI từ Ralo lại thành «xin chuyển sang video». Gọi thoại phải độc lập với xin chuyển video; chỉ xin video khi người dùng chủ động bấm.
2. Chuyển sang video ⇒ phải có bảng CHỌN CAMERA; nếu lúc đầu đã chọn «tự động (HA)» thì không hỏi nữa, dùng camera HA.
3. Mic, Loa: bấm biểu tượng ⇒ hiện THANH TRƯỢT âm lượng (không phải bật/tắt); BỎ hai ô «− Mic % +», «− Loa % +». (Mic 0% trong ảnh là chủ máy tự giảm — không phải lỗi.) Camera: chỉ bật/tắt.
4. Thu gọn: mic, loa, camera chỉ còn BIỂU TƯỢNG; trên mỗi biểu tượng có mũi tên nhỏ để chọn LOẠI nguồn.
5. Mỗi loại chỉ MỘT nguồn tại một lúc: HA / tự động / thiết bị này / URL — chọn cái này thì bỏ cái kia, không tranh nhau, không còn cặp «máy này» + «nhà» cùng bật.
6. Tách cửa sổ: bảng điều khiển (mic, loa, cam) ĐI THEO cửa sổ tách; toàn hệ chỉ có MỘT bảng điều khiển.
7. Làm cho cả PC/Web nếu cuộc gọi ở chế độ đó dùng chung giao diện (chắc chắn dùng chung WebUI).
