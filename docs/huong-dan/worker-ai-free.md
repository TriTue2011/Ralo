# Tạo Worker dùng AI miễn phí của Cloudflare (Workers AI)

Dựng một Cloudflare Worker biến **Workers AI** thành endpoint **OpenAI-tương-thích**
để cắm vào Ralo / Home Assistant / bất kỳ client OpenAI nào — **chat + streaming +
tool-calling + tạo ảnh**, **miễn phí**, không cần khoá API nhà cung cấp ngoài.

Mã nguồn đầy đủ nằm ngay trong kho: **[`vi-du/ai-proxy/`](vi-du/ai-proxy/)**.

---

## Workers AI free là gì
- Chạy model AI ngay trên edge Cloudflare, **free ~10.000 "neuron"/ngày**.
- Model chat hỗ trợ **tool-calling**: `@cf/meta/llama-3.3-70b-instruct-fp8-fast`,
  `@cf/zai-org/glm-4.7-flash`, `@cf/google/gemma-4-26b-a4b-it`,
  `@cf/mistralai/mistral-small-3.1-24b-instruct`.
- Tạo ảnh: `@cf/black-forest-labs/flux-1-schnell`.

## Worker làm gì
Phơi các endpoint chuẩn OpenAI:
- `POST /v1/chat/completions` — chat, có `stream:true` (SSE) và `tools` (tool-calling).
- `POST /v1/images/generations` — tạo ảnh (trả `b64_json`).
- `GET /v1/models` — liệt kê model.

---

## Hai điểm QUAN TRỌNG (dễ sai)
1. **Dùng AI binding `env.AI`, KHÔNG gọi REST API bằng token.** Gọi REST sai token =
   lỗi `Authentication error (code 10000)`. Binding tự xác thực — không cần token trong mã.
   Khai trong `wrangler.jsonc`:
   ```jsonc
   "ai": { "binding": "AI" }
   ```
2. **`stream:true` phải trả SSE** (`data: {...chat.completion.chunk...}\n\n` … `data: [DONE]`).
   Trả JSON thường khi client yêu cầu stream = client (vd Home Assistant) **hỏng**.

(Cả hai đã xử lý sẵn trong `vi-du/ai-proxy/src/index.ts`.)

---

## Deploy (trên máy có Node)
```bash
cd docs/huong-dan/vi-du/ai-proxy
npm install
npx wrangler login        # mở trình duyệt, đăng nhập Cloudflare (free)
npx wrangler deploy        # in ra URL https://ai-proxy.<tên>.workers.dev
```

Thử nhanh:
```bash
U=https://ai-proxy.<tên>.workers.dev
curl -s $U/v1/chat/completions -X POST -H 'Content-Type: application/json' \
  -d '{"model":"llama","messages":[{"role":"user","content":"2+2=?"}]}'
# tạo ảnh:
curl -s $U/v1/images/generations -X POST -H 'Content-Type: application/json' \
  -d '{"prompt":"a cat"}'
```

---

## Dùng làm nguồn AI

Worker là endpoint OpenAI chuẩn, nên chỗ nào nhập được **Base URL + API key + Model**
là cắm được. Ba thông số:
- **Base URL:** `https://ai-proxy.<tên>.workers.dev/v1`
- **API key:** chuỗi `PROXY_TOKEN` nếu bạn đặt khoá; **không đặt thì điền gì cũng được** (vd `sk-free`).
- **Model:** `llama` (hoặc `glm`, `gemma`, `mistral`; để trống → mặc định llama-3.3-70b).

### A. Nối vào LLM dạng OpenAI (Home Assistant)

Dùng với tích hợp hội thoại OpenAI-tương-thích của HA (vd *OpenAI Conversation* /
*Extended OpenAI Conversation* / tích hợp LLM nhận Base URL):

1. **Cài đặt → Thiết bị & Dịch vụ → Thêm tích hợp** → chọn tích hợp OpenAI(-compatible).
2. **API Key:** điền `PROXY_TOKEN` (hoặc `sk-free` nếu Worker không đặt khoá).
3. **Base URL / API base:** `https://ai-proxy.<tên>.workers.dev/v1`
   *(quan trọng: có `/v1` ở cuối, không thêm `/chat/completions`).*
4. **Model:** `llama`.
5. Lưu. Nếu tích hợp có ô "recommended/model list" mà không thấy model, gõ tay `llama`.
6. Gán tích hợp này làm **Conversation agent** (Cài đặt → Voice assistants) để trợ lý HA dùng nó.

> Nếu HA báo lỗi khi bật: thường do (a) thiếu `/v1`, hoặc (b) client dùng streaming —
> Worker này đã trả SSE nên OK; nếu vẫn lỗi, kiểm Base URL và thử model khác.

### B. Nối vào Zalo (Ralo)

1. Mở Ralo → **Cài đặt → AI** (hoặc menu Chức năng → **AI Assistant**).
2. Mục **Nguồn AI → Thêm nguồn** (loại **OpenAI-tương-thích / Custom**):
   - **Base URL:** `https://ai-proxy.<tên>.workers.dev/v1`
   - **Khoá:** `PROXY_TOKEN` (hoặc `sk-free` nếu không đặt khoá)
   - **Model:** `llama`
3. **Lưu** → bấm **Kiểm tra kết nối** (phải báo thành công + liệt kê model).
4. Dùng nguồn này cho **AI Assistant** hoặc **Tự trả lời** (chế độ công cụ qua MCP).

> Ralo chỉ nhận nguồn **OpenAI-tương-thích** và cần model hỗ trợ `tool_calls` nếu dùng
> chế độ công cụ — `llama`/`glm` của Workers AI đều hỗ trợ.

### C. Client OpenAI bất kỳ
Trỏ Base URL vào Worker + đặt model là `llama`. Hợp với Open WebUI, LobeChat, code gọi SDK OpenAI…

---

## (Tuỳ chọn) đặt khoá bảo vệ
Mặc định Worker công khai (ai có URL đều gọi). Thêm khoá:
```bash
npx wrangler secret put PROXY_TOKEN   # nhập chuỗi bí mật
```
Khi có khoá, client phải gửi header `Authorization: Bearer <khoá>`.

---

## Giới hạn & lưu ý
- Free **~10.000 neuron/ngày** (mỗi câu trả lời tốn vài neuron). Quá thì tạm hết đến hôm sau.
- Chất lượng model Workers AI tốt cho tác vụ thường; việc nặng có thể cần model mạnh hơn.
- Model/giá có thể đổi — xem `developers.cloudflare.com/workers-ai`.
