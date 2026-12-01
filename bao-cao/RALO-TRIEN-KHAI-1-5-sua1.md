# Báo cáo [RALO-TRIEN-KHAI-1-5-sua1] Sửa M3 phiếu 5: chuẩn hoá options của poll

- **Phiếu:** RALO-TRIEN-KHAI-1-5-sua1 (sửa M3 của phiếu RALO-TRIEN-KHAI-1-5)
- **Người làm:** muse8-tho-rust (Thợ Rust 2)
- **Nhánh nền:** `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-5` (commit `e26bdee09`)
- **Nhánh nộp:** `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-5-sua1`
- **Ngày:** 2026-12-02
- **Tin giao:** `msg-20261202-gm-giao-5-sua1` (muse1-gm, 06:34 ngày 2026-12-02; Ba duyệt tách riêng lúc 06:32 ngày 2026-12-02)
- **Trạng thái:** đã làm xong, test Node đậu, chờ GM giao benbap115 soát
- **Tệp đổi:** `static/zalo/app.js` (+33 dòng, −3 dòng), `tests/ralo_p2_webui_test.cjs` (+104 dòng, 4 test mới)

## Lỗi M3 (theo tin GM, nguyên văn ý chính)

- `p2LoadBoard`/`p2BoardTopicRow` (`app.js:8902,8924`) đưa `t.options` thẳng vào `drawPollCard` -> `pollCardModel` gọi `opts.reduce`, giả định options là mảng object; `get_list_board` chưa kiểm chứng nên hình dạng thật chưa biết.
- Nếu options là chuỗi CSV thì `opts.reduce` ném TypeError, cả `p2LoadBoard` hỏng (bảng tin kẹt ở 'Đang tải...', `p2LoadTodo` cũng không chạy); nếu là mảng chuỗi thì hàng hiện trống, vote gửi `option_ids` 'undefined'.

## Phân tích trước khi sửa (cầu nối)

- `create_poll` gửi options dạng CSV (`options.join(",")`, xem test P2-6 cũ: `"9 giờ,10 giờ"`), và catalog `src/rest/svc_catalog.json` cũng ghi `create_poll.options` kiểu `csv` — nên khả năng `get_list_board` trả options dạng chuỗi CSV là có thật, không chỉ giả định.
- `get_list_board` vẫn `chua_kiem_chung` (`src/rest/svc_kiem_chung.json:273`); **không đọc được `get_list_board` thật trên nhóm thử có poll từ máy này** (không có phiên Ralo sống / không có quyền gọi API thật), nên hình dạng thật vẫn chưa biết — sửa theo hướng phòng thủ cho mọi hình dạng, và ghi rõ mục cần kiểm sống bên dưới.
- Cả hai đường vẽ poll đều đi qua `pollCardModel` (`drawPollCard` trực tiếp từ bảng tin và `renderPollCard` qua `/api/group/<gid>/polls`), nên chuẩn hoá một chỗ trong `pollCardModel` là đủ cho cả hai.

## Thay đổi

| Tệp | Thay đổi |
|---|---|
| `static/zalo/app.js` | Thêm `normalizePollOptions(options)`; `pollCardModel` dùng nó thay cho `(poll && poll.options) \|\| []`; `p2LoadBoard` bọc `try/catch` từng dòng (`p2BoardTopicRow`); export thêm `normalizePollOptions`, `pollCardModel` vào `__ZALO_TEST_HOOK__` |
| `tests/ralo_p2_webui_test.cjs` | Thêm 4 test P2-6c/6d/6e/6f |

### `normalizePollOptions(options)` — chuẩn hoá về `[{option_id, content, votes}]`

- Mảng object: giữ nguyên, ép kiểu — `option_id` (rơi xuống `id`, rồi chỉ số vị trí nếu thiếu), `content` (rơi xuống `text`/`name`), `votes` (rơi xuống `vote_count`/`count`, ép số, mặc định 0).
- Mảng chuỗi: mỗi chuỗi thành một object, `content` là chuỗi đó, `votes: 0`, `option_id` là chỉ số vị trí (`"0"`, `"1"`, ...).
- Chuỗi CSV (`"Cơm,Phở"`): tách dấu phẩy, bỏ khoảng trắng/phần tử rỗng, rồi như mảng chuỗi.
- Chuỗi JSON (`'[{"option_id":"a",...}]'`): `JSON.parse` rồi chuẩn hoá tiếp; parse hỏng thì rơi xuống tách CSV.
- Dạng khác (`null`, số, ...): `[]` — vẽ poll rỗng thay vì ném lỗi.

### `p2LoadBoard` — bọc `try/catch` từng dòng

- `topics.map` nay bọc từng `p2BoardTopicRow(t, gid)` trong `try/catch`; dòng nào lỗi thì hiện dòng báo `"Không hiển thị được một mục trên bảng tin: ..."` thay vì làm sập cả bảng tin và chặn `p2LoadTodo`.

### Lưu ý về `option_ids` khi vote (quan trọng, cần kiểm sống)

- Với mảng object, vote gửi đúng `option_id` thật như cũ (test P2-6 cũ vẫn đậu, `option_ids: "a"`).
- Với CSV/mảng chuỗi, payload bảng tin không chứa id thật nào nên vote gửi **id vị trí** (`"0"`, `"1"`, ...) thay vì `"undefined"`. Máy chủ có thể từ chối id vị trí vì `vote_poll` cần `option_id` thật — đây là giới hạn của dữ liệu đầu vào, không phải lỗi vẽ. Nếu kiểm sống thấy máy chủ từ chối, hướng sửa tiếp là: với poll có options không phải mảng object thì gọi `get_poll_detail` lấy id thật rồi mới vẽ (cần biết hình dạng `get_poll_detail` thật trước).

## Test (đỏ-trước-xanh)

- Viết 4 test mới trước, chạy trên code chưa sửa: **cả 4 đỏ** — P2-6c/6d/6f lỗi đúng M3 (`opts.reduce is not a function` ở `pollCardModel`, bảng tin không vẽ được, todo không chạy), P2-6e lỗi `normalizePollOptions is not a function`.
- Sau khi sửa, chạy lại: **4/4 xanh**.

| Test | Nội dung | Kết quả |
|---|---|---|
| P2-6c | options dạng chuỗi CSV `"Cơm,Phở"`: vẽ được câu hỏi + 2 lựa chọn, todo vẫn chạy ("Mua vé"), vote gửi `poll_id "7"`, `option_ids "0"` | PASS |
| P2-6d | options dạng mảng chuỗi `["Cơm","Phở"]`: vẽ được, todo vẫn chạy, vote lựa chọn thứ hai gửi `option_ids "1"` | PASS |
| P2-6e | Unit `normalizePollOptions`: CSV, mảng chuỗi, mảng object, object thiếu `option_id`, chuỗi JSON, `null`, `42`, `""` | PASS |
| P2-6f | Một dòng hỏng (`options: 42`) + một poll tốt + một mục thường: poll tốt và mục thường vẫn hiện, todo vẫn chạy | PASS |

## Gate bắt buộc

- `node --check static/zalo/app.js`: PASS (cú pháp đúng).
- `node --test tests/ralo_p2_webui_test.cjs`: **16/16 PASS** (12 cũ + 4 mới, 0 fail).
- Toàn bộ test Node (`node --test tests/*_test.cjs tests/*.test.cjs`): **471 test, 425 pass, 46 fail**.
  - Đối chiếu baseline ở commit nền `e26bdee09` (stash thay đổi rồi chạy lại): **467 test, 421 pass, 46 fail** — đúng 46 lỗi có sẵn, cùng số lượng; các lỗi này ở khu vực không liên quan (thiếu `google-chrome`, emoji, wallpaper, call/mic/cam, ...). Thay đổi này không gây thêm lỗi nào (+4 test mới, +4 pass).
- Không build Rust (phiếu chỉ đổi JS + test Node; không đụng `src/`, `Cargo.toml`, `static/zalo/index.html`, `static/zalo/app.css`).
- Không có cảnh báo git hooks khi commit/đẩy.

## Tự duyệt

- Đã tự review toàn bộ diff (2 tệp, +134/−3 dòng): chỉ chạm `pollCardModel` (qua hàm chuẩn hoá mới), `p2LoadBoard` (try/catch từng dòng), export test hook, và test mới. Không đổi hành vi với options mảng object (test P2-6 cũ vẫn đậu nguyên). Không có bí mật, đường dẫn tuyệt đối hay dữ liệu người dùng trong code/test/báo cáo.
- **review_pass=true.**

## Còn tạm giữ / cần kiểm sống (cho GM)

1. Hình dạng thật của `options` trong `get_list_board` trên nhóm thử có poll — vẫn chưa đọc được từ máy này; cần kiểm sống để biết trong 3 dạng (CSV / mảng chuỗi / mảng object) dạng nào là thật, và `num_vote`/`votes` có khớp không.
2. Vote bằng id vị trí (`"0"`, `"1"`) khi options là CSV/mảng chuỗi — cần kiểm sống xem máy chủ có chấp nhận không; nếu không thì làm tiếp hướng `get_poll_detail` như mục "Lưu ý" ở trên.
3. Nhờ GM giao benbap115 soát phiếu này theo tin giao.
