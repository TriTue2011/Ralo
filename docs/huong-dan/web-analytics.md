# Cloudflare Web Analytics (miễn phí, không cookie)

Thống kê lượt truy cập một trang web: số khách, trang xem nhiều, nguồn truy cập, thiết bị…
**Miễn phí, riêng tư (không cookie, không theo dõi cá nhân).**

> **Hợp với Ralo không?** Ít. Ralo là app riêng tư của bạn/nhóm, không phải web công khai
> cần đếm khách. Dùng Web Analytics khi bạn có **trang web/landing page công khai**
> (giới thiệu, bán hàng…). Với Ralo riêng tư thì bỏ qua.

## Cách bật (2 kiểu)

### Kiểu 1 — Tự động (nếu tên miền đã proxy qua Cloudflare)
1. Dashboard → **Analytics & Logs** → **Web Analytics**.
2. **Add a site** → chọn tên miền đang trỏ Cloudflare → bật.
3. Dữ liệu tự thu, không cần sửa code. (Chỉ áp cho lưu lượng đi qua Cloudflare proxy.)

### Kiểu 2 — Bằng snippet (trang bất kỳ)
1. **Analytics & Logs** → **Web Analytics** → **Add a site** → chọn **"Manual / JS snippet"**.
2. Nó cho một đoạn như:
   ```html
   <script defer src="https://static.cloudflareinsights.com/beacon.min.js"
     data-cf-beacon='{"token":"<TOKEN_CỦA_BẠN>"}'></script>
   ```
3. Dán vào trước `</body>` của mọi trang HTML cần đếm.
4. Xem báo cáo trong dashboard sau vài phút.

## Lưu ý
- Chỉ thống kê **web** (trang HTML), không đo app/mobile.
- Miễn phí, không giới hạn lượt xem đáng kể cho nhu cầu cá nhân.
- Muốn thống kê Ralo thật sự thì phải nhúng snippet vào trang Ralo (một sửa đổi mã) —
  thường **không cần** cho app riêng tư.
