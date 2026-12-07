// ai-proxy — OpenAI-tương-thích đứng trước Cloudflare Workers AI, dùng AI binding (không cần token REST → hết lỗi 10000).
// /v1/chat/completions (có tool-calling), /v1/models, /v1/images/generations. Deploy: wrangler deploy.

interface Env {
  AI: any; // Workers AI binding
  PROXY_TOKEN?: string; // tuỳ chọn: nếu đặt, client phải gửi Authorization: Bearer <PROXY_TOKEN>
}

// Model Workers AI hỗ trợ function-calling (chat) + ảnh.
const CHAT_MODELS = [
  "@cf/meta/llama-3.3-70b-instruct-fp8-fast",
  "@cf/zai-org/glm-4.7-flash",
  "@cf/google/gemma-4-26b-a4b-it",
  "@cf/mistralai/mistral-small-3.1-24b-instruct",
];
const DEFAULT_CHAT = CHAT_MODELS[0];
const IMAGE_MODEL = "@cf/black-forest-labs/flux-1-schnell";

const CORS = {
  "Access-Control-Allow-Origin": "*",
  "Access-Control-Allow-Methods": "POST, GET, OPTIONS",
  "Access-Control-Allow-Headers": "Content-Type, Authorization",
};
const json = (o: any, status = 200) => new Response(JSON.stringify(o), { status, headers: { ...CORS, "Content-Type": "application/json" } });

function normalizeModel(m: string | undefined): string {
  if (!m) return DEFAULT_CHAT;
  if (m.startsWith("@cf/")) return m;
  // map tên OpenAI-ish → Workers AI
  const lm = m.toLowerCase();
  if (lm.includes("llama")) return "@cf/meta/llama-3.3-70b-instruct-fp8-fast";
  if (lm.includes("glm")) return "@cf/zai-org/glm-4.7-flash";
  if (lm.includes("gemma")) return "@cf/google/gemma-4-26b-a4b-it";
  if (lm.includes("mistral")) return "@cf/mistralai/mistral-small-3.1-24b-instruct";
  return DEFAULT_CHAT;
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    if (request.method === "OPTIONS") return new Response(null, { headers: CORS });

    if (request.method === "GET" && url.pathname === "/") {
      return new Response("Cloudflare AI Proxy (Workers AI, chat+tools+image) đang hoạt động!", { headers: { ...CORS, "Content-Type": "text/plain" } });
    }

    if (env.PROXY_TOKEN) {
      const auth = request.headers.get("Authorization") || "";
      if (auth !== "Bearer " + env.PROXY_TOKEN) return json({ error: { message: "Unauthorized", type: "auth" } }, 401);
    }

    if (url.pathname === "/v1/models") {
      return json({ object: "list", data: [...CHAT_MODELS, IMAGE_MODEL].map((id) => ({ id, object: "model", owned_by: "cloudflare" })) });
    }

    if (url.pathname === "/v1/chat/completions" && request.method === "POST") {
      let body: any;
      try { body = await request.json(); } catch { return json({ error: { message: "Bad JSON" } }, 400); }
      const model = normalizeModel(body.model);
      const input: any = { messages: body.messages || [] };
      if (Array.isArray(body.tools) && body.tools.length) input.tools = body.tools;
      if (body.max_tokens) input.max_tokens = body.max_tokens;
      if (typeof body.temperature === "number") input.temperature = body.temperature;
      try {
        const out = await env.AI.run(model, input);
        // Workers AI chat trả { response, tool_calls? }. Map sang OpenAI.
        const toolCalls = Array.isArray(out?.tool_calls) && out.tool_calls.length
          ? out.tool_calls.map((tc: any, i: number) => ({
              id: tc.id || `call_${i}_${Date.now()}`,
              type: "function",
              function: { name: tc.name, arguments: typeof tc.arguments === "string" ? tc.arguments : JSON.stringify(tc.arguments || {}) },
            }))
          : undefined;
        const id = "chatcmpl-" + Date.now();
        const created = Math.floor(Date.now() / 1000);
        const finish = toolCalls ? "tool_calls" : "stop";
        const contentOut = out?.response ?? (toolCalls ? null : "");
        if (body.stream) {
          // SSE kiểu OpenAI (chat.completion.chunk) — client streaming (vd HA) cần định dạng này.
          const delta: any = { role: "assistant", content: contentOut };
          if (toolCalls) delta.tool_calls = toolCalls;
          const c1 = { id, object: "chat.completion.chunk", created, model, choices: [{ index: 0, delta, finish_reason: null }] };
          const c2 = { id, object: "chat.completion.chunk", created, model, choices: [{ index: 0, delta: {}, finish_reason: finish }] };
          const sse = `data: ${JSON.stringify(c1)}\n\ndata: ${JSON.stringify(c2)}\n\ndata: [DONE]\n\n`;
          return new Response(sse, { headers: { ...CORS, "Content-Type": "text/event-stream", "Cache-Control": "no-cache" } });
        }
        const message: any = { role: "assistant", content: contentOut };
        if (toolCalls) message.tool_calls = toolCalls;
        return json({
          id, object: "chat.completion", created, model,
          choices: [{ index: 0, message, finish_reason: finish }],
          usage: out?.usage || { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
        });
      } catch (e: any) {
        return json({ error: { message: "Workers AI lỗi: " + (e?.message || String(e)).slice(0, 300), type: "ai_error" } }, 500);
      }
    }

    if (url.pathname === "/v1/images/generations" && request.method === "POST") {
      let body: any;
      try { body = await request.json(); } catch { return json({ error: { message: "Bad JSON" } }, 400); }
      const prompt = String(body.prompt || "").trim();
      if (!prompt) return json({ error: { message: "Thiếu prompt" } }, 400);
      try {
        const out = await env.AI.run(IMAGE_MODEL, { prompt, steps: Math.min(Number(body.steps) || 4, 8) });
        // flux-schnell trả { image: base64 }
        const b64 = out?.image || out;
        return json({ created: Math.floor(Date.now() / 1000), data: [{ b64_json: typeof b64 === "string" ? b64 : "" }] });
      } catch (e: any) {
        return json({ error: { message: "Tạo ảnh lỗi: " + (e?.message || String(e)).slice(0, 300) } }, 500);
      }
    }

    return json({ error: { message: "Not found: " + url.pathname } }, 404);
  },
};
