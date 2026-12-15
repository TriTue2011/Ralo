# Ralo: khảo sát và thiết kế chế độ điện thoại

Ngày khảo sát: 12/12/2026. Phạm vi: mã trong worktree và bản ZolaKit nằm ở `tham-khao/zolakit/`; không gọi API Zalo, không đăng nhập, không mở socket thật, không thử trên tài khoản chủ máy. Không giải mã TLS/Frida/mitm, không sửa mã sản phẩm. Các dẫn chứng dưới đây là đường dẫn tương đối và dòng tại thời điểm khảo sát. Thư mục tham khảo chỉ được đọc, không đưa vào thay đổi.

**Kết luận:** Có cơ sở triển khai đường mobile cho chat và gọi 1-1, kể cả nâng cấp thoại→video. **Không thể kết luận mọi dịch vụ đã dùng mobile, hoặc đăng nhập iOS mới giữ điện thoại thật online.** Đăng nhập thành công 12/12 qua 2048/OTP là thông tin chủ máy cung cấp, không phải phép thử thực hiện trong khảo sát này. Không có thao tác chuyển mã sang Rust trong đợt thiết kế; chưa chạy rust-anything và không tuyên bố gate nào đạt.

## 1. Mobile có gửi/nhận các loại tin không?

**Có trong ZolaKit; Không trong luồng chat chính Ralo hiện tại.** `src/mobile/transport.rs:490` cung cấp gửi lệnh tổng quát, không phải API nhắn tin. `src/mobile/session.rs:484` là lưu phiên. Các handler chat chính vẫn đòi PC session và Receive (`src/rest/send.rs:7`). Push mobile hiện chỉ chuyển cmd 600 vào hàng đợi Timeline (`src/mobile/transport.rs:343`); các frame khác chủ yếu ghép waiter theo seq/cmd (`src/mobile/transport.rs:364`). Cần thêm phân phối sự kiện chat/call, không thể chỉ đổi tên phiên.

Ký hiệu `cmd/sub` dưới đây là mã thập phân; mã bên ngoài HTTP khác mã ChatElement bên trong. Bằng chứng SDK cho khả năng giao thức, chưa phải kiểm chứng live của Rust.

| Tính năng | Có/Không/Chưa rõ | Mã lệnh và bằng chứng |
|---|---|---|
| Gửi text 1-1 | Có ở SDK | Inner 113, sub 1 plain hoặc 41 mcrypt; SDK mặc định yêu cầu cryptKey (`tham-khao/zolakit/Sources/ZolaKit/ZolaClient.swift:2557`), không mặc định gửi plain; outer HTTP failover 130 (E2EE outer 10130, không coi tương đương plain): `tham-khao/zolakit/Sources/ZolaKit/ZolaConstants.swift:22`; API `ZolaClient.swift:2550` trong cùng thư mục |
| Gửi text nhóm, mention/quote | Có ở SDK | 201 không properties, 207 có TLV properties; `tham-khao/zolakit/Sources/ZolaKit/ZolaClient.swift:2863`. UTF-16 offsets; ACK theo seq, không thành công chỉ vì đã ghi socket |
| Nhận tin 1-1/nhóm | Có ở SDK | Switch nhận 101, 113, 121, 201, 224, 1992, 10109, 10207, 10209 và reaction 1780/1782/1785/1787: `tham-khao/zolakit/Sources/ZolaKit/ZolaClient.swift:4353`; offline 121/224 sub 1 đầu, 0 trang tiếp: `ZolaCrypto.swift:1863` cùng thư mục |
| Ảnh, tệp, sticker 1-1 | Có ở SDK | Inner 113, outer 130; sub ảnh 32, tệp 46, sticker 36. `tham-khao/zolakit/Sources/ZolaKit/ZolaZCA.swift:1427`, `ZolaZCA.swift:1483`, `ZolaClient.swift:2668` cùng thư mục. Upload và bubble là hai bước riêng |
| Ảnh, tệp, sticker nhóm | Có ở SDK | 201/207; sub 32/46/36; `tham-khao/zolakit/Sources/ZolaKit/ZolaGroupMedia.swift:4`, `ZolaGroupMedia.swift:25`, `ZolaGroupMedia.swift:40`. Không HTTP failover cho group media |
| Voice/video dạng tin nhắn | Có ở SDK | sub 31/44, nhóm media cho phép 31,32,44,46: `tham-khao/zolakit/Sources/ZolaKit/ZolaConstants.swift:28`, `ZolaGroupMedia.swift:16` cùng thư mục. Khác cuộc gọi thời gian thực |
| Thu hồi | Có native SDK, chưa nối Rust | 114/2 (1-1), 204/2 (nhóm): `tham-khao/zolakit/Sources/ZolaKit/ZolaMessageActions.swift:49`. Native recall yêu cầu JSON success rõ ràng ở dòng 54; không nhầm xoá phía tôi. Wrapper cũ còn safety gate nhóm (`ZolaZCA.swift:945` cùng thư mục), cần chọn native implementation và test tương ứng |
| Gửi đã nhận/đã xem | Có ở SDK | 102/3 (1-1), 202/3 (nhóm), JSON seen=0/1: `tham-khao/zolakit/Sources/ZolaKit/ZolaCrypto.swift:1891`. seen chỉ dùng server ID hợp lệ: `ZolaNativeChatSignals.swift:161` cùng thư mục |
| Nhận trạng thái xem | Có ở SDK | Receipt 102,104,107,1996,202,203,208,209,212,213; seen 107,1996,203,209,213; ACK-of-status 103/108 hoặc 210/211: `tham-khao/zolakit/Sources/ZolaKit/ZolaNativeChatSignals.swift:54`, dòng 129 |
| Đang gõ | Có ở SDK | 106/1, 206/1: `tham-khao/zolakit/Sources/ZolaKit/ZolaNativeChatSignals.swift:157` |

Các đường dẫn rút gọn trong ô được giải theo thư mục SDK ghi ngay trong ô. E2EE, khoá hội thoại, lịch sử đã mã hoá và media download cần kiểm riêng; có bộ giải mã trong SDK không chứng minh đã có đủ khoá của tài khoản.

## 2. Gọi thoại/video và nâng cấp giữa cuộc gọi

**Có báo hiệu mobile trong SDK. Chưa rõ có thể dùng nguyên trạng relay/media Rust; Có thể thiết kế tái dùng các lớp media sau khi đối chiếu wire.** Ralo hiện gắn CallService vào `Arc<Chat>` PC (`src/calls/service.rs:237`, dòng 327), upgrade gọi `ensure_pc_session()` (`src/calls/service.rs:2824`). Không có adapter MobileSocket cho các API call chính.

| Báo hiệu mobile SDK | Mã | Bằng chứng trong `tham-khao/zolakit/Sources/ZolaKit/Call/` |
|---|---|---|
| Xác thực VoIP / xin cuộc gọi | 425/sub cấu hình, 401/4 | `ZolaCrypto+Voip.swift:147`, dòng 167 |
| Đàm phán ZRTP voice/video | 416/2 voice, 416/3 video | `ZolaCrypto+Voip.swift:264` |
| Trả lời/busy/reject | 402/3, status 0/1/3/6 | `ZolaCrypto+Voip.swift:276`, dòng 327 |
| Báo đổ chuông / ACK trả lời / kết thúc | 407/0, 408/0, 409/0 | `ZolaCrypto+Voip.swift:493`, dòng 401, dòng 374 |
| Huỷ / xác nhận nhận / camera / log cuối | 405/0, 415/0, 421/0, 406 với sub được chọn | `ZolaCrypto+Voip.swift:458`, dòng 550, dòng 523, dòng 679 |
| Các event nhận | 402; 403/424; 405; 407; 408; 409; 412; 421 | `ZolaVoipSocket.swift:346`, dòng 400, dòng 464, dòng 501 |

**Có lệnh nâng cấp riêng:** `upgradeVoipToVideo` gửi lại 416/3 với callType=1 và codec H.264, giữ callId/sessionId/địa chỉ relay của cuộc gọi, rồi cập nhật video state (`tham-khao/zolakit/Sources/ZolaKit/Call/ZolaClient+VoipCall.swift:959`, dòng 986). Nhận chuyển video là cmd 412 (`ZolaVoipSocket.swift:464` cùng thư mục). Camera 421 đơn thuần không mở thương lượng video hai chiều; SDK ghi rõ phải ghép với nâng cấp. Không suy mã iOS từ nút Android.

PC đã có REST `/api/call/upgrade_video` (`src/rest.rs:145`), state machine request upgrade (`src/calls/service.rs:2824`) và control 421 request/accept/reject (`src/calls/wire.rs:145`). Đây là nền tái dùng UI/state machine, không phải chứng cứ 421 thay được 416/3 mobile. Cần adapter riêng cho từng signaling backend.

Media đều có họ ZRTC/UDP relay: SDK dựng init pktCmd 11/12 (`tham-khao/zolakit/Sources/ZolaKit/Call/ZolaCrypto+Voip.swift:687`), Rust có relay control kind 32 và 421 (`src/calls/wire.rs:246`, dòng 270), abstraction `MediaTransport` (`src/calls/media.rs:175`). Đề xuất tái dùng Opus/H.264, thiết bị, đường browser PCM/video, trace và ownership theo tài khoản; đối chiếu init/token/session/SSRC/sequence, relay lựa chọn, SRTP mode, codec payload và RTCP trước khi nối. Không dùng relay/token hardcode trong fallback SDK. Chưa có bằng chứng call mobile thực tế của Rust hoặc tương thích mọi biến thể relay. Gọi nhóm/screen share chưa được xác nhận bởi đường VoIP 1-1 này.

## 3. Song song phiên và rủi ro lớn nhất

**Mobile Ralo + PC cùng tài khoản: Chưa rõ về vận hành thực tế; Có cấu trúc lưu riêng.** `src/rest/zalo_login.rs:127` dựng MobileRuntime bên cạnh PC state theo dir và expected UID; `src/mobile/session.rs:484` lưu mobile_session.json riêng. Không có thử nghiệm ở đây chứng minh hạn mức “1 điện thoại + 1 PC + 1 web” hoặc chính sách hiện tại của máy chủ. Việc có hai object không chứng minh hai phiên cùng sống lâu dài.

**Đăng nhập iOS Ralo có đá điện thoại thật: Chưa rõ lần đăng nhập cụ thể, nhưng Có rủi ro trực tiếp đã được cả hai dự án cảnh báo.** `static/zalo/timeline.js:7` cảnh báo có thể đăng xuất Zalo trên điện thoại đang dùng tài khoản và bị khoá. FAQ `tham-khao/zolakit/README.md:666` nói phiên ZolaKit không dùng chung Web; dòng 670 nói ZolaKit đóng vai iPhone và có thể đăng xuất phiên di động khác. Vì vậy mobile Ralo không phải một slot PC bổ sung; không hứa hẹn giữ điện thoại thật online. Chạy “cả hai” vẫn chỉ là PC Ralo + mobile Ralo, không cấp thêm slot điện thoại thật.

`loadInteropSessionsFromBridgeData` chỉ parse JSON exporter sessions[] hoặc một object uid/session_key (`tham-khao/zolakit/Sources/ZolaKit/ZolaSessionStore.swift:237`). Trường key/host/keyset được đọc ở dòng 190 trở đi. Hàm này không login, không thương lượng slot thiết bị, không chứng minh được phép nhân bản phiên điện thoại hoặc miễn logout. Không đưa trích xuất phiên điện thoại bằng hook/TLS vào thiết kế.

Ưu tiên kiểm trên tài khoản thử riêng: ghi trước/sau trạng thái điện thoại thật, PC và Web; login iOS một lần do người vận hành chủ động, kiểm nhận/gửi hai chiều và revoke/logout từng phiên; lưu thời điểm, error code và trạng thái, che bí mật. Chưa đủ phép thử thì tính năng giữ nhãn thử nghiệm, không tự đăng nhập mobile khi khởi động hoặc khi PC hỏng. OTP lặp, danh tính thay liên tục, reconnect sau revoked có thể làm tăng rủi ro khoá; giới hạn retry và dừng ở lỗi xác thực cuối cùng (`src/mobile/transport.rs:98`, `src/mobile/login.rs:71`). Không thể bảo đảm tránh khoá tài khoản.

## 4. Dịch vụ × chế độ

Catalog có **328 action, 18 group**, đếm trực tiếp từ `src/rest/svc_catalog.json`. `src/rest/svc.rs:20` phân loại manual → upload → wire → zca → multistep → legacy → native → chưa triển khai; zca/multistep gắn unverified, dòng 48 và dòng 145. “native” ở catalog là loại handler Rust hiện hành, **không đồng nghĩa native mobile**. Svc dispatch hiện đi qua `send::receiving` (`src/rest/svc.rs:93`), nên tất cả action này vẫn vào runtime PC hoặc trả lỗi/chưa triển khai; không có chuyển toàn bộ sang mobile bằng cách đổi session key.

| Phạm vi hiện có | PC/Web hiện tại | Mobile hiện tại / thiết kế |
|---|---|---|
| `/api/thread/{id}` send, sendlink, sendcontact, sendfile, sendvoice, seen; history, updates, export | Có route: `src/rest.rs:161`, dòng 211, dòng 254; chat yêu cầu PC ở `src/rest/send.rs:7` | Chưa nối. Có ứng viên SDK cho text/link/contact/media/seen. History cần offline cursors và store; export/updates tái dùng dữ liệu local sau ingress |
| `/api/call/*`, `/api/calls`, calltrace | Có route request/answer/reject/end/media/video/upgrade/snapshot/view/say/audio/video in/out/client_trace: `src/rest.rs:138` | Chưa nối. Tái dùng API/media UI; signaling mobile riêng, call cố định backend; gọi nhóm chưa rõ |
| `/api/mobile/*`, `/api/timeline/*` | PC không thay được phiên mobile cho Timeline | Đã có runtime/login/OTP/trace và Timeline REST: `src/rest.rs:185`, `src/rest/timeline_api.rs:50`, dòng 265. Không xác nhận live trong đợt này |
| Bạn bè/hồ sơ/nhóm | Catalog hiện có, chất lượng từng handler khác nhau | Có API SDK cho getGroupInfo/getUserProfile (`tham-khao/zolakit/Sources/ZolaKit/ZolaClient.swift:543`, dòng 579); lời mời 373/3, 374/1, 375/2, 378/1, 396/4, 397/1 (`ZolaConstants.swift:52` cùng thư mục). Không suy rộng sang mọi quản trị nhóm/hồ sơ |
| Reaction, pin board, poll | Có action tương ứng | Có module SDK: `tham-khao/zolakit/Sources/ZolaKit/ZolaNativeReactions.swift:22`, `ZolaNativePinBoard.swift:168`, `ZolaGroupPoll.swift:63` cùng thư mục; cần mapping contract/action và quyền trước khi bật |
| Board/to-do, business/OA/catalog/ngân hàng, cloud/family, backup/sync, dịch/AI sticker, cài đặt sâu | Giữ đường PC hiện có, kể cả lỗi manual/unverified | Chưa đủ chứng cứ tương đương toàn bộ. Đặc biệt pull_mobile/request_sync_from_phone là quy trình PC yêu cầu điện thoại, không tự đổi sang mobile |
| Auth cookie, context/session export, QR PC, focus/active PC | Gắn danh tính PC/Web | Giữ backend PC cho chính contract PC, hoặc báo unsupported ở mobile. get_cookie không thể trả mobile session key thay cookie |
| Local store, SSE/webhooks, retention/export, automation/AI, browser audio/video | Tích hợp hiện hành | Có thể dùng chung sau chuẩn hoá ingress và outbound router; tránh các caller nội bộ đi thẳng Chat. Phạm vi account middleware ở `src/rest/account_registry.rs:60` |

**Cái nào chỉ PC có?** Có các contract phụ thuộc cookie/context/QR và đồng bộ từ điện thoại của PC; phải giữ PC cho contract đó. **Chưa rõ** dịch vụ Zalo nào tuyệt đối không tồn tại trên mobile: không thấy implementation không đủ để kết luận máy chủ không hỗ trợ. Bảng chi tiết dưới ghi rõ ứng viên và phần chưa có chứng cứ, không gán nhầm “PC-only” cho toàn bộ cloud/business.

## 5. Thiết kế thêm kiểu đăng nhập Điện thoại

**Có thể thiết kế tái dùng login mobile; Không có cờ pc/mobile/both trong metadata hiện tại** (`src/accounts.rs:30`, `src/rest/zalo_login.rs:127`). Các mục sau là đề xuất triển khai, chưa thay đổi sản phẩm.

### Dữ liệu và danh tính tài khoản

Đề xuất `session_mode = pc | mobile | both` theo UID trong accounts metadata (UI hiển thị “PC/Web”, “Điện thoại”, “Cả hai”). Schema hiện tại chưa có cờ này (`src/accounts.rs:30`); mặc định di trú là pc, không tự kích hoạt mobile. Cờ thể hiện mong muốn; trạng thái từng phiên là độc lập: logged_out/pending_verification/ready/expired, và capability supported/unverified/unsupported. both không tự buộc login cả hai hoặc tự retry login.

Tái dùng MobileRuntime theo tài khoản (`src/rest/zalo_login.rs:127`) và kho riêng `mobile_session.json` (`src/mobile/session.rs:484`); giữ device identity ổn định, atomic/private permissions (`src/mobile/session.rs:508`), không dùng cookie PC cho mobile. Nhiều tài khoản cần pending-login ID riêng trước khi biết UID, sau thành công xác thực UID, chuyển vào đúng account dir và gắn account registry; không ghi đè root hoặc phiên tài khoản khác. Registry hiện có fallback UID mobile cho root chưa có PC (`src/rest/account_registry.rs:19`) nhưng `send::receiving` vẫn chặn mobile-only; phải sửa readiness theo capability ở đợt triển khai. Schema dự kiến thêm preferred backend/capability overrides; không lưu mật khẩu, OTP, activation token vào metadata/log/report.

### Luồng đăng nhập và UI

Đây là chọn kiểu đăng nhập **tài khoản Zalo chính**, không thay trang đăng nhập mật khẩu ứng dụng `static/login.html`. Thêm lựa chọn Điện thoại tại hộp thêm/đăng nhập tài khoản chính, dùng chung component xác minh với Timeline hiện tại. Hiển thị cảnh báo đá điện thoại/khoá trước thao tác gửi login và yêu cầu người dùng xác nhận rủi ro; việc xác nhận là thiết kế sản phẩm tương lai, không cần đăng nhập thật trong khảo sát.

Tái dùng `/api/mobile/login`, secure complete/QR/question/answer và OTP request/verify (`src/rest.rs:185`); MobileLoginClient có password tại `src/mobile/login.rs:735`, xử lý 2048 tại dòng 748, request OTP dòng 879, verify dòng 1172. Luồng: chọn account/mode → cảnh báo → số điện thoại/mật khẩu → kết quả ready hoặc challenge → chọn phương thức máy chủ cung cấp (thiết bị gần đây/SMS/cuộc gọi tổng đài, QR/câu hỏi nếu có) → OTP/secure verify → hydrate và lưu phiên → mở socket → kiểm UID/capability → cập nhật UI. Không hardcode “2048 là lỗi mật khẩu”, không coi OTP submit thành công là socket ready; challenge hết hạn phải báo và cho bắt đầu lại có chủ ý. Không thêm vòng tự xin OTP.

Hiển thị riêng PC connected/mobile connected, đang xác minh/expired, dịch vụ chưa hỗ trợ, cảnh báo rủi ro, logout từng backend và logout toàn tài khoản. Chọn both hiển thị backend đang dùng cho từng dịch vụ; lỗi capability không ép người dùng logout PC hay tự tạo phiên iOS mới. Logout mobile giữ device identity theo cơ chế hiện có (`src/mobile/session.rs:537`), không xoá dữ liệu PC.

### Router và hợp nhất sự kiện

Giải account đúng một lần qua middleware hiện có (`src/rest/account_registry.rs:54`), rồi gọi router theo account + operation + thread kind + capability. Đề xuất pc giữ hành vi cũ; mobile dùng mobile hoặc trả unsupported/needs_verification; both ưu tiên mobile khi operation đã được kiểm chứng, giữ PC cho phần chưa có mobile và thể hiện lựa chọn trong capability response. Không fallback ngầm sau timeout gửi: kết quả có thể đã tới máy chủ. Giữ cliMsgId, trả delivery_unknown, đối chiếu echo/server ACK trước retry. Nếu người dùng yêu cầu backend=mobile thì unsupported phải trả rõ, không lén dùng PC.

Chuẩn hoá sự kiện chat mobile vào ingress/store/SSE/webhook chung với khoá dedup `(account_uid, thread_type, thread_id, server_msg_id)`, lưu cliMsgId cho echo/outgoing, thêm origin backend và generation; không dedup chỉ theo timestamp. Persist trước delivery ACK, chỉ seen khi người dùng/automation yêu cầu; giữ watermark riêng từng nguồn và E2EE state riêng. Xử lý backpressure, reconnect/generation cũ, offline paging và thu hồi/receipt không tạo tin mới. SDK mẫu commit/ACK sau persistence tại `tham-khao/zolakit/Sources/ZolaKit/ZolaClient.swift:4579`. Các waiter mobile hiện ghép seq/cmd, chỉ fallback theo cmd khi seq=0 (`src/mobile/transport.rs:364`), cần kiểm concurrency trước khi cho nhiều lệnh chat đồng thời. **Điểm chặn cụ thể:** transport bỏ ACK msgType=4/retCode=0/body rỗng (`src/mobile/transport.rs:351`), còn send_command mặc định parse JSON (`src/mobile/transport.rs:609`); group send của SDK cần ACK msgType=4 theo seq (`tham-khao/zolakit/Sources/ZolaKit/ZolaClient.swift:2863`). Phải có API nhận frame/ACK nhị phân theo operation, giữ đường JSON Timeline; không dùng nguyên send_command cho mọi chat/call, không để receipt rỗng thành business success của recall.

Tách signaling interface khỏi CallService đang phụ thuộc Chat; adapter PC giữ protocol cũ, adapter mobile đóng gói ChatElement và phân phối event. Chốt `(account, callId, backend, session_generation)` từ lúc nhận/gọi; không chuyển backend giữa cuộc gọi khi đổi mode/default account. Nâng cấp qua state audio→upgrade_pending→video hoặc audio nếu reject/timeout; không tự bật camera trước chấp thuận, giữ âm thanh khi nâng cấp lỗi, hỗ trợ bên kia đề nghị, collision và remote end. AccountMedia ownership hiện có là nền (`src/calls/account_media.rs:135`), chưa phải adapter mobile đã làm.

Router phải bao phủ `/api/thread/*`, `/api/svc/*`, `/api/call/*`, các caller automation/AI/recall/upload và nền nhận tin; không chỉ REST. Capability catalog mới trả mode support, verification level, reason và backend thực dùng; không gắn nhãn “mobile hỗ trợ” chỉ vì có cmd tổng quát.

### Docker, add-on, macOS

Giữ cùng binary Rust, không nhúng Swift SDK chạy server: SDK chỉ hỗ trợ iOS/macOS (`tham-khao/zolakit/README.md:675`). Docker đã copy src/static, volume `/data`, expose 8080 (`Dockerfile:18`, dòng 69). Thiết kế lưu phiên trong state volume mỗi account; cần outbound TCP tới socket endpoints và UDP relay, không mặc định cần mở cổng inbound mới. Kiểm NAT/relay bằng dữ liệu runtime; không sửa firewall hay restart dịch vụ thật trong khảo sát.

Add-on đã map data rw (`addon/zalo-rs/config.yaml:34`); UI qua ingress phải dùng base path, giữ lựa chọn account và audio/video token scope. Session mode thuộc account, không đặt thành global addon option; backup chứa secret cần quyền phù hợp và không log payload. Browser mic/camera vẫn cần quyền và môi trường truy cập phù hợp như luồng hiện tại.

macOS giữ data dir/instance hiện có (`src/bin/macos_app.rs:903`), UI dùng cùng REST router; không bắt người dùng cài ZolaKit. Đã có camera/microphone entitlement (`deploy/macos/entitlements.plist:9`) và usage descriptions (`deploy/macos/Info.plist:29`); phải kiểm lại xin quyền, WebKit/browser camera/audio, ffmpeg và sleep/wake/reconnect khi triển khai. Xác thực iOS protocol không có nghĩa chương trình chỉ chạy trên iOS.

## Kế hoạch chia đợt và điều kiện nghiệm thu

| Đợt | Làm được / đầu vào còn thiếu | Điều kiện qua |
|---|---|---|
| 1: nền tài khoản và login | Có thể làm ngay: schema mode, di trú pc, UI cảnh báo và tái dùng login/2048/OTP, capability router khung, giữ PC hiện hành | Offline fixtures cho challenge/expired/UID mismatch, multi-account isolation, restart phục hồi, logout riêng; tài khoản thử do người vận hành chọn để xác nhận PC+mobile và tác động điện thoại thật trước bật mặc định |
| 2: chat cơ bản mobile | Text 1-1/nhóm, receive/offline, seen/typing, thu hồi; cần fixture ACK/echo/offline/seq chính xác, test SDK liên quan và đối chiếu dữ liệu giả đã che bí mật | Gửi/nhận 1-1/nhóm hai chiều, không duplicate khi both/reconnect; persist trước ACK, unknown delivery không tự gửi lại; API cũ chạy được mobile-only |
| 3: upload và dịch vụ mở rộng | Ảnh/tệp/sticker/voice/video messages, reaction/poll/pin, profile/friend/group theo action; cần upload host/keyset/session token và response contract riêng, quyền/giới hạn/E2EE | Upload→bubble đúng metadata, history render đúng, recall/seen server IDs; mỗi action có capability và bài kiểm lỗi thực, phần chưa rõ vẫn disabled hoặc PC |
| 4: call mobile 1-1 | Adapter signaling, đối chiếu MediaTransport/relay, thoại rồi video và 416/3 upgrade; cần fixture invite/answer/ZRTP/412/421/end, thông số relay thực đã che secret | Gọi đi/đến audio/video hai chiều, upgrade accept/reject/timeout/collision, camera off/on, end/reconnect/NAT, không mất audio và không lẫn backend/account; kiểm Docker/add-on/macOS |
| 5: phần còn lại | Business/cloud/backup/sync, nhóm call/screen share, dịch vụ chưa mapping; cần contract và fixture riêng từng action | Không suy 1-1 sang group; chỉ bật action đạt kiểm chứng, công bố phần giữ PC và phần chưa hỗ trợ |

Không bắt buộc làm tất cả đợt cùng lúc. Đợt 1 không được quảng bá rằng mọi chat/call đã mobile. Nếu port Swift/thuật toán sang Rust ở các đợt sau: đọc skill rust-anything, chạy analyze→bridge→record→port→build (`cargo build -j 4`)→diff→shadow→gate; chỉ tuyên bố phần port xong khi gate đạt. Shadow đối với thao tác ghi phải dùng replay/offline, không gửi kép tin nhắn hoặc cuộc gọi thật. Không chuyển ứng dụng trong khảo sát này.

## Phụ lục: toàn bộ action catalog theo chế độ

Mỗi hàng trỏ tới dòng định nghĩa action trong `src/rest/svc_catalog.json`; đó là bằng chứng contract PC hiện có, không phải chứng cứ live. Loại handler theo đúng thứ tự dispatch ở `src/rest/svc.rs:20`. Mobile hiện tại cho tất cả 328 action qua `/api/svc/*`: **Không có router mobile**. Cột mobile là đánh giá thiết kế: “Ứng viên” có tham chiếu SDK ở các mục trên, vẫn cần port/mapping/test; “Chưa rõ” chưa xác nhận tương đương contract; “Giữ PC” dành cho contract gắn PC. Manual/chưa triển khai không được coi hoạt động trên PC.

| Action | Nhóm | Handler PC | Mobile đề xuất | Căn cứ catalog |
|---|---|---|---|---|
| `accept_friend_request` | ho_so | wire | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:2` |
| `ack_cloud_onboarding` | zcloud | multistep | Chưa rõ | `src/rest/svc_catalog.json:3` |
| `ack_ding_todo` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:4` |
| `add_conversation_label` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:5` |
| `add_group_blocked_member` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:6` |
| `add_group_deputy` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:7` |
| `add_poll_options` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:8` |
| `add_quick_message` | nhac | wire | Chưa rõ | `src/rest/svc_catalog.json:9` |
| `add_reaction` | tin_nhan | legacy | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:10` |
| `add_unread_mark` | hoi_thoai | wire | Chưa rõ | `src/rest/svc_catalog.json:11` |
| `add_user_group_call` | call | native | Chưa rõ | `src/rest/svc_catalog.json:12` |
| `add_user_to_group` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:13` |
| `analyse_group` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:14` |
| `answer_ack_voice_call` | call | native | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:15` |
| `answer_group_call` | call | native | Chưa rõ | `src/rest/svc_catalog.json:16` |
| `answer_voice_call` | call | native | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:17` |
| `block_o_a` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:18` |
| `block_user` | ho_so | wire | Chưa rõ | `src/rest/svc_catalog.json:19` |
| `block_view_feed` | ho_so | wire | Chưa rõ | `src/rest/svc_catalog.json:20` |
| `broadcast_group_call_state` | call | native | Chưa rõ | `src/rest/svc_catalog.json:21` |
| `cancel_group_call` | call | native | Chưa rõ | `src/rest/svc_catalog.json:22` |
| `cancel_pull_mobile` | sync | native | Giữ PC contract | `src/rest/svc_catalog.json:23` |
| `cancel_voice_call` | call | native | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:24` |
| `change_account_avatar` | ho_so | upload | Chưa rõ | `src/rest/svc_catalog.json:25` |
| `change_friend_alias` | ho_so | wire | Chưa rõ | `src/rest/svc_catalog.json:26` |
| `change_group_avatar` | nhom | upload | Chưa rõ | `src/rest/svc_catalog.json:27` |
| `change_group_name` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:28` |
| `change_group_owner` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:29` |
| `check_quota_community_member` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:30` |
| `clear_unread_friend_requests` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:31` |
| `convert_o_a_ids` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:32` |
| `create_auto_reply` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:33` |
| `create_bank_account` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:34` |
| `create_catalog` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:35` |
| `create_controller` | call | native | Chưa rõ | `src/rest/svc_catalog.json:36` |
| `create_group` | nhom | wire | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:37` |
| `create_note` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:38` |
| `create_note_group` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:39` |
| `create_poll` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:40` |
| `create_product_catalog` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:41` |
| `create_reminder` | nhac | wire | Chưa rõ | `src/rest/svc_catalog.json:42` |
| `create_rtc_session` | call | native | Chưa rõ | `src/rest/svc_catalog.json:43` |
| `create_todo` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:44` |
| `decrypt_gids` | auth | zca | Chưa rõ | `src/rest/svc_catalog.json:45` |
| `delete_auto_reply` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:46` |
| `delete_avatar` | profile | zca | Chưa rõ | `src/rest/svc_catalog.json:47` |
| `delete_bank_account` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:48` |
| `delete_catalog` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:49` |
| `delete_chat` | hoi_thoai | wire | Chưa rõ | `src/rest/svc_catalog.json:50` |
| `delete_conversation_label` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:51` |
| `delete_group_invite_box` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:52` |
| `delete_message` | tin_nhan | legacy | Chưa rõ | `src/rest/svc_catalog.json:53` |
| `delete_mobile_msg_snapshot` | sync | zca | Giữ PC contract | `src/rest/svc_catalog.json:54` |
| `delete_product_catalog` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:55` |
| `delete_single_product` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:56` |
| `delete_todo` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:57` |
| `ding_todo` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:58` |
| `disable_group_link` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:59` |
| `disable_limit_search_phone_reminder` | profile | zca | Chưa rõ | `src/rest/svc_catalog.json:60` |
| `disperse_group` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:61` |
| `download_transfer_sync` | sync | native | Chưa rõ | `src/rest/svc_catalog.json:62` |
| `edit_note` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:63` |
| `edit_note_group` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:64` |
| `edit_reminder` | nhac | wire | Chưa rõ | `src/rest/svc_catalog.json:65` |
| `enable_group_link` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:66` |
| `encrypt_gids` | auth | zca | Chưa rõ | `src/rest/svc_catalog.json:67` |
| `end_group_call` | call | native | Chưa rõ | `src/rest/svc_catalog.json:68` |
| `end_voice_call` | call | native | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:69` |
| `export_session` | auth | manual | Giữ PC contract | `src/rest/svc_catalog.json:70` |
| `fetch_account_info` | profile | zca | Chưa rõ | `src/rest/svc_catalog.json:71` |
| `fetch_important` | tin_nhan | wire | Chưa rõ | `src/rest/svc_catalog.json:72` |
| `find_user` | ho_so | wire | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:73` |
| `find_user_by_username` | friend | zca | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:74` |
| `finish_group_call` | call | native | Chưa rõ | `src/rest/svc_catalog.json:75` |
| `forward_message` | tin_nhan | legacy | Chưa rõ | `src/rest/svc_catalog.json:76` |
| `get_a_i_sticker_list` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:77` |
| `get_alias_list` | ho_so | wire | Chưa rõ | `src/rest/svc_catalog.json:78` |
| `get_alias_list_v2` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:79` |
| `get_archived_chat_list` | hoi_thoai | wire | Chưa rõ | `src/rest/svc_catalog.json:80` |
| `get_auto_delete_chat` | hoi_thoai | wire | Chưa rõ | `src/rest/svc_catalog.json:81` |
| `get_auto_reply_list` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:82` |
| `get_avatar_list` | ho_so | wire | Chưa rõ | `src/rest/svc_catalog.json:83` |
| `get_avatar_url_profile` | profile | zca | Chưa rõ | `src/rest/svc_catalog.json:84` |
| `get_backup_msg_info` | sync | zca | Chưa rõ | `src/rest/svc_catalog.json:85` |
| `get_biz_account` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:86` |
| `get_block_friends` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:87` |
| `get_block_list` | ho_so | wire | Chưa rõ | `src/rest/svc_catalog.json:88` |
| `get_block_sharing_conversations` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:89` |
| `get_catalog_list` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:90` |
| `get_close_friends` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:91` |
| `get_cloud_download_urls` | zcloud | multistep | Chưa rõ | `src/rest/svc_catalog.json:92` |
| `get_cloud_info` | zcloud | multistep | Chưa rõ | `src/rest/svc_catalog.json:93` |
| `get_cloud_settings` | zcloud | multistep | Chưa rõ | `src/rest/svc_catalog.json:94` |
| `get_cloud_upload_url` | zcloud | multistep | Chưa rõ | `src/rest/svc_catalog.json:95` |
| `get_cloud_viewer_key` | zcloud | native | Chưa rõ | `src/rest/svc_catalog.json:96` |
| `get_context` | auth | manual | Giữ PC contract | `src/rest/svc_catalog.json:97` |
| `get_conv_offline_messages` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:98` |
| `get_conversation_media` | media | zca | Chưa rõ | `src/rest/svc_catalog.json:99` |
| `get_cookie` | auth | manual | Giữ PC contract | `src/rest/svc_catalog.json:100` |
| `get_cross_db_info` | sync | zca | Chưa rõ | `src/rest/svc_catalog.json:101` |
| `get_default_guggy_gifs` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:102` |
| `get_direct_message_status` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:103` |
| `get_e2ee_group_list` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:104` |
| `get_emoji_status_config` | profile | zca | Chưa rõ | `src/rest/svc_catalog.json:105` |
| `get_enterprise_profiles` | profile | zca | Chưa rõ | `src/rest/svc_catalog.json:106` |
| `get_extra_friend_info` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:107` |
| `get_extra_group_info` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:108` |
| `get_family_profile` | zcloud | multistep | Chưa rõ | `src/rest/svc_catalog.json:109` |
| `get_family_usage` | zcloud | multistep | Chưa rõ | `src/rest/svc_catalog.json:110` |
| `get_family_viewer_key` | zcloud | native | Chưa rõ | `src/rest/svc_catalog.json:111` |
| `get_friend_board_list` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:112` |
| `get_friend_onlines` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:113` |
| `get_friend_recommendations` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:114` |
| `get_friend_recommends` | ho_so | wire | Chưa rõ | `src/rest/svc_catalog.json:115` |
| `get_friend_request_status` | friend | zca | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:116` |
| `get_friends_active_p_c_web` | friend | zca | Giữ PC contract | `src/rest/svc_catalog.json:117` |
| `get_friends_emoji_status` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:118` |
| `get_full_avatar` | profile | zca | Chưa rõ | `src/rest/svc_catalog.json:119` |
| `get_gif_categories` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:120` |
| `get_gif_dictionaries` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:121` |
| `get_gifs_by_category` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:122` |
| `get_gifs_by_dictionary` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:123` |
| `get_group_blocked_member` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:124` |
| `get_group_blocked_members` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:125` |
| `get_group_call_state` | call | native | Chưa rõ | `src/rest/svc_catalog.json:126` |
| `get_group_chat_history` | tin_nhan | wire | Chưa rõ | `src/rest/svc_catalog.json:127` |
| `get_group_cloud_message_jump` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:128` |
| `get_group_cloud_message_path` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:129` |
| `get_group_info` | nhom | wire | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:130` |
| `get_group_info_v2` | group | native | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:131` |
| `get_group_invite_box_info` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:132` |
| `get_group_invite_box_list` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:133` |
| `get_group_link` | nhom | wire | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:134` |
| `get_group_link_info` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:135` |
| `get_group_list_v3` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:136` |
| `get_group_members_info` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:137` |
| `get_group_message_status` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:138` |
| `get_hidden_conversations` | hoi_thoai | wire | Chưa rõ | `src/rest/svc_catalog.json:139` |
| `get_labels` | nhan | wire | Chưa rõ | `src/rest/svc_catalog.json:140` |
| `get_last_read_contact_tab` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:141` |
| `get_last_seen` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:142` |
| `get_last_seen_reaction` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:143` |
| `get_list_bank` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:144` |
| `get_list_bank_account` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:145` |
| `get_list_board` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:146` |
| `get_list_device` | auth | zca | Chưa rõ | `src/rest/svc_catalog.json:147` |
| `get_list_pin_topics` | board | zca | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:148` |
| `get_list_reminder` | nhac | wire | Chưa rõ | `src/rest/svc_catalog.json:149` |
| `get_media_store_preview` | media | zca | Chưa rõ | `src/rest/svc_catalog.json:150` |
| `get_message_effect_by_id` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:151` |
| `get_message_effects` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:152` |
| `get_mini_profile` | profile | zca | Chưa rõ | `src/rest/svc_catalog.json:153` |
| `get_multi_group_cloud_messages` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:154` |
| `get_multi_user_q_r_codes` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:155` |
| `get_multi_users_by_phones` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:156` |
| `get_mute` | hoi_thoai | wire | Chưa rõ | `src/rest/svc_catalog.json:157` |
| `get_my_profile` | ho_so | wire | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:158` |
| `get_noised_ids` | auth | multistep | Chưa rõ | `src/rest/svc_catalog.json:159` |
| `get_o_a_profile` | business | native | Chưa rõ | `src/rest/svc_catalog.json:160` |
| `get_own_id` | auth | native | Chưa rõ | `src/rest/svc_catalog.json:161` |
| `get_pending_group_members` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:162` |
| `get_personal_media` | media | zca | Chưa rõ | `src/rest/svc_catalog.json:163` |
| `get_personal_media_preview` | media | zca | Chưa rõ | `src/rest/svc_catalog.json:164` |
| `get_personalized_sticker_list` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:165` |
| `get_phonebook_v2` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:166` |
| `get_pin_conversations` | hoi_thoai | wire | Chưa rõ | `src/rest/svc_catalog.json:167` |
| `get_poll_detail` | nhom | wire | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:168` |
| `get_product_catalog_list` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:169` |
| `get_product_detail` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:170` |
| `get_profile_extra` | profile | zca | Chưa rõ | `src/rest/svc_catalog.json:171` |
| `get_profile_rank` | profile | zca | Chưa rõ | `src/rest/svc_catalog.json:172` |
| `get_profile_verification_status` | profile | zca | Chưa rõ | `src/rest/svc_catalog.json:173` |
| `get_q_r` | auth | zca | Giữ PC contract | `src/rest/svc_catalog.json:174` |
| `get_quick_message` | nhac | wire | Chưa rõ | `src/rest/svc_catalog.json:175` |
| `get_quota_community` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:176` |
| `get_recent_search_list` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:177` |
| `get_recommended_stickers` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:178` |
| `get_related_friend_group` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:179` |
| `get_reminder` | nhac | wire | Chưa rõ | `src/rest/svc_catalog.json:180` |
| `get_reminder_responses` | nhac | wire | Chưa rõ | `src/rest/svc_catalog.json:181` |
| `get_sent_friend_requests` | ho_so | wire | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:182` |
| `get_settings` | ho_so | wire | Chưa rõ | `src/rest/svc_catalog.json:183` |
| `get_sticker_categories_v2` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:184` |
| `get_sticker_category_detail` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:185` |
| `get_sticker_hello` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:186` |
| `get_sticker_suggest_keywords` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:187` |
| `get_sticker_suggestion` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:188` |
| `get_stickers` | sticker | wire | Chưa rõ | `src/rest/svc_catalog.json:189` |
| `get_stickers_detail` | sticker | wire | Chưa rõ | `src/rest/svc_catalog.json:190` |
| `get_suggested_conversations` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:191` |
| `get_sync_data` | sync | native | Chưa rõ | `src/rest/svc_catalog.json:192` |
| `get_tenor_sticker_mapping` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:193` |
| `get_todo_detail` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:194` |
| `get_todo_list` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:195` |
| `get_translate_setting` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:196` |
| `get_trending_gifs` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:197` |
| `get_unread_mark` | hoi_thoai | wire | Chưa rõ | `src/rest/svc_catalog.json:198` |
| `get_usage_my_cloud` | zcloud | multistep | Chưa rõ | `src/rest/svc_catalog.json:199` |
| `get_usage_z_cloud` | zcloud | multistep | Chưa rõ | `src/rest/svc_catalog.json:200` |
| `get_user_by_phone` | ho_so | wire | Chưa rõ | `src/rest/svc_catalog.json:201` |
| `get_user_info` | ho_so | wire | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:202` |
| `hold_voice_call` | call | native | Chưa rõ | `src/rest/svc_catalog.json:203` |
| `invite_members_v2` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:204` |
| `invite_user_to_groups` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:205` |
| `join_group` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:206` |
| `join_group_call` | call | native | Chưa rõ | `src/rest/svc_catalog.json:207` |
| `join_group_invite_box` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:208` |
| `last_online` | ho_so | wire | Chưa rõ | `src/rest/svc_catalog.json:209` |
| `leave_group` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:210` |
| `lock_poll` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:211` |
| `log_end_voice_call` | call | native | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:212` |
| `lost_focus` | auth | zca | Giữ PC contract | `src/rest/svc_catalog.json:213` |
| `mark_seen` | tin_nhan | legacy | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:214` |
| `mark_sub_tab_seen` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:215` |
| `migrate_cloud_recent` | zcloud | multistep | Chưa rõ | `src/rest/svc_catalog.json:216` |
| `multi_unpin_board_topics` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:217` |
| `notify_group_call` | call | native | Chưa rõ | `src/rest/svc_catalog.json:218` |
| `parse_link` | tin_nhan | wire | Chưa rõ | `src/rest/svc_catalog.json:219` |
| `pin_board_topic` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:220` |
| `pin_friend_message` | board | zca | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:221` |
| `ping_group_call` | call | native | Chưa rõ | `src/rest/svc_catalog.json:222` |
| `preload_conversations` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:223` |
| `pull_mobile` | sync | native | Giữ PC contract | `src/rest/svc_catalog.json:224` |
| `push_profile_verification_message` | profile | zca | Chưa rõ | `src/rest/svc_catalog.json:225` |
| `quote_message` | tin_nhan | legacy | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:226` |
| `read_contact_tab` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:227` |
| `register_catalog` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:228` |
| `register_trial_biz_account` | profile | zca | Chưa rõ | `src/rest/svc_catalog.json:229` |
| `reject_friend_request` | ho_so | wire | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:230` |
| `remove_conversation_media` | media | zca | Chưa rõ | `src/rest/svc_catalog.json:231` |
| `remove_friend` | ho_so | wire | Chưa rõ | `src/rest/svc_catalog.json:232` |
| `remove_friend_alias` | ho_so | wire | Chưa rõ | `src/rest/svc_catalog.json:233` |
| `remove_friend_recommendation` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:234` |
| `remove_friend_recommendation_v2` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:235` |
| `remove_group_blocked_member` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:236` |
| `remove_group_deputy` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:237` |
| `remove_group_topic` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:238` |
| `remove_personal_media` | media | zca | Chưa rõ | `src/rest/svc_catalog.json:239` |
| `remove_quick_message` | nhac | wire | Chưa rõ | `src/rest/svc_catalog.json:240` |
| `remove_reminder` | nhac | wire | Chưa rõ | `src/rest/svc_catalog.json:241` |
| `remove_unread_mark` | hoi_thoai | wire | Chưa rõ | `src/rest/svc_catalog.json:242` |
| `remove_user_from_group` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:243` |
| `remove_user_from_groups` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:244` |
| `renew_message_link` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:245` |
| `reorder_conversation_labels` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:246` |
| `reorder_friend_board` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:247` |
| `reorder_pin_topics` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:248` |
| `request_audio_to_video_call` | call | native | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:249` |
| `request_group_call` | call | native | Chưa rõ | `src/rest/svc_catalog.json:250` |
| `request_share_screen_call` | call | native | Chưa rõ | `src/rest/svc_catalog.json:251` |
| `request_sync_from_phone` | sync | native | Giữ PC contract | `src/rest/svc_catalog.json:252` |
| `request_voice_call` | call | native | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:253` |
| `reset_cloud_queue` | zcloud | multistep | Chưa rõ | `src/rest/svc_catalog.json:254` |
| `reset_hidden_convers_pin` | hoi_thoai | wire | Chưa rõ | `src/rest/svc_catalog.json:255` |
| `reuse_avatar` | profile | zca | Chưa rõ | `src/rest/svc_catalog.json:256` |
| `review_pending_member_request` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:257` |
| `ring_ring_group_call` | call | native | Chưa rõ | `src/rest/svc_catalog.json:258` |
| `ring_ring_voice_call` | call | native | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:259` |
| `scan_u_r_l` | auth | zca | Chưa rõ | `src/rest/svc_catalog.json:260` |
| `search_gifs` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:261` |
| `search_guggy_gifs` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:262` |
| `search_sticker` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:263` |
| `send_bank_card` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:264` |
| `send_delivered_event` | chat | native | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:265` |
| `send_friend_request` | ho_so | wire | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:266` |
| `send_report` | chat | native | Chưa rõ | `src/rest/svc_catalog.json:267` |
| `send_request_group_call` | call | native | Chưa rõ | `src/rest/svc_catalog.json:268` |
| `send_request_voice_call` | call | native | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:269` |
| `send_seen_event` | chat | native | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:270` |
| `send_sticker` | sticker | wire | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:271` |
| `send_typing_event` | nhan | wire | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:272` |
| `send_voice_call` | call | native | Chưa rõ | `src/rest/svc_catalog.json:273` |
| `set_hidden_conversations` | hoi_thoai | wire | Chưa rõ | `src/rest/svc_catalog.json:274` |
| `set_mute` | hoi_thoai | wire | Chưa rõ | `src/rest/svc_catalog.json:275` |
| `set_pinned_conversation` | hoi_thoai | wire | Chưa rõ | `src/rest/svc_catalog.json:276` |
| `set_pinned_conversations` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:277` |
| `share_poll` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:278` |
| `share_screen_group_call` | call | native | Chưa rõ | `src/rest/svc_catalog.json:279` |
| `submit_cloud_media_ext_info` | zcloud | multistep | Chưa rõ | `src/rest/svc_catalog.json:280` |
| `submit_cloud_verify_action` | zcloud | multistep | Chưa rõ | `src/rest/svc_catalog.json:281` |
| `submit_sync_media_actions` | sync | zca | Chưa rõ | `src/rest/svc_catalog.json:282` |
| `sync_profiles` | ho_so | native | Chưa rõ | `src/rest/svc_catalog.json:283` |
| `translate_message` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:284` |
| `translate_message_auto` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:285` |
| `translate_message_suggest` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:286` |
| `unblock_o_a` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:287` |
| `unblock_user` | ho_so | wire | Chưa rõ | `src/rest/svc_catalog.json:288` |
| `undo` | chat | native | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:289` |
| `undo_friend_request` | ho_so | wire | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:290` |
| `undo_message` | tin_nhan | legacy | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:291` |
| `undo_multi_message` | chat | native | Chưa rõ | `src/rest/svc_catalog.json:292` |
| `unhold_voice_call` | call | native | Chưa rõ | `src/rest/svc_catalog.json:293` |
| `unpin_board_topic` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:294` |
| `unpin_friend_messages` | board | zca | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:295` |
| `update_active_status` | auth | native | Chưa rõ | `src/rest/svc_catalog.json:296` |
| `update_archived_chat_list` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:297` |
| `update_auto_delete_chat` | hoi_thoai | wire | Chưa rõ | `src/rest/svc_catalog.json:298` |
| `update_auto_reply` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:299` |
| `update_bank_account` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:300` |
| `update_block_sharing_conversation` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:301` |
| `update_call_media_state` | call | native | Ứng viên; cần kiểm | `src/rest/svc_catalog.json:302` |
| `update_catalog` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:303` |
| `update_close_friend` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:304` |
| `update_conversation_label_item` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:305` |
| `update_group_settings` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:306` |
| `update_hidden_convers_pin` | hoi_thoai | wire | Chưa rõ | `src/rest/svc_catalog.json:307` |
| `update_label` | nhan | wire | Chưa rõ | `src/rest/svc_catalog.json:308` |
| `update_lang` | auth | zca | Chưa rõ | `src/rest/svc_catalog.json:309` |
| `update_personalized_sticker_list` | sticker | zca | Chưa rõ | `src/rest/svc_catalog.json:310` |
| `update_pin_conversations` | chat | native | Chưa rõ | `src/rest/svc_catalog.json:311` |
| `update_product_catalog` | business | zca | Chưa rõ | `src/rest/svc_catalog.json:312` |
| `update_profile` | ho_so | wire | Chưa rõ | `src/rest/svc_catalog.json:313` |
| `update_profile_bio` | profile | zca | Chưa rõ | `src/rest/svc_catalog.json:314` |
| `update_profile_mode` | profile | zca | Chưa rõ | `src/rest/svc_catalog.json:315` |
| `update_quick_message` | nhac | wire | Chưa rõ | `src/rest/svc_catalog.json:316` |
| `update_recent_search` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:317` |
| `update_settings` | ho_so | wire | Chưa rõ | `src/rest/svc_catalog.json:318` |
| `update_todo` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:319` |
| `update_todo_status` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:320` |
| `update_translate_setting` | chat | zca | Chưa rõ | `src/rest/svc_catalog.json:321` |
| `upgrade_group_to_community` | group | zca | Chưa rõ | `src/rest/svc_catalog.json:322` |
| `upload_attachment` | media | upload | Chưa rõ | `src/rest/svc_catalog.json:323` |
| `upload_backup_chunk` | sync | upload | Chưa rõ | `src/rest/svc_catalog.json:324` |
| `upload_product_photo` | business | upload | Chưa rõ | `src/rest/svc_catalog.json:325` |
| `verify_cloud_media` | zcloud | multistep | Chưa rõ | `src/rest/svc_catalog.json:326` |
| `verify_friend` | friend | zca | Chưa rõ | `src/rest/svc_catalog.json:327` |
| `verify_todo` | board | zca | Chưa rõ | `src/rest/svc_catalog.json:328` |
| `vote_poll` | nhom | wire | Chưa rõ | `src/rest/svc_catalog.json:329` |
