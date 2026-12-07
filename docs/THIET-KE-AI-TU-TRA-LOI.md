# Thiết kế: AI trợ lý + tự trả lời (nhạy cảm) — gom yêu cầu chủ máy 07/12

> Trạng thái: THIẾT KẾ (chưa làm). Nền đã có: AI P1 (ai-settings.js — cấu hình nhà cung cấp AI).
> Vai trò: Ralo = UI cấu hình + đường gửi Zalo + trigger (webhook tin đến). Bộ não AI + dữ liệu = c2a/HA. Nhắc hẹn = create_reminder (đồng bộ điện thoại).

## Nguyên tắc nền: AI là nhạy cảm → mặc định TẮT, phân quyền rõ
Tự trả lời có thể gửi nhầm/lộ dữ liệu cho người ngoài ⇒ không được "tù mù". Mọi tầng mặc định an toàn, bật thủ công có xác nhận, và ghi log để soát.

## Tầng 0 — Công tắc tổng
- Tự trả lời AI: TẮT mặc định. Bật tổng rồi mới xét từng nhóm.
- Chế độ: (a) CHỈ GỢI Ý cho chủ máy bấm gửi (human-in-the-loop) — mặc định; (b) TỰ GỬI — phải bật riêng, rủi ro cao.

## Tầng 1 — Phân nhóm đối tượng (AI NÀO trả lời + AI nào được quyền + ai được nhận)
Ma trận theo nhóm, ưu tiên cụ thể→chung (người cụ thể > nhóm/nhiều người cụ thể > danh bạ > người lạ):

| Nhóm | Bật? | AI nào | Phạm vi dữ liệu | Chế độ |
|---|---|---|---|---|
| Người cụ thể (ghim tên) | tuỳ | chọn | riêng cho người đó | gợi ý/tự gửi |
| Nhóm / nhiều người cụ thể | tuỳ | chọn | của nhóm | gợi ý/tự gửi |
| Người trong danh bạ | tuỳ | chọn | dữ liệu "bạn bè" | gợi ý/tự gửi |
| Người lạ | MẶC ĐỊNH TẮT | chọn (nếu bật) | CHỈ dữ liệu công khai | nên chỉ gợi ý |

"Ai được NHẬN trả lời" = chính cột Bật? của từng nhóm + danh sách chặn/cho phép riêng (allowlist/denylist theo người).

## Tầng 2 — Mỗi AI một phạm vi dữ liệu riêng (cách ly) + NHIỀU BỘ DỮ LIỆU theo phạm trù
- Mỗi nguồn AI (Gemini/OpenAI/c2a/HA…) gắn một PHẠM VI DỮ LIỆU được phép dùng để trả lời.
- AI phục vụ NGƯỜI LẠ chỉ được truy cập dữ liệu CÔNG KHAI; không bao giờ chạm danh bạ/tin riêng/ghi chú cá nhân.
- Người lạ GÁN ĐƯỢC NHIỀU BỘ DỮ LIỆU có nhãn theo phạm trù (chủ máy 07/12). Ví dụ tư vấn bán hàng:
  bộ "Mặt hàng/giá", bộ "Bảo hành", bộ "Hướng dẫn xử lý lỗi" — các phạm trù KHÁC NHAU.
- Cơ chế: AI PHÂN LOẠI câu hỏi đến → định tuyến tới ĐÚNG bộ dữ liệu → trả lời chỉ dựa bộ đó
  (multi-collection RAG + router). Không phạm trù nào khớp chắc → KHÔNG trả bừa (nối với Tầng 3).
- AI phục vụ người cụ thể/danh bạ có thể được cấp phạm vi rộng hơn, do chủ máy chỉ định.
- NHIỀU BỘ DỮ LIỆU theo phạm trù áp cho MỌI nhóm (chủ máy 07/12): người lạ, danh bạ, người cụ thể, nhóm
  đều gán được nhiều bộ dữ liệu có nhãn + router chọn đúng bộ. Khác nhau ở PHẠM VI được phép (người lạ hẹp nhất).

## Nguồn kho dữ liệu = CONNECTOR cắm được (chủ máy 07/12: "qua Drive hay bất kỳ kho online, hoặc MCP")
Mỗi phạm trù trỏ tới một NGUỒN, không chỉ upload cục bộ. Các loại nguồn:
- **MCP server** (ưu tiên, phổ quát): nối tới kho qua MCP (filesystem, Google Drive, DB, HTTP…). Cấu hình: địa chỉ/command MCP + resource/tool = dữ liệu của phạm trù. "Bất kỳ kho online" đạt được qua hệ sinh thái MCP.
- **Google Drive**: thư mục Drive theo phạm trù (OAuth) — có thể làm qua MCP Drive hoặc connector riêng.
- **Kho online khác** (HTTP/WebDAV/S3…): URL + xác thực.
- **Upload cục bộ**: nền cơ bản, không cần mạng (dùng để chạy/kiểm end-to-end trong hộp cát).
Truy hồi qua giao diện chung `retrieve(category, query) -> đoạn liên quan`; mỗi loại nguồn là một adapter.

**Vị trí kỹ thuật:** nguồn cần mạng/OAuth/MCP (Drive, online, MCP) nên đặt client ở nơi CÓ MẠNG. Nếu bộ não AI là c2a/HA ⇒ truy hồi MCP/Drive làm ở c2a (Ralo gửi category+query, c2a truy hồi + nối đất). Nếu dùng nhà cung cấp OpenAI-thuần ⇒ Ralo cần adapter truy hồi (MCP client Rust / HTTP). Hộp cát agy KHÔNG có mạng ⇒ live MCP/Drive = P2b (kiểm nơi có mạng); P2a dựng ABSTRACTION + adapter upload + định nghĩa giao diện MCP.

## Học từ TỰ ĐỘNG HOÁ của mefun (đọc code 07/12) — lấy mô hình, sửa lỗi
Cơ chế mefun: Workflow = danh sách bước trigger/condition/action, mỗi bước config dạng Record<string,string>.
Trigger: keyword/unread/new_contact/time/platform. Action: tag, task, mark_priority, ai_reply, notify.
Có mẫu dựng sẵn (Sale "báo giá", VIP "gấp", khách mới). Lưu localStorage, engine không chạy mã/không gọi mạng.
ai_reply: LUÔN tạo bản nháp; nếu autoSend + có serviceId + không phải thủ công + qua cooldown 30s → phát sự kiện gửi thật.
- ĐÁNG HỌC: (1) mô hình rule trigger→action + mẫu sẵn; (2) LUÔN tạo nháp (người duyệt) kể cả khi tự gửi;
  (3) cooldown 30s/hội thoại; (4) bỏ thủ công/nhóm.
- PHẢI SỬA (lỗi mefun): (a) ĐOÁN action/trigger từ CHỮ trong nhãn khi thiếu actionId (nhãn có "ai" → ai_reply) —
  lỗi khớp chuỗi; (b) autoSend gửi text AI sinh từ TIN ĐẾN chưa tin cậy, KHÔNG kiểm phạm vi dữ liệu/nối đất
  (tiêm lệnh); (c) câu mặc định chung chung = đúng kiểu "tù mù" chủ máy muốn tránh; (d) khớp liên hệ theo tên viết thường.
⇒ Ta lấy mô hình rule + nháp-trước + cooldown; THAY phần yếu bằng: actionId tường minh (không đoán chữ),
  AI + phạm vi dữ liệu theo nhóm (Tầng 1-2), cổng nối đất trước khi gửi (Tầng 3).

## Tầng 3 — Không "tù mù": đánh giá + nối đất (grounding) trước khi trả
- Trước khi gửi, AI phải đánh giá: có đủ dữ liệu trong phạm vi được phép để trả lời không?
- Đủ độ tin → trả lời (nêu theo dữ liệu nào). Không đủ → KHÔNG tự gửi; fallback: im lặng / chuyển chủ máy / câu mẫu "để mình chuyển cho chủ".
- Người lạ: cổng nối đất chặt nhất.

## Tầng 4 — Lịch + AI có quyền lên lịch
- AI được cấp "công cụ" tạo nhắc hẹn (create_reminder của Zalo) từ nội dung chat — chỉ cần nhắn là đặt được, ĐỒNG BỘ ĐIỆN THOẠI.
- Màn hình Lịch hiển thị nhắc hẹn, CÓ LỊCH ÂM.
- Quyền lên lịch là một quyền riêng trong ma trận (bật/tắt theo nhóm).

## An toàn/kiểm toán (bắt buộc vì nhạy cảm)
- Mặc định tắt; bật có xác nhận.
- Ghi log mỗi auto-reply: gửi cho ai, AI nào, dùng dữ liệu nào, nội dung — để chủ máy soát.
- Chống vòng lặp: cooldown mỗi hội thoại; bỏ tin của chính mình; mặc định bỏ nhóm (học nguyên tắc #10 của mefun).
- Không đẩy danh bạ/tin riêng vào lời nhắc gửi ra nhà cung cấp AI ngoài (bài học bảo mật mefun).

## QUYẾT ĐỊNH ĐÃ CHỐT (chủ máy 07/12)
1. Chế độ mặc định: **TỰ GỬI NGAY** (không chỉ gợi ý).
2. Người lạ: **CHO TỰ GỬI**, chỉ dùng **dữ liệu công khai** + cổng nối đất.
3. Nguồn dữ liệu: **Chủ máy tự nạp tài liệu theo phạm trù** (upload theo nhãn) + **xem cách làm mefun** để học/tránh.
4. Lộ trình: **TÁCH 3 ĐỢT P2a / P2b / P2c**.

### Ràng buộc an toàn do lựa chọn "tự gửi" (BẮT BUỘC — vì AI nhạy cảm)
Chủ máy chọn tự gửi cả cho người lạ ⇒ KHÔNG được gửi khi chưa nối đất. Luật cứng:
- **Tự gửi CHỈ khi cổng nối đất ĐẠT**: tìm được dữ liệu trong phạm trù được phép + đủ độ tin.
  Không đạt (không rõ phạm trù / không đủ dữ liệu) ⇒ KHÔNG gửi, rơi về nháp hoặc im lặng. Không bao giờ "tù mù".
- Người lạ: chỉ phạm vi công khai, không bao giờ chạm danh bạ/tin riêng.
- Vì vậy tính năng TỰ GỬI chỉ bật khi cổng nối đất có mặt ⇒ **P2a ra cấu hình + nạp dữ liệu + tự gửi CÓ nối đất tối thiểu**;
  P2b siết nối đất + kiểm toán đầy đủ; P2c lịch + lịch âm. Trong P2a nếu nối đất chưa đủ thì mặc nhiên là nháp.
- Chống vòng lặp (cooldown/bỏ nhóm/bỏ tin mình), ghi log mỗi lần tự gửi (ai/AI nào/phạm trù nào/nội dung).

### Lộ trình đợt
- **P2a**: ma trận cấu hình theo nhóm (người lạ/danh bạ/người/nhóm) × AI × phạm trù dữ liệu; nạp tài liệu theo nhãn; tự gửi có cổng nối đất tối thiểu.
- **P2b**: siết nối đất (phân loại câu hỏi→phạm trù, độ tin), kiểm toán/log đầy đủ, allowlist/denylist theo người.
- **P2c**: AI lên lịch (create_reminder, đồng bộ điện thoại) + màn Lịch có lịch âm.
