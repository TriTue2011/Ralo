// MCP server cho Ralo — chạy trên Cloudflare Workers (free). Streamable HTTP + JSON-RPC 2.0.
// Công cụ keyless: thời tiết (Open-Meteo), âm lịch VN, ngày giờ, đọc web, tin tức (Google News/Bing News/VnExpress RSS).
// Không lưu trạng thái (stateless) — không cần Durable Object. Deploy: `wrangler deploy`.

interface Env {
  MCP_TOKEN?: string; // tuỳ chọn: nếu đặt, client phải gửi Authorization: Bearer <MCP_TOKEN>
}

type ToolResult = { content: Array<{ type: "text"; text: string }>; isError?: boolean };

const TZ = "Asia/Ho_Chi_Minh";

// ---- Công cụ ------------------------------------------------------------
const TOOLS = [
  {
    name: "thoi_tiet",
    description: "Thời tiết hiện tại và dự báo ngắn cho một địa điểm (nguồn Open-Meteo, miễn phí).",
    inputSchema: {
      type: "object",
      properties: { dia_diem: { type: "string", description: "Tên thành phố/địa điểm, ví dụ 'Hà Nội'." } },
      required: ["dia_diem"],
    },
  },
  {
    name: "am_lich",
    description: "Đổi ngày dương sang âm lịch Việt Nam (can chi, ngày/tháng/năm âm). Mặc định hôm nay.",
    inputSchema: {
      type: "object",
      properties: { ngay: { type: "string", description: "Ngày dương dạng YYYY-MM-DD. Bỏ trống = hôm nay." } },
    },
  },
  {
    name: "ngay_gio",
    description: "Ngày giờ hiện tại theo giờ Việt Nam (thứ, ngày, tháng, năm, giờ).",
    inputSchema: { type: "object", properties: {} },
  },
  {
    name: "doc_web",
    description: "Tải một URL và trả về nội dung văn bản (đã bỏ thẻ HTML). Dùng để đọc trang web.",
    inputSchema: {
      type: "object",
      properties: { url: { type: "string", description: "URL http(s) cần đọc." } },
      required: ["url"],
    },
  },
  {
    name: "tin_tuc",
    description: "Tin tức mới theo từ khoá hoặc chủ đề (Google News RSS tiếng Việt, miễn phí).",
    inputSchema: {
      type: "object",
      properties: {
        tu_khoa: { type: "string", description: "Từ khoá/chủ đề. Bỏ trống = tin nổi bật." },
        so_luong: { type: "number", description: "Số tin trả về (mặc định 5, tối đa 15)." },
      },
    },
  },
];

async function callTool(name: string, args: any): Promise<ToolResult> {
  const text = (t: string): ToolResult => ({ content: [{ type: "text", text: t }] });
  const err = (t: string): ToolResult => ({ content: [{ type: "text", text: t }], isError: true });
  try {
    if (name === "ngay_gio") {
      const now = new Date();
      const f = new Intl.DateTimeFormat("vi-VN", { timeZone: TZ, weekday: "long", day: "2-digit", month: "2-digit", year: "numeric", hour: "2-digit", minute: "2-digit", hour12: false });
      return text(f.format(now) + " (giờ Việt Nam).");
    }
    if (name === "am_lich") {
      const d = args?.ngay ? new Date(args.ngay + "T04:00:00+07:00") : new Date();
      if (isNaN(d.getTime())) return err("Ngày không hợp lệ (cần YYYY-MM-DD).");
      return text(solarToLunarVN(d));
    }
    if (name === "thoi_tiet") {
      const q = String(args?.dia_diem || "").trim();
      if (!q) return err("Thiếu địa điểm.");
      const g = await fetchJson(`https://geocoding-api.open-meteo.com/v1/search?name=${encodeURIComponent(q)}&count=1&language=vi&format=json`);
      const loc = g?.results?.[0];
      if (!loc) return err(`Không tìm thấy địa điểm "${q}".`);
      const w = await fetchJson(`https://api.open-meteo.com/v1/forecast?latitude=${loc.latitude}&longitude=${loc.longitude}&current=temperature_2m,relative_humidity_2m,weather_code,wind_speed_10m&daily=temperature_2m_max,temperature_2m_min,weather_code&timezone=${encodeURIComponent(TZ)}&forecast_days=2`);
      const c = w?.current || {};
      const dmax = w?.daily?.temperature_2m_max || [];
      const dmin = w?.daily?.temperature_2m_min || [];
      const place = [loc.name, loc.admin1, loc.country].filter(Boolean).join(", ");
      return text(
        `Thời tiết ${place}: hiện ${c.temperature_2m}°C, ${wmo(c.weather_code)}, độ ẩm ${c.relative_humidity_2m}%, gió ${c.wind_speed_10m} km/h. ` +
        `Hôm nay ${dmin[0]}–${dmax[0]}°C; mai ${dmin[1]}–${dmax[1]}°C.`
      );
    }
    if (name === "doc_web") {
      const url = String(args?.url || "").trim();
      if (!/^https?:\/\//i.test(url)) return err("URL phải bắt đầu bằng http(s)://.");
      const r = await fetch(url, { headers: { "User-Agent": "RaloMCP/1.0" }, cf: { cacheTtl: 60 } as any });
      if (!r.ok) return err(`Tải URL lỗi HTTP ${r.status}.`);
      const html = await r.text();
      const body = html.replace(/<script[\s\S]*?<\/script>/gi, " ").replace(/<style[\s\S]*?<\/style>/gi, " ").replace(/<[^>]+>/g, " ").replace(/&[a-z]+;/gi, " ").replace(/\s+/g, " ").trim();
      return text(body.slice(0, 4000));
    }
    if (name === "tin_tuc") {
      const q = String(args?.tu_khoa || "").trim();
      const n = Math.min(Math.max(Number(args?.so_luong) || 5, 1), 15);
      // Nguồn tin hay chập chờn từ IP Cloudflare (Google News thỉnh thoảng chặn) ⇒ thử lần lượt nhiều nguồn.
      // `loc` = nguồn chỉ có tin mới nhất (không tìm theo từ khoá) nên phải lọc tiêu đề theo TỪNG TỪ của từ khoá.
      const enc = encodeURIComponent(q);
      const VNE = { url: "https://vnexpress.net/rss/tin-moi-nhat.rss", loc: true };
      const sources: Array<{ url: string; loc: boolean }> = q
        ? [
            { url: `https://news.google.com/rss/search?q=${enc}&hl=vi&gl=VN&ceid=VN:vi`, loc: false },
            { url: `https://www.bing.com/news/search?q=${enc}&format=rss&setlang=vi&mkt=vi-VN`, loc: false },
            VNE,
          ]
        : [VNE, { url: "https://news.google.com/rss?hl=vi&gl=VN&ceid=VN:vi", loc: false }];
      const tokens = foldVi(q).split(/\s+/).filter(Boolean);
      let items: string[] = [];
      for (const src of sources) {
        try {
          const r = await fetch(src.url, { headers: { "User-Agent": "Mozilla/5.0 (compatible; RaloMCP/1.0)" } });
          if (!r.ok) continue;
          const xml = await r.text();
          let its = [...xml.matchAll(/<item>([\s\S]*?)<\/item>/g)]
            .map((m) => decodeXml(((m[1].match(/<title>([\s\S]*?)<\/title>/) || [])[1] || "").replace(/<!\[CDATA\[|\]\]>/g, "")).trim())
            .filter(Boolean);
          if (q && src.loc) {
            its = its.filter((t) => { const f = foldVi(t); return tokens.every((k) => f.includes(k)); });
          }
          if (its.length) { items = its.slice(0, n).map((t) => "• " + t); break; }
        } catch { /* thử nguồn sau */ }
      }
      if (items.length) return text((q ? `Tin về "${q}":\n` : "Tin nổi bật:\n") + items.join("\n"));
      // Thông báo lỗi chỉ đường cho AI: nó còn công cụ khác để thử thay vì bỏ cuộc.
      return err(q
        ? `Không lấy được tin về "${q}" (nguồn tin đang lỗi hoặc không có tin khớp). Hãy thử công cụ tim_web với từ khoá này, hoặc thoi_tiet nếu người dùng hỏi về thời tiết.`
        : "Chưa lấy được tin lúc này.");
    }
    return err(`Công cụ không tồn tại: ${name}`);
  } catch (e: any) {
    return err("Lỗi gọi công cụ: " + (e?.message || String(e)).slice(0, 200));
  }
}

// Bỏ dấu + hạ chữ thường để so khớp từ khoá không phân biệt dấu ("Thời tiết" khớp "thoi tiet").
function foldVi(t: string): string {
  return t.normalize("NFD").replace(/[\u0300-\u036f]/g, "").replace(/đ/g, "d").replace(/Đ/g, "d").toLowerCase().trim();
}
function decodeXml(t: string): string {
  const cp = (n: number) => (n > 0 && n <= 0x10ffff ? String.fromCodePoint(n) : "");
  return t
    .replace(/&#x([0-9a-f]+);/gi, (_m, h) => cp(parseInt(h, 16)))
    .replace(/&#(\d+);/g, (_m, d) => cp(parseInt(d, 10)))
    .replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"').replace(/&apos;/g, "'").replace(/&amp;/g, "&");
}

async function fetchJson(url: string): Promise<any> {
  const r = await fetch(url, { headers: { "User-Agent": "RaloMCP/1.0" } });
  if (!r.ok) throw new Error("HTTP " + r.status);
  return r.json();
}

function wmo(code: number): string {
  const m: Record<number, string> = { 0: "trời quang", 1: "ít mây", 2: "có mây", 3: "nhiều mây", 45: "sương mù", 48: "sương muối", 51: "mưa phùn nhẹ", 53: "mưa phùn", 55: "mưa phùn nặng", 61: "mưa nhẹ", 63: "mưa", 65: "mưa to", 71: "tuyết nhẹ", 80: "mưa rào", 81: "mưa rào", 82: "mưa rào to", 95: "giông", 96: "giông kèm mưa đá" };
  return m[code] || "không rõ";
}

// ---- Âm lịch VN (thuật toán Hồ Ngọc Đức, múi giờ +7) --------------------
function solarToLunarVN(date: Date): string {
  const tz = 7;
  const dd = Number(new Intl.DateTimeFormat("en-CA", { timeZone: TZ, day: "2-digit" }).format(date));
  const mm = Number(new Intl.DateTimeFormat("en-CA", { timeZone: TZ, month: "2-digit" }).format(date));
  const yy = Number(new Intl.DateTimeFormat("en-CA", { timeZone: TZ, year: "numeric" }).format(date));
  const jd = jdFromDate(dd, mm, yy);
  let k = Math.floor((jd - 2415021.076998695) / 29.530588853);
  let monthStart = getNewMoonDay(k + 1, tz);
  if (monthStart > jd) monthStart = getNewMoonDay(k, tz);
  let a11 = getLunarMonth11(yy, tz);
  let b11 = a11;
  let lunarYear: number;
  if (a11 >= monthStart) { lunarYear = yy; a11 = getLunarMonth11(yy - 1, tz); }
  else { lunarYear = yy + 1; b11 = getLunarMonth11(yy + 1, tz); }
  const lunarDay = jd - monthStart + 1;
  const diff = Math.floor((monthStart - a11) / 29);
  let lunarLeap = 0;
  let lunarMonth = diff + 11;
  if (b11 - a11 > 365) {
    const leapMonthDiff = getLeapMonthOffset(a11, tz);
    if (diff >= leapMonthDiff) { lunarMonth = diff + 10; if (diff === leapMonthDiff) lunarLeap = 1; }
  }
  if (lunarMonth > 12) lunarMonth -= 12;
  if (lunarMonth >= 11 && diff < 4) lunarYear -= 1;
  const CAN = ["Giáp", "Ất", "Bính", "Đinh", "Mậu", "Kỷ", "Canh", "Tân", "Nhâm", "Quý"];
  const CHI = ["Tý", "Sửu", "Dần", "Mão", "Thìn", "Tỵ", "Ngọ", "Mùi", "Thân", "Dậu", "Tuất", "Hợi"];
  const canNam = CAN[(lunarYear + 6) % 10], chiNam = CHI[(lunarYear + 8) % 12];
  return `Dương lịch ${dd}/${mm}/${yy} = Âm lịch ${lunarDay}/${lunarMonth}${lunarLeap ? " (nhuận)" : ""}/${lunarYear}, năm ${canNam} ${chiNam}.`;
}
function jdFromDate(dd: number, mm: number, yy: number): number {
  const a = Math.floor((14 - mm) / 12), y = yy + 4800 - a, m = mm + 12 * a - 3;
  let jd = dd + Math.floor((153 * m + 2) / 5) + 365 * y + Math.floor(y / 4) - Math.floor(y / 100) + Math.floor(y / 400) - 32045;
  if (jd < 2299161) jd = dd + Math.floor((153 * m + 2) / 5) + 365 * y + Math.floor(y / 4) - 32083;
  return jd;
}
function getNewMoonDay(k: number, tz: number): number {
  const T = k / 1236.85, T2 = T * T, T3 = T2 * T, dr = Math.PI / 180;
  let Jd1 = 2415020.75933 + 29.53058868 * k + 0.0001178 * T2 - 0.000000155 * T3;
  Jd1 += 0.00033 * Math.sin((166.56 + 132.87 * T - 0.009173 * T2) * dr);
  const M = 359.2242 + 29.10535608 * k - 0.0000333 * T2 - 0.00000347 * T3;
  const Mpr = 306.0253 + 385.81691806 * k + 0.0107306 * T2 + 0.00001236 * T3;
  const F = 21.2964 + 390.67050646 * k - 0.0016528 * T2 - 0.00000239 * T3;
  let C1 = (0.1734 - 0.000393 * T) * Math.sin(M * dr) + 0.0021 * Math.sin(2 * dr * M);
  C1 -= 0.4068 * Math.sin(Mpr * dr) + 0.0161 * Math.sin(2 * dr * Mpr);
  C1 -= 0.0004 * Math.sin(3 * dr * Mpr);
  C1 += 0.0104 * Math.sin(2 * dr * F) - 0.0051 * Math.sin((M + Mpr) * dr);
  C1 -= 0.0074 * Math.sin((M - Mpr) * dr) + 0.0004 * Math.sin((2 * F + M) * dr);
  C1 -= 0.0004 * Math.sin((2 * F - M) * dr) - 0.0006 * Math.sin((2 * F + Mpr) * dr);
  C1 += 0.0010 * Math.sin((2 * F - Mpr) * dr) + 0.0005 * Math.sin((2 * Mpr + M) * dr);
  let deltat = T < -11 ? 0.001 + 0.000839 * T + 0.0002261 * T2 - 0.00000845 * T3 - 0.000000081 * T * T3 : -0.000278 + 0.000265 * T + 0.000262 * T2;
  const JdNew = Jd1 + C1 - deltat;
  return Math.floor(JdNew + 0.5 + tz / 24);
}
function getSunLongitude(jdn: number, tz: number): number {
  const T = (jdn - 2451545.5 - tz / 24) / 36525, T2 = T * T, dr = Math.PI / 180;
  const M = 357.52910 + 35999.05030 * T - 0.0001559 * T2 - 0.00000048 * T * T2;
  const L0 = 280.46645 + 36000.76983 * T + 0.0003032 * T2;
  let DL = (1.914600 - 0.004817 * T - 0.000014 * T2) * Math.sin(dr * M);
  DL += (0.019993 - 0.000101 * T) * Math.sin(dr * 2 * M) + 0.000290 * Math.sin(dr * 3 * M);
  let L = L0 + DL; L = L * dr; L = L - 2 * Math.PI * Math.floor(L / (2 * Math.PI));
  return Math.floor((L / Math.PI) * 6);
}
function getLunarMonth11(yy: number, tz: number): number {
  const off = jdFromDate(31, 12, yy) - 2415021;
  const k = Math.floor(off / 29.530588853);
  let nm = getNewMoonDay(k, tz);
  const sunLong = getSunLongitude(nm, tz);
  if (sunLong >= 9) nm = getNewMoonDay(k - 1, tz);
  return nm;
}
function getLeapMonthOffset(a11: number, tz: number): number {
  const k = Math.floor((a11 - 2415021.076998695) / 29.530588853 + 0.5);
  let last = 0, i = 1, arc = getSunLongitude(getNewMoonDay(k + i, tz), tz);
  do { last = arc; i++; arc = getSunLongitude(getNewMoonDay(k + i, tz), tz); } while (arc !== last && i < 14);
  return i - 1;
}

// ---- JSON-RPC / MCP ------------------------------------------------------
function rpcResult(id: any, result: any) { return { jsonrpc: "2.0", id, result }; }
function rpcError(id: any, code: number, message: string) { return { jsonrpc: "2.0", id, error: { code, message } }; }

async function handleRpc(req: any): Promise<any> {
  const { id, method, params } = req || {};
  if (method === "initialize") {
    return rpcResult(id, {
      protocolVersion: "2024-11-05",
      capabilities: { tools: {} },
      serverInfo: { name: "ralo-mcp", version: "1.0.0" },
    });
  }
  if (method === "notifications/initialized") return null; // notification, không trả
  if (method === "ping") return rpcResult(id, {});
  if (method === "tools/list") return rpcResult(id, { tools: TOOLS });
  if (method === "tools/call") {
    const res = await callTool(params?.name, params?.arguments || {});
    return rpcResult(id, res);
  }
  return rpcError(id, -32601, "Method not found: " + method);
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const cors = {
      "Access-Control-Allow-Origin": "*",
      "Access-Control-Allow-Methods": "POST, GET, OPTIONS",
      "Access-Control-Allow-Headers": "Content-Type, Authorization, Mcp-Session-Id",
    };
    if (request.method === "OPTIONS") return new Response(null, { headers: cors });
    if (request.method === "GET") return new Response("Ralo MCP server (Cloudflare). POST JSON-RPC MCP tới đây.", { headers: { ...cors, "Content-Type": "text/plain" } });
    if (request.method !== "POST") return new Response("Method Not Allowed", { status: 405, headers: cors });

    if (env.MCP_TOKEN) {
      const auth = request.headers.get("Authorization") || "";
      if (auth !== "Bearer " + env.MCP_TOKEN) return new Response(JSON.stringify(rpcError(null, -32000, "Unauthorized")), { status: 401, headers: { ...cors, "Content-Type": "application/json" } });
    }

    let body: any;
    try { body = await request.json(); } catch { return new Response(JSON.stringify(rpcError(null, -32700, "Parse error")), { status: 400, headers: { ...cors, "Content-Type": "application/json" } }); }

    const batch = Array.isArray(body) ? body : [body];
    const out: any[] = [];
    for (const msg of batch) { const r = await handleRpc(msg); if (r !== null) out.push(r); }
    const payload = Array.isArray(body) ? out : out[0] ?? null;
    return new Response(JSON.stringify(payload), { headers: { ...cors, "Content-Type": "application/json" } });
  },
};
