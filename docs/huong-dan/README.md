# Hướng dẫn Ralo

Hướng dẫn chi tiết từng tính năng. Mỗi tính năng một tệp riêng.

| Tính năng | Tệp | Tóm tắt |
|---|---|---|
| Cloudflare Tunnel | [tunnel-cloudflare.md](tunnel-cloudflare.md) | Đưa Ralo ra internet qua tên miền, miễn phí, không mở cổng; có cả bản tích hợp trong Ralo và add-on. |
| Worker AI free (Workers AI) | [worker-ai-free.md](worker-ai-free.md) | Dựng Worker dùng AI miễn phí của Cloudflare (chat+tools+stream+ảnh), nối vào LLM OpenAI/HA và Zalo. Mã ở [vi-du/ai-proxy/](vi-du/ai-proxy/). |
| MCP server trên Cloudflare | [mcp-server-cloudflare.md](mcp-server-cloudflare.md) | Dựng MCP server (thời tiết/âm lịch/ngày/web/tin) miễn phí; nối vào Ralo tự-trả-lời và MCP client; cách thêm công cụ. Mã ở [vi-du/mcp-server/](vi-du/mcp-server/). |
| Web Analytics | [web-analytics.md](web-analytics.md) | Thống kê truy cập web miễn phí (không cookie). *Ít hợp Ralo — dùng cho web công khai.* |
| Realtime TURN/SFU | [cloudflare-realtime-turn.md](cloudflare-realtime-turn.md) | TURN/SFU cho WebRTC. *Không áp cho gọi Ralo (Ralo dùng relay Zalo, không WebRTC).* |

> Các tính năng đang làm sẽ bổ sung tệp hướng dẫn tại đây: tự-trả-lời AI qua MCP,
> tên miền công khai, Turnstile, nguồn AI (Workers AI/ai-proxy), MCP server…
