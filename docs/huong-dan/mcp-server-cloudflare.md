# Tạo MCP server trên Cloudflare (miễn phí)

Dựng một **MCP server** (nơi chứa công cụ cho AI gọi) chạy trên Cloudflare Workers,
**miễn phí** (100.000 request/ngày). AI của Ralo (hoặc Claude Desktop, hay client MCP
bất kỳ) nối tới đây để **tự gọi công cụ** trả lời: thời tiết, âm lịch, ngày giờ, đọc web, tin tức.

Mã nguồn đầy đủ trong kho: **[`vi-du/mcp-server/`](vi-du/mcp-server/)**.

---

## MCP là gì (ngắn gọn)
**MCP (Model Context Protocol)** = chuẩn để AI gọi "công cụ" ở máy chủ ngoài. AI hỏi
server `có công cụ gì?` (`tools/list`), rồi `gọi công cụ X với tham số…` (`tools/call`),
lấy kết quả về để trả lời. Server này nói **JSON-RPC 2.0 qua HTTP POST** (Streamable HTTP),
**không cần SDK nặng** — chỉ là Worker nhận/trả JSON.

## Công cụ sẵn có (đều KEYLESS — không cần khoá API)
| Công cụ | Việc |
|---|---|
| `thoi_tiet(dia_diem)` | Thời tiết hiện tại + dự báo 2 ngày (Open-Meteo). |
| `am_lich(ngay?)` | Đổi dương → âm lịch VN + can chi (thuật toán Hồ Ngọc Đức). |
| `ngay_gio()` | Ngày giờ hiện tại giờ Việt Nam. |
| `doc_web(url)` | Tải URL, trả nội dung văn bản (bỏ HTML). |
| `tin_tuc(tu_khoa?, so_luong?)` | Tin mới (VnExpress RSS, dự phòng Google News). |

---

## Giao thức (3 method cần có)
Worker xử lý 3 method JSON-RPC (xem `src/index.ts` hàm `handleRpc`):
- `initialize` → trả `protocolVersion`, `capabilities.tools`, `serverInfo`.
- `tools/list` → trả `{tools:[{name,description,inputSchema}]}`.
- `tools/call` với `params:{name,arguments}` → chạy công cụ, trả `{content:[{type:"text",text}]}`.

Mẫu gọi:
```bash
curl -s $URL -X POST -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'
curl -s $URL -X POST -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"thoi_tiet","arguments":{"dia_diem":"Hà Nội"}}}'
```

---

## Deploy (trên máy có Node)
```bash
cd docs/huong-dan/vi-du/mcp-server
npm install
npx wrangler login        # đăng nhập Cloudflare (free)
npx wrangler deploy        # ra URL https://ralo-mcp.<tên>.workers.dev
```

### (Tuỳ chọn) đặt khoá bảo vệ
```bash
npx wrangler secret put MCP_TOKEN
```
Có khoá thì client phải gửi `Authorization: Bearer <khoá>`.

---

## Nối vào Ralo (chế độ "Tự trả lời" dùng công cụ)
1. Ralo → Cài đặt → **Tự trả lời** → mục **MCP server** → **Thêm**:
   - URL: `https://ralo-mcp.<tên>.workers.dev`
   - Khoá: `MCP_TOKEN` nếu đã đặt (không thì để trống).
2. Ở nhóm/người muốn dùng (vd Nguyễn Thử), trong mục **Chế độ nguồn** tích **Công cụ (MCP)** (có thể giữ hoặc bỏ **Kho dữ liệu (KB nối đất)**) + chọn MCP server này.
3. Khi người đó nhắn "thời tiết Hà Nội?" → AI tự gọi `thoi_tiet` → trả lời.

> Cần nguồn AI hỗ trợ **tool-calling** (vd glm-5.3, llama của Workers AI — xem
> [worker-ai-free.md](worker-ai-free.md)).

## Nối vào MCP client khác (Claude Desktop, v.v.)
Khai một remote MCP server trỏ URL Worker (transport `streamable_http`), khoá nếu có.

---

## Thêm công cụ của riêng bạn
Trong `src/index.ts`:
1. Thêm mô tả vào mảng **`TOOLS`** (`name`, `description`, `inputSchema` kiểu JSON Schema).
2. Thêm nhánh xử lý trong hàm **`callTool`**: đọc `args`, làm việc, trả `text("...")` (hoặc `err("...")`).
3. `npx wrangler deploy` lại.

Ví dụ khung một công cụ mới:
```ts
// trong TOOLS:
{ name: "ty_gia", description: "Tỷ giá ngoại tệ", inputSchema: { type:"object",
  properties:{ ma:{type:"string"} }, required:["ma"] } }
// trong callTool:
if (name === "ty_gia") {
  const d = await fetchJson("https://.../rates?base=" + encodeURIComponent(args.ma));
  return text("Tỷ giá " + args.ma + ": " + JSON.stringify(d.rates));
}
```

---

## Giới hạn & lưu ý
- Free **100.000 request/ngày**, stateless (không cần Durable Object).
- Công cụ gọi API ngoài: chọn nguồn **miễn phí/keyless** khi được (Open-Meteo, RSS…);
  nguồn cần khoá thì đặt qua `wrangler secret` và đọc từ `env`.
- Một số site (vd Google News) có thể chặn IP Worker → dùng nguồn thay thế (đã làm với tin tức).
