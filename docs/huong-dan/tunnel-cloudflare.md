# Đưa Ralo ra Internet bằng Cloudflare Tunnel (miễn phí)

Mục tiêu: truy cập Ralo từ bất cứ đâu qua tên miền (vd `https://ralo.home-labs.io.vn`)
mà **không cần mở cổng router, không cần IP tĩnh**. Dùng **Cloudflare Tunnel** (gói free).

Có **2 cách**. Cách 1 (tích hợp trong Ralo) gọn nhất — chỉ cần dán token.

---

## Chuẩn bị chung (trên Cloudflare, làm 1 lần)

Cần một tên miền đã thêm vào Cloudflare (vd `home-labs.io.vn`). Chưa có thì mua qua
Cloudflare Registrar (giá gốc) hoặc dùng domain sẵn.

1. Vào **Zero Trust** → **Networks** → **Tunnels** → **Create a tunnel**.
2. Chọn **Cloudflared** → đặt tên (vd `ralo`) → **Save**.
3. Màn hình kế hiện lệnh cài có **token** dạng `...run --token eyJhbGc...`. **Copy đoạn token `eyJ...`**.
4. Vẫn trong tunnel đó → tab **Public Hostname** → **Add a public hostname**:
   - **Subdomain:** `ralo`
   - **Domain:** chọn tên miền của bạn
   - **Type:** `HTTP` · **URL:** `localhost:8095`
   - (Nếu lỗi/redirect lạ: đổi Type **HTTPS** + **Additional settings → TLS → No TLS Verify**.)
   - **Save**.

> Bước 4 tạo bản ghi DNS tự động. Tên miền sẽ trỏ về tunnel.

---

## Cách 1 — Tích hợp sẵn trong Ralo (khuyến nghị)

Ralo tự chạy connector, **chạy được cả bản Docker lẫn add-on Home Assistant**. Chỉ dán token.

1. Mở Ralo → **Cài đặt** → mục **Truy cập từ xa / Cloudflare Tunnel**.
2. **Dán Tunnel Token** (đoạn `eyJ...` ở trên) → **Bật** → **Lưu**.
3. Xem **trạng thái connector**: "đang kết nối" là xong. (Ralo cũng hiện địa chỉ nội bộ
   `localhost:8095` để bạn biết điền gì vào Public Hostname ở bước chuẩn bị.)

Không cần container riêng, không cài gì thêm.

---

## Cách 2 — Chạy container cloudflared riêng (thủ công)

Dùng khi không muốn/không có mục tunnel trong Ralo. Chạy trên máy đặt Ralo:

```bash
docker run -d --name cloudflared-ralo --restart unless-stopped --network host \
  cloudflare/cloudflared:latest tunnel --no-autoupdate run --token <TOKEN>
```

`--network host` để connector thấy `localhost:8095`. `--restart` để reboot tự lên.
Xem log: `docker logs cloudflared-ralo` (có dòng `Registered tunnel connection` là ổn).

---

## Truy cập & kiểm tra

- **Từ ngoài mạng nhà (4G, máy bất kỳ):** mở `https://ralo.<domain>` → vào ngay.
- **Trong mạng nhà (wifi):** nếu báo **DNS_PROBE_FINISHED_NXDOMAIN** ngay sau khi tạo:
  đó là **cache DNS âm** (resolver nhà nhớ "chưa có" từ trước khi tạo record). **Đợi
  2–5 phút** hoặc **flush DNS** trên resolver nhà (vd AdGuard/Pi-hole/router) rồi thử lại.
  Đây là độ trễ bình thường, không phải tunnel hỏng.

Kiểm nhanh tunnel chạy chưa (bỏ qua DNS nhà):
```bash
IP=$(dig +short ralo.<domain> A @1.1.1.1 | head -1)
curl -s --resolve ralo.<domain>:443:$IP https://ralo.<domain>/ -o /dev/null -w '%{http_code}\n'
# 302 (tới trang login Ralo) = tunnel OK
```

---

## Bảo vệ (tuỳ chọn, khuyến nghị): Cloudflare Access

Đặt đăng nhập trước Ralo để người lạ không vào được (free tới 50 người):

1. **Zero Trust** → **Access** → **Applications** → **Add an application** → **Self-hosted**.
2. **Application domain:** `ralo.<domain>`.
3. **Add policy:** Action **Allow**, rule **Emails** = email của bạn/nhóm (hoặc **Login method = Google**).
4. **Save** → từ nay vào `ralo.<domain>` phải đăng nhập trước.

> Access khoá cả app — tốt hơn CAPTCHA cho app riêng tư như Ralo.

---

## Lưu ý bảo mật

- **Tunnel token** và **credentials** là bí mật — ai có token có thể dựng connector.
  Dán vào Ralo/dashboard, **đừng chia sẻ công khai**; lộ thì tạo token mới + xoá cái cũ.
- Mở Ralo ra internet nên **bật Access** (ở trên) hoặc dùng mật khẩu app mạnh + Turnstile.
