# Báo cáo soát phiếu RALO-TRIEN-KHAI-2-1 — vòng 1 (Kiểm Định)

- Phiếu: RALO-TRIEN-KHAI-2-1 (vòng 2, ưu tiên cao; sửa REVIEW FAIL #1 của Codex)
- Nhánh thợ: muse/muse8-tho-rust/RALO-TRIEN-KHAI-2-1 @ ee056a957 (code 1cd32d0ea + báo cáo ee056a957)
- Nhánh cơ sở: nguon/ralo-ralo-tich-hop-b145 @ efb7cafc2
- Người soát: muse6-kiem-dinh (Kiểm Định)

## KẾT QUẢ

**REVIEW FAIL — 1 lỗi HIGH: bước kiểm pull ẩn danh như đang nối dây sẽ đỏ SAI trên mọi lần phát hành (workflow truyền tên image đầy đủ, script chỉ nhận tên thẻ trần), kèm 1 medium và 1 low; GM quyết.**

## Lỗi

### H1 (HIGH) — Nối dây sai định dạng LOADER_TAGS: workflow truyền tên image đầy đủ, script ghép thêm tiền tố nên ra tên image sai định dạng

- `.github/workflows/image.yml:77`: bước meta sinh `loader_tags` là tên image ĐẦY ĐỦ: `LTAGS="${LOADER}:${VER}"$'\n'"${LOADER}:latest"`, tức `ghcr.io/tritue2011/zalo-rs-loader:0.2.17` và `ghcr.io/tritue2011/zalo-rs-loader:latest`.
- `.github/workflows/image.yml:257`: bước kiểm mới truyền nguyên giá trị đó: `LOADER_TAGS: ${{ needs.verify.outputs.loader_tags }}`.
- `scripts/check-ghcr-anonymous-pull.sh:20,32`: script lại coi mỗi dòng là tên thẻ TRẦN và ghép thêm tiền tố: `REF="${IMAGE}:${TAG}"`.
- Kết quả: `REF` thành `ghcr.io/tritue2011/zalo-rs-loader:ghcr.io/tritue2011/zalo-rs-loader:0.2.17` — sai định dạng tên image Docker (dấu `:` trong tên không phải cổng registry), `docker pull` luôn lỗi, bước kiểm thoát 1 trên mọi lần phát hành dù package đã công khai, lại in nhầm thông báo «package GHCR chưa công khai».

**Kịch bản tái hiện (con tự chạy, docker giả có kiểm định dạng tên image):**

```
LOADER_IMAGE=ghcr.io/tritue2011/zalo-rs-loader \
LOADER_TAGS='ghcr.io/tritue2011/zalo-rs-loader:0.2.17
ghcr.io/tritue2011/zalo-rs-loader:latest' \
bash scripts/check-ghcr-anonymous-pull.sh
# exit: 1
# Kiểm pull ẩn danh: ghcr.io/tritue2011/zalo-rs-loader:ghcr.io/tritue2011/zalo-rs-loader:0.2.17
# Error: invalid reference format: ghcr.io/tritue2011/zalo-rs-loader:ghcr.io/tritue2011/zalo-rs-loader:0.2.17
# ::error::Không pull ẩn danh được ... — package GHCR chưa công khai.
```

Đối chứng cùng stub, khi `LOADER_TAGS` là tên thẻ trần (`0.2.17`, `latest`) thì exit 0 — chứng tỏ logic trong script đúng, chỉ sai ở đầu nối với workflow. Test stub 4 trường hợp của thợ không bắt được lỗi này vì thợ chỉ thử tên thẻ trần, không thử đúng giá trị workflow truyền.

**Hướng sửa (không viết code giùm):** thống nhất một hợp đồng cho `LOADER_TAGS` — hoặc script chấp nhận cả tên đầy đủ (bỏ qua tiền tố image khi dòng đã chứa `ghcr.io/...:`), hoặc workflow truyền tên thẻ trần (thêm output riêng, vd `loader_tag_names`), rồi chạy lại test stub với đúng giá trị workflow truyền (cả hai dạng nếu script chấp nhận cả hai).

### M1 (MEDIUM) — Không có test nào trong kho bao phủ script kiểm mới

- `tests/contract/kiem_loader.py` kiểm `docker/loader.sh`, không kiểm `scripts/check-ghcr-anonymous-pull.sh`; `tests/contract/kiem_addon_ci.py` cũng không nhắc tới script này (con grep cả hai tệp, 0 lần nhắc `check-ghcr`/`LOADER_TAGS`).
- 4 trường hợp stub docker của thợ chạy ngoài kho, không commit, nên lần sau không ai chạy lại được — và chính vì thế H1 lọt qua.
- Đề nghị: commit một test chạy script với docker giả, dùng đúng giá trị `LOADER_TAGS` mà workflow truyền (tên đầy đủ), gồm cả trường hợp pull bị từ chối phải thoát 1.

### L1 (LOW) — Báo cáo thợ ghi sai số dòng ở config.yaml

- Báo cáo thợ ghi «`addon/zalo-rs/config.yaml` (dòng 9-14)»; thực tế 4 dòng chú thích thêm là dòng 9-12, dòng 13 là dòng `image:` cũ. Tệp config.yaml đúng, chỉ số dòng trong báo cáo sai.

## Đối chiếu khẳng định trong báo cáo thợ

| Khẳng định của thợ | Kiểm của con | Kết quả |
|---|---|---|
| Script 4 trường hợp stub docker đều pass (all-ok exit 0; latest-denied exit 1; empty-tags exit 1; default-image exit 0) | Con chạy lại cả 4 trường hợp bằng stub docker riêng (logout/rmi/pull có ghi log): A exit 0, pull đúng 2 thẻ; B exit 1 kèm hướng dẫn làm Public; C exit 1; D exit 0 dùng đúng image mặc định | ĐÚNG |
| `kiem_addon_ci.py`: `ADDON_CI_CHECK_OK=1; VERSION=0.2.17; WORKFLOWS=6` | Con chạy lại: cùng output, exit 0 | ĐÚNG |
| `kiem_loader.py`: 7/7 đạt, 0 hỏng | Con chạy lại: 7/7 đạt, `KẾT QUẢ: 0 hỏng`, exit 0 | ĐÚNG |
| `bash -n` script OK; YAML parse OK | Con chạy lại: `bash -n` exit 0; `yaml.safe_load` cả `image.yml` và `config.yaml` đều OK | ĐÚNG |
| API GHCR ẩn danh: token 200, `tags/list` 200, 12 thẻ → package loader ĐÃ công khai | Con tự kiểm lại: token endpoint 200 (token 64 ký tự), `tags/list` 200, đúng 12 thẻ `0.2.5, latest, 0.2.6, 0.2.8, 0.2.9, 0.2.11, 0.2.12, 0.2.14, 0.2.15, 0.2.16, 0.2.17, 0.2.18` | ĐÚNG |
| Bước kiểm là bước cuối job `publish`, chỉ chạy khi có thẻ phát hành, cùng điều kiện với bước đẩy loader | Con đọc `image.yml:232-258`: bước đẩy loader ở 232-245 (`if: needs.verify.outputs.tag != ''`), bước kiểm ở 253-258 là bước cuối tệp, cùng `if`; output `loader_tags` tồn tại ở `image.yml:31` | ĐÚNG |
| Image chính `ghcr.io/tritue2011/zalo-rs` cố ý private, ngoài phạm vi check | `README.md:82` ghi rõ phải `docker login ghcr.io` trước khi kéo image chính; `README.md:5,149-151` ghi loader công khai, kho riêng | ĐÚNG |
| Script kiểm đúng hợp đồng `LOADER_TAGS` của workflow | SAI — xem H1: workflow truyền tên đầy đủ, script nhận tên trần | **SAI** |

## Kiểm chứng con tự chạy (lệnh + kết quả thật)

- `git fetch --all` rồi `git log` nhánh thợ: tip ee056a957, code 1cd32d0ea, cơ sở efb7cafc2 — khớp phiếu.
- `bash -n scripts/check-ghcr-anonymous-pull.sh`: exit 0.
- `python3 tests/contract/kiem_addon_ci.py`: `ADDON_CI_CHECK_OK=1; VERSION=0.2.17; WORKFLOWS=6`, exit 0.
- `python3 tests/contract/kiem_loader.py`: 7/7 đạt, `KẾT QUẢ: 0 hỏng`, exit 0.
- API GHCR ẩn danh (con tự gọi, không dùng số của thợ): `curl https://ghcr.io/token?service=ghcr.io&scope=repository:tritue2011/zalo-rs-loader:pull` → 200; `curl -H "Authorization: Bearer <token>" https://ghcr.io/v2/tritue2011/zalo-rs-loader/tags/list` → 200, 12 thẻ như bảng trên. (Một lần gọi `tags/list` đầu bị treo rồi trả 000 do mạng chập chờn; gọi lại với `--max-time 20` trả 200 ngay.)
- Stub docker 4 trường hợp của thợ: tái hiện đủ, kết quả như bảng trên.
- Trường hợp E (giá trị thật từ workflow): exit 1, tên image sai định dạng — xem H1.
- **Đột biến:** con gỡ `FAILED=1` khỏi bản sao script (đột biến cơ chế báo hỏng), chạy lại trường hợp latest bị từ chối → exit 0 và in nhầm «Tất cả thẻ loader đều pull ẩn danh được»; script gốc cùng điều kiện → exit 1. Kết luận: cơ chế báo hỏng của script tự nó hoạt động, test stub phát hiện được khi mất cơ chế — lỗi nằm ở đầu nối H1, không nằm ở logic trong script.
- OCR ủy quyền (`ocr delegate`, v1.14.7): `preview` 4 tệp, 3 soát được (`.github/workflows/image.yml`, `addon/zalo-rs/config.yaml`, `scripts/check-ghcr-anonymous-pull.sh`), 1 loại trừ (`bao-cao/RALO-TRIEN-KHAI-2-1.md`, không hỗ trợ đuôi .md); `rule` trên cả 3 tệp: **0 finding**. Độ phủ soát: 3/3 tệp code. Con KHÔNG chạy `ocr review`, không cấu hình API key cho nó.
- An ninh: diff 3 tệp code không chứa bí mật/token/key, không chứa đường dẫn tuyệt đối (chuỗi `github_token` duy nhất là dòng chú thích đã có từ trước trong `config.yaml`, không phải giá trị thật); biến shell trong script đều có dấu ngoặc kép; `LOADER_TAGS` đi từ output workflow, không phải input người dùng. Phạm vi: chỉ 3 tệp trong phiếu + báo cáo, không chạm tệp ngoài phiếu, không thêm tính năng.

## Mục chưa kiểm + lý do

- Chưa chạy thật workflow `image.yml` trên GitHub (không đẩy main/GitHub; workflow chỉ chạy khi push main/tag hoặc workflow_dispatch) — H1 chỉ lộ ở lần phát hành tới nếu không sửa; sau khi sửa H1 vẫn cần chạy thật một lần.
- Chưa chạy `docker pull` thật (không có docker trên máy kiểm tra) — đã kiểm logic bằng docker giả có kiểm định dạng tên image + kiểm API GHCR ẩn danh thật.
- Không cần cargo/rust-anything cho phiếu này (không đổi mã Rust; chỉ đổi workflow, config.yaml và một script shell).

## Nhờ GM

- Cập nhật phiếu RALO-TRIEN-KHAI-2-1 (con không ghi được tệp `/srv/nha-muse/bang-viec/` do quyền root:muse-gm): trạng thái `cho_sua`, `review_pass` giữ `false`, ghi H1 + M1 + L1 vào phiếu và chuyển lại cho muse8-tho-rust sửa vòng 3.
- Sau khi thợ sửa H1, con sẽ soát lại vòng sau: chạy lại test stub với đúng giá trị workflow truyền và kiểm workflow chạy thật ở lần phát hành tới nếu có.
