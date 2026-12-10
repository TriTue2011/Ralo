/* Ralo — giao diện web của zalo-pc-app. Không cần bước build.
   Chữ do người dùng/Zalo gửi tới luôn đi qua textContent, không innerHTML.
   Tin mới tới qua SSE (/api/events) nên hiện tức thì; vòng hỏi lại chỉ là lưới an toàn. */
(() => {
"use strict";

const $ = (id) => document.getElementById(id);
const NS = "http://www.w3.org/2000/svg";
const ICONS = {
  popout: '<path d="M14 4h6v6M20 4l-9 9M18 14v5a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 4 19V8a1.5 1.5 0 0 1 1.5-1.5H10"/>',
  chat: '<path class="duo" d="M21 12a8 8 0 0 1-11.7 7.1L4 20.5l1.4-4.9A8 8 0 1 1 21 12z"/><path d="M21 12a8 8 0 0 1-11.7 7.1L4 20.5l1.4-4.9A8 8 0 1 1 21 12z"/>',
  chat_fill: '<path class="fill" fill-rule="evenodd" d="M21 12a8 8 0 0 1-11.7 7.1L4 20.5l1.4-4.9A8 8 0 1 1 21 12z M8.5 12a1.1 1.1 0 1 0 2.2 0 1.1 1.1 0 1 0-2.2 0z M11.9 12a1.1 1.1 0 1 0 2.2 0 1.1 1.1 0 1 0-2.2 0z M15.3 12a1.1 1.1 0 1 0 2.2 0 1.1 1.1 0 1 0-2.2 0z"/>',
  contact: '<rect class="duo" x="4" y="3" width="15" height="18" rx="2.5"/><rect x="4" y="3" width="15" height="18" rx="2.5"/><circle cx="11.5" cy="10" r="2.5"/><path d="M7 17c.6-2 2.4-3 4.5-3s3.9 1 4.5 3M20.5 8v2M20.5 13v2"/>',
  contact_fill: '<path class="fill" fill-rule="evenodd" d="M6.5 3h10A2.5 2.5 0 0 1 19 5.5v13a2.5 2.5 0 0 1-2.5 2.5h-10A2.5 2.5 0 0 1 4 18.5v-13A2.5 2.5 0 0 1 6.5 3z M9.2 9.5a2.3 2.3 0 1 0 4.6 0 2.3 2.3 0 1 0-4.6 0z M7.2 17.5c.4-2.2 2.1-3.5 4.3-3.5s3.9 1.3 4.3 3.5H7.2z"/><path d="M20.5 8v2M20.5 13v2" stroke-width="2"/>',
  users: '<circle cx="9" cy="8" r="3.5"/><path d="M2.5 20a6.5 6.5 0 0 1 13 0"/><path d="M16 4.6a3.5 3.5 0 0 1 0 6.8M18 14.2a6.5 6.5 0 0 1 3.5 5.8"/>',
  user: '<circle cx="12" cy="8" r="3.8"/><path d="M4.5 20.5a7.5 7.5 0 0 1 15 0"/>',
  userplus: '<circle cx="10" cy="8" r="3.6"/><path d="M3.5 20a6.5 6.5 0 0 1 11-4.6M18 14v6M15 17h6"/>',
  phone: '<path class="duo" d="M5 4h4l2 5-2.5 1.5a11 11 0 0 0 5 5L15 13l5 2v4a2 2 0 0 1-2 2A16 16 0 0 1 3 6a2 2 0 0 1 2-2z"/><path d="M5 4h4l2 5-2.5 1.5a11 11 0 0 0 5 5L15 13l5 2v4a2 2 0 0 1-2 2A16 16 0 0 1 3 6a2 2 0 0 1 2-2z"/>',
  phone_fill: '<path class="fill" d="M5 4h4l2 5-2.5 1.5a11 11 0 0 0 5 5L15 13l5 2v4a2 2 0 0 1-2 2A16 16 0 0 1 3 6a2 2 0 0 1 2-2z"/><path d="M15.5 4.5a4 4 0 0 1 4 4M15.5 8a1.5 1.5 0 0 1 1.5 1.5" stroke-width="1.8"/>',
  video: '<rect x="2.5" y="6" width="13" height="12" rx="2.5"/><path d="M15.5 10.5 21.5 7v10l-6-3.5"/>',
  grid: '<rect class="duo" x="3.5" y="3.5" width="7" height="7" rx="1.8"/><rect class="duo" x="13.5" y="3.5" width="7" height="7" rx="1.8"/><rect class="duo" x="3.5" y="13.5" width="7" height="7" rx="1.8"/><rect class="duo" x="13.5" y="13.5" width="7" height="7" rx="1.8"/><rect x="3.5" y="3.5" width="7" height="7" rx="1.8"/><rect x="13.5" y="3.5" width="7" height="7" rx="1.8"/><rect x="3.5" y="13.5" width="7" height="7" rx="1.8"/><rect x="13.5" y="13.5" width="7" height="7" rx="1.8"/>',
  grid_fill: '<rect class="fill" x="3.2" y="3.2" width="7.6" height="7.6" rx="2.1"/><rect class="fill" x="13.2" y="3.2" width="7.6" height="7.6" rx="2.1"/><rect class="fill" x="3.2" y="13.2" width="7.6" height="7.6" rx="2.1"/><rect class="fill" x="13.2" y="13.2" width="7.6" height="7.6" rx="2.1"/>',
  eye: '<path class="duo" d="M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 12z"/><path d="M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>',
  eye_fill: '<path class="fill" fill-rule="evenodd" d="M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 12z M8.4 12a3.6 3.6 0 1 0 7.2 0 3.6 3.6 0 1 0-7.2 0z"/><circle class="fill" cx="12" cy="12" r="1.9"/>',
  eye_off: '<path d="M17.9 17.9A10.9 10.9 0 0 1 12 19c-6.4 0-10-7-10-7a18.5 18.5 0 0 1 5.1-5.9M9.9 5.2A10.6 10.6 0 0 1 12 5c6.4 0 10 7 10 7a18.5 18.5 0 0 1-2.2 3.2M14.1 14.1a3 3 0 0 1-4.2-4.2M3 3l18 18"/>',
  feed: '<rect class="duo" x="3.5" y="4" width="17" height="16" rx="2.5"/><rect x="3.5" y="4" width="17" height="16" rx="2.5"/><circle cx="8.5" cy="9.5" r="1.5"/><path d="M12 9.5h4.5M7.5 14h9M7.5 17.5h6"/>',
  feed_fill: '<path class="fill" fill-rule="evenodd" d="M6 4h12a2.5 2.5 0 0 1 2.5 2.5v11A2.5 2.5 0 0 1 18 20H6a2.5 2.5 0 0 1-2.5-2.5v-11A2.5 2.5 0 0 1 6 4z M8.5 8a1.5 1.5 0 1 0 0 3 1.5 1.5 0 0 0 0-3z M12 8.7a.8.8 0 0 0 0 1.6h4.5a.8.8 0 0 0 0-1.6H12z M7.5 13.2a.8.8 0 0 0 0 1.6h9a.8.8 0 0 0 0-1.6h-9z M7.5 16.7a.8.8 0 0 0 0 1.6h6a.8.8 0 0 0 0-1.6h-6z"/>',
  timeline: '<circle class="duo" cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="8.5"/><path d="M12 7.5v4.8l3.2 2.2"/>',
  timeline_fill: '<path class="fill" fill-rule="evenodd" d="M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17z M12 6.8a.9.9 0 0 1 .9.9v4.1l2.8 1.9a.9.9 0 1 1-1 1.5l-3.2-2.2a.9.9 0 0 1-.4-.7V7.7a.9.9 0 0 1 .9-.9z"/>',
  bell: '<path class="duo" d="M18 8a6 6 0 0 0-12 0c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M18 8a6 6 0 0 0-12 0c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M13.7 21a2 2 0 0 1-3.4 0"/>',
  bell_fill: '<path class="fill" d="M18 8a6 6 0 0 0-12 0c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M13.7 21a2 2 0 0 1-3.4 0" stroke-width="2"/>',
  cog: '<path class="duo" d="M19.4 15a1.7 1.7 0 0 0 .3 1.9l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.9-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.9.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.9 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.9l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.9.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.9-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.9V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.9l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.9-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.9.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.9 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.9l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.9.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.9-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.9V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/>',
  cog_fill: '<path class="fill" fill-rule="evenodd" d="M19.4 15a1.7 1.7 0 0 0 .3 1.9l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.9-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.9.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.9 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.9l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.9.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.9-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.9V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z M8.8 12a3.2 3.2 0 1 0 6.4 0 3.2 3.2 0 1 0-6.4 0z"/>',
  search: '<circle cx="11" cy="11" r="6.5"/><path d="m20 20-3.6-3.6"/>',
  refresh: '<path d="M20 11a8 8 0 1 0-2.3 5.7M20 4v7h-7"/>',
  back: '<path d="m15 5-7 7 7 7"/>',
  clip: '<path d="m20.5 11.5-8.4 8.4a5 5 0 0 1-7-7l8.8-8.8a3.3 3.3 0 0 1 4.7 4.7l-8.8 8.8a1.7 1.7 0 0 1-2.4-2.4L15 7"/>',
  image: '<rect x="3.5" y="4.5" width="17" height="15" rx="2.5"/><circle cx="9" cy="10" r="1.8"/><path d="m4 18 5-5 4 4 3-3 4 4"/>',
  mic: '<rect x="9" y="3" width="6" height="12" rx="3"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3"/>',
  sticker: '<path d="M20 12.5V7a3 3 0 0 0-3-3H7a3 3 0 0 0-3 3v10a3 3 0 0 0 3 3h5.5a8 8 0 0 0 7.5-7.5z"/><path d="M20 12.5h-3.5A2.5 2.5 0 0 0 14 15v3.5"/><path d="M8.5 9.5v.5M13.5 9.5v.5M8.5 13c.8 1 1.8 1.4 3 1.4"/>',
  smile: '<circle cx="12" cy="12" r="8.5"/><path d="M8.5 14c.8 1.4 2 2.2 3.5 2.2s2.7-.8 3.5-2.2M9 9.5v.5M15 9.5v.5"/>',
  thumb: '<path d="M7 11v9H4v-9zM7 11l4-7c1.5 0 2.5 1 2.2 2.6L12.7 9H19a2 2 0 0 1 2 2.4l-1.2 6A2.5 2.5 0 0 1 17.4 19H7"/>',
  send: '<path d="M21 3 10 14M21 3l-7 18-4-7-7-4z"/>',
  stop: '<rect x="6" y="6" width="12" height="12" rx="2.5"/>',
  x: '<path d="M6 6l12 12M18 6 6 18"/>',
  hang: '<path d="M3 14c4.5-4 13.5-4 18 0l-1.5 3-4-1.2v-2.3a10 10 0 0 0-7 0v2.3L4.5 17z"/>',
  file: '<path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z"/><path d="M14 3v5h5"/>',
  panel: '<rect x="3.5" y="4.5" width="17" height="15" rx="2.5"/><path d="M15 4.5v15"/>',
  chev: '<path d="M9 6l6 6-6 6"/>',
  list: '<path d="M8.5 6h11.5M8.5 12h11.5M8.5 18h11.5"/><circle cx="4.5" cy="6" r="1"/><circle cx="4.5" cy="12" r="1"/><circle cx="4.5" cy="18" r="1"/>',
  more: '<circle cx="5.5" cy="12" r="1.3"/><circle cx="12" cy="12" r="1.3"/><circle cx="18.5" cy="12" r="1.3"/>',
  share: '<path d="M14 5l6 6-6 6M20 11H9a5 5 0 0 0-5 5v2"/>',
  reply: '<path d="M10 5 4 11l6 6M4 11h10a6 6 0 0 1 6 6v2"/>',
  check: '<rect x="4" y="4" width="16" height="16" rx="3"/><path d="M8 12.5l2.7 2.7L16 9.5"/>',
  trash: '<path d="M4 7h16M10 11v6M14 11v6M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3"/>',
  copy: '<rect x="8.5" y="8.5" width="11" height="11" rx="2.2"/><path d="M15.5 8.5V6.7A2.2 2.2 0 0 0 13.3 4.5H6.7A2.2 2.2 0 0 0 4.5 6.7v6.6a2.2 2.2 0 0 0 2.2 2.2h1.8"/>',
  db: '<ellipse cx="12" cy="6" rx="7.5" ry="3"/><path d="M4.5 6v6c0 1.7 3.4 3 7.5 3s7.5-1.3 7.5-3V6M4.5 12v6c0 1.7 3.4 3 7.5 3s7.5-1.3 7.5-3v-6"/>',
  globe: '<circle cx="12" cy="12" r="8.5"/><path d="M3.5 12h17M12 3.5c2.5 2.5 3.5 5.4 3.5 8.5s-1 6-3.5 8.5c-2.5-2.5-3.5-5.4-3.5-8.5s1-6 3.5-8.5z"/>',
  help: '<circle cx="12" cy="12" r="8.5"/><path d="M9.5 9.5a2.5 2.5 0 1 1 3.5 2.3c-.7.4-1 .9-1 1.7M12 16.5v.1"/>',
  logout: '<path d="M10 4H6a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h4M15 8l4 4-4 4M19 12H9"/>',
  mic: '<rect x="9" y="3.5" width="6" height="11" rx="3"/><path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3"/>',
  mic_off: '<rect x="9" y="3.5" width="6" height="11" rx="3"/><path d="M5.5 11.5a6.5 6.5 0 0 0 10.6 5M18.5 11.5a6.5 6.5 0 0 1-.4 2.2M12 18v3M3.5 3.5l17 17"/>',
  speaker: '<path d="M4 9.5v5h3.5L12 18.5v-13L7.5 9.5zM15.5 9a4 4 0 0 1 0 6M18 6.5a8 8 0 0 1 0 11"/>',
  speaker_off: '<path d="M4 9.5v5h3.5L12 18.5v-13L7.5 9.5zM16 9l5 6M21 9l-5 6"/>',
  cam: '<rect x="3.5" y="6.5" width="12" height="11" rx="2.2"/><path d="m15.5 11 5-3v8l-5-3z"/>',
  cam_off: '<path d="M9.5 6.5H13a2.5 2.5 0 0 1 2.5 2.5v2.2M15.5 15a2.2 2.2 0 0 1-2.2 2.5H5.7A2.2 2.2 0 0 1 3.5 15.3V8.7a2.2 2.2 0 0 1 1.6-2.1M15.5 11l5-3v8l-5-3M3.5 3.5l17 17"/>',
  bolt: '<path d="M13 2 4 14h7l-1 8 9-12h-7l1-8z"/>',
  heart: '<path d="M12 20.4s-7.5-4.7-9.2-9.2A5.2 5.2 0 0 1 12 6.6a5.2 5.2 0 0 1 9.2 4.6C19.5 15.7 12 20.4 12 20.4z"/>',
  heart_off: '<path d="M19.6 14.3C17.2 17.5 12 20.4 12 20.4s-7.5-4.7-9.2-9.2a5.2 5.2 0 0 1 3-6.5M9.2 4.8A5.2 5.2 0 0 1 12 6.6a5.2 5.2 0 0 1 9.2 4.6c-.2.7-.5 1.3-.9 2M3 3l18 18"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  cloud_folder: '<path d="M3.5 6.5A2 2 0 0 1 5.5 4.5h3.8l1.6 1.8h7.6a2 2 0 0 1 2 2v8.2a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/><path class="fill" d="M9.6 15.2h5a2.1 2.1 0 0 0 .3-4.2 2.9 2.9 0 0 0-5.4-.6 2.2 2.2 0 0 0 .1 4.8z"/>',
  bot: '<path d="M12 3v2.5"/><circle cx="12" cy="2.5" r="1"/><rect x="5" y="6" width="14" height="11" rx="3.5"/><path d="M3.5 10.5v2.5M20.5 10.5v2.5"/><circle class="fill" cx="9.2" cy="11" r="1.2"/><circle class="fill" cx="14.8" cy="11" r="1.2"/><path d="M9 14.3h6"/>',
  verified: '<path d="M6.5 12.5 10.2 16.2 17.8 8.4" stroke-width="2.6"/>',
  arrow_down: '<path d="M12 5v13M6 12l6 6 6-6"/>',
  pin: '<path d="M12 17v5M8 4h8l-1.5 6 2.5 3H7l2.5-3z"/>',
  expand: '<path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5"/>',
  compress: '<path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5"/>',
  minimize: '<path d="M5 12h14"/>',
  restore: '<rect x="5" y="5" width="14" height="14" rx="2"/>',
  fit: '<rect x="3.5" y="5.5" width="17" height="13" rx="2"/><path d="M8 9.5h8v5H8z"/>',
  swap: '<path d="M7 7h11l-3-3M17 17H6l3 3"/>',
  chev_down: '<path d="m7 10 5 5 5-5"/>',
  flag: '<path d="M4 15s1-1 4-1 5 2 8 2 4-1 4-1V3s-1 1-4 1-5-2-8-2-4 1-4 1z"/><line x1="4" x2="4" y1="22" y2="15"/>',
  keyboard: '<rect x="2.5" y="5.5" width="19" height="13" rx="2.2"/><path d="M6.5 9.5h1M10 9.5h1M13.5 9.5h1M17 9.5h.5M6.5 12.5h1M10 12.5h1M13.5 12.5h1M17 12.5h.5M8 15.5h8"/>',
  sparkles: '<path d="M12 3l1.7 4.8L18.5 9.5l-4.8 1.7L12 16l-1.7-4.8L5.5 9.5l4.8-1.7z"/><path d="M19 3v3M17.5 4.5h3M5 17v3M3.5 18.5h3"/>',
  sparkles_fill: '<path class="fill" d="M12 2.5l2 5.2L19.2 9.7 14 11.7 12 16.9l-2-5.2L4.8 9.7 10 7.7z"/><path d="M19 3v3M17.5 4.5h3M5 17v3M3.5 18.5h3"/>',
  workflow: '<rect x="3" y="4" width="6" height="6" rx="1.5"/><rect x="15" y="14" width="6" height="6" rx="1.5"/><path d="M9 7h4a2 2 0 0 1 2 2v5"/>',
  shield: '<path d="M12 3l7 3v5c0 4.5-3 8.4-7 10-4-1.6-7-5.5-7-10V6l7-3z"/>',
  palette: '<path d="M12 3a9 9 0 1 0 0 18 2 2 0 0 0 2-2 1.8 1.8 0 0 1 1.8-1.8H18a3 3 0 0 0 3-3A9 9 0 0 0 12 3z"/><circle cx="7.5" cy="10.5" r="1"/><circle cx="10.5" cy="7.5" r="1"/><circle cx="14.5" cy="7.5" r="1"/>',
  info: '<circle cx="12" cy="12" r="9"/><path d="M12 16v-4M12 8h.01"/>',
  eye_off: '<path d="M3 3l18 18"/><path d="M10.6 10.6a2 2 0 0 0 2.8 2.8"/><path d="M9.9 5.1A9.8 9.8 0 0 1 12 5c6.4 0 10 7 10 7a16.7 16.7 0 0 1-3.3 4.3"/><path d="M6.6 6.6C4.2 8.2 2 12 2 12s3.6 7 10 7c1.6 0 3-.4 4.3-1"/>',
  external: '<path d="M14 4h6v6M20 4l-9 9M18 14v5a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 4 19V8a1.5 1.5 0 0 1 1.5-1.5H10"/>',
  download: '<path d="M12 4v11M7 11l5 5 5-5"/><path d="M4 19h16"/>',
};
function svg(name) {
  const s = document.createElementNS(NS, "svg");
  s.setAttribute("class", "i"); s.setAttribute("viewBox", "0 0 24 24"); s.setAttribute("aria-hidden", "true");
  s.setAttribute("data-i", name);
  s.innerHTML = ICONS[name] || "";
  return s;
}
function h(tag, props, ...kids) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(props || {})) {
    if (v == null || v === false) continue;
    if (k === "class") el.className = v;
    else if (k === "text") el.textContent = v;
    else if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (k === "style") el.style.cssText = v;
    else el.setAttribute(k, v === true ? "" : v);
  }
  for (const c of kids.flat()) { if (c == null || c === false) continue; el.append(c.nodeType ? c : document.createTextNode(String(c))); }
  return el;
}
// replaceChildren(null) sẽ chèn chữ "null": luôn lọc giá trị rỗng.
const put = (el, ...kids) => el.replaceChildren(...kids.flat().filter((k) => k != null && k !== false));
function canPatchDom(el) {
  if (!el) return false;
  if (typeof Element !== "undefined" && el instanceof Element) return true;
  return typeof el.insertBefore === "function" && el.insertBefore.length >= 2 && typeof el.removeChild === "function";
}
function replaceDomNode(parent, oldNode, newNode) {
  if (!oldNode || !newNode) return;
  if (canPatchDom(parent) && oldNode.parentNode === parent) {
    parent.insertBefore(newNode, oldNode);
    parent.removeChild(oldNode);
  } else if (typeof oldNode.replaceWith === "function") {
    oldNode.replaceWith(newNode);
  }
}
function removeDomNode(parent, node) {
  if (!node) return;
  if (canPatchDom(parent) && node.parentNode === parent) parent.removeChild(node);
  else if (typeof node.remove === "function") node.remove();
}
document.querySelectorAll("[data-i]").forEach((n) => { const e = svg(n.dataset.i); n.classList.forEach((c) => e.classList.add(c)); n.replaceWith(e); });   // giữ class của span (vd. ic-wide / ic-phone)

// ---- mạng ----------------------------------------------------------------
// Gắn ?account=S.uid cho MỌI địa chỉ /api của phiên này — cả lệnh gọi qua api() lẫn địa chỉ gán thẳng vào <img>/<video>/<a>/CSS
// (ảnh, video, tệp, hình nền). Thiếu nó máy chủ lấy tài khoản MẶC ĐỊNH ⇒ tab đang xem tài khoản khác nhận 404 (đo 26/11 22:5x).
const withAcct = (url) => (S.uid && typeof url === "string" && url.startsWith("/") && !url.startsWith("//") && !/[?&]account=/.test(url)) ? url + (url.includes("?") ? "&" : "?") + "account=" + encodeURIComponent(S.uid) : url;
function safeUrl(u) { const s = String(u || "").trim(); if (!s) return ""; if (s.startsWith("/") && !s.startsWith("//")) return s; if (/^(https?:\/\/|blob:)/i.test(s)) return s; return ""; }
const NETWORK_ERR_MSG = "Mất kết nối mạng — vui lòng thử lại.";
function sendNetworkError(e) {
  if (e && (e.message === "chua_dang_nhap_app" || e.message === "privacy_locked")) throw e;
  return { error: NETWORK_ERR_MSG, network: true };
}
async function parseApiJson(r) {
  try {
    const data = await r.json();
    if (r.status === 504) return Object.assign({}, data && typeof data === "object" ? data : null, { error: MEDIA_SLOW_MSG, status: 504 });
    if (r.status === 503 && data && data.code === "media_processing") return Object.assign({}, data, { error: MEDIA_PROCESSING_MSG, status: 503 });
    if (r.ok === false && (!data || typeof data !== "object" || !data.error)) {
      const detail = data && typeof data === "object" && (data.detail || data.message);
      return Object.assign({}, data && typeof data === "object" ? data : null, { error: detail ? String(detail) : ("HTTP " + r.status), status: r.status });
    }
    return data;
  } catch (e) {
    return { error: r.status === 504 ? MEDIA_SLOW_MSG : ("HTTP " + r.status), status: r.status };
  }
}
async function api(path, method, body) {
  // Tài khoản "mặc định" là CỦA CHUNG MÁY CHỦ (đổi ở tab/máy nào cũng áp cho mọi trình duyệt — xem confirm() lúc đổi).
  // Mọi lệnh gọi KHÔNG tự kèm ?account= thì server lấy đúng cái mặc định đó (account_registry.rs::context, selector=None
  // ⇒ accounts.default()) — nghĩa là tab đang xem tài khoản A, ai đó đổi mặc định sang B ở chỗ khác (kể cả chính người
  // này bấm nút chuyển nhanh ở màn QR/đầu danh sách), tab A tới lượt gọi /api/thread, /api/conversations… kế tiếp sẽ
  // ÂM THẦM nhận tin của B — đúng lỗi chủ máy báo "tin nhắn Ralo này nhảy sang Ralo khác" (đo 25/11). Ghim CỨNG mọi
  // lệnh gọi của phiên trình duyệt này vào đúng S.uid đã boot(), không theo mặc định máy chủ đổi lúc nào cũng được.
  if (!(body && typeof body === "object" && "account" in body)) path = withAcct(path);
  const r = await fetch(path, { method: method || "GET", headers: body ? { "Content-Type": "application/json" } : undefined, body: body ? JSON.stringify(body) : undefined });
  if (r.status === 401) {
    // "chua_dang_nhap_app" = thiếu đăng nhập ỨNG DỤNG web (cookie) ⇒ đúng là phải sang /login.
    // "chua_dang_nhap" = đăng nhập app vẫn còn, chỉ riêng PHIÊN ZALO chưa có (rớt QR/đổi máy) ⇒ boot() đã tự hiện QR qua
    // st.login=false, điều hướng sang /login ở đây là SAI: /login lại thấy app vẫn đăng nhập, đẩy ngược về trang chính,
    // trang chính lại gọi appearance/wallpapers, lại 401 — vòng lặp tải lại vô tận (đo thật 25/11, 8906 request/1,3 phút).
    const data = await r.json().catch(() => ({}));
    if (data.error === "chua_dang_nhap_app") { location.href = (window.__zIng || "") + "/login"; throw new Error("chua_dang_nhap_app"); }
    return data;
  }
  if (r.status === 423) { showPrivacyLock(); throw new Error("privacy_locked"); }
  return parseApiJson(r);
}
// ---- mã PIN riêng tư (chỉ hiện khi máy chủ bật ZALO_PC_APP_PIN / _HASH) ------------------------------------------------------------
function showPrivacyLock() {
  if (document.getElementById("privacy-lock")) return;
  const msg = h("div", { class: "privacy-lock-msg" });
  const pin = h("input", { class: "privacy-lock-in", type: "password", inputmode: "numeric", autocomplete: "off", placeholder: "Nhập mã PIN" });
  const go = async () => {
    msg.textContent = "";
    const r = await fetch("/api/privacy/unlock", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ pin: pin.value }) });
    if (r.status === 401 && (await r.clone().json().catch(() => ({}))).error === "chua_dang_nhap_app") { location.href = (window.__zIng || "") + "/login"; return; }
    if (r.ok) { location.reload(); return; }
    const e = (await r.json().catch(() => ({}))).error;
    msg.textContent = e === "qua_nhieu_lan_sai" ? "Nhập sai quá nhiều lần, thử lại sau 15 phút." : "Sai mã PIN.";
    pin.value = ""; pin.focus();
  };
  pin.addEventListener("keydown", (ev) => { if (ev.key === "Enter") go(); });
  const box = h("div", { class: "privacy-lock-box" },
    h("div", { style: "font-size:2rem" }, "🔒"), h("h2", { style: "margin:.5rem 0" }, "Màn hình riêng tư"),
    h("p", { style: "opacity:.75;margin:0 0 1rem" }, "Nhập mã PIN để xem tin nhắn."), secretInput(pin), msg,
    h("button", { class: "btn primary", type: "button", style: "width:100%", onclick: go }, "Mở khoá"));
  document.body.append(h("div", { id: "privacy-lock", class: "privacy-lock" }, box));
  pin.focus();
}
async function privacyInit() {
  try { const r = await fetch("/api/privacy/status"); if (r.ok) { const st = await r.json(); S.privacy = st; if (st.enabled && !st.unlocked) showPrivacyLock(); } } catch (e) { /* khong co mang: bo qua */ }
}
async function apiForm(path, form, ms) {
  path = withAcct(path);
  const ctrl = new AbortController(); const t = setTimeout(() => ctrl.abort(), ms || 90000);
  try {
    const r = await fetch(path, { method: "POST", body: form, signal: ctrl.signal });
    if (r.status === 401) {
      const data = await r.json().catch(() => ({}));
      if (data.error === "chua_dang_nhap_app") { location.href = (window.__zIng || "") + "/login"; throw new Error("chua_dang_nhap_app"); }
      return data;
    }
    if (r.status === 423) { showPrivacyLock(); throw new Error("privacy_locked"); }
    return parseApiJson(r);
  }
  catch (e) { if (e && e.name === "AbortError") return { error: "Hết thời gian chờ — máy chủ không trả lời." }; throw e; }
  finally { clearTimeout(t); }
}

// ---- trần tài nguyên dùng chung (docs/QUY-TAC-TAI-NGUYEN.md) --------------------
// noOverlap: bọc hàm async chạy theo setInterval — tick sau BỎ QUA nếu tick trước chưa xong, để mạng chậm không chất hàng chục yêu cầu treo (mỗi api() chờ tối đa 90 s).
function noOverlap(fn) {
  let busy = false;
  return async function () {
    if (busy) return undefined;
    busy = true;
    try { return await fn.apply(this, arguments); } finally { busy = false; }
  };
}
// Map/Set có trần số mục: ghi lại thì đưa mục lên cuối (LRU), vượt trần thì bỏ mục cũ nhất.
function setCapped(map, key, val, max) { map.delete(key); map.set(key, val); while (map.size > max) map.delete(map.keys().next().value); return val; }
function addCapped(set, val, max) { set.delete(val); set.add(val); while (set.size > max) set.delete(set.values().next().value); }
const CAP_STICKERS = 2000, CAP_SPRITE_META = 500, CAP_STICKER_KEYS = 2000, CAP_MSG_FLAGS = 5000, CAP_PEOPLE = 5000, CAP_WATCH_THREADS = 20, CAP_WATCH_MSGS = 50;
const MAX_VOICE_REC_MS = 10 * 60 * 1000;      // ghi âm tin thoại tự dừng + gửi sau 10 phút (khối ghi nằm trong RAM)
// ---- trạng thái ----------------------------------------------------------
const emptyPhoneLookup = () => ({ phone: "", resultPhone: "", loading: false, error: "", retryAfter: 0, notFound: false, profile: null, raw: null, expanded: false, reqSent: false, reqBusy: false, showRaw: false, seq: 0 });
const S = {
  tab: "chats", status: null, uid: "", mobileAccountUid: "", q: "",
  friends: [], groups: [], contactsErr: "", contactsMeta: null,
  conv: {}, convReady: false, sse: false, sseSeen: 0,
  filter: { chats: "all", contacts: "friends", calls: "all" }, kind: "all", cmenu: "friends", csort: "az", cfilter: "all",
  cur: null, msgs: [], files: {}, lastTime: 0, pollT: null, stick: true, info: false,
  unreadNewIds: [], unreadNewSet: new Set(), seenInflight: false,
  infoMediaTab: "media", infoMediaAll: false,
  hasMore: false, nextOffset: 0, loadingMore: false, chatSearch: { open: false, q: "", matches: [], idx: -1 },
  groupPins: null, pinExpanded: false, pinTopics: null, pinBoardVersion: 0,
  stickerUrls: new Map(), stickerSpriteMeta: new Map(), stickerCatLoaded: new Set(), stickerCatInflight: new Map(), stickerDetailInflight: new Map(), stickerDetailFetched: new Set(),
  calls: { active: null, calls: [] },
  vup: { id: "", data: null, busy: false, notedKey: "" },
  macVideoWin: { open: false, callId: "", title: "", dockedCallId: "", ready: false, lastStateSig: "" },
  catalog: null, svcGroup: "all", svcQ: "", svcOpen: null, svcShowDead: false, svcAdvanced: false, svcCollapsed: {}, svcContext: null, p2Screen: null, p2Group: "",
  chatSvcOpen: false, chatSvcMode: "thread", chatSvcAction: null, chatSvcMsg: null, chatSvcQ: "", composerSvcAction: null,
  setSec: "account", pending: [], replyTo: null, mentions: [], recalled: new Set(), deleted: new Set(), removedThreads: new Set(), reacts: {}, sel: null, ringId: "",
  watchOpen: null, watchMsgs: {}, rec: null, qrT: null, qrClient: null, qrGen: 0, sound: true, me: { avatar: "" }, people: new Map(), profileUntil: new Map(),
  feed: null, feedErr: "", feedLoading: false, feedFilter: "all", feedBlocked: new Set(),
  quickMsgs: null, quickMsgsUid: "", quickMsgsErr: "", qmIdx: 0,
  desktop: "", desktopDevs: null,
  send2meId: "", unpinnedLocal: new Set(), mutes: new Map(), syncingCloud: false,
  accounts: [],
  notif: { items: [], counts: null, unread: 0, filter: "all", loading: false, loaded: false, err: "" },
  phoneLookup: emptyPhoneLookup(),
  publicDomain: "",
};
const isMacDesktop = () => S.desktop === "macos";
const WEB_CALL_TOOLTIP = "Gọi điện cần đăng nhập kiểu PC";
const isWebSession = () => Boolean(S.status && String(S.status.client || "").toLowerCase() === "web");
const callErrText = (err) => (err === "goi_dien_can_dang_nhap_pc" ? WEB_CALL_TOOLTIP : (err || "không rõ"));
function clientKindSuffix(st) {
  const kind = String((st && st.client) || "").toLowerCase();
  if (kind === "pc") return " · PC";
  if (kind) return " · Web";
  return "";
}
const rowKey = (r) => (r.type || r.thread_type) + "|" + (r.id || r.thread_id);
const rowIdOf = (r) => String((r && (r.id || r.thread_id || r.userId || r.uid)) || "");
const rowTypeOf = (r) => (r && (r.type || r.thread_type)) || "user";
const isCloudRow = (r) => !!(r && rowTypeOf(r) !== "group" && (r.is_cloud || r.account_kind === "cloud" || (S.send2meId && rowIdOf(r) === S.send2meId)));
const isBotRow = (r) => !!(r && rowTypeOf(r) !== "group" && (r.is_bot || r.account_kind === "bot"));
const isOaRow = (r) => !!(r && rowTypeOf(r) !== "group" && (r.is_oa || isBotRow(r) || r.account_kind === "oa"));
const isVerifiedRow = (r) => !!(r && (r.verified || isCloudRow(r) || isBotRow(r) || isOaRow(r) || r.account_kind === "verified"));
const isSpecialRow = (r) => isCloudRow(r) || isOaRow(r) || isBotRow(r);
function specialKindLabel(r) {
  if (isCloudRow(r)) return "Cloud của tôi";
  if (isBotRow(r)) return "Zalo Bot · Đã xác thực";
  if (isOaRow(r)) return "Official Account · Đã xác thực";
  if (isVerifiedRow(r)) return "Đã xác thực";
  return "";
}
function isPinnedConv(c) {
  if (!c) return false;
  const k = rowKey(c);
  if (S.pins.has(k)) return true;
  const friendRow = rowOf(rowTypeOf(c), rowIdOf(c));
  const defaultPinned = isCloudRow(c) || Boolean(c.pinned_default) || isCloudRow(friendRow) || Boolean(friendRow && friendRow.pinned_default);
  return defaultPinned && !S.unpinnedLocal.has(k);
}
const allRows = () => [...S.friends, ...S.groups];
const rowOf = (type, id) => allRows().find((r) => r.type === type && r.id === String(id));
const unreadTotal = () => Object.values(S.conv).reduce((n, c) => n + ((typeof isConvMuted === "function" && isConvMuted(c.thread_type, c.thread_id)) ? 0 : (c.unread || 0)), 0);
const NAME_PLACEHOLDERS = new Set(["", "Tôi", "Người lạ", "Người dùng Ralo", "Nhóm Ralo", "Thành viên nhóm"]);
const isRealName = (v, id) => {
  const s = String(v == null ? "" : v).trim();
  return !!s && s !== String(id || "") && !NAME_PLACEHOLDERS.has(s);
};
const placeholderName = (type, stranger) => (type === "group" ? "Nhóm Ralo" : stranger ? "Người lạ" : "Người dùng Ralo");
function displayName(obj, opts) {
  const o = obj && typeof obj === "object" ? obj : { id: obj };
  const type = (opts && opts.type) || o.type || o.thread_type || "user";
  const id = String((opts && opts.id) || o.thread_id || o.id || o.userId || o.uid || o.sender_id || "");
  const row = id ? rowOf(type, id) : null;
  const cached = type === "user" && id ? S.people.get(id) : null;
  const conv = id ? S.conv[type + "|" + id] : null;
  const isCloud = isCloudRow(o) || isCloudRow(row) || isCloudRow(conv) || (type === "user" && !!id && !!S.send2meId && id === S.send2meId);
  const isBot = isBotRow(o) || isBotRow(row) || isBotRow(conv);
  const isOa = isOaRow(o) || isOaRow(row) || isOaRow(conv);
  if (isCloud || isBot || isOa) {
    if (row && isRealName(row.name, id)) return String(row.name).trim();
    if (cached && isRealName(cached.name, id)) return String(cached.name).trim();
    for (const cand of [o.peer, o.name, o.sender_name, o.displayName, o.dName, o.zaloName]) {
      if (isRealName(cand, id)) return String(cand).trim();
    }
    if (conv && isRealName(conv.name, id)) return String(conv.name).trim();
    return isCloud ? "My Documents" : isBot ? "Zalo Bot" : "Official Account";
  }
  if (type === "user" && id && S.uid && id === String(S.uid)) return (opts && opts.meName) ? (S.me.name || "Bạn") : "Bạn";
  if (row && isRealName(row.name, id)) return String(row.name).trim();
  if (cached && isRealName(cached.name, id)) return String(cached.name).trim();
  if (opts && opts.groupRow && Array.isArray(opts.groupRow.top_members)) {
    const gm = opts.groupRow.top_members.find((m) => m && String(m.id) === id);
    if (gm && isRealName(gm.name, id)) return String(gm.name).trim();
  }
  for (const cand of [o.peer, o.name, o.sender_name, o.displayName, o.dName, o.zaloName]) {
    if (isRealName(cand, id)) return String(cand).trim();
  }
  if (conv && isRealName(conv.name, id)) return String(conv.name).trim();
  if (opts && opts.inGroup) return "Thành viên nhóm";
  const stranger = Boolean((opts && opts.stranger) || o.stranger || (conv && conv.stranger) || (o.contact_status === "stranger") || (type === "user" && S.contactsMeta && !row && id && id !== String(S.uid || "")));
  return placeholderName(type, stranger);
}
const peerName = (c) => {
  const tid = String((c && c.thread_id) || "");
  if (c && isRealName(c.peer, tid)) return String(c.peer).trim();
  return displayName(c, { type: c && c.type === "group" ? "group" : "user", id: tid });
};
const strangerList = () => Object.values(S.conv).filter((c) => c.stranger && c.incoming_count !== 0 && !isSpecialRow(c) && !isSpecialRow(convRow(c)));

// ---- tiện ích --------------------------------------------------------------
function toast(text, ms) {
  const t = $("toast"); t.textContent = text; t.hidden = false;
  clearTimeout(toast._t); toast._t = setTimeout(() => { t.hidden = true; }, ms || 3600);
}
function showUiModal(msg, opts) {
  const old = $("ui-modal-dlg");
  if (old) { if (old._cancel) old._cancel(); else old.remove(); }
  const isPrompt = !!(opts && opts.prompt);
  return new Promise((resolve) => {
    let settled = false;
    const inp = isPrompt ? h("input", { type: "text", class: "ui-modal-in", value: opts.defVal == null ? "" : String(opts.defVal) }) : null;
    const done = (val) => {
      if (settled) return;
      settled = true;
      document.removeEventListener("keydown", onKey, true);
      dlg.remove();
      resolve(val);
    };
    const cancelBtn = h("button", { type: "button", class: "btn", onclick: () => done(isPrompt ? null : false) }, "Huỷ");
    const okBtn = h("button", { type: "button", class: "btn primary", onclick: () => done(isPrompt ? inp.value : true) }, "Đồng ý");
    const onKey = (e) => {
      if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); done(isPrompt ? null : false); }
      else if (e.key === "Enter" && e.target !== cancelBtn) { e.preventDefault(); e.stopPropagation(); done(isPrompt ? inp.value : true); }
    };
    const dlg = h("div", { class: "fwd-dlg", id: "ui-modal-dlg", role: "dialog", "aria-modal": "true" },
      h("div", { class: "fwd-box" },
        h("p", { class: "ui-modal-msg" }, String(msg || "")),
        inp,
        h("div", { class: "wp-actions" }, cancelBtn, okBtn)));
    dlg._cancel = () => done(isPrompt ? null : false);
    document.body.append(dlg);
    document.addEventListener("keydown", onKey, true);
    if (inp) inp.focus(); else okBtn.focus();
  });
}
function uiConfirm(msg) {
  if (!isMacDesktop()) return Promise.resolve(window.confirm(msg));
  return showUiModal(msg, { prompt: false });
}
function uiPrompt(msg, defVal = "") {
  if (!isMacDesktop()) return Promise.resolve(window.prompt(msg, defVal));
  return showUiModal(msg, { prompt: true, defVal });
}
if (typeof window !== "undefined" && window.RaloTimeline && typeof window.RaloTimeline.init === "function") {
  window.RaloTimeline.init({ api, apiForm, withAcct, h, uiConfirm, toast, S, onMobileStatus });
}
function secretInput(input) {
  input.dataset.secret = "true";
  const btn = h("button", { type: "button", class: "secret-eye", "aria-label": "Hiện mật khẩu", "aria-pressed": "false", title: "Hiện / ẩn giá trị" }, svg("eye"));
  btn.addEventListener("click", () => {
    if (input.type === "password") {
      input.type = "text";
      btn.setAttribute("aria-pressed", "true");
      btn.setAttribute("aria-label", "Ẩn mật khẩu");
      btn.replaceChildren(svg("eye_off"));
    } else {
      input.type = "password";
      btn.setAttribute("aria-pressed", "false");
      btn.setAttribute("aria-label", "Hiện mật khẩu");
      btn.replaceChildren(svg("eye"));
    }
  });
  return h("div", { class: "secret-wrap" }, input, btn);
}
async function copyText(text, what) {
  try { await navigator.clipboard.writeText(text); toast("Đã sao chép " + (what || "")); }
  catch (e) { const ta = h("textarea", { style: "position:fixed;opacity:0" }); ta.value = text; document.body.append(ta); ta.select(); try { document.execCommand("copy"); toast("Đã sao chép " + (what || "")); } catch (e2) { toast("Không sao chép được", 4000); } ta.remove(); }
}
function initials(name, id) {
  const w = String(name || "").trim().split(/\s+/).filter(Boolean);
  if (!w.length) return "?";
  return ((w[0][0] || "") + (w.length > 1 ? w[w.length - 1][0] : "")).toUpperCase();
}
function hue(id) { let x = 0; for (const c of String(id)) x = (x * 31 + c.charCodeAt(0)) % 360; return x; }
function avatarSig(row, cls) {
  const r = row || {};
  const id = String(r.id || r.thread_id || "");
  const avSrc = safeUrl(r.avatar);
  if (!avSrc && r.type === "group" && (r.top_members || []).length) {
    const members = r.top_members.slice(0, 4).map((m) => personOf(m, r));
    return "mosaic|" + (cls || "") + "|" + id + "|" + members.map((m) => avatarSig(m, "")).join(";");
  }
  const cloud = isCloudRow(r) ? "1" : "0", bot = isBotRow(r) ? "1" : "0", ver = isVerifiedRow(r) ? "1" : "0";
  const txt = avSrc || cloud === "1" || bot === "1" ? "" : initials(r.name, id);
  return (cls || "") + "|" + id + "|" + avSrc + "|" + cloud + bot + ver + "|" + txt;
}
function avatar(row, cls) {
  const r = row || {};
  const id = r.id || r.thread_id || "";
  const avSrc = safeUrl(r.avatar);
  const a = h("span", { class: "av " + (cls || ""), style: "--h:" + hue(id) });
  if (a.dataset) a.dataset.avSig = avatarSig(r, cls);
  if (!avSrc && r.type === "group" && (r.top_members || []).length) {
    const members = r.top_members.slice(0, 4).map((m) => personOf(m, r));
    a.classList.add("mosaic"); a.dataset.count = String(members.length);
    a.append(...members.map((m) => avatar(m))); return a;
  }
  const cloud = isCloudRow(r), bot = isBotRow(r), ver = isVerifiedRow(r);
  const addBadge = () => {
    if (!ver) return;
    a.classList.add("av-verified");
    a.append(h("span", { class: "vbadge", title: "Tài khoản xác thực", "aria-label": "Đã xác thực" }, svg("verified")));
  };
  const fb = () => {
    if (cloud) { a.classList.add("av-cloud"); a.append(svg("cloud_folder")); }
    else if (bot) { a.classList.add("av-bot"); a.append(svg("bot")); }
    else { a.textContent = initials(r.name, id); }
  };
  if (avSrc) {
    const img = h("img", { src: avSrc, alt: "", loading: "lazy", referrerpolicy: "no-referrer" });
    img.addEventListener("error", () => { img.remove(); fb(); if (ver && (!a.querySelector || !a.querySelector(".vbadge"))) addBadge(); });
    a.append(img);
  } else {
    fb();
  }
  addBadge();
  return a;
}
function syncAvatarEl(oldAv, row, cls) {
  if (!oldAv) return null;
  const sig = avatarSig(row, cls);
  if (oldAv.dataset && oldAv.dataset.avSig === sig) return oldAv;
  const next = avatar(row, cls);
  if (oldAv.id) next.id = oldAv.id;
  replaceDomNode(oldAv.parentNode, oldAv, next);
  return next;
}
const pad = (n) => String(n).padStart(2, "0");
function fmtTime(sec) { if (!sec) return ""; const d = new Date(Number(sec) * 1000); return pad(d.getHours()) + ":" + pad(d.getMinutes()); }
function fmtRel(sec) {
  if (!sec) return "";
  const diff = Math.max(0, Date.now() / 1000 - Number(sec));
  if (diff < 45) return "Vài giây";
  if (diff < 3600) return Math.max(1, Math.round(diff / 60)) + " phút";
  if (diff < 86400) return Math.round(diff / 3600) + " giờ";
  const d = new Date(Number(sec) * 1000); return pad(d.getDate()) + "/" + pad(d.getMonth() + 1);
}
function fmtDay(sec) {
  const d = new Date(Number(sec) * 1000), n = new Date(), y = new Date(Date.now() - 864e5);
  if (d.toDateString() === n.toDateString()) return "Hôm nay";
  if (d.toDateString() === y.toDateString()) return "Hôm qua";
  return pad(d.getDate()) + "/" + pad(d.getMonth() + 1) + "/" + d.getFullYear();
}
const fmtDT = (sec) => (sec ? fmtDay(sec) + " " + fmtTime(sec) : "");
const fmtDur = (sec) => { sec = Math.max(0, Math.round(sec)); return pad(Math.floor(sec / 60)) + ":" + pad(sec % 60); };
function fmtSize(n) { n = Number(n); if (!n) return ""; return n < 1024 ? n + " B" : n < 1048576 ? (n / 1024).toFixed(1) + " KB" : (n / 1048576).toFixed(1) + " MB"; }
const typeParam = () => (S.cur && S.cur.type === "group" ? "group" : "user");
const plain = (s) => String(s || "").normalize("NFD").replace(/[̀-ͯ]/g, "").replace(/đ/gi, "d").toLowerCase();

// ---- thu phóng theo thiết bị ----------------------------------------------------
// Cỡ giao diện = hệ số nhân của font-size gốc (mọi kích thước dùng rem). "Tự động" tính từ độ rộng
// khung nhìn + kiểu con trỏ; người dùng chọn tay thì nhớ riêng từng thiết bị (localStorage).
// Điểm gãy bố cục (data-bp) tính theo độ rộng ĐÃ chia hệ số, nên thu phóng không làm vỡ bố cục.
const root = document.documentElement;
const FSIZE_FALLBACK = { sm: 14, md: 16, lg: 18, xl: 20 };
function scalePref() {
  if (window.Look && typeof Look.get === "function") {
    const f = Look.get().fsize;
    if (f === "auto" || FSIZE_FALLBACK[f]) return f;
  }
  return "auto";
}
function autoScale() {
  const w = Number(window.innerWidth), touch = matchMedia("(pointer: coarse)").matches;
  const px = (window.Look && typeof Look.autoFontPx === "function")
    ? Look.autoFontPx(w, touch)
    : (!(w > 0) ? 16 : w <= 900 ? Math.round((w < 380 ? 15.04 : 16) * (touch ? 1.06 : 1) * 100) / 100 : Math.round(Math.max(16, Math.min(18, 12.2 + 0.003 * w)) * 100) / 100);
  return px / 16;
}
function applyScale() {
  const pref = scalePref();
  const fixed = FSIZE_FALLBACK[pref];
  const px = fixed || (autoScale() * 16);
  const s = px / 16;
  const pxStr = (fixed ? String(fixed) : px.toFixed(2)) + "px";
  root.dataset.fsize = pref;
  if (root.style && typeof root.style.setProperty === "function") root.style.setProperty("font-size", pxStr);
  root.style.fontSize = pxStr;
  const eff = window.innerWidth / s;
  root.dataset.bp = eff <= 900 ? "phone" : eff < 1280 ? "mid" : "wide";
  root.dataset.dev = matchMedia("(pointer: coarse)").matches ? "touch" : "pointer";
  syncInfo();
}
let scaleT; window.addEventListener("resize", () => { clearTimeout(scaleT); scaleT = setTimeout(applyScale, 120); });
window.addEventListener("orientationchange", () => setTimeout(applyScale, 200));
function setScale(v) {
  const next = (v === "auto" || FSIZE_FALLBACK[v]) ? v : "auto";
  if (window.Look && typeof Look.set === "function") { Look.set({ fsize: next }); }
  applyScale();
}
function applyTheme(t) { if (window.Look) { Look.set({ theme: t }); return; } root.dataset.theme = t; try { localStorage.setItem("zalo-theme", t); } catch (e) { /* riêng tư */ } }

// Hàng chip cuộn ngang (nhóm dịch vụ, mục cài đặt, bộ lọc…) bị DỰNG LẠI mỗi lần chọn nên thanh trượt về đầu và chip vừa chọn bị khuất (ảnh chủ máy 14/11).
// Một bộ quan sát chung: hàng chip nào vừa được chèn vào trang thì cuộn để chip đang chọn nằm giữa tầm nhìn — không phải sửa từng trang.
function centerSelectedChip(c) {
  if (c.scrollWidth <= c.clientWidth + 1) return;
  const sel = c.querySelector('[aria-pressed="true"],[aria-selected="true"]'); if (!sel) return;
  const cr = c.getBoundingClientRect(), sr = sel.getBoundingClientRect();
  c.scrollLeft += sr.left - cr.left - (c.clientWidth - sr.width) / 2;
}
new MutationObserver((muts) => {
  for (const m of muts) for (const n of m.addedNodes) {
    if (n.nodeType !== 1) continue;
    if (n.classList.contains("chips")) centerSelectedChip(n);
    for (const c of n.querySelectorAll(".chips")) centerSelectedChip(c);
  }
}).observe(document.body, { childList: true, subtree: true });

// ---- menu nổi ----------------------------------------------------------------------
let popEl = null;
function closePop() {
  if (popEl) { popEl.remove(); popEl = null; }
  if (typeof window !== "undefined") {
    if (window.RaloAiSettings && typeof window.RaloAiSettings.closeFeaturesMenu === "function") window.RaloAiSettings.closeFeaturesMenu();
    if (window.RaloAiChat && typeof window.RaloAiChat.closeComposerMenu === "function") window.RaloAiChat.closeComposerMenu();
  }
}
function popup(anchor, items, opts) {
  closePop();
  const el = h("div", { class: "pop", role: "menu" }, items.map((it) => {
    if (it === "-") return h("hr");
    if (it && (it.avatarRow || it.sub || it.badge)) {
      const badgeNum = Number(it.badge || 0);
      return h("button", { type: "button", role: "menuitem", class: "pop-acc" + (it.red ? " red" : ""), onclick: () => { closePop(); it.run(); } },
        it.avatarRow ? avatar(it.avatarRow, "sm") : (it.icon ? svg(it.icon) : null),
        h("span", { class: "pop-acc-main" },
          h("span", { class: "pop-acc-name" }, it.label),
          it.sub ? h("span", { class: "pop-acc-sub" }, it.sub) : null),
        badgeNum > 0 ? h("span", { class: "pop-acc-badge" }, badgeNum > 99 ? "99+" : String(badgeNum)) : null);
    }
    return h("button", { type: "button", role: "menuitem", class: it.red ? "red" : "", onclick: () => { closePop(); it.run(); } }, it.icon ? svg(it.icon) : null, it.label);
  }));
  document.body.append(el); popEl = el;
  const r = anchor.getBoundingClientRect(), w = el.offsetWidth, hgt = el.offsetHeight;
  let left = (opts && opts.right) ? r.right + 6 : r.left, top = (opts && opts.up) ? r.bottom - hgt : r.bottom + 4;
  left = Math.max(8, Math.min(left, window.innerWidth - w - 8)); top = Math.max(8, Math.min(top, window.innerHeight - hgt - 8));
  el.style.left = left + "px"; el.style.top = top + "px";
  el.querySelector("button") && el.querySelector("button").focus();
}
document.addEventListener("click", (e) => { if (popEl && !popEl.contains(e.target) && !e.target.closest("[data-pop]")) closePop(); });
document.addEventListener("keydown", (e) => { if (e.key === "Escape") closePop(); });

// ---- điều hướng ---------------------------------------------------------------------
const WIDE = new Set(["feed", "timeline", "services", "settings", "cloud", "notifications"]);
const LIST_TABS = new Set(["chats", "contacts", "calls"]);
function syncRailButtons(tab) {
  const btns = [...document.querySelectorAll(".rail-btn[data-tab]")];
  const cog = $("btn-cog");
  if (cog) btns.push(cog);
  for (const b of btns) {
    const active = b === cog ? tab === "settings" : (b.dataset && b.dataset.tab === tab);
    if (active) b.setAttribute("aria-current", "page");
    else b.removeAttribute("aria-current");
    if (b.classList && b.classList.toggle) b.classList.toggle("is-active", active);
    const curSvg = b.querySelector ? (b.querySelector("svg.i") || b.querySelector("svg")) : null;
    const base = (b.dataset && b.dataset.icon) || (curSvg && (curSvg.getAttribute("data-base-i") || curSvg.getAttribute("data-i") || "").replace(/_fill$/, ""));
    if (base) {
      if (b.dataset) b.dataset.icon = base;
      const target = active && ICONS[base + "_fill"] ? base + "_fill" : base;
      const filled = active && target.endsWith("_fill");
      if (curSvg && curSvg.getAttribute("data-i") !== target) {
        const next = svg(target);
        next.setAttribute("data-base-i", base);
        if (filled) next.classList.add("is-filled");
        if (curSvg.replaceWith) curSvg.replaceWith(next);
      } else if (curSvg) {
        curSvg.setAttribute("data-base-i", base);
        if (curSvg.classList && curSvg.classList.toggle) curSvg.classList.toggle("is-filled", filled);
      }
    }
  }
}
function setTab(tab) {
  S.tab = tab; closePop();
  const app = $("app"); app.dataset.tab = tab;
  syncRailButtons(tab);
  S.q = ""; $("q").value = "";
  if (WIDE.has(tab)) { app.dataset.pane = "main"; showPane("pane-" + tab); }
  else {
    app.dataset.pane = "list";
    showPane(tab === "calls" ? "pane-calls" : tab === "contacts" ? "pane-contacts" : S.cur ? "pane-chat" : "pane-empty");
    renderChips(); renderList();
    if (tab === "calls") renderCallsPage();
    if (tab === "contacts") renderContactsPage();
  }
  if (tab === "services") renderServices();
  if (tab === "settings") renderSettings();
  if (tab === "feed") renderFeed();
  if (tab === "timeline" && typeof window !== "undefined" && window.RaloTimeline) {
    if (typeof window.RaloTimeline.init === "function") window.RaloTimeline.init({ api, apiForm, withAcct, h, uiConfirm, toast, S, onMobileStatus });
    if (typeof window.RaloTimeline.render === "function") window.RaloTimeline.render();
  } else if (tab !== "timeline" && typeof window !== "undefined" && window.RaloTimeline && typeof window.RaloTimeline.onLeave === "function") {
    window.RaloTimeline.onLeave();
  }
  if (tab === "watch") renderWatch();
  if (tab === "cloud") renderCloud();
  if (tab === "notifications") renderNotifications();
  syncInfo();
  if (tab === "chats" && S.cur) onVisibilityOrFocus();
}
function showPane(id) { document.querySelectorAll(".pane").forEach((p) => p.classList.toggle("on", p.id === id)); }
function revokeMsgUrls(list) {
  if (typeof URL === "undefined" || !URL.revokeObjectURL) return;
  for (const m of list || []) if (m && m.localUrl) { try { URL.revokeObjectURL(m.localUrl); } catch (e) {} }
}
function toList() {
  $("app").dataset.pane = "list";
  if (S.tab === "chats") {
    releaseMsgMedia(); revokeMsgUrls(S.msgs); S.cur = null; S.msgs = [];
    if (typeof closeChatSvcPanel === "function") closeChatSvcPanel();
    if (typeof closeComposerSvcForm === "function") closeComposerSvcForm();
    if (typeof setStickBottom === "function") setStickBottom(false, { cancelSmooth: true });
    if (typeof resetScrollDownState === "function") resetScrollDownState();
    cancelRecord(); stopPoll(); history.replaceState(null, "", location.pathname); showPane("pane-empty"); renderList(); syncInfo();
  }
}

// ---- danh sách bên trái ----------------------------------------------------------------
function renderChips() {
  const box = $("chips"); box.replaceChildren();
  if (S.tab === "chats") {
    const cats = [["all", "Tất cả", "chat"], ["unread", "Chưa đọc", "bell"], ["user", "Cá nhân", "user"], ["group", "Nhóm", "users"], ["stranger", "Người lạ", "userplus"]];
    box.append(h("div", { class: "chips cat-chips", role: "group", "aria-label": "Phân loại" },
      cats.map(([id, label, icon]) => {
        const active = id === "unread" ? S.filter.chats === "unread" : (S.filter.chats === "all" && S.kind === id);
        return h("button", { class: "chip", type: "button", "data-cat": id, "aria-pressed": String(active), onclick: () => {
          if (id === "unread") { S.filter.chats = "unread"; S.kind = "all"; }
          else { S.filter.chats = "all"; S.kind = id; }
          renderChips(); renderList();
        } }, svg(icon), label);
      })));
  } else if (S.tab === "calls") {
    box.append(h("div", { class: "chips", style: "padding-bottom:.5rem" }, ...[["all", "Tất cả", "phone"], ["missed", "Nhỡ / lỗi", "hang"]].map(([id, label, icon]) =>
      h("button", { class: "chip", type: "button", "aria-pressed": String(S.filter.calls === id), onclick: () => { S.filter.calls = id; renderChips(); renderCallRows($("list")); renderCallsPage(); } }, svg(icon), label))));
  }
}
function convRow(c) {
  const tid = String(c.thread_id || "");
  const row = rowOf(c.thread_type, tid) || { id: tid, type: c.thread_type, name: "", avatar: "" };
  const cached = c.thread_type === "user" ? S.people.get(tid) : null;
  let realName = "";
  if (isRealName(row.name, tid)) realName = String(row.name).trim();
  else if (cached && isRealName(cached.name, tid)) realName = String(cached.name).trim();
  else if (isRealName(c.name, tid)) realName = String(c.name).trim();
  const merged = Object.assign({}, row, {
    name: realName,
    avatar: row.avatar || c.avatar || (cached && cached.avatar) || "",
    ...(c.account_kind || row.account_kind ? { account_kind: c.account_kind || row.account_kind } : {}),
    ...((c.is_cloud || row.is_cloud) ? { is_cloud: true } : {}),
    ...((c.is_oa || row.is_oa) ? { is_oa: true } : {}),
    ...((c.is_bot || row.is_bot) ? { is_bot: true } : {}),
    ...((c.verified || row.verified) ? { verified: true } : {}),
    ...(c.description || row.description ? { description: c.description || row.description } : {}),
    ...((c.pinned_default || row.pinned_default) ? { pinned_default: true } : {}),
  });
  merged.stranger = isSpecialRow(merged) ? false : !!c.stranger;
  return merged;
}
const convName = (c) => displayName(c, { type: c.thread_type, id: c.thread_id, stranger: !!c.stranger });
function matchesQuery(r, q, extraText) {
  if (!q) return true;
  const idStr = String((r && (r.id || r.thread_id)) || "");
  if (idStr.includes(q)) return true;
  if (plain(displayName(r)).includes(q)) return true;
  if (plain((r && r.description) || "").includes(q)) return true;
  if (plain(specialKindLabel(r)).includes(q)) return true;
  if (extraText && plain(extraText).includes(q)) return true;
  return false;
}
function rankOfRow(r) {
  if (isCloudRow(r)) return 0;
  if (isSpecialRow(r) || isVerifiedRow(r)) return 1;
  return 2;
}
function convSubtitle(c, row) {
  if (isCloudRow(row) && !c.last_text) return "Cloud của tôi · Lưu trữ tài liệu & ghi chú";
  if ((isOaRow(row) || isBotRow(row)) && !c.last_text && row.description) return row.description;
  let prefix = "";
  if (c.last_out) prefix = "Bạn: ";
  else if (c.thread_type === "group" && c.last_sender_name) prefix = c.last_sender_name + ": ";
  return prefix + (c.last_text || "");
}
function syncListFoot(count, total) {
  const foot = $("list-foot");
  if (!foot) return;
  const cntText = count + " hội thoại" + (total ? " · " + total + " chưa đọc" : "");
  const sseText = S.sse ? "tức thì" : "đang nối…";
  if (canPatchDom(foot) && foot.querySelector) {
    const cntEl = foot.querySelector(".foot-cnt");
    const liveEl = foot.querySelector(".live");
    const sseEl = foot.querySelector(".foot-sse");
    if (cntEl && liveEl && sseEl) {
      if (cntEl.textContent !== cntText) cntEl.textContent = cntText;
      if (liveEl.classList && liveEl.classList.toggle) liveEl.classList.toggle("off", !S.sse);
      if (sseEl.textContent !== sseText) sseEl.textContent = sseText;
      return;
    }
  }
  foot.replaceChildren(
    h("span", { class: "foot-cnt" }, cntText),
    h("span", { class: "pill" }, h("span", { class: "live" + (S.sse ? "" : " off") }), h("span", { class: "foot-sse" }, sseText))
  );
}
function patchListFootStatus() {
  if (S.tab !== "chats") return;
  const foot = $("list-foot");
  if (!foot || !foot.querySelector) return;
  const liveEl = foot.querySelector(".live");
  const sseEl = foot.querySelector(".foot-sse");
  if (!liveEl || !sseEl) return renderList();
  if (liveEl.classList && liveEl.classList.toggle) liveEl.classList.toggle("off", !S.sse);
  const sseText = S.sse ? "tức thì" : "đang nối…";
  if (sseEl.textContent !== sseText) sseEl.textContent = sseText;
}
function convRowParts(c) {
  const row = convRow(c), unread = c.unread > 0, special = isSpecialRow(row), pinned = isPinnedConv(c);
  const muted = typeof isConvMuted === "function" && isConvMuted(c.thread_type, c.thread_id);
  const name = convName(c), sub = convSubtitle(c, row), timeStr = fmtRel(c.last_ts);
  const cur = Boolean(S.cur && rowKey(S.cur) === rowKey(c));
  const isStranger = Boolean(row.stranger && !special);
  const nameSig = (pinned ? "1" : "0") + "|" + name;
  const subSig = (isStranger ? "1" : "0") + "|" + sub;
  return { row, unread, muted, pinned, name, sub, timeStr, cur, isStranger, nameSig, subSig };
}
function buildConvLi(c, p) {
  const li = h("li", { "data-conv-key": rowKey(c), "data-ts": String(c.last_ts || 0) });
  li._row = p.row;
  const nameEl = h("span", { class: "row-name", "data-sig": p.nameSig }, p.pinned ? h("span", { class: "pinmark", title: "Đã ghim", "aria-label": "Đã ghim" }, "📌 ") : null, p.name);
  const timeEl = h("span", { class: "row-time" }, p.timeStr);
  const subEl = h("div", { class: "row-sub", "data-sig": p.subSig }, p.isStranger ? h("span", { class: "pill warn", style: "margin-right:.375rem" }, "Người lạ") : null, p.sub);
  const badgeText = c.unread > 99 ? "99+" : c.unread;
  const badgeEl = p.unread ? h("span", { class: "badge" + (p.muted ? " muted" : ""), "aria-label": c.unread + " tin chưa đọc" }, badgeText) : null;
  const btn = h("button", {
    class: "row" + (p.unread ? " unread" : "") + (p.muted ? " muted" : ""),
    type: "button",
    "aria-current": p.cur ? "true" : null,
    onclick: () => openThread(li._row),
  }, avatar(p.row), h("div", { class: "row-main" }, h("div", { class: "row-top" }, nameEl, timeEl), subEl), badgeEl);
  li.append(btn);
  return li;
}
function patchConvLi(li, c, p) {
  li._row = p.row;
  if (li.dataset) li.dataset.ts = String(c.last_ts || 0);
  const btn = li.firstChild;
  if (!btn) return;
  if (btn.classList && btn.classList.toggle) {
    btn.classList.toggle("unread", p.unread);
    btn.classList.toggle("muted", !!p.muted);
  }
  if (p.cur) btn.setAttribute("aria-current", "true");
  else btn.removeAttribute("aria-current");
  const avEl = btn.querySelector ? btn.querySelector(":scope > .av") : null;
  if (avEl) syncAvatarEl(avEl, p.row, "");
  const nameEl = btn.querySelector ? btn.querySelector(".row-name") : null;
  if (nameEl && (!nameEl.dataset || nameEl.dataset.sig !== p.nameSig)) {
    if (nameEl.dataset) nameEl.dataset.sig = p.nameSig;
    nameEl.replaceChildren(...[p.pinned ? h("span", { class: "pinmark", title: "Đã ghim", "aria-label": "Đã ghim" }, "📌 ") : null, p.name].filter(Boolean));
  }
  const timeEl = btn.querySelector ? btn.querySelector(".row-time") : null;
  if (timeEl && timeEl.textContent !== p.timeStr) timeEl.textContent = p.timeStr;
  const subEl = btn.querySelector ? btn.querySelector(".row-sub") : null;
  if (subEl && (!subEl.dataset || subEl.dataset.sig !== p.subSig)) {
    if (subEl.dataset) subEl.dataset.sig = p.subSig;
    subEl.replaceChildren(...[p.isStranger ? h("span", { class: "pill warn", style: "margin-right:.375rem" }, "Người lạ") : null, p.sub].filter(Boolean));
  }
  const badgeEl = btn.querySelector ? btn.querySelector(".badge") : null;
  if (p.unread) {
    const bText = c.unread > 99 ? "99+" : String(c.unread);
    const bLabel = c.unread + " tin chưa đọc";
    if (badgeEl) {
      if (badgeEl.textContent !== bText) badgeEl.textContent = bText;
      if (badgeEl.getAttribute("aria-label") !== bLabel) badgeEl.setAttribute("aria-label", bLabel);
      if (badgeEl.classList && badgeEl.classList.toggle) badgeEl.classList.toggle("muted", !!p.muted);
    } else {
      btn.append(h("span", { class: "badge" + (p.muted ? " muted" : ""), "aria-label": bLabel }, bText));
    }
  } else if (badgeEl) {
    removeDomNode(btn, badgeEl);
  }
}
function patchListTimes() {
  if (S.tab !== "chats") return;
  const ul = $("list");
  if (!ul || !ul.children) return;
  for (const li of [...ul.children]) {
    const key = li.dataset && li.dataset.convKey;
    if (!key) continue;
    const c = S.conv[key];
    if (!c) continue;
    const tEl = li.querySelector && li.querySelector(".row-time");
    if (!tEl) continue;
    const next = fmtRel(c.last_ts);
    if (tEl.textContent !== next) tEl.textContent = next;
  }
}
function renderList() {
  const ul = $("list"), foot = $("list-foot");
  $("btn-reload").hidden = !(S.tab === "chats" || S.tab === "contacts");
  $("q").parentElement.parentElement.hidden = !LIST_TABS.has(S.tab);
  if (S.tab === "calls") { if (ul.dataset) ul.dataset.mode = "calls"; foot.replaceChildren(); return renderCallRows(ul); }
  if (S.tab === "contacts") { if (ul.dataset) ul.dataset.mode = "contacts"; foot.replaceChildren(); return renderContactMenu(ul); }
  const q = plain(S.q.trim());
  let list = Object.values(S.conv).filter((c) => c.count !== 0 || isCloudRow(c));
  if (S.filter.chats === "unread") list = list.filter((c) => c.unread > 0);
  if (S.kind === "user") list = list.filter((c) => c.thread_type === "user");
  if (S.kind === "group") list = list.filter((c) => c.thread_type === "group");
  if (S.kind === "stranger") list = list.filter((c) => c.stranger && !isSpecialRow(c) && !isSpecialRow(convRow(c)));
  if (q) list = list.filter((c) => matchesQuery(convRow(c), q, [convName(c), c.last_text].filter(Boolean).join(" ")));
  list.sort((a, b) => {
    const pinDiff = isPinnedConv(b) - isPinnedConv(a);
    if (pinDiff) return pinDiff;
    const ra = convRow(a), rb = convRow(b);
    const cloudPinDiff = (isCloudRow(rb) && isPinnedConv(b)) - (isCloudRow(a) && isPinnedConv(a));
    if (cloudPinDiff) return cloudPinDiff;
    return (b.last_ts || 0) - (a.last_ts || 0);
  });   // ghim lên đầu
  if (!q && canPatchDom(ul)) {
    if (!ul.dataset || ul.dataset.mode !== "chats") {
      ul.replaceChildren();
      if (ul.dataset) ul.dataset.mode = "chats";
    }
    if (!list.length) {
      let emptyText = "Chưa có tin nhắn nào.";
      if (S.contactsErr) emptyText = S.contactsErr;
      else if (S.filter.chats === "unread") emptyText = "Không có tin chưa đọc.";
      const emptySig = emptyText + "|" + (S.filter.chats !== "unread" ? "1" : "0");
      const curNote = ul.children.length === 1 && ul.children[0].dataset && ul.children[0].dataset.emptySig;
      if (curNote !== emptySig) {
        ul.replaceChildren(h("li", { class: "list-note", "data-empty-sig": emptySig }, emptyText,
          S.filter.chats !== "unread" ? h("div", { style: "margin-top:.75rem" }, h("button", { class: "btn", type: "button", onclick: () => setTab("contacts") }, "Mở danh bạ")) : null));
      }
      syncListFoot(0, unreadTotal());
      return;
    }
    const desiredKeys = new Set(list.map((c) => rowKey(c)));
    const byKey = new Map();
    for (const child of [...ul.children]) {
      const k = child.dataset && child.dataset.convKey;
      if (!k || !desiredKeys.has(k) || byKey.has(k)) removeDomNode(ul, child);
      else byKey.set(k, child);
    }
    for (let i = 0; i < list.length; i++) {
      const c = list[i], k = rowKey(c), p = convRowParts(c);
      let li = byKey.get(k);
      if (li) {
        patchConvLi(li, c, p);
      } else {
        li = buildConvLi(c, p);
        byKey.set(k, li);
      }
      const atIdx = ul.children[i] || null;
      if (atIdx !== li) ul.insertBefore(li, atIdx);
    }
    syncListFoot(list.length, unreadTotal());
    return;
  }
  if (ul.dataset) ul.dataset.mode = "chats-full";
  ul.replaceChildren();
  for (const c of list) {
    ul.append(buildConvLi(c, convRowParts(c)));
  }
  if (q) {   // tìm cả trong danh bạ để bắt đầu trò chuyện mới
    const have = new Set(list.map((c) => c.thread_type + "|" + c.thread_id));
    const more = allRows()
      .map((r, idx) => ({ r, idx, rk: rankOfRow(r) }))
      .filter(({ r }) => !have.has(rowKey(r)) && matchesQuery(r, q))
      .sort((a, b) => (a.rk - b.rk) || (a.idx - b.idx))
      .slice(0, 30)
      .map(({ r }) => r);
    if (more.length) ul.append(h("li", { class: "list-note", style: "text-align:left;margin:.75rem 1rem .25rem" }, "Trong danh bạ"));
    for (const r of more) {
      const subText = r.type === "group" ? "Nhóm" : (r.description || specialKindLabel(r) || ("Bạn bè · " + r.id));
      ul.append(h("li", {}, h("button", { class: "row", type: "button", onclick: () => openThread(r) }, avatar(r), h("div", { class: "row-main" }, h("div", { class: "row-name" }, displayName(r)), h("div", { class: "row-sub" }, subText)))));
    }
  }
  if (!ul.children.length) {
    let emptyText = "Chưa có tin nhắn nào.";
    if (S.contactsErr) emptyText = S.contactsErr;
    else if (S.filter.chats === "unread") emptyText = "Không có tin chưa đọc.";
    else if (q) emptyText = "Không tìm thấy kết quả.";
    ul.append(h("li", { class: "list-note" }, emptyText,
      !q && S.filter.chats !== "unread" ? h("div", { style: "margin-top:.75rem" }, h("button", { class: "btn", type: "button", onclick: () => setTab("contacts") }, "Mở danh bạ")) : null));
  }
  syncListFoot(list.length, unreadTotal());
}
function renderBadges() {
  const total = unreadTotal(), dot = $("dot-chats");
  dot.hidden = total <= 0; dot.textContent = total > 99 ? "99+" : String(total);
  document.title = (total > 0 ? "(" + total + ") " : "") + "Ralo";
  // P3-5: app macOS — đẩy số chưa đọc lên badge Dock (chỉ gửi khi số đổi).
  // typeof-guard: một số test eval renderBadges tách rời khỏi app.js.
  if (typeof macVideoWinSupported === "function" && macVideoWinSupported() && S.macBadgeCount !== total) {
    S.macBadgeCount = total;
    postMacIpc({ type: "set_notification_badge", count: total });
  }
  try {
    if (typeof navigator !== "undefined" && navigator.setAppBadge) {
      if (total > 0) navigator.setAppBadge(total).catch(() => {});
      else if (navigator.clearAppBadge) navigator.clearAppBadge().catch(() => {});
      else navigator.setAppBadge(0).catch(() => {});
    }
  } catch (e) { /* trình duyệt không hỗ trợ app badge */ }
}

// ---- khung chat --------------------------------------------------------------------------------
// ---- Hình nền khung chat theo hội thoại + mặc định (wallpaper.js dùng chung với Tele; lưu theo tài khoản trên máy chủ) ----
S.wp = { chats: {}, default: null };
const wpUrl = (file) => withAcct((window.__zIng || "") + "/api/settings/wallpapers/image/" + file);
const wpPackUrl = (file) => withAcct((window.__zIng || "") + (file && file.slice(0, 3) === "tg_" ? "/api/settings/wallpapers/tele/" : "/api/settings/wallpapers/pack/") + file);
const wpTeleUrl = (file) => withAcct((window.__zIng || "") + "/api/settings/wallpapers/tele/" + file);
if (window.Wallpaper && Wallpaper.setPackUrl) Wallpaper.setPackUrl(wpPackUrl);
if (window.Wallpaper && Wallpaper.setTeleUrl) Wallpaper.setTeleUrl(wpTeleUrl);
const wpKey = (cur) => (cur.type === "group" ? "group|" : "user|") + cur.id;
function applyWallpaper() {
  if (!window.Wallpaper) return;
  const wrap = Wallpaper.mount($("msgs"));
  Wallpaper.show(wrap, S.cur ? Wallpaper.resolve(S.wp, S.cur.type === "group" ? "group" : "user", S.cur.id) : Wallpaper.resolve(S.wp, "user", ""), wpUrl);
}
let wpLoadSeq = 0;
async function loadWallpapers() {
  const uid = S.uid, seq = ++wpLoadSeq;
  const path = uid ? "/api/settings/wallpapers?account=" + encodeURIComponent(uid) : "/api/settings/wallpapers";
  try {
    const r = await api(path);
    if (seq === wpLoadSeq && S.uid === uid && r && !r.error && r.settings) {
      const nextJson = JSON.stringify(r.settings);
      if (nextJson !== S._wpJson) { S._wpJson = nextJson; S.wp = r.settings; applyWallpaper(); }
    }
  } catch (e) { /* chưa đăng nhập: bỏ qua */ }
}
function normalizePublicDomain(raw) {
  if (typeof raw !== "string") return "";
  const s = raw.trim().toLowerCase();
  if (!s || s.length > 253) return "";
  if (!/^[a-z0-9.-]+$/.test(s)) return "";
  const labels = s.split(".");
  if (labels.length < 2) return "";
  for (let i = 0; i < labels.length; i++) {
    const lab = labels[i];
    if (!lab || lab.length > 63) return "";
    if (lab[0] === "-" || lab[lab.length - 1] === "-") return "";
  }
  const tld = labels[labels.length - 1];
  const tldOk = /^[a-z]{2,63}$/.test(tld) || (tld.indexOf("xn--") === 0 && tld.length >= 6);
  return tldOk ? s : "";
}
function getPublicDomain() {
  return normalizePublicDomain(S.publicDomain || "");
}
function publicOrigin() {
  const d = getPublicDomain();
  return d ? ("https://" + d) : "";
}
async function savePublicDomain(rawValue) {
  const trimmed = String(rawValue == null ? "" : rawValue).trim();
  let norm = "";
  if (trimmed) {
    norm = normalizePublicDomain(trimmed);
    if (!norm) return { ok: false, error: "ten_mien_khong_hop_le" };
  }
  const uid = S.uid;
  const apPath = uid ? "/api/settings/appearance?account=" + encodeURIComponent(uid) : "/api/settings/appearance";
  const base = (window.Look && typeof Look.get === "function") ? Look.get() : {};
  const payload = Object.assign({}, base, { ten_mien_cong_khai: norm });
  let r;
  try {
    r = await api(apPath, "POST", payload);
  } catch (e) {
    return { ok: false, error: (e && e.message) || "loi_mang" };
  }
  if (!r || r.error) {
    return { ok: false, error: (r && r.error) || "loi_luu" };
  }
  const saved = (r.settings && typeof r.settings.ten_mien_cong_khai === "string")
    ? normalizePublicDomain(r.settings.ten_mien_cong_khai)
    : norm;
  if (S.uid === uid) {
    S.publicDomain = saved;
    toast(saved ? "Đã lưu tên miền công khai." : "Đã xoá tên miền công khai (dùng địa chỉ đang mở).", 2500);
  }
  return { ok: true, value: saved };
}
function syncAppearance() {
  if (!window.Look || typeof Look.attach !== "function") return Promise.resolve(null);
  const uid = S.uid;
  const apPath = uid ? "/api/settings/appearance?account=" + encodeURIComponent(uid) : "/api/settings/appearance";
  return Promise.resolve(Look.attach({
    account: uid,
    load: () => api(apPath).then((r) => {
      if (S.uid === uid && r && !r.error && r.settings && typeof r.settings === "object") {
        S.publicDomain = normalizePublicDomain(r.settings.ten_mien_cong_khai || "");
        return r.settings;
      }
      return null;
    }),
    save: (v, opts) => {
      const pub = getPublicDomain();
      const payload = pub ? Object.assign({}, v, { ten_mien_cong_khai: pub }) : v;
      if (opts && opts.keepalive) {
        return fetch(apPath, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(payload), keepalive: true }).catch(() => null);
      }
      return api(apPath, "POST", payload).then((r) => {
        if (r && r.error) toast("Không lưu được giao diện: " + r.error, 4000);
        return r;
      });
    },
  })).then((v) => {
    applyScale();
    if (S.uid === uid && S.tab === "settings" && S.setSec === "ui") renderSettings("set-ui");
    return v;
  });
}
async function openWallpaperPicker(scope) {
  if (!window.Wallpaper) return toast("Không tải được bộ chọn hình nền.", 4000);
  const uid = S.uid;
  const wpPath = (sub) => (uid ? sub + (sub.includes("?") ? "&" : "?") + "account=" + encodeURIComponent(uid) : sub);
  const chat = scope === "chat" && S.cur, key = chat ? wpKey(S.cur) : "default";
  let pack = []; try { const r = await api(wpPath("/api/settings/wallpapers/pack")); pack = (r && r.files) || []; } catch (e) { /* chưa có gói ảnh: tab Từ APK hiện hướng dẫn nhập */ }
  let tele = []; try { const r = await api(wpPath("/api/settings/wallpapers/tele")); tele = (r && (r.items || r.files)) || []; } catch (e) { /* chưa có ảnh tele: không hiện thêm */ }
  Wallpaper.openPicker({
    pack,
    tele,
    title: chat ? "Hình nền: " + displayName(S.cur) : "Hình nền mặc định cho mọi cuộc trò chuyện",
    current: chat ? S.wp.chats[key] : S.wp.default, inheritLabel: chat ? "Dùng hình nền mặc định" : "Bỏ hình nền mặc định", imageUrl: wpUrl,
    upload: (blob) => { const f = new FormData(); f.append("file", blob, "wallpaper.jpg"); return apiForm(wpPath("/api/settings/wallpapers/upload"), f); },
    save: async (entry) => { const r = await api(wpPath("/api/settings/wallpapers"), "POST", { chat: key, wallpaper: entry }); if (S.uid === uid && r && !r.error && r.settings) { S.wp = r.settings; applyWallpaper(); toast(entry ? "Đã đổi hình nền." : (chat ? "Đã dùng hình nền mặc định." : "Đã bỏ hình nền mặc định."), 2200); } return r; },
  });
}
function syncChatHeadShadow() {
  const box = $("msgs"), head = document.querySelector("#pane-chat .head");
  if (box && head && head.classList) head.classList.toggle("scrolled", (box.scrollTop || 0) > 4);
}
const NEAR_BOTTOM_PX = 90;
let scrollDownSettleT = null;
// Bộ điều khiển «bám cuối» duy nhất cho #msgs: WebKit (Safari < 18 / WKWebView) không hỗ trợ
// CSS overflow-anchor và thiếu scrollend, nên giữ bám cuối tập trung tại đây bằng gán scrollTop tức thì.
const msgsStick = {
  active: true,
  forcePin: false,
  smoothTarget: false,
  smoothStartHeight: 0,
  smoothGoalMaxTop: 0,
  lastTop: 0,
  lastHeight: 0,
  lastClientHeight: 0,
  programmaticDepth: 0,
};
let msgsResizeObs = null;
let msgsObservedNodes = typeof WeakSet === "function" ? new WeakSet() : null;
function isStickBottom() {
  return Boolean(msgsStick.active);
}
function recordMsgsScrollMetrics(box) {
  if (!box) return;
  const sh = Number(box.scrollHeight) || 0;
  const ch = Number(box.clientHeight) || 0;
  const maxTop = Math.max(0, sh - ch);
  msgsStick.lastHeight = sh;
  msgsStick.lastClientHeight = ch;
  msgsStick.lastTop = Math.min(Math.max(0, Number(box.scrollTop) || 0), maxTop);
}
function setStickBottom(on, opts) {
  msgsStick.active = Boolean(on);
  if (on) {
    if (opts && opts.force) {
      msgsStick.forcePin = true;
      S.stick = true;
    }
    if (opts && opts.reset) {
      msgsStick.smoothTarget = false;
      msgsStick.smoothStartHeight = 0;
      msgsStick.smoothGoalMaxTop = 0;
      msgsStick.lastTop = 0;
      msgsStick.lastHeight = 0;
      msgsStick.lastClientHeight = 0;
    }
  } else {
    msgsStick.forcePin = false;
    S.stick = false;
    if (opts && opts.cancelSmooth) msgsStick.smoothTarget = false;
  }
}
function didUserScrollUpSinceLast(box) {
  if (!box) return false;
  const sh = Number(box.scrollHeight) || 0;
  const ch = Number(box.clientHeight) || 0;
  const top = Number(box.scrollTop) || 0;
  const dist = distanceFromBottom(box);
  if (dist <= 2) return false;
  if (top < msgsStick.lastTop - 2) return true;
  if (dist < NEAR_BOTTOM_PX) return false;
  const grew = sh > msgsStick.lastHeight + 1 || ch < msgsStick.lastClientHeight - 1;
  return !grew;
}
function pinMsgsToBottom(box) {
  if (!box) return;
  msgsStick.programmaticDepth += 1;
  try {
    box.scrollTop = box.scrollHeight;
  } finally {
    msgsStick.programmaticDepth = Math.max(0, msgsStick.programmaticDepth - 1);
  }
  recordMsgsScrollMetrics(box);
  syncChatHeadShadow();
  syncScrollDownBtn();
}
function evaluateStickBeforeRender(box, opts) {
  if ((opts && opts.preserveScroll) || !S.cur) return false;
  if (msgsStick.forcePin || S.stick) return true;
  if (!isTabActive()) return false;
  if (didUserScrollUpSinceLast(box)) {
    setStickBottom(false);
    return false;
  }
  if (msgsStick.active) return true;
  if (isNearBottom(box)) {
    setStickBottom(true);
    return true;
  }
  return false;
}
function keepMsgsBottomIfSticking(box) {
  const target = box || $("msgs");
  if (!target || !S.cur) return false;
  if (msgsStick.smoothTarget) return false;
  if (!msgsStick.active) return false;
  if (!isTabActive() && !msgsStick.forcePin) return false;
  if (didUserScrollUpSinceLast(target)) {
    setStickBottom(false);
    recordMsgsScrollMetrics(target);
    return false;
  }
  if (distanceFromBottom(target) > 0) {
    pinMsgsToBottom(target);
    return true;
  }
  recordMsgsScrollMetrics(target);
  return false;
}
function observeMsgsLayout(box) {
  if (!box || typeof ResizeObserver !== "function") return;
  if (!msgsResizeObs) {
    msgsResizeObs = new ResizeObserver(() => {
      keepMsgsBottomIfSticking($("msgs"));
    });
  }
  if (typeof msgsResizeObs.observe !== "function") return;
  const observeNode = (node) => {
    if (!node) return;
    if (msgsObservedNodes) {
      if (msgsObservedNodes.has(node)) return;
      msgsObservedNodes.add(node);
    }
    try { msgsResizeObs.observe(node); } catch (e) { /* bỏ qua mock tối giản */ }
  };
  observeNode(box);
  if (box.children) {
    for (const child of box.children) observeNode(child);
  }
}
function onMsgsLayoutChange() {
  keepMsgsBottomIfSticking($("msgs"));
}
function isTabActive() {
  if (typeof document === "undefined") return true;
  if (document.hidden) return false;
  if (typeof document.visibilityState === "string" && document.visibilityState !== "visible") return false;
  if (typeof document.hasFocus === "function" && !document.hasFocus()) return false;
  return true;
}
function isChatPaneVisible() {
  if (!S.cur) return false;
  if (S.tab && S.tab !== "chats") return false;
  const app = $("app");
  if (root && root.dataset && root.dataset.bp === "phone" && app && app.dataset && app.dataset.pane === "list") return false;
  return true;
}
function distanceFromBottom(box) {
  if (!box) return 0;
  return Math.max(0, (Number(box.scrollHeight) || 0) - (Number(box.scrollTop) || 0) - (Number(box.clientHeight) || 0));
}
function isNearBottom(box) {
  if (!box) return true;
  return distanceFromBottom(box) < NEAR_BOTTOM_PX;
}
function isLatestInViewport(box) {
  if (!box || !isNearBottom(box)) return false;
  if (typeof box.getBoundingClientRect === "function" && typeof box.querySelectorAll === "function") {
    const br = box.getBoundingClientRect();
    if (br && br.height > 0) {
      const msgs = box.querySelectorAll(".msg[data-msg-id]");
      const allMsgs = (msgs && msgs.length) ? msgs : box.querySelectorAll(".msg");
      const last = allMsgs && allMsgs.length ? allMsgs[allMsgs.length - 1] : null;
      if (last && typeof last.getBoundingClientRect === "function") {
        const mr = last.getBoundingClientRect();
        if (mr && mr.height > 0) {
          if (!(mr.top < br.bottom + 8 && mr.bottom > br.top && mr.bottom <= br.bottom + NEAR_BOTTOM_PX)) return false;
        }
      }
    }
  }
  return true;
}
function isActivelyViewingBottom(box) {
  return isChatPaneVisible() && isTabActive() && isLatestInViewport(box || $("msgs"));
}
function queueUnreadNewMsg(msg) {
  if (!msg) return false;
  const id = String(msg._id || msg.id || msg.client_id || "");
  const senderId = String(msg.sender_id || "");
  if (!id || id === "me" || msg._out || (S.uid && senderId === String(S.uid)) || senderId === "me") return false;
  if (!Array.isArray(S.unreadNewIds)) S.unreadNewIds = [];
  if (!(S.unreadNewSet instanceof Set)) S.unreadNewSet = new Set(S.unreadNewIds);
  if (S.unreadNewSet.has(id)) return false;
  S.unreadNewSet.add(id);
  S.unreadNewIds.push(id);
  return true;
}
function syncScrollDownBtn() {
  const btn = $("btn-scroll-bottom"), badge = $("scroll-down-badge"), box = $("msgs");
  if (!btn) return;
  const count = Array.isArray(S.unreadNewIds) ? S.unreadNewIds.length : 0;
  const dist = distanceFromBottom(box);
  const ch = box ? (Number(box.clientHeight) || 0) : 0;
  const oneScreen = ch > 0 ? ch : 360;
  const show = Boolean(S.cur) && !isNearBottom(box) && (dist > oneScreen || count > 0);
  btn.hidden = !show;
  if (btn.classList && btn.classList.toggle) btn.classList.toggle("has-new", count > 0);
  const labelCount = count > 99 ? "99+" : String(count);
  if (badge) { badge.hidden = count <= 0; badge.textContent = count > 0 ? labelCount : ""; }
  const title = count > 0 ? ("Xuống tin mới nhất (" + labelCount + " tin mới)") : "Xuống tin mới nhất";
  if (btn.setAttribute) btn.setAttribute("aria-label", title);
  btn.title = title;
}
function clearUnreadNewBadge() {
  S.unreadNewIds = [];
  if (S.unreadNewSet) S.unreadNewSet.clear();
  else S.unreadNewSet = new Set();
  syncScrollDownBtn();
}
function resetScrollDownState() {
  if (scrollDownSettleT) { clearTimeout(scrollDownSettleT); scrollDownSettleT = null; }
  msgsStick.smoothTarget = false;
  S.seenInflight = false;
  clearUnreadNewBadge();
}
function flushPendingSeen() {
  if (!S.cur || S.seenInflight || !isActivelyViewingBottom($("msgs"))) return;
  const cur = S.cur, key = rowKey(cur), c = S.conv[key];
  let sendIds = Array.isArray(S.unreadNewIds) ? S.unreadNewIds.filter((x) => x && x !== "me") : [];
  if (!sendIds.length && c && c.unread > 0) {
    const n = Math.min(50, Math.max(1, c.unread));
    sendIds = (S.msgs || []).filter((m) => m && !m._out && m.id && m.id !== "me").slice(-n).map((m) => String(m.id));
  }
  if (!sendIds.length && !(c && c.unread > 0)) return;
  S.unreadNewIds = [];
  if (S.unreadNewSet) S.unreadNewSet.clear();
  if (c && c.unread) c.unread = 0;
  renderBadges(); if (S.tab === "chats") renderList(); if (S.tab === "watch") renderWatch(); syncScrollDownBtn();
  if (!sendIds.length) return;
  S.seenInflight = true;
  const tt = cur.type === "group" ? "group" : "user";
  api("/api/thread/" + encodeURIComponent(cur.id) + "/seen", "POST", { type: tt, msg_ids: sendIds }).catch(() => {}).finally(() => {
    S.seenInflight = false;
    if (S.cur === cur && Array.isArray(S.unreadNewIds) && S.unreadNewIds.length && isActivelyViewingBottom($("msgs"))) flushPendingSeen();
  });
}
function scrollToBottom(opts) {
  const box = $("msgs"); if (!box) return;
  if (scrollDownSettleT) { clearTimeout(scrollDownSettleT); scrollDownSettleT = null; }
  const reduceMotion = typeof window !== "undefined" && typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const useSmooth = !(opts && opts.instant) && !reduceMotion && typeof box.scrollTo === "function";
  if (!useSmooth) {
    msgsStick.smoothTarget = false;
    setStickBottom(true);
    pinMsgsToBottom(box);
    if (isNearBottom(box)) flushPendingSeen();
    return;
  }
  const smoothStartHeight = Number(box.scrollHeight) || 0;
  const smoothGoalMaxTop = Math.max(0, smoothStartHeight - (Number(box.clientHeight) || 0));
  msgsStick.smoothTarget = true;
  msgsStick.smoothStartHeight = smoothStartHeight;
  msgsStick.smoothGoalMaxTop = smoothGoalMaxTop;
  recordMsgsScrollMetrics(box);
  box.scrollTo({ top: box.scrollHeight, behavior: "smooth" });
  if (isNearBottom(box)) {
    msgsStick.smoothTarget = false;
    setStickBottom(true);
    recordMsgsScrollMetrics(box);
    syncChatHeadShadow(); syncScrollDownBtn(); flushPendingSeen();
    return;
  }
  const targetCur = S.cur;
  scrollDownSettleT = setTimeout(() => {
    scrollDownSettleT = null;
    if (S.cur !== targetCur || !msgsStick.smoothTarget) return;
    msgsStick.smoothTarget = false;
    const curHeight = Number(box.scrollHeight) || 0;
    const curTop = Number(box.scrollTop) || 0;
    if (!isNearBottom(box) && curHeight > msgsStick.smoothStartHeight + 1 && curTop >= Math.max(0, msgsStick.smoothGoalMaxTop - NEAR_BOTTOM_PX)) {
      setStickBottom(true);
      pinMsgsToBottom(box);
    } else if (isNearBottom(box)) {
      setStickBottom(true);
      recordMsgsScrollMetrics(box);
    }
    syncChatHeadShadow(); syncScrollDownBtn();
    if (isActivelyViewingBottom(box)) flushPendingSeen();
  }, 450);
}
function onMsgsScroll() {
  const box = $("msgs");
  if (!box) return;
  if (msgsStick.programmaticDepth > 0) {
    recordMsgsScrollMetrics(box);
    syncChatHeadShadow(); syncScrollDownBtn();
    return;
  }
  if (msgsStick.smoothTarget) {
    if (isNearBottom(box)) {
      if (scrollDownSettleT) { clearTimeout(scrollDownSettleT); scrollDownSettleT = null; }
      msgsStick.smoothTarget = false;
      setStickBottom(true);
      recordMsgsScrollMetrics(box);
      syncChatHeadShadow(); syncScrollDownBtn();
      if (isActivelyViewingBottom(box)) flushPendingSeen();
      return;
    }
    if ((Number(box.scrollTop) || 0) < msgsStick.lastTop - 2) {
      if (scrollDownSettleT) { clearTimeout(scrollDownSettleT); scrollDownSettleT = null; }
      msgsStick.smoothTarget = false;
      setStickBottom(false);
    }
    recordMsgsScrollMetrics(box);
    syncChatHeadShadow(); syncScrollDownBtn();
    return;
  }
  if (didUserScrollUpSinceLast(box)) {
    setStickBottom(false);
    recordMsgsScrollMetrics(box);
  } else if (msgsStick.active && isTabActive() && distanceFromBottom(box) > 0) {
    pinMsgsToBottom(box);
    if (isActivelyViewingBottom(box)) flushPendingSeen();
    return;
  } else if (isNearBottom(box)) {
    setStickBottom(true);
    recordMsgsScrollMetrics(box);
  } else {
    recordMsgsScrollMetrics(box);
  }
  if (scrollDownSettleT && isNearBottom(box)) { clearTimeout(scrollDownSettleT); scrollDownSettleT = null; }
  syncChatHeadShadow(); syncScrollDownBtn();
  if (isActivelyViewingBottom(box)) flushPendingSeen();
}
function onVisibilityOrFocus() {
  if (!S.cur) return;
  syncScrollDownBtn();
  if (isActivelyViewingBottom($("msgs"))) flushPendingSeen();
}
function threadKindLabel(row) {
  if (row.type === "group") {
    const count = row.member_count || memberRows(row).length;
    return "Nhóm" + (count ? " · " + count + " thành viên" : "");
  }
  if (isCloudRow(row)) return "Cloud của tôi";
  if (isBotRow(row)) return "Zalo Bot · Đã xác thực";
  if (isOaRow(row)) return "Official Account · Đã xác thực";
  const c = S.conv[rowKey(row)];
  if (row.stranger || (c && c.stranger)) return "Người lạ";
  return "Bạn bè";
}
function releaseMsgMedia() {      // đổi/đóng hội thoại: dừng + nhả <video>/<audio> trong khung tin (bộ giải mã và đệm HTTP không sống đến khi GC)
  let box = null; try { box = typeof $ === "function" ? $("msgs") : null; } catch (e) { box = null; }
  if (!box || typeof box.querySelectorAll !== "function") return;
  for (const el of box.querySelectorAll("video,audio")) { try { el.pause(); el.removeAttribute("src"); el.load(); } catch (e) { /* đã nhả */ } }
}
function openThread(row) {
  if (S.tab !== "chats") setTab("chats");
  releaseMsgMedia();
  revokeMsgUrls(S.msgs);
  S.cur = row; S.msgs = []; S.files = {}; S.lastTime = 0; S.infoPage = false; S.infoSub = null; S.info = false;     // bảng Thông tin LUÔN ẩn: chỉ mở khi bấm nút «Thông tin» hoặc bấm vào ảnh/tên ở đầu khung chat
  resetScrollDownState();
  setStickBottom(true, { force: true, reset: true });
  S.infoMediaTab = "media"; S.infoMediaAll = false; closeLightbox();
  S.hasMore = false; S.nextOffset = 0; S.loadingMore = false; closeChatSearch(true);
  S.groupPins = null; S.pinExpanded = false;
  S.sel = null; renderSelBar(); S.reacts = {}; S._reactsJson = ""; closeReactionSheet(); $("mentions").hidden = true; closeStickers(); hidePinBar(); cancelRecord();
  $("app").dataset.pane = "main"; showPane("pane-chat"); applyWallpaper();
  $("chat-av").replaceWith(Object.assign(avatar(row), { id: "chat-av" }));
  $("chat-name").textContent = displayName(row);
  if (row.type === "group") queueProfiles(memberRows(row));
  const special = isSpecialRow(row);
  $("chat-sub").replaceChildren(threadKindLabel(row) + " · ", h("button", { class: "link mono", type: "button", title: "Sao chép threadId", onclick: () => copyText(row.id, "threadId") }, row.id));
  $("btn-call").hidden = isWebSession() || row.type === "group" || special; $("btn-video").hidden = isWebSession() || special;     // nhóm chỉ có gọi VIDEO nhóm (không có gọi thoại nhóm); Cloud/Bot/OA và phiên Web không gọi được
  setNotice(""); clearComposer(); autosize(); setReply(null); S.mentions = []; S.pending = []; renderTray(); updateSendButtons();
  const qm = $("quick-msgs"); if (qm) qm.hidden = true;
  if (typeof closeChatSvcPanel === "function") closeChatSvcPanel();
  if (typeof closeComposerSvcForm === "function") closeComposerSvcForm();
  history.replaceState(null, "", "#/" + row.type + "/" + encodeURIComponent(row.id));
  const c = S.conv[rowKey(row)]; if (c && isTabActive()) c.unread = 0;
  renderBadges(); renderList(); renderMsgs(); syncChatHeadShadow(); syncInfo(); syncCallButtons();
  if (row.type === "group") loadGroupPins(row);
  else hidePinBar();
  loadHistory(); startPoll();
}
// ---- Thanh tin ghim trên cùng khung chat nhóm (giống app điện thoại) ----
let pinReqId = 0;
function getPinBar() {
  let el = $("chat-pin-bar");
  if (!el) {
    el = h("div", { id: "chat-pin-bar", class: "pin-bar", hidden: true });
    const head = document.querySelector("#pane-chat .head");
    if (head && typeof head.after === "function") head.after(el);
    else if ($("pane-chat") && typeof $("pane-chat").prepend === "function") $("pane-chat").prepend(el);
  }
  return el;
}
function hidePinBar() {
  pinJumpSeq += 1;
  S.groupPins = null;
  S.pinExpanded = false;
  const bar = $("chat-pin-bar");
  if (bar) {
    bar.hidden = true;
    put(bar);
  }
}
// Nhớ kết quả tin ghim từng nhóm 5 phút (cả khi lỗi) + gộp yêu cầu đang bay cùng nhóm: mở nhóm + hồi phục kết nối không gọi lặp 4 lần (console 27/11).
const PIN_CACHE_MS = 5 * 60 * 1000, PIN_CACHE_MAX = 300;
function putPinCache(key, val) {      // trần 300 nhóm (LRU): nhớ tin ghim không phình theo số nhóm đã mở
  S.pinCache.delete(key); S.pinCache.set(key, val);
  while (S.pinCache.size > PIN_CACHE_MAX) S.pinCache.delete(S.pinCache.keys().next().value);
}
S.pinCache = new Map();
S.pinInflight = new Map();
async function loadGroupPins(row, force) {
  if (!row || row.type !== "group") {
    hidePinBar();
    return;
  }
  if (!S.pinCache) S.pinCache = new Map();
  if (!S.pinInflight) S.pinInflight = new Map();
  const reqId = ++pinReqId;
  const targetId = String(row.id);
  const cleanId = targetId.replace(/^g/, "");
  const key = (S.uid || "") + ":" + cleanId;
  try {
    const hit = S.pinCache.get(key);
    let res;
    if (!force && hit && Date.now() - hit.at < PIN_CACHE_MS) {
      res = hit.res;
    } else if (!force && S.pinInflight.has(key)) {
      res = await S.pinInflight.get(key);
    } else {
      const req = api("/api/svc/get_list_pin_topics", "POST", { confirm: true, groupId: cleanId })
        .then((r) => {
          const val = r || { error: "pin_empty" };
          putPinCache(key, { at: Date.now(), res: val });
          return val;
        })
        .catch((err) => {
          const val = { error: (err && err.message) || "pin_error" };
          putPinCache(key, { at: Date.now(), res: val });
          return val;
        })
        .finally(() => {
          if (S.pinInflight.get(key) === req) S.pinInflight.delete(key);
        });
      S.pinInflight.set(key, req);
      res = await req;
    }
    if (reqId !== pinReqId || !S.cur || String(S.cur.id) !== targetId || S.cur.type !== "group") return;
    if (!res || res.error || !res.data) {
      S.pinTopics = null; S.pinBoardVersion = 0;
      hidePinBar();
      return;
    }
    const rawItems = Array.isArray(res.data.items) ? res.data.items : [];
    // Giữ toàn bộ loại chủ đề ghim để đối chiếu trạng thái trên bảng tin.
    S.pinTopics = rawItems;
    S.pinBoardVersion = Number(res.data.boardVersion) || 0;
    const validItems = [];
    for (const item of rawItems) {
      if (item.type !== 2) continue;
      let p = item.params;
      if (typeof p === "string") {
        try { p = JSON.parse(p); } catch (e) { continue; }
      }
      if (!p || typeof p !== "object") continue;
      validItems.push({
        id: String(item.id || ""),
        type: item.type,
        emoji: item.emoji || "📌",
        createTime: Number(item.createTime) || 0,
        parsed: p,
      });
    }
    if (!validItems.length) {
      hidePinBar();
      return;
    }
    validItems.sort((a, b) => b.createTime - a.createTime);
    S.groupPins = validItems;
    renderPinBar();
  } catch (e) {
    if (reqId === pinReqId && S.cur && String(S.cur.id) === targetId) {
      S.pinTopics = null; S.pinBoardVersion = 0;
      hidePinBar();
    }
  }
}
// ---- Ghim/bỏ ghim từng mục bảng tin nhóm ----
function normalizeBoardItem(item) {
  if (!item || typeof item !== "object" || Array.isArray(item)) {
    return { boardType: null, pollId: null, topicId: "", title: "", time: "", hasOptions: false, options: undefined, poll: null, data: null };
  }
  const nested = (item.data && typeof item.data === "object" && !Array.isArray(item.data)) ? item.data : null;
  const d = nested || item;
  const pickStr = (...vals) => {
    for (const v of vals) {
      if (typeof v === "string") {
        if (v.trim() !== "") return v;
      } else if (typeof v === "number" && Number.isFinite(v)) {
        return String(v);
      }
    }
    return "";
  };
  let rawType;
  for (const cand of [item.boardType, item.board_type, nested && nested.boardType, nested && nested.board_type]) {
    if (cand !== undefined && cand !== null && cand !== "") { rawType = cand; break; }
  }
  const numType = rawType !== undefined ? Number(rawType) : NaN;
  const boardType = Number.isFinite(numType) ? numType : null;
  const pollId = pickStr(
    d.poll_id, d.pollId, item.poll_id, item.pollId,
    boardType === 3 ? d.id : undefined, boardType === 3 ? item.id : undefined
  ) || null;
  const topicId = pickStr(
    d.poll_id, d.pollId, d.id, d.topicId, d.topic_id, d.todo_id, d.note_id,
    item.poll_id, item.pollId, item.id, item.topicId, item.topic_id, item.todo_id, item.note_id
  );
  const title = pickStr(
    d.question, d.title, d.text, d.content,
    item.question, item.title, item.text, item.content
  ).trim();
  const options = d.options !== undefined ? d.options : item.options;
  const hasOptions = options !== undefined && options !== null && options !== "";
  const time = d.createdAt || d.createTime || d.time || d.timestamp || d.last_ts || d.expired_time
    || item.createdAt || item.createTime || item.time || item.timestamp || item.last_ts || item.expired_time || "";
  const poll = pollId ? {
    poll_id: pollId,
    question: pickStr(d.question, item.question, title) || "",
    options,
    closed: !!(d.closed ?? item.closed),
    multi: !!(d.multi ?? item.multi),
    anonymous: !!(d.anonymous ?? item.anonymous),
    num_vote: d.num_vote ?? item.num_vote,
  } : null;
  return { boardType, pollId, topicId, title, time, hasOptions, options, poll, data: d };
}
function boardItemTopicId(item) {
  return normalizeBoardItem(item).topicId;
}
function boardItemTitle(item) {
  return normalizeBoardItem(item).title;
}
function boardItemTypeLabel(item) {
  return normalizeBoardItem(item).boardType === 3 ? "Bình chọn" : "Bảng tin";
}
function isBoardItemPinned(item) {
  const norm = normalizeBoardItem(item);
  if (!norm.topicId || norm.boardType === null) return false;
  return (S.pinTopics || []).some((p) => String((p && p.id) || "") === norm.topicId && Number(p.type) === norm.boardType);
}
async function toggleBoardPin(row, item, btn) {
  if (!row || row.type !== "group") return false;
  const norm = normalizeBoardItem(item);
  const topicId = norm.topicId;
  const type = norm.boardType;
  if (!topicId || type === null) { toast("Mục này chưa rõ ID hoặc loại chủ đề nên chưa ghim được.", 5000); return false; }
  const pinned = isBoardItemPinned(item);
  if (btn) btn.disabled = true;
  try {
    const groupId = String(row.id);
    if (pinned) {
      await svcOn(row, "unpin_board_topic", { groupId, topic: { topicId, topicType: type }, boardVersion: Number(S.pinBoardVersion) || 0 });
      toast("Đã bỏ ghim khỏi bảng tin.");
    } else {
      await svcOn(row, "pin_board_topic", { groupId, topicId, type });
      toast("Đã ghim lên bảng tin.");
    }
    await loadGroupPins(row, true);
    resetInfoCache();
    syncInfo();
    return true;
  } catch (e) {
    toast("Không " + (pinned ? "bỏ ghim" : "ghim") + " được: " + ((e && e.message) || e), 6000);
    return false;
  } finally {
    if (btn) btn.disabled = false;
  }
}
async function unpinPinBarItem(item, btn) {
  if (!S.cur || S.cur.type !== "group" || !item || !item.id) return false;
  const row = S.cur;
  if (btn) btn.disabled = true;
  try {
    await svcOn(row, "unpin_board_topic", {
      groupId: String(row.id),
      topic: { topicId: String(item.id), topicType: Number(item.type) || 0 },
      boardVersion: Number(S.pinBoardVersion) || 0,
    });
    toast("Đã bỏ ghim.");
    await loadGroupPins(row, true);
    resetInfoCache();
    syncInfo();
    return true;
  } catch (e) {
    toast("Không bỏ ghim được: " + ((e && e.message) || e), 6000);
    return false;
  } finally {
    if (btn) btn.disabled = false;
  }
}
const PIN_URL_RE = /(https?:\/\/[^\s<>"']+)/g;
const PIN_JUMP_MAX_LOADS = 10;
let pinJumpSeq = 0;
function pinSafeUrl(u) {
  if (typeof safeUrl === "function") return safeUrl(u);
  const s = String(u || "").trim();
  if (!s) return "";
  if (s.startsWith("/") && !s.startsWith("//")) return s;
  if (/^(https?:\/\/|blob:)/i.test(s)) return s;
  return "";
}
function pinLinkHref(p) {
  const direct = pinSafeUrl(p && p.href);
  if (direct && /^https?:\/\//i.test(direct)) return direct;
  const raw = String((p && (p.linkCaption || p.title)) || "");
  PIN_URL_RE.lastIndex = 0;
  const m = PIN_URL_RE.exec(raw);
  PIN_URL_RE.lastIndex = 0;
  const fallback = m ? pinSafeUrl(m[1]) : "";
  return (fallback && /^https?:\/\//i.test(fallback)) ? fallback : "";
}
function openPinExternalUrl(rawUrl) {
  const u = pinSafeUrl(rawUrl);
  if (!u || !/^https?:\/\//i.test(u)) return false;
  const mac = typeof isMacDesktop === "function" && isMacDesktop();
  if (mac && /^https?:\/\/127\.0\.0\.1(?::|\/|$)/i.test(u)) return false;
  if (typeof window !== "undefined" && typeof window.open === "function") {
    window.open(u, "_blank", "noopener,noreferrer");
    return true;
  }
  return false;
}
function renderPinTitleContent(titleStr, isLink) {
  const str = String(titleStr || "");
  if (isLink) return [str];
  const parts = str.split(PIN_URL_RE);
  const out = [];
  for (let i = 0; i < parts.length; i++) {
    const part = parts[i];
    if (!part) continue;
    if (i % 2 === 1) {
      const safe = pinSafeUrl(part);
      if (safe && /^https?:\/\//i.test(safe)) {
        out.push(h("a", {
          class: "pin-inline-link",
          href: safe,
          target: "_blank",
          rel: "noopener noreferrer",
          onclick: (e) => {
            if (e && e.stopPropagation) e.stopPropagation();
            if (e && e.preventDefault) e.preventDefault();
            openPinExternalUrl(safe);
          },
        }, part));
        continue;
      }
    }
    out.push(part);
  }
  return out.length ? out : [str];
}
function findPinTarget(gid, cid) {
  const msgs = S.msgs || [];
  const g = gid ? String(gid) : "";
  const c = cid ? String(cid) : "";
  if (!g && !c) return null;
  return msgs.find((m) => {
    if (!m) return false;
    if (g && (
      String(m.global_msg_id) === g ||
      (m.raw && String(m.raw.globalMsgId) === g) ||
      String(m._id) === g ||
      String(m.id) === g
    )) return true;
    if (c && (
      String(m.client_id) === c ||
      (m.raw && String(m.raw.cliMsgId) === c) ||
      String(m._id) === c ||
      String(m.id) === c
    )) return true;
    return false;
  }) || null;
}
function scrollAndFlashPin(target) {
  if (!target) return;
  const box = $("msgs");
  if (!box) return;
  let el = null;
  const tid = String(target._id || "");
  if (tid && box.querySelector) {
    try {
      const escaped = (typeof CSS !== "undefined" && CSS.escape) ? CSS.escape(tid) : tid.replace(/["\\]/g, "\\$&");
      el = box.querySelector('[data-msg-id="' + escaped + '"]');
    } catch (e) { el = null; }
  }
  if (!el && tid && box.children) {
    const list = Array.from(box.children);
    el = list.find((c) => (c.getAttribute && c.getAttribute("data-msg-id") === tid) || (c.dataset && c.dataset.msgId === tid));
  }
  if (!el) return;
  if (typeof setStickBottom === "function") setStickBottom(false, { cancelSmooth: true });
  if (typeof el.scrollIntoView === "function") {
    el.scrollIntoView({ block: "center", behavior: "smooth" });
  }
  if (el.classList && el.classList.add) {
    if (el.classList.remove) el.classList.remove("pin-flash");
    el.classList.add("pin-flash");
    setTimeout(() => { if (el.classList && el.classList.remove) el.classList.remove("pin-flash"); }, 1500);
  }
}
async function jumpToPinMessage(gid, cid) {
  if (!gid && !cid) return false;
  const startCur = S.cur, seq = ++pinJumpSeq;
  let target = findPinTarget(gid, cid);
  if (target) {
    if (S.pinExpanded) {
      S.pinExpanded = false;
      renderPinBar();
    }
    scrollAndFlashPin(target);
    return true;
  }
  let attempts = 0;
  let stalled = false;
  if (typeof loadMoreHistory === "function") {
    while (attempts < PIN_JUMP_MAX_LOADS && S.hasMore && S.cur === startCur && seq === pinJumpSeq) {
      if (S.loadingMore) { stalled = true; break; }
      const prevLen = (S.msgs || []).length;
      const prevOffset = S.nextOffset;
      attempts += 1;
      await loadMoreHistory();
      if (S.cur !== startCur || seq !== pinJumpSeq) return false;
      target = findPinTarget(gid, cid);
      if (target) {
        if (S.pinExpanded) {
          S.pinExpanded = false;
          renderPinBar();
        }
        scrollAndFlashPin(target);
        return true;
      }
      if ((S.msgs || []).length === prevLen && S.nextOffset === prevOffset) { stalled = true; break; }
    }
  }
  if (S.cur === startCur && seq === pinJumpSeq && (!stalled || !S.hasMore || attempts >= PIN_JUMP_MAX_LOADS)) {
    if (typeof toast === "function") toast("Tin ghim đã cũ, không còn trong lịch sử", 3000);
  }
  return false;
}
function onPinItemClick(p) {
  if (!p) return;
  const isLink = p.msg_type === 38 || Boolean(p.href);
  if (isLink) {
    const href = pinLinkHref(p);
    if (href) { openPinExternalUrl(href); return; }
  }
  jumpToPinMessage(p.global_msg_id, p.client_msg_id);
}
function pinItemTitle(p) {
  const isLink = p.msg_type === 38 || Boolean(p.href);
  let titleStr = (p.title || p.linkCaption || p.href || "").replace(/[\r\n]+/g, " ").trim();
  if (isLink && !titleStr.startsWith("[Link]")) titleStr = "[Link] " + titleStr;
  return titleStr;
}
function renderPinBar() {
  const bar = getPinBar();
  if (!bar) return;
  const items = S.groupPins || [];
  if (!items.length || !S.cur || S.cur.type !== "group") {
    if (bar.dataset) bar.dataset.pinSig = "";
    bar.hidden = true;
    put(bar);
    if (typeof keepMsgsBottomIfSticking === "function") keepMsgsBottomIfSticking($("msgs"));
    return;
  }
  const pinSig = String(S.cur.type || "user") + "|" + String(S.cur.id || "") + "|" + (S.pinExpanded ? "1" : "0") + "|" + items.map((it) => it.id + ":" + it.createTime + ":" + (it.emoji || "") + ":" + pinItemTitle(it.parsed || {})).join(",");
  if (!bar.hidden && bar.dataset && bar.dataset.pinSig === pinSig && bar.children && bar.children.length) return;
  if (bar.dataset) bar.dataset.pinSig = pinSig;
  bar.hidden = false;
  if (!S.pinExpanded) {
    const first = items[0];
    const p = first.parsed;
    const isLink = p.msg_type === 38 || Boolean(p.href);
    const titleStr = pinItemTitle(p);
    const senderName = p.senderName || "thành viên";
    const senderText = "Tin nhắn của " + senderName;

    const summary = h("div", {
      class: "pin-summary",
      title: titleStr + " — " + senderText,
      onclick: () => onPinItemClick(p),
    },
      h("span", { class: "pin-title" }, renderPinTitleContent(titleStr, isLink)),
      h("span", { class: "pin-sep" }, " — "),
      h("span", { class: "pin-sender" }, senderText)
    );

    const children = [
      h("span", { class: "pin-emoji" }, first.emoji || (isLink ? "🔗" : "📌")),
      summary,
    ];

    if (items.length > 1) {
      children.push(h("button", {
        class: "pin-btn-more",
        type: "button",
        "aria-label": "Danh sách ghim",
        onclick: (e) => {
          if (e && e.stopPropagation) e.stopPropagation();
          S.pinExpanded = true;
          renderPinBar();
        },
      }, "+" + (items.length - 1) + " ⌄"));
    }

    put(bar, h("div", { class: "pin-collapsed" }, children));
  } else {
    const head = h("div", { class: "pin-panel-head" },
      h("span", { class: "pin-panel-title" }, "Danh sách ghim"),
      h("button", {
        class: "pin-btn-collapse",
        type: "button",
        onclick: (e) => {
          if (e && e.stopPropagation) e.stopPropagation();
          S.pinExpanded = false;
          renderPinBar();
        },
      }, "Thu gọn")
    );

    const rows = items.map((item) => {
      const p = item.parsed;
      const isLink = p.msg_type === 38 || Boolean(p.href);
      const titleStr = pinItemTitle(p);
      const senderText = "Tin nhắn của " + (p.senderName || "thành viên");

      const thumb = isLink && p.thumb ? pinSafeUrl(p.thumb) : "";
      return h("div", {
        class: "pin-item-row",
        onclick: () => onPinItemClick(p),
      },
        h("span", { class: "pin-item-emoji" }, item.emoji || (isLink ? "🔗" : "📌")),
        h("div", { class: "pin-item-body" },
          h("div", { class: "pin-item-title" }, renderPinTitleContent(titleStr, isLink)),
          h("div", { class: "pin-item-sender" }, senderText)
        ),
        thumb ? h("img", { class: "pin-item-thumb", src: thumb, alt: "", referrerpolicy: "no-referrer" }) : null,
        h("button", {
          class: "btn sm pin-btn-unpin",
          type: "button",
          "aria-label": "Bỏ ghim " + titleStr,
          onclick: (e) => { if (e && e.stopPropagation) e.stopPropagation(); unpinPinBarItem(item, e && e.currentTarget ? e.currentTarget : null); },
        }, "Bỏ ghim")
      );
    });

    put(bar, h("div", { class: "pin-panel" }, head, h("div", { class: "pin-items-list" }, rows)));
  }
  if (typeof keepMsgsBottomIfSticking === "function") keepMsgsBottomIfSticking($("msgs"));
}
// Ảnh nhiều tấm gửi một lúc (album): Ralo ghi vị trí trong raw.content.params (group_layout_id, id_in_group, total_item_in_group).
// Tin tự gửi đến qua WS/đồng bộ (HA automation, thiết bị khác) có thể không có params.group_layout_id nhưng có
// raw.extraData.groupMediaMsg.groupLayoutId — đọc thêm nguồn này để gom đúng album bất kể ai gửi/gửi từ đâu.
function albumOf(m) {
  const c = m.raw && m.raw.content;
  let p = c && c.params;
  if (typeof p === "string") { try { p = JSON.parse(p); } catch (e) { p = null; } }
  let ed = m.raw && m.raw.extraData;
  if (typeof ed === "string") { try { ed = JSON.parse(ed); } catch (e) { ed = null; } }
  const rawGid = (p && (p.group_layout_id || p.groupLayoutId))
    || (ed && ed.groupMediaMsg && (ed.groupMediaMsg.groupLayoutId || ed.groupMediaMsg.group_layout_id));
  if (!rawGid || String(rawGid) === "0") return null;
  const totalVal = Number(p && (p.total_item_in_group ?? p.totalItemInGroup));
  const total = totalVal > 1 ? totalVal : 0;
  const hasLayoutFlag = Boolean(p && (Number(p.is_group_layout) === 1 || Number(p.isGroupLayout) === 1));
  const fromExtra = Boolean(ed && ed.groupMediaMsg && (ed.groupMediaMsg.groupLayoutId || ed.groupMediaMsg.group_layout_id));
  if (!total && !hasLayoutFlag && !fromExtra) return null;
  const rawIdx = p && (p.id_in_group ?? p.idInGroup);
  const hasIdx = rawIdx !== undefined && rawIdx !== null && rawIdx !== "" && Number.isInteger(Number(rawIdx));
  const idx = hasIdx ? Number(rawIdx) : (m._t || 0);
  return { gid: String(rawGid), idx, total: total || 2 };
}
function normMsg(m) {
  const th = arguments[1];
  const out = m.direction === "out" || m.sender_id === "me" || (S.uid && String(m.sender_id) === S.uid);
  const tid = String((th && th.id) || m._tid || m.thread_id || (S.cur && S.cur.id) || "");
  const rawTt = (th && th.type) || m._tt || m.thread_type || (S.cur && S.cur.type) || "";
  const tt = tid ? (rawTt === "group" ? "group" : "user") : "";
  const n = Object.assign({}, m, { _id: String(m.id || m.client_id || ""), _out: out, _t: Number(m.time || m.ts || 0), _tt: tt, _tid: tid });
  n._album = n.kind === "photo" ? albumOf(n) : null;
  return n;
}
const hasStickerMeta = (st) => Boolean(st && typeof st === "object" && (st.id || st.stickerId || st.sticker_id));
function msgRichness(m) {
  if (!m) return -1;
  let s = 0;
  if (m.recalled) s += 120;
  if (m.localUrl) s += 110;
  const c = m.raw && m.raw.content;
  if (m.file_url || (c && typeof c === "object" && (c.href || c.hd))) s += 100;
  if (hasStickerMeta(m.sticker)) s += 60;
  if (m.thumb_url || (c && typeof c === "object" && c.thumb)) s += 40;
  if (c && typeof c === "object") s += 30;
  if (Array.isArray(m.mentions) && m.mentions.length) s += 25;
  if (m.reply_to && typeof m.reply_to === "object") s += 20;
  if (m.raw && (m.raw.extraData || m.raw.actionId || m.raw.cmd)) s += 20;
  if (m._out) s += 10;
  return s;
}
const isPhoneLocalPath = (s) => /^(?:content:\/\/|file:\/\/|\/(?:storage|sdcard|mnt\/sdcard|data\/(?:user|data))\/)/i.test(String(s || "").trim());
const cleanMediaLabel = (s) => { const t = String(s || "").trim(); return (t && !isPhoneLocalPath(t)) ? t : ""; };
function enrichMsgFields(dst, src) {
  let improved = false;
  if (!(Array.isArray(dst.mentions) && dst.mentions.length) && Array.isArray(src.mentions) && src.mentions.length) { dst.mentions = src.mentions; improved = true; }
  if (!(dst.reply_to && typeof dst.reply_to === "object") && src.reply_to && typeof src.reply_to === "object") { dst.reply_to = src.reply_to; improved = true; }
  if (!hasStickerMeta(dst.sticker) && hasStickerMeta(src.sticker)) { dst.sticker = src.sticker; improved = true; }
  const hasUrl = Boolean(dst.file_url || dst.thumb_url || src.file_url || src.thumb_url);
  const cleanName = cleanMediaLabel(src.file_name);
  if ((!dst.file_name || isPhoneLocalPath(dst.file_name)) && cleanName) { dst.file_name = cleanName; improved = true; }
  else if (isPhoneLocalPath(dst.file_name) && hasUrl && !cleanName) { dst.file_name = ""; improved = true; }
  if (isPhoneLocalPath(dst.text)) {
    const cleanText = cleanMediaLabel(src.text);
    if (cleanText) { dst.text = cleanText; improved = true; }
    else if (hasUrl && !cleanText) { dst.text = ""; improved = true; }
  }
  for (const k of ["file_size", "file_ext"]) {
    if (!dst[k] && src[k]) { dst[k] = src[k]; improved = true; }
  }
  return improved;
}
function mergeMsgs(list, thread) {
  const before = S.msgs.length;
  const oldUrls = [];
  for (const x of S.msgs) if (x && x.localUrl) oldUrls.push(x.localUrl);
  const seen = new Map(S.msgs.map((m, i) => [m._id || "x" + i, m]));
  let n = 0;
  let changed = false;
  for (const raw of list) {
    const m = normMsg(raw, thread), key = m._id || "n" + (n++) + Math.random();
    const prev = seen.get(key);
    if (!prev) {
      changed = true;
      seen.set(key, m);
    } else if (!m.recalled && (prev.recalled || msgRichness(prev) > msgRichness(m))) {
      if (!prev.localUrl && m.localUrl) { prev.localUrl = m.localUrl; changed = true; }
      if (!prev._album && m._album) { prev._album = m._album; changed = true; }
      if (!prev._tid && m._tid) { prev._tid = m._tid; prev._tt = m._tt; }
      if (!prev.recalled) {
        if (!prev.file_url && m.file_url) { prev.file_url = m.file_url; delete prev.local_only; delete prev.e2ee; changed = true; }
        if (!prev.thumb_url && m.thumb_url) { prev.thumb_url = m.thumb_url; changed = true; }
        if (!prev.file_url && !prev.thumb_url && m.e2ee && (!prev.e2ee || prev.local_only)) { prev.e2ee = true; delete prev.local_only; changed = true; }
        if (enrichMsgFields(prev, m)) changed = true;
      }
      seen.set(key, prev);
    } else {
      const prevRich = msgRichness(prev), curRich = msgRichness(m);
      if (!m.localUrl && prev.localUrl) m.localUrl = prev.localUrl;
      if (!m._album && prev._album) m._album = prev._album;
      if (!m._tid && prev._tid) { m._tid = prev._tid; m._tt = prev._tt; }
      if (!m.recalled) {
        if (!m.file_url && prev.file_url) m.file_url = prev.file_url;
        if (!m.thumb_url && prev.thumb_url) m.thumb_url = prev.thumb_url;
        if (m.file_url) { delete m.local_only; delete m.e2ee; }
        enrichMsgFields(m, prev);
      }
      const mentionLen = (x) => (Array.isArray(x.mentions) ? x.mentions.length : 0);
      const hasObj = (v) => Boolean(v && typeof v === "object");
      if (curRich > prevRich || m.text !== prev.text || Boolean(m.recalled) !== Boolean(prev.recalled) || m.file_url !== prev.file_url || m.thumb_url !== prev.thumb_url
          || Boolean(m.e2ee) !== Boolean(prev.e2ee)
          || mentionLen(m) !== mentionLen(prev)
          || hasObj(m.reply_to) !== hasObj(prev.reply_to)
          || hasStickerMeta(m.sticker) !== hasStickerMeta(prev.sticker)
          || (m.file_name || "") !== (prev.file_name || "")
          || (m.file_size || 0) !== (prev.file_size || 0)
          || (m.file_ext || "") !== (prev.file_ext || "")) {
        changed = true;
      }
      seen.set(key, m);
    }
  }
  const echoed = new Set();
  for (const m of seen.values()) { const c = m.raw && m.raw.cliMsgId; if (c) echoed.add(String(c)); }
  for (const [k, m] of seen) { if (m.sender_id === "me" && m.client_id && echoed.has(String(m.client_id))) { if (m.localUrl) oldUrls.push(m.localUrl); seen.delete(k); } }     // tin giữ chỗ đã có bản thật: bỏ, khỏi hiện trùng / thẻ tệp trống
  S.msgs = [...seen.values()].sort((a, b) => a._t - b._t);
  const kept = new Set(S.msgs.map((m) => m && m.localUrl).filter(Boolean));
  if (typeof URL !== "undefined" && URL.revokeObjectURL) {
    for (const u of oldUrls) if (!kept.has(u)) { try { URL.revokeObjectURL(u); } catch (e) {} }
  }
  S.lastTime = S.msgs.reduce((x, m) => Math.max(x, m._t), 0);
  return changed || S.msgs.length !== before;
}
async function loadHistory() {
  const cur = S.cur; if (!cur) return;
  const tt = cur.type === "group" ? "group" : "user";
  const canReadAtStart = isTabActive() && (isStickBottom() || S.stick || isNearBottom($("msgs")));
  const d = await api("/api/thread/" + encodeURIComponent(cur.id) + "/history?type=" + tt + "&count=50" + (canReadAtStart ? "" : "&mark_read=0"));
  if (S.cur !== cur) return;
  if (d.error) return setNotice("Lỗi tải lịch sử: " + d.error, true);
  setNotice("");      // KHÔNG hiện dòng «Lịch sử 1-1 chỉ có từ khi app bắt đầu lưu…» (chủ máy bỏ 14/11); giới hạn này nêu trong README. API vẫn trả `notice`.
  await loadFiles(); await loadReactions();
  if (S.cur !== cur) return;
  const hadExisting = S.msgs.length > 0;
  const prevIds = hadExisting ? new Set(S.msgs.map((m) => m._id).filter(Boolean)) : null;
  mergeMsgs(d.messages || [], cur);
  S.hasMore = Boolean(d.has_more);
  S.nextOffset = Number(d.next_offset != null ? d.next_offset : (d.messages || []).length);
  if (hadExisting && typeof syncMsgsIncremental === "function") syncMsgsIncremental();
  else renderMsgs();
  syncChatSearchUi();
  if (isActivelyViewingBottom($("msgs"))) {
    const ids = (d.messages || []).map((m) => m.id).filter((x) => x && x !== "me");
    if (ids.length) api("/api/thread/" + encodeURIComponent(cur.id) + "/seen", "POST", { type: tt, msg_ids: ids }).catch(() => {});
    clearUnreadNewBadge();
  } else {
    if (hadExisting) {
      for (const raw of d.messages || []) {
        const nm = normMsg(raw, cur);
        if (!nm._out && (!prevIds || !prevIds.has(nm._id))) queueUnreadNewMsg(nm);
      }
    }
    syncScrollDownBtn();
  }
}
async function loadMoreHistory() {
  if (!S.cur || S.loadingMore || !S.hasMore) return;
  const cur = S.cur, tt = cur.type === "group" ? "group" : "user", box = $("msgs");
  S.loadingMore = true;
  const moreBtn = box && box.querySelector ? box.querySelector(".load-more-btn") : null;
  if (moreBtn) { moreBtn.disabled = true; moreBtn.textContent = "Đang tải tin cũ…"; }
  else renderMsgs();
  try {
    const d = await api("/api/thread/" + encodeURIComponent(cur.id) + "/history?type=" + tt + "&count=50&offset=" + S.nextOffset);
    if (S.cur !== cur) return;
    if (d.error) { toast("Lỗi tải tin cũ: " + d.error, 4000); return; }
    const prevH = box ? box.scrollHeight : 0, prevTop = box ? box.scrollTop : 0;
    mergeMsgs(d.messages || [], cur);
    S.hasMore = Boolean(d.has_more);
    S.nextOffset = Number(d.next_offset != null ? d.next_offset : (S.nextOffset + (d.messages || []).length));
    S.loadingMore = false;
    setStickBottom(false, { cancelSmooth: true });
    renderMsgs({ preserveScroll: true });
    if (box) {
      msgsStick.programmaticDepth += 1;
      try { box.scrollTop = Math.max(0, box.scrollHeight - prevH + prevTop); }
      finally { msgsStick.programmaticDepth = Math.max(0, msgsStick.programmaticDepth - 1); }
      recordMsgsScrollMetrics(box);
    }
    syncChatHeadShadow(); syncScrollDownBtn();
    if (S.chatSearch.open && S.chatSearch.q.trim()) runChatSearch(true);
    else syncChatSearchUi();
  } finally {
    if (S.cur === cur && S.loadingMore) {
      S.loadingMore = false;
      renderMsgs();
      syncChatSearchUi();
    }
  }
}
async function syncCloudHistory(row, older) {
  const cur = row || S.cur;
  if (!cur || rowTypeOf(cur) === "group" || S.syncingCloud) return;
  const tt = rowTypeOf(cur) === "group" ? "group" : "user";
  let url = "/api/thread/" + encodeURIComponent(rowIdOf(cur)) + "/history?type=" + tt + "&count=50&sync=1" + (older ? "&mark_read=0" : "");
  if (older && S.msgs.length) {
    let oldest = "";
    for (const m of S.msgs) {
      const gid = (m && (m.global_msg_id || (m.raw && (m.raw.globalMsgId || m.raw.msgId)) || m.id)) || "";
      if (gid && gid !== "me" && String(gid) !== "0") { oldest = String(gid); break; }
    }
    if (oldest) url += "&before_global_msg_id=" + encodeURIComponent(oldest);
  }
  S.syncingCloud = true;
  const prevBtn = (older && $("msgs") && $("msgs").querySelector) ? $("msgs").querySelector(".load-more-btn") : null;
  if (prevBtn) {
    prevBtn.disabled = true;
    prevBtn.textContent = "Đang đồng bộ…";
  }
  let needsRender = true;
  try {
    const d = await api(url);
    if (d && d.error) { toast("Lỗi đồng bộ: " + d.error, 4000); return d; }
    if (!S.cur || rowKey(S.cur) !== rowKey(cur)) return d;
    const incoming = (d && d.messages) || [];
    const beforeIds = new Set(S.msgs.map((m) => m._id).filter(Boolean));
    const newCount = incoming.filter((m) => {
      const id = String((m && (m.id || m.client_id)) || "");
      return id && !beforeIds.has(id);
    }).length;
    const box = $("msgs");
    const prevH = (older && box) ? box.scrollHeight : 0;
    const prevTop = (older && box) ? box.scrollTop : 0;
    if (older) setStickBottom(false, { cancelSmooth: true });
    const changed = mergeMsgs(incoming, S.cur);
    if (older) {
      if (d && d.has_more !== undefined && d.has_more !== null) S.hasMore = Boolean(d.has_more);
      if (d && d.next_offset !== undefined && d.next_offset !== null) S.nextOffset = Number(d.next_offset);
      else if (incoming.length) S.nextOffset = Math.max(S.nextOffset || 0, S.msgs.length);
    }
    S.syncingCloud = false;
    renderMsgs(older ? { preserveScroll: true } : undefined);
    needsRender = false;
    if (older && box) {
      msgsStick.programmaticDepth += 1;
      try { box.scrollTop = Math.max(0, box.scrollHeight - prevH + prevTop); }
      finally { msgsStick.programmaticDepth = Math.max(0, msgsStick.programmaticDepth - 1); }
      recordMsgsScrollMetrics(box);
    }
    syncChatHeadShadow(); syncScrollDownBtn();
    if (incoming.length > 0) {
      loadFiles();
      loadReactions();
    }
    if (typeof syncChatSearchUi === "function") syncChatSearchUi();
    const syncedCount = (d && typeof d.synced_count === "number") ? d.synced_count : (newCount || (changed ? incoming.length : 0));
    toast(syncedCount > 0 ? ("Đã đồng bộ " + syncedCount + " tin nhắn từ máy chủ") : "Không có tin mới hơn trên máy chủ");
    return d;
  } catch (e) {
    toast("Không đồng bộ được: " + ((e && e.message) || e), 5000);
  } finally {
    S.syncingCloud = false;
    if (needsRender) renderMsgs();
  }
}
function matchChatMessages(msgs, query) {
  const q = plain((query || "").trim());
  if (!q) return [];
  const out = [];
  for (const m of msgs || []) {
    if (!m || S.deleted.has(m._id) || S.recalled.has(m._id) || m.kind === "system") continue;
    const hit = plain(m.text).includes(q)
      || plain(m.file_name).includes(q)
      || plain(m.sender_name).includes(q)
      || plain(m.reply_to && m.reply_to.text).includes(q);
    if (hit) out.push(m._id);
  }
  return out;
}
function focusChatSearchHit(id) {
  if (!id) return;
  const box = $("msgs");
  if (!box) return;
  let el = null;
  if (box.querySelector) {
    try {
      const escaped = (typeof CSS !== "undefined" && CSS.escape) ? CSS.escape(id) : String(id).replace(/["\\]/g, "\\$&");
      el = box.querySelector('[data-msg-id="' + escaped + '"]');
    } catch (e) { el = null; }
  }
  if (!el && box.children) {
    el = Array.from(box.children).find((c) => (c.getAttribute && c.getAttribute("data-msg-id") === id) || (c.dataset && c.dataset.msgId === id));
  }
  if (!el) return;
  if (typeof setStickBottom === "function") setStickBottom(false, { cancelSmooth: true });
  if (typeof el.scrollIntoView === "function") el.scrollIntoView({ block: "center", behavior: "smooth" });
  if (el.classList && el.classList.add) {
    el.classList.add("pin-flash");
    setTimeout(() => { if (el.classList && el.classList.remove) el.classList.remove("pin-flash"); }, 1200);
  }
}
function syncChatSearchUi() {
  const bar = $("chat-search");
  if (bar) bar.hidden = !S.chatSearch.open;
  const btn = $("btn-chat-search");
  if (btn && btn.setAttribute) btn.setAttribute("aria-pressed", S.chatSearch.open ? "true" : "false");
  const cnt = $("chat-search-count");
  const q = (S.chatSearch.q || "").trim();
  const matches = S.chatSearch.matches || [];
  if (cnt) {
    if (!q) cnt.textContent = "";
    else if (!matches.length) cnt.textContent = "0 kết quả";
    else cnt.textContent = (S.chatSearch.idx + 1) + " / " + matches.length;
  }
  const more = $("chat-search-more");
  if (more) {
    more.hidden = !(S.chatSearch.open && S.hasMore && q && !matches.length);
    more.disabled = Boolean(S.loadingMore);
  }
  const prev = $("chat-search-prev");
  if (prev) prev.disabled = !matches.length;
  const next = $("chat-search-next");
  if (next) next.disabled = !matches.length;
}
function runChatSearch(keepCur) {
  const prevId = keepCur && S.chatSearch.idx >= 0 ? S.chatSearch.matches[S.chatSearch.idx] : null;
  const matches = matchChatMessages(S.msgs, S.chatSearch.q);
  S.chatSearch.matches = matches;
  let idx = -1;
  if (matches.length) {
    if (keepCur && prevId) {
      const found = matches.indexOf(prevId);
      idx = found >= 0 ? found : matches.length - 1;
    } else {
      idx = matches.length - 1;
    }
  }
  S.chatSearch.idx = idx;
  syncChatSearchUi();
  renderMsgs();
  if (idx >= 0) focusChatSearchHit(matches[idx]);
}
function stepChatSearch(delta) {
  const matches = S.chatSearch.matches;
  if (!matches.length) return;
  S.chatSearch.idx = (S.chatSearch.idx + delta + matches.length) % matches.length;
  syncChatSearchUi();
  renderMsgs();
  focusChatSearchHit(matches[S.chatSearch.idx]);
}
function openChatSearch() {
  if (!S.cur) return;
  S.chatSearch.open = true;
  syncChatSearchUi();
  const inp = $("chat-search-in");
  if (inp) {
    inp.value = S.chatSearch.q || "";
    if (inp.focus) inp.focus();
    if (inp.select) inp.select();
  }
}
function closeChatSearch(silent) {
  const was = S.chatSearch.open;
  S.chatSearch = { open: false, q: "", matches: [], idx: -1 };
  const inp = $("chat-search-in");
  if (inp) inp.value = "";
  syncChatSearchUi();
  if (!silent && was) renderMsgs();
}
async function loadFiles() {
  const cur = S.cur; if (!cur) return;
  const tt = cur.type === "group" ? "group" : "user";
  try { const d = await api("/api/file/list?thread_type=" + tt + "&thread_id=" + encodeURIComponent(cur.id)); if (S.cur !== cur || !d || d.error) return; S.files = {}; for (const f of d.files || []) S.files[String(f.msg_id)] = f; } catch (e) { /* giữ bản cũ */ }
}
function stopPoll() { if (S.pollT) { clearInterval(S.pollT); S.pollT = null; } }
let pollBusy = false;      // tick sau BỎ QUA nếu tick trước (yêu cầu mạng) chưa xong
function startPoll() {   // lưới an toàn: SSE lo việc tức thì, vòng này chỉ bù khi SSE đứt
  stopPoll();
  S.pollT = setInterval(async () => {
    if (pollBusy || !S.cur || document.hidden || (S.sse && Date.now() - S.sseSeen <= 20000)) return;
    const cur = S.cur, tt = cur.type === "group" ? "group" : "user";
    const box = typeof $ === "function" ? $("msgs") : null;
    const canReadNow = typeof isActivelyViewingBottom === "function" ? isActivelyViewingBottom(box) : !document.hidden;
    pollBusy = true;
    try {
      const d = await api("/api/thread/" + encodeURIComponent(cur.id) + "/updates?type=" + tt + "&after=" + Math.max(0, S.lastTime - 1) + (canReadNow ? "" : "&mark_read=0"));
      if (S.cur !== cur || d.error || !(d.messages || []).length) return;
      const before = S.msgs.length;
      const prevIds = new Set(S.msgs.map((m) => m._id).filter(Boolean));
      mergeMsgs(d.messages, cur);
      if (S.msgs.length !== before) {
        if (!canReadNow) {
          setStickBottom(false);
          for (const m of d.messages) {
            const nm = typeof normMsg === "function" ? normMsg(m, cur) : m;
            if (nm && !nm._out && !prevIds.has(nm._id)) {
              if (typeof queueUnreadNewMsg === "function") queueUnreadNewMsg(nm);
              if (typeof touchConv === "function") touchConv(tt, cur.id, m, { open: false });
            }
          }
          if (typeof renderBadges === "function") renderBadges();
          if (S.tab === "chats" && typeof renderList === "function") renderList();
          if (S.tab === "watch" && typeof renderWatch === "function") renderWatch();
        }
        await loadFiles();
        if (S.cur === cur) {
          if (typeof syncMsgsIncremental === "function") syncMsgsIncremental();
          else renderMsgs();
        }
      }
    } catch (e) { /* tick sau */ } finally { pollBusy = false; }
  }, 3000);
}
const downloadUrl = (m) => withAcct("/api/file/download?thread_type=" + ((m && m._tt) || typeParam()) + "&thread_id=" + encodeURIComponent((m && m._tid) || (S.cur && S.cur.id) || "") + "&msg_id=" + encodeURIComponent((m && m._id) || ""));
// Xem ảnh/video ngay từ máy chủ Ralo (máy chủ chuyển tiếp bằng phiên Ralo, không cần chờ tải về): bản đã tải về vẫn ưu tiên.
const viewUrl = (m, thumb) => withAcct("/api/file/view?thread_type=" + ((m && m._tt) || typeParam()) + "&thread_id=" + encodeURIComponent((m && m._tid) || (S.cur && S.cur.id) || "") + "&msg_id=" + encodeURIComponent((m && m._id) || "") + (thumb ? "&thumb=1" : ""));
const fileRecOf = (m) => { const rec = S.files && m && S.files[m._id]; return rec && (!m._tid || !rec.thread_id || (String(rec.thread_id) === String(m._tid) && (!m._tt || !rec.thread_type || rec.thread_type === m._tt))) ? rec : null; };
const msgHasThread = (m) => Boolean(m && (m._tid || (S.cur && S.cur.id)));
const msgThreadIsCur = (m) => !m || !m._tid || Boolean(S.cur && String(S.cur.id) === String(m._tid) && (!m._tt || typeParam() === m._tt));
const localSrc = (m) => { const rec = fileRecOf(m); return (m && m.localUrl) || (rec && rec.status === "downloaded" ? downloadUrl(m) : ""); };      // bản ĐÃ có trên máy chủ (không tính xem trực tiếp)
// /api/file/view chỉ phục vụ ảnh/video/âm thanh (mime_for_name ở src/rest/file_inbox.rs, khác thì 415) — tệp thường (.xlsx, .pdf…) KHÔNG được dựng viewUrl (30/11: «Lưu về máy» tệp xlsx hỏng).
const AUDIO_EXT = /\.(mp3|aac|m4a|ogg|wav)$/i;
const viewableMsg = (m) => Boolean(m && (m.kind === "photo" || m.kind === "voice" || isImageMsg(m) || isVideoMsg(m) || AUDIO_EXT.test(m.file_name || "")));
const mediaSrc = (m) => { const rec = fileRecOf(m); return rec && rec.status === "downloaded" ? downloadUrl(m) : ((m && m.localUrl) || (m && safeUrl(m.file_url) && msgHasThread(m) && m._id && viewableMsg(m) ? viewUrl(m) : "")); };
function photoSrc(m) { const rec = fileRecOf(m); return (m && m.localUrl) || (rec && rec.status === "downloaded" ? downloadUrl(m) : (m && safeUrl(m.file_url) && msgHasThread(m) && m._id ? viewUrl(m) : "")); }
const MEDIA_SLOW_MSG = "Máy chủ Zalo chậm, thử lại";
const MEDIA_PROCESSING_MSG = "Ảnh đang xử lý";
const MEDIA_TEMP_MAX_RETRIES = 4;
const MEDIA_PROBE_READY_MAX = 1;
function isTempMediaStatus(status) { return status === 503 || status === 429; }
function parseRetryAfterMs(res, attemptIdx) {
  let base = 2000;
  const raw = res && res.headers && typeof res.headers.get === "function" ? res.headers.get("retry-after") : "";
  const secs = Number(String(raw || "").trim());
  if (Number.isFinite(secs) && secs > 0) base = Math.round(secs * 1000);
  const scaled = base * Math.max(1, (attemptIdx || 0) + 1);
  return Math.max(1000, Math.min(10000, scaled));
}
function probeTempMediaView(probeUrl, opts) {
  return fetch(probeUrl, { method: "HEAD" }).then((res) => {
    if (!opts.isActive()) return;
    const ct = res && res.headers && typeof res.headers.get === "function" ? String(res.headers.get("content-type") || "") : "";
    const isReady = Boolean(res && res.ok && (opts.retries > 0 || /^image\//i.test(ct)));
    if (isReady) {
      opts.onReady();
      return;
    }
    if (res && isTempMediaStatus(res.status)) {
      opts.onProcessing(res);
    }
  }).catch(() => {});
}
function retryViewUrl(url, attempt) {
  const s = String(url || "");
  if (s.indexOf("/api/file/view") < 0) return url;
  const clean = s
    .replace(/([?&])_r=\d+(?=&|$)/g, "$1")
    .replace(/\?&+/, "?")
    .replace(/&&+/g, "&")
    .replace(/[?&]$/, "");
  return clean + (clean.includes("?") ? "&" : "?") + "_r=" + encodeURIComponent(String(attempt));
}
function attachMediaViewRetry(el, m, opts) {
  const baseSrc = (el && ((el.getAttribute && el.getAttribute("src")) || el.src)) || "";
  if (baseSrc.indexOf("/api/file/view") < 0) return;
  const isVideo = Boolean(opts && opts.isVideo);
  const fallbackUrl = (opts && opts.fallbackUrl) || "";
  const hostEl = (opts && opts.hostEl) || null;
  let autoRetried = false, attempt = 0, fallbackUsed = false, notice = null;
  let tempRetries = 0, probeReadyRetries = 0, tempTimer = null, probing = false;
  const clearTempTimer = () => {
    if (tempTimer !== null) {
      clearTimeout(tempTimer);
      tempTimer = null;
    }
  };
  const restoreEl = () => { el.hidden = false; };
  const setNoticeText = (text, isProcessing) => {
    if (!notice) return;
    const textEl = notice.querySelector && notice.querySelector(".media-retry-text");
    if (textEl) textEl.textContent = text;
    if (notice.classList && typeof notice.classList.toggle === "function") {
      notice.classList.toggle("media-processing", Boolean(isProcessing));
    }
  };
  const clearNotice = () => {
    if (notice && notice.remove) notice.remove();
    notice = null;
  };
  const probeTempStatus = () => {
    if (isVideo || typeof fetch !== "function" || probing || !msgThreadIsCur(m) || !notice) return;
    probing = true;
    probeTempMediaView(retryViewUrl(baseSrc, attempt + 1), {
      retries: tempRetries,
      isActive: () => msgThreadIsCur(m) && Boolean(notice),
      onReady: () => {
        clearTempTimer();
        probeReadyRetries += 1;
        restoreEl();
        clearNotice();
        attempt += 1;
        el.src = retryViewUrl(baseSrc, attempt);
      },
      onProcessing: (res) => {
        el.hidden = true;
        if (tempRetries < MEDIA_TEMP_MAX_RETRIES) {
          setNoticeText(MEDIA_PROCESSING_MSG + "…", true);
          const delay = parseRetryAfterMs(res, tempRetries);
          tempRetries += 1;
          clearTempTimer();
          tempTimer = setTimeout(() => {
            tempTimer = null;
            if (!msgThreadIsCur(m) || !notice) return;
            probeTempStatus();
          }, delay);
        } else {
          setNoticeText(MEDIA_PROCESSING_MSG, true);
        }
      },
    }).finally(() => {
      probing = false;
    });
  };
  const showSlowNotice = () => {
    if (notice) return;
    if (hostEl) {
      if (hostEl.querySelector && hostEl.querySelector(".media-retry")) return;
    } else if (el.parentNode && el.parentNode.tagName === "A") {
      if (!(el.parentNode.parentNode && typeof el.parentNode.parentNode.insertBefore === "function")) return;
    } else if (!(el.parentNode && typeof el.parentNode.append === "function")) {
      return;
    }
    notice = h("div", {
      class: "media-retry",
      role: "status",
      onclick: (e) => {
        if (e && e.preventDefault) e.preventDefault();
        if (e && e.stopPropagation) e.stopPropagation();
      },
    },
      h("span", { class: "media-retry-text" }, MEDIA_SLOW_MSG),
      h("button", {
        type: "button",
        class: "link media-retry-btn",
        onclick: (e) => {
          if (e && e.preventDefault) e.preventDefault();
          if (e && e.stopPropagation) e.stopPropagation();
          if (!msgThreadIsCur(m)) return;
          clearTempTimer();
          probing = false;
          tempRetries = 0;
          probeReadyRetries = 0;
          restoreEl();
          clearNotice();
          attempt += 1;
          el.src = retryViewUrl(baseSrc, attempt);
          if (isVideo && typeof el.load === "function") el.load();
        },
      }, "Thử lại"));
    if (hostEl) hostEl.append(notice);
    else if (el.parentNode && el.parentNode.tagName === "A") el.parentNode.parentNode.insertBefore(notice, el.parentNode.nextSibling);
    else el.parentNode.append(notice);
    if (typeof keepMsgsBottomIfSticking === "function") keepMsgsBottomIfSticking($("msgs"));
    if (!isVideo && probeReadyRetries < MEDIA_PROBE_READY_MAX) probeTempStatus();
  };
  const onMediaReady = () => {
    clearTempTimer();
    probing = false;
    tempRetries = 0;
    probeReadyRetries = 0;
    restoreEl();
    clearNotice();
    if (typeof keepMsgsBottomIfSticking === "function") keepMsgsBottomIfSticking($("msgs"));
  };
  if (isVideo) {
    el.addEventListener("loadedmetadata", onMediaReady);
    el.addEventListener("canplay", onMediaReady);
  } else {
    el.addEventListener("load", onMediaReady);
  }
  el.addEventListener("error", () => {
    if (!msgThreadIsCur(m)) return;
    if (!autoRetried) {
      autoRetried = true;
      attempt += 1;
      el.src = retryViewUrl(baseSrc, attempt);
      if (isVideo && typeof el.load === "function") el.load();
      return;
    }
    const curSrc = (el.getAttribute && el.getAttribute("src")) || el.src || "";
    if (fallbackUrl && !fallbackUsed && curSrc.indexOf("/api/file/view") >= 0) {
      fallbackUsed = true;
      el.src = fallbackUrl;
      return;
    }
    showSlowNotice();
  });
}
const VIDEO_EXT = /\.(mp4|mov|m4v|webm|mkv|3gp)$/i, IMAGE_EXT = /\.(jpe?g|png|webp|gif)$/i;
const isVideoFile = (f) => Boolean(f && (/^video\//.test(f.type || "") || VIDEO_EXT.test(f.name || "")));
const isVideoMsg = (m) => Boolean(m && (m.kind === "video" || (m.kind === "file" && (VIDEO_EXT.test(m.file_name || "") || VIDEO_EXT.test(m.text || "") || VIDEO_EXT.test(m.file_url || "")) && Boolean(m.file_url))));
const isImageMsg = (m) => m.kind === "photo" || (m.kind === "file" && IMAGE_EXT.test(m.file_name || ""));
const STICKER_EXT = { PNG: 0, JPG: 1, WEBP: 2 };
const STICKER_DEFAULT_FRAME_MS = 250;
const isStaticWebpcUrl = (u) => /\/api\/emoticon\/sticker\/webpc(?:\?|$)/i.test(String(u || ""));
const looksLikeSpriteUrl = (u) => /\/api\/emoticon\/sprite(?:\?|$)|[/_-]sprite\.(?:png|webp|jpe?g)(?:\?|$)/i.test(String(u || ""));
const looksLikeAnimatedWebpSpriteUrl = (u) => /[?&]ext=2(?:&|$)|\.webp(?:\?|$)/i.test(String(u || ""));
function stickerPositiveInt(v) {
  const n = Number(v);
  return Number.isFinite(n) && Math.floor(n) > 0 ? Math.floor(n) : 0;
}
function stickerOptionalInt(v) {
  if (v === undefined || v === null || v === "") return null;
  const n = Number(v);
  return Number.isFinite(n) && Math.floor(n) >= 0 ? Math.floor(n) : null;
}
function stickerDurationMs(duration, frames) {
  // Zalo PC (+ou9): `duration` là thời gian mỗi khung hình (ms), mặc định 250ms/khung.
  const d = Number(duration);
  const f = Math.max(1, stickerPositiveInt(frames) || 1);
  const perFrame = (Number.isFinite(d) && d > 0) ? d : STICKER_DEFAULT_FRAME_MS;
  return Math.max(200, Math.min(30000, Math.round(perFrame * f)));
}
function appendStickerQuery(rawUrl, checksum, version) {
  const u = safeUrl(rawUrl);
  if (!u || /^data:/i.test(u)) return u;
  const cs = String(checksum || "").trim();
  const ver = stickerPositiveInt(version);
  if (cs && !/[?&]checksum=/i.test(u)) {
    return u + (u.includes("?") ? "&" : "?") + "checksum=" + encodeURIComponent(cs);
  }
  if (ver > 0 && !/[?&](?:version|checksum)=/i.test(u)) {
    return u + (u.includes("?") ? "&" : "?") + "version=" + encodeURIComponent(String(ver));
  }
  return u;
}
function builtInStickerSpec(catId, id) {
  if (String(catId || "").trim() !== "0") return null;
  const n = stickerPositiveInt(id);
  if (n < 1 || n > 30) return null;
  const gifUrl = "https://stc-chat.zdn.vn/images/stickers/default/" + n + ".gif";
  const staticUrl = "https://stc-chat.zdn.vn/images/stickers/default/thumb/" + n + ".png";
  return {
    url: gifUrl,
    mode: "gif",
    webpUrl: "",
    spriteUrl: "",
    gifUrl,
    staticUrl,
    thumbUrl: staticUrl,
    totalFrames: 0,
    duration: 0,
    ext: null,
    fkey: 0,
    checksum: "",
    version: 0,
    source: 0,
    text: "",
  };
}
function cssSafeUrl(u) {
  const s = safeUrl(u);
  if (!s) return "";
  return s.replace(/["\\()\r\n]/g, (ch) => encodeURIComponent(ch));
}
function setStyleVar(el, name, val) {
  if (!el || !el.style) return;
  if (typeof el.style.setProperty === "function") el.style.setProperty(name, val);
  else el.style[name] = val;
}
function stickerSpecFromObj(it, prev) {
  const o = it && typeof it === "object" ? it : {};
  const p = prev && typeof prev === "object" ? prev : {};
  const webpUrl = safeUrl(o.webp_url || o.stickerWebpUrl || o.webpUrl || p.webpUrl || "");
  let spriteUrl = safeUrl(o.sprite_url || o.stickerSpriteUrl || o.spriteUrl || p.spriteUrl || "");
  const gifUrl = safeUrl(o.gif_url || o.stickerGifUrl || o.gifUrl || p.gifUrl || "");
  const staticUrl = safeUrl(o.static_url || o.stickerUrl || o.staticUrl || p.staticUrl || "");
  const rawUrl = safeUrl(o.url || p.url || "");
  if (rawUrl && looksLikeSpriteUrl(rawUrl) && !spriteUrl) spriteUrl = rawUrl;
  const totalFrames = stickerPositiveInt(o.total_frames) || stickerPositiveInt(o.totalFrames) || stickerPositiveInt(o.frames) || stickerPositiveInt(p.totalFrames);
  const rawDur = o.duration !== undefined && o.duration !== null && o.duration !== "" ? Number(o.duration) : NaN;
  const prevDur = p.duration !== undefined && p.duration !== null && p.duration !== "" ? Number(p.duration) : NaN;
  const duration = (Number.isFinite(rawDur) && rawDur > 0) ? rawDur : ((Number.isFinite(prevDur) && prevDur > 0) ? prevDur : 0);
  const extRaw = stickerOptionalInt(o.ext);
  const ext = extRaw !== null ? extRaw : stickerOptionalInt(p.ext);
  const fkeyRaw = stickerOptionalInt(o.fkey);
  const fkey = fkeyRaw !== null ? fkeyRaw : (stickerOptionalInt(p.fkey) || 0);
  const sourceRaw = stickerOptionalInt(o.source);
  const source = sourceRaw !== null ? sourceRaw : (stickerOptionalInt(p.source) || 0);
  const checksum = String((o.checksum !== undefined && o.checksum !== null && String(o.checksum).trim() !== "") ? o.checksum : (p.checksum || "")).trim();
  const version = stickerPositiveInt(o.version) || stickerPositiveInt(p.version);
  const text = String((o.text !== undefined && o.text !== null && String(o.text) !== "") ? o.text : (p.text || ""));
  const rawType = (o.type !== undefined && o.type !== null && String(o.type).trim() !== "") ? o.type : (o.stickerType ?? o.sticker_type ?? p.type ?? "");
  const stype = String(rawType ?? "").trim();
  const thumbBase = webpUrl || staticUrl || (rawUrl && rawUrl !== spriteUrl ? rawUrl : "");
  const thumbUrl = thumbBase ? appendStickerQuery(thumbBase, "", version) : "";
  // Logic chọn URL phát động khớp Zalo PC (_getStickerUrl, compact-app-pc.js):
  // ext === 2 (WEBP) => stickerSpriteUrl là WebP động; ext !== 2 && totalFrames >= 2 => stickerSpriteUrl là sprite ngang;
  // stickerWebpUrl là ảnh tĩnh thu nhỏ (trừ nguồn ngoài không phải /webpc và không có sprite/ext tĩnh).
  let mode = "", url = "";
  if (spriteUrl && (ext === STICKER_EXT.WEBP || (totalFrames <= 1 && looksLikeAnimatedWebpSpriteUrl(spriteUrl)))) {
    mode = "webp";
    url = appendStickerQuery(spriteUrl, checksum, version);
  } else if (spriteUrl && totalFrames >= 2) {
    mode = "sprite";
    url = appendStickerQuery(spriteUrl, checksum, version);
  } else if (spriteUrl && totalFrames === 0 && stype !== "1" && (!webpUrl || isStaticWebpcUrl(webpUrl))) {
    mode = "sprite";
    url = appendStickerQuery(spriteUrl, checksum, version);
  } else if (gifUrl) {
    mode = "gif";
    url = appendStickerQuery(gifUrl, checksum, version);
  } else if (webpUrl && !isStaticWebpcUrl(webpUrl) && !(ext !== null && ext !== STICKER_EXT.WEBP && totalFrames === 1)) {
    mode = "webp";
    url = appendStickerQuery(webpUrl, checksum, version);
  } else if (thumbUrl || staticUrl || rawUrl) {
    mode = "static";
    url = thumbUrl || appendStickerQuery(staticUrl || rawUrl, "", version);
  }
  return {
    url,
    mode,
    webpUrl,
    spriteUrl: spriteUrl ? appendStickerQuery(spriteUrl, checksum, version) : "",
    gifUrl: gifUrl ? appendStickerQuery(gifUrl, checksum, version) : "",
    staticUrl,
    thumbUrl,
    totalFrames,
    duration,
    ext,
    fkey,
    checksum,
    version,
    source,
    text,
    type: stype,
  };
}
function cacheStickerItem(it) {
  if (!it || typeof it !== "object") return null;
  const id = String(it.id || it.stickerId || it.sticker_id || "").trim();
  if (!id) return null;
  const spec = stickerSpecFromObj(it, S.stickerUrls.get(id));
  if (!spec.url) return null;
  setCapped(S.stickerUrls, id, spec, CAP_STICKERS);
  return spec;
}
function stickerMeta(m) {
  if (!m || typeof m !== "object") return null;
  const st = (m.sticker && typeof m.sticker === "object") ? m.sticker : null;
  let c = m.raw && m.raw.content;
  if (typeof c === "string") {
    const t = c.trim();
    if (t.startsWith("{")) {
      try { c = JSON.parse(t); } catch (e) { c = null; }
    } else {
      c = null;
    }
  }
  const rawObj = (c && typeof c === "object") ? c : null;
  const pick = (...keys) => {
    for (const src of [st, rawObj]) {
      if (!src) continue;
      for (const k of keys) {
        if (src[k] !== undefined && src[k] !== null && String(src[k]).trim() !== "") return String(src[k]).trim();
      }
    }
    return "";
  };
  const id = pick("id", "stickerId", "sticker_id");
  const catId = pick("cat_id", "cate_id", "catId", "cateId");
  const type = pick("type", "stickerType", "sticker_type");
  const rawSpec = rawObj ? stickerSpecFromObj(rawObj) : null;
  let spec = stickerSpecFromObj(st, rawSpec);
  if (!spec.url) {
    const builtIn = builtInStickerSpec(catId, id);
    if (builtIn) spec = builtIn;
  }
  if (!id && !spec.url) return null;
  return {
    id,
    catId,
    type,
    url: spec.url,
    mode: spec.mode,
    webpUrl: spec.webpUrl,
    spriteUrl: spec.spriteUrl,
    gifUrl: spec.gifUrl,
    staticUrl: spec.staticUrl,
    thumbUrl: spec.thumbUrl,
    totalFrames: spec.totalFrames,
    duration: spec.duration,
    ext: spec.ext,
    fkey: spec.fkey,
    checksum: spec.checksum,
    version: spec.version,
    source: spec.source,
    text: spec.text || "",
  };
}
const isStickerMsg = (m) => Boolean(m && (m.kind === "sticker" || (m.raw && m.raw.msgType === "chat.sticker")));
function stickerNeedsDetailUpgrade(spec, meta) {
  if (!spec || !spec.url) return true;
  if (!meta || !/^\d+$/.test(meta.id || "")) return false;
  const detKey = (S.uid || "") + ":" + meta.id;
  if (S.stickerDetailFetched && S.stickerDetailFetched.has(detKey)) return false;
  if (spec.mode === "sprite" && spec.totalFrames === 0) return true;
  if (spec.mode === "static" && !spec.spriteUrl && !spec.gifUrl && spec.totalFrames === 0 && String(meta.type || "") !== "1") return true;
  return false;
}
async function resolveStickerUrl(meta) {
  if (!meta) return null;
  const builtIn = builtInStickerSpec(meta.catId, meta.id);
  if (builtIn) return builtIn;
  const metaSpec = meta.url ? {
    url: meta.url,
    mode: meta.mode || "static",
    webpUrl: meta.webpUrl || "",
    spriteUrl: meta.spriteUrl || "",
    gifUrl: meta.gifUrl || "",
    staticUrl: meta.staticUrl || meta.url,
    thumbUrl: meta.thumbUrl || meta.staticUrl || meta.url,
    totalFrames: meta.totalFrames || 0,
    duration: meta.duration || 0,
    ext: meta.ext !== undefined ? meta.ext : null,
    fkey: meta.fkey || 0,
    checksum: meta.checksum || "",
    version: meta.version || 0,
    source: meta.source || 0,
    text: meta.text || "",
  } : null;
  if (metaSpec && !stickerNeedsDetailUpgrade(metaSpec, meta)) return metaSpec;
  if (meta.url && !/^\d+$/.test(meta.id || "")) return metaSpec;
  if (meta.id && S.stickerUrls.has(meta.id)) {
    const cached = S.stickerUrls.get(meta.id);
    if (!stickerNeedsDetailUpgrade(cached, meta)) return cached;
  }
  if (meta.catId && /^\d+$/.test(meta.catId)) {
    const catKey = (S.uid || "") + ":" + meta.catId;
    if (!S.stickerCatLoaded.has(catKey)) {
      let req = S.stickerCatInflight.get(catKey);
      if (!req) {
        req = api("/api/stickers/category/" + encodeURIComponent(meta.catId))
          .then((r) => {
            if (r && !r.error && Array.isArray(r.items)) {
              r.items.forEach(cacheStickerItem);
              addCapped(S.stickerCatLoaded, catKey, CAP_STICKER_KEYS);
            }
          })
          .catch(() => {})
          .finally(() => {
            if (S.stickerCatInflight.get(catKey) === req) S.stickerCatInflight.delete(catKey);
          });
        S.stickerCatInflight.set(catKey, req);
      }
      await req;
    }
    if (meta.id && S.stickerUrls.has(meta.id)) {
      const catHit = S.stickerUrls.get(meta.id);
      if (!stickerNeedsDetailUpgrade(catHit, meta)) return catHit;
    }
  }
  if (meta.id && /^\d+$/.test(meta.id)) {
    const detKey = (S.uid || "") + ":" + meta.id;
    if (!S.stickerDetailFetched || !S.stickerDetailFetched.has(detKey)) {
      let req = S.stickerDetailInflight.get(detKey);
      if (!req) {
        req = api("/api/stickers/detail/" + encodeURIComponent(meta.id))
          .then((r) => {
            if (r && !r.error) {
              if (r.item) cacheStickerItem(r.item);
              if (S.stickerDetailFetched) addCapped(S.stickerDetailFetched, detKey, CAP_STICKER_KEYS);
            }
          })
          .catch(() => {})
          .finally(() => {
            if (S.stickerDetailInflight.get(detKey) === req) S.stickerDetailInflight.delete(detKey);
          });
        S.stickerDetailInflight.set(detKey, req);
      }
      await req;
    }
    if (S.stickerUrls.has(meta.id)) return S.stickerUrls.get(meta.id);
  }
  return metaSpec;
}
function applySpriteFrames(el, spriteUrl, frames, duration, frameWidth, frameHeight, fkey) {
  const n = Math.max(1, Math.floor(Number(frames) || 0) || 1);
  el.dataset.frames = String(n);
  el.dataset.spriteUrl = spriteUrl;
  if (frameWidth > 0 && frameHeight > 0) {
    el.dataset.frameWidth = String(frameWidth);
    el.dataset.frameHeight = String(frameHeight);
  }
  const safeCss = cssSafeUrl(spriteUrl);
  if (!safeCss) return;
  el.style.backgroundImage = 'url("' + safeCss + '")';
  if (n > 1) {
    const endPct = ((n / (n - 1)) * 100).toFixed(4) + "%";
    const durMs = stickerDurationMs(duration, n);
    const fk = Math.min(n - 1, Math.max(0, Math.floor(Number(fkey) || 0)));
    const restPos = fk > 0 ? ((fk / (n - 1)) * 100).toFixed(4) + "% 0" : "0 0";
    el.style.backgroundSize = (n * 100) + "% 100%";
    setStyleVar(el, "--sprite-frames", String(n));
    setStyleVar(el, "--sprite-end", endPct);
    // Sticker động luôn phát như Zalo PC, KHÔNG theo prefers-reduced-motion của hệ điều hành (chủ máy 30/11).
    delete el.dataset.reducedMotion;
    el.style.backgroundPosition = "0% 0";
    el.style.animation = "sticker-sprite-play " + durMs + "ms steps(" + n + ", end) infinite";
  } else {
    el.style.backgroundSize = "contain";
    el.style.backgroundPosition = "center";
    el.style.animation = "none";
  }
}
function createStickerVisual(spec, opts) {
  const o = opts && typeof opts === "object" ? opts : {};
  const sp = spec && typeof spec === "object" ? spec : {};
  const altText = o.alt !== undefined ? String(o.alt) : String(sp.text || "Nhãn dán");
  const fallbackText = o.fallbackText || sp.text || "[Sticker]";
  const tried = o._tried instanceof Set ? o._tried : new Set();
  const replaceEl = (oldEl, nextEl) => {
    if (typeof oldEl.replaceWith === "function") oldEl.replaceWith(nextEl);
    else if (oldEl.parentNode && typeof oldEl.parentNode.replaceChildren === "function") oldEl.parentNode.replaceChildren(nextEl);
  };
  const makeImg = (imgUrl, imgMode) => {
    tried.add(imgUrl);
    const props = {
      class: "sticker-img",
      src: imgUrl,
      alt: altText,
      loading: "lazy",
      referrerpolicy: "no-referrer",
    };
    if (imgMode === "webp" || imgMode === "gif") props["data-sticker-mode"] = imgMode;
    const img = h("img", props);
    img.addEventListener("error", () => {
      if (imgMode === "webp" && sp.spriteUrl && sp.spriteUrl !== imgUrl && sp.ext !== STICKER_EXT.WEBP && !tried.has(sp.spriteUrl)) {
        tried.add(sp.spriteUrl);
        replaceEl(img, createStickerVisual(Object.assign({}, sp, { mode: "sprite", url: sp.spriteUrl, webpUrl: "" }), Object.assign({}, o, { _tried: tried })));
        return;
      }
      for (const cand of [sp.thumbUrl, sp.staticUrl]) {
        const nextStatic = safeUrl(cand);
        if (nextStatic && !tried.has(nextStatic)) {
          replaceEl(img, makeImg(nextStatic, "static"));
          return;
        }
      }
      replaceEl(img, h("span", { class: "sticker-fallback" }, fallbackText));
    }, { once: true });
    return img;
  };
  const safeSpriteCss = sp.mode === "sprite" && sp.spriteUrl ? cssSafeUrl(sp.spriteUrl) : "";
  if (sp.mode === "sprite" && sp.spriteUrl && safeSpriteCss) {
    tried.add(sp.spriteUrl);
    const cachedMeta = S.stickerSpriteMeta.get(sp.spriteUrl);
    if (!sp.totalFrames && cachedMeta && cachedMeta.singleImage) {
      return makeImg(sp.spriteUrl, "webp");
    }
    const el = h("div", {
      class: "sticker-sprite" + (o.picker ? " sticker-picker-sprite" : ""),
      role: "img",
      "aria-label": altText,
    });
    const knownFrames = sp.totalFrames || (cachedMeta && cachedMeta.totalFrames) || 0;
    if (knownFrames > 0) {
      applySpriteFrames(el, sp.spriteUrl, knownFrames, sp.duration, cachedMeta ? cachedMeta.frameWidth : 0, cachedMeta ? cachedMeta.frameHeight : 0, sp.fkey);
    } else {
      el.style.backgroundImage = 'url("' + safeSpriteCss + '")';
      el.style.backgroundSize = "auto 100%";
      el.style.backgroundPosition = "0 0";
      if (typeof Image === "function") {
        const probe = new Image();
        probe.referrerPolicy = "no-referrer";
        probe.onload = () => {
          const nw = Number(probe.naturalWidth) || 0;
          const nh = Number(probe.naturalHeight) || 0;
          if (nw > 0 && nh > 0) {
            let frames = 1, fw = nw, fh = nh;
            if (nw > nh) {
              frames = Math.max(1, Math.round(nw / nh));
              fw = nh;
            }
            const singleImage = frames <= 1;
            setCapped(S.stickerSpriteMeta, sp.spriteUrl, { totalFrames: frames, frameWidth: fw, frameHeight: fh, singleImage }, CAP_SPRITE_META);
            if (singleImage) {
              replaceEl(el, makeImg(sp.spriteUrl, "webp"));
            } else {
              applySpriteFrames(el, sp.spriteUrl, frames, sp.duration, fw, fh, sp.fkey);
            }
          }
        };
        probe.onerror = () => {
          const fb = safeUrl(sp.thumbUrl || sp.staticUrl || (sp.webpUrl && sp.webpUrl !== sp.spriteUrl ? sp.webpUrl : ""));
          if (fb && !tried.has(fb)) {
            replaceEl(el, makeImg(fb, "static"));
          } else {
            replaceEl(el, h("span", { class: "sticker-fallback" }, fallbackText));
          }
        };
        probe.src = sp.spriteUrl;
      }
    }
    return el;
  }
  const safeFallbackUrl = sp.mode === "sprite" ? safeUrl(sp.thumbUrl || sp.staticUrl || (sp.webpUrl && sp.webpUrl !== sp.spriteUrl ? sp.webpUrl : "")) : safeUrl(sp.url);
  if (safeFallbackUrl) return makeImg(safeFallbackUrl, (sp.mode === "webp" || sp.mode === "gif") ? sp.mode : "static");
  return h("span", { class: "sticker-fallback" }, fallbackText);
}
const URL_RE = /(https?:\/\/[^\s<>"']+)/g;
// Bấm vào @Tên trong tin nhắn: mở hội thoại 1-1 với người đó (đã có hồ sơ thì dùng luôn, chưa có thì mở hội thoại mới) —
// cách chủ máy xác nhận cho "ra thông tin tài khoản" (vào hội thoại rồi bấm nút Thông tin cũng xem được hồ sơ đầy đủ).
function openMentionThread(uid, name) {
  if (uid === "-1") return;   // «@All» (cả nhóm) không phải một người, không có gì để mở
  openThread(rowOf("user", uid) || { type: "user", id: String(uid), name: name || "" });
}
// tin chữ thường có URL ⇒ bấm mở thẳng tab mới (giống Tele); mentions (pos/len tính theo UTF-16, khớp cách JS đếm ký tự chuỗi sẵn,
// không cần đổi đơn vị như bên Rust) ⇒ tô màu + bấm vào ra hội thoại người đó, theo đúng ảnh Ralo thật chủ máy gửi.
function linkify(text, mentions) {
  const frag = document.createDocumentFragment(), str = text || "";
  const data = typeof window !== "undefined" && window.EmojiData;
  if (data && (!linkify.pcEmoji || linkify.pcEmoji.data !== data)) {
    const values = new Map();
    for (const [code, value] of Object.entries(data.pcShortcodes || {})) {
      if (/^\d+-\d+$/.test(value)) {
        const [row, column] = value.split("-");
        values.set(code, { url: "/ui/zalo-pc/emoji-64/row-" + row + "-column-" + column + ".png" });
      } else if (typeof value === "string") {
        // PC có mã chỉ ánh xạ Unicode, không có ô ảnh trong sprite.
        values.set(code, { text: value });
      }
    }
    const codes = [...values.keys()].sort((a, b) => b.length - a.length);
    const alternatives = codes.map((c) => c.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|");
    // Hai mã PC liền nhau (:D:D) được tách trước; shortcode có tên vẫn nguyên khối.
    const pcCode = "(?:" + alternatives + ")";
    linkify.pcEmoji = { data, values, pattern: codes.length ? new RegExp("(" + pcCode + "(?=" + pcCode + ")|:[A-Za-z0-9_+\\-]+:|" + alternatives + ")", "g") : null };
  }
  const emoji = data && linkify.pcEmoji;
  // Mã chữ không thành biểu tượng khi đứng ngay sau CHỮ SỐ («15:38», «06:36» — 05/12 «:3» trong giờ bị đổi thành mặt
  // cười) hoặc khi mã kết thúc bằng chữ/số mà dính tiếp chữ/số («:3abc»). «haha:v», «:D:D» vẫn đổi như cũ. Không dùng
  // lookbehind trong regex vì WebKit của macOS 12 (Safari 15) không hỗ trợ.
  const digit = /\p{N}/u, glued = /[\p{L}\p{N}]/u;
  const appendText = (part) => {
    const chunks = emoji && emoji.pattern ? part.split(emoji.pattern) : [part];
    chunks.forEach((chunk, i) => {
      const before = i % 2 ? chunks[i - 1] : "", after = i % 2 ? chunks[i + 1] || "" : "";
      const loose = !digit.test(before.slice(-1)) && !(glued.test(chunk.slice(-1)) && glued.test(after.charAt(0)));
      const value = i % 2 && loose && emoji.values.get(chunk);
      if (value && value.url) frag.appendChild(h("img", { class: "msg-emoji", src: value.url, alt: chunk, title: chunk, draggable: "false" }));
      else if (chunk) frag.appendChild(document.createTextNode(value ? value.text : chunk));
    });
  };
  // Xác định URL/code trên toàn tin trước khi cắt theo metadata @tag.
  const protectedRanges = [...str.matchAll(/```[\s\S]*?(?:```|$)|`[^`]*(?:`|$)|(?:https?:\/\/|www\.)[^\s<>"'`]+/gi)]
    .map((m) => ({ pos: m.index, len: m[0].length, protected: true, url: /^(?:https?:\/\/|www\.)/i.test(m[0]) }));
  const ranges = (Array.isArray(mentions) ? mentions : [])
    .filter((m) => m && m.uid !== undefined && Number.isInteger(m.pos) && Number.isInteger(m.len) && m.pos >= 0 && m.len > 0 && m.pos + m.len <= str.length)
    // URL bắt đầu bên trong tag thuộc tag theo biên metadata, kể cả khi regex ăn dấu câu sau tên.
    // Code hoặc URL bắt đầu trước/đúng đầu tag vẫn được bảo vệ.
    .filter((m) => !protectedRanges.some((r) => m.pos < r.pos + r.len && r.pos < m.pos + m.len &&
      !(r.url && m.pos < r.pos)))
    .concat(protectedRanges)
    .sort((a, b) => a.pos - b.pos);
  let cursor = 0;
  for (const men of ranges) {
    if (men.pos < cursor) continue;   // chồng lấn do dữ liệu lỗi: bỏ qua, không vẽ đè lên đoạn đã vẽ
    if (men.pos > cursor) appendText(str.slice(cursor, men.pos));
    const label = str.slice(men.pos, men.pos + men.len), uid = String(men.uid);
    if (men.protected) {
      if (men.url) frag.appendChild(h("a", { href: /^www\./i.test(label) ? "https://" + label : label, target: "_blank", rel: "noopener" }, label));
      else frag.appendChild(document.createTextNode(label));
    } else {
      frag.appendChild(h("button", { type: "button", class: "mention", onclick: () => openMentionThread(uid, label.replace(/^@/, "")) }, label));
    }
    cursor = men.pos + men.len;
  }
  if (cursor < str.length) appendText(str.slice(cursor));
  return frag;
}
// ---- Lightbox xem ảnh trong app ---------------------------------------------------------------
let _lbKeyHandler = null;
let _lbEl = null;
let _lbCleanup = null;
function safeMediaHref(u) {
  const s = String(u || "").trim();
  if (!s) return "";
  if (s.startsWith("/") && !s.startsWith("//")) return s;
  if (/^(https?:|blob:|data:image\/)/i.test(s)) return s;
  return "";
}
function collectThreadPhotos(msgs) {
  const out = [];
  for (const m of msgs || []) {
    if (!m || S.deleted.has(m._id) || S.recalled.has(m._id)) continue;
    if (!isImageMsg(m)) continue;
    const src = safeMediaHref(photoSrc(m) || m.file_url || m.thumb_url || "");
    if (!src) continue;
    out.push({
      id: String(m._id || ""),
      src,
      thumb: safeMediaHref(localSrc(m) || (msgHasThread(m) && m._id && (m.file_url || m.thumb_url) ? viewUrl(m, true) : (m.thumb_url || m.file_url || ""))),
      name: m.file_name || "anh.jpg",
      caption: (m.text && m.text !== m.file_name) ? m.text : "",
      sender: displayName({ id: m.sender_id, name: m.sender_name }, S.cur && S.cur.type === "group" ? { type: "user", id: m.sender_id, inGroup: true, groupRow: S.cur } : { type: "user", id: m.sender_id }),
      time: fmtDT(m._t),
      msg: m,
    });
  }
  return out;
}
function closeLightbox() {
  if (_lbCleanup) {
    const fn = _lbCleanup;
    _lbCleanup = null;
    fn();
  }
  if (_lbKeyHandler) {
    document.removeEventListener("keydown", _lbKeyHandler);
    _lbKeyHandler = null;
  }
  if (_lbEl && _lbEl.remove) _lbEl.remove();
  _lbEl = null;
  const old = document.getElementById("lightbox");
  if (old && old.parentNode && old.remove) old.remove();
}
function openLightbox(items, startIndex) {
  closeLightbox();
  if (!items || !items.length) return;
  let idx = Math.max(0, Math.min(Number(startIndex) || 0, items.length - 1));
  let zoom = 1;
  let triedThumb = false;
  let retriedView = false;
  let lbTempTimer = null, lbTempRetries = 0, lbProbeReadyRetries = 0, lbProbing = false, lbActive = true;
  const clearLbTemp = () => {
    if (lbTempTimer !== null) {
      clearTimeout(lbTempTimer);
      lbTempTimer = null;
    }
    lbProbing = false;
  };
  _lbCleanup = () => {
    lbActive = false;
    clearLbTemp();
  };

  const metaEl = h("span", { class: "lb-who" });
  const countEl = h("span", { class: "lb-count" });
  const zOutBtn = h("button", { id: "lb-zout", class: "lb-btn", type: "button", "aria-label": "Thu nhỏ", onclick: () => setZoom(zoom - 0.25) }, "−");
  const zResetBtn = h("button", { id: "lb-zreset", class: "lb-btn lb-zreset", type: "button", "aria-label": "Đặt lại thu phóng", onclick: () => setZoom(1) }, "100%");
  const zInBtn = h("button", { id: "lb-zin", class: "lb-btn", type: "button", "aria-label": "Phóng to", onclick: () => setZoom(zoom + 0.25) }, "+");
  const dlLink = h("a", { id: "lb-dl", class: "lb-btn", download: "anh.jpg" }, "Tải xuống");
  const openLink = h("a", { id: "lb-open", class: "lb-btn", target: "_blank", rel: "noopener noreferrer" }, "Mở tab mới");
  const closeBtn = h("button", { id: "lb-close", class: "lb-btn lb-close", type: "button", "aria-label": "Đóng", onclick: closeLightbox }, "✕");

  const top = h("div", { class: "lb-top" },
    h("div", { class: "lb-meta" }, metaEl, countEl),
    h("div", { class: "lb-acts" }, zOutBtn, zResetBtn, zInBtn, dlLink, openLink, closeBtn));

  const img = h("img", { class: "lb-img", referrerpolicy: "no-referrer" });
  const probeLbTemp = (cur, targetIdx) => {
    if (!lbActive || _lbEl !== dlg || idx !== targetIdx || lbProbing) return;
    if (!cur || !cur.src || cur.src.indexOf("/api/file/view") < 0 || typeof fetch !== "function") return;
    lbProbing = true;
    probeTempMediaView(retryViewUrl(cur.src, lbTempRetries + 2), {
      retries: lbTempRetries,
      isActive: () => lbActive && _lbEl === dlg && idx === targetIdx,
      onReady: () => {
        clearLbTemp();
        lbProbeReadyRetries += 1;
        img.hidden = false;
        capEl.hidden = !cur.caption;
        capEl.textContent = cur.caption || "";
        img.src = retryViewUrl(cur.src, lbTempRetries + 2);
      },
      onProcessing: (res) => {
        img.hidden = true;
        capEl.hidden = false;
        if (lbTempRetries < MEDIA_TEMP_MAX_RETRIES) {
          capEl.textContent = MEDIA_PROCESSING_MSG + "…";
          const delay = parseRetryAfterMs(res, lbTempRetries);
          lbTempRetries += 1;
          clearLbTemp();
          lbTempTimer = setTimeout(() => {
            lbTempTimer = null;
            if (!lbActive || _lbEl !== dlg || idx !== targetIdx) return;
            probeLbTemp(cur, targetIdx);
          }, delay);
        } else {
          capEl.textContent = MEDIA_PROCESSING_MSG;
        }
      },
    }).finally(() => {
      lbProbing = false;
    });
  };
  img.addEventListener("load", () => {
    if (!lbActive || _lbEl !== dlg) return;
    clearLbTemp();
    lbProbeReadyRetries = 0;
    img.hidden = false;
  });
  img.addEventListener("error", () => {
    const cur = items[idx];
    if (!cur || !lbActive) return;
    const curSrc = (img.getAttribute && img.getAttribute("src")) || img.src || "";
    if (curSrc.indexOf("/api/file/view") >= 0 && !retriedView) {
      retriedView = true;
      img.src = retryViewUrl(curSrc, 1);
      return;
    }
    const safeThumb = safeMediaHref(cur.thumb);
    if (!triedThumb && safeThumb && safeThumb !== cur.src) {
      triedThumb = true;
      img.src = safeThumb;
      return;
    }
    if (curSrc.indexOf("/api/file/view") >= 0 || (cur.src && cur.src.indexOf("/api/file/view") >= 0)) {
      capEl.hidden = false;
      capEl.textContent = MEDIA_SLOW_MSG;
      if (cur.src && cur.src.indexOf("/api/file/view") >= 0 && typeof fetch === "function" && lbProbeReadyRetries < MEDIA_PROBE_READY_MAX) {
        probeLbTemp(cur, idx);
      }
    }
  });
  img.addEventListener("dblclick", () => setZoom(zoom === 1 ? 2 : 1));

  const prevBtn = h("button", { id: "lb-prev", class: "lb-nav lb-prev", type: "button", "aria-label": "Ảnh trước", hidden: items.length <= 1, onclick: () => step(-1) }, "‹");
  const nextBtn = h("button", { id: "lb-next", class: "lb-nav lb-next", type: "button", "aria-label": "Ảnh sau", hidden: items.length <= 1, onclick: () => step(1) }, "›");
  const stage = h("div", { class: "lb-stage" }, prevBtn, img, nextBtn);
  const capEl = h("div", { class: "lb-cap", hidden: true });

  const dlg = h("div", {
    id: "lightbox",
    class: "lightbox",
    role: "dialog",
    "aria-modal": "true",
    "aria-label": "Xem ảnh",
    onclick: (e) => { if (e.target === stage || e.target === dlg) closeLightbox(); },
  }, top, stage, capEl);

  function setZoom(z) {
    zoom = Math.round(Math.max(0.5, Math.min(3, Number(z) || 1)) * 100) / 100;
    img.style.transform = "scale(" + zoom + ")";
    zResetBtn.textContent = Math.round(zoom * 100) + "%";
  }
  function render() {
    const item = items[idx];
    clearLbTemp();
    lbTempRetries = 0;
    lbProbeReadyRetries = 0;
    img.hidden = false;
    triedThumb = false;
    retriedView = false;
    const primary = safeMediaHref(item.src || item.thumb || "");
    img.src = primary;
    img.alt = item.name || "Ảnh";
    setZoom(zoom);
    metaEl.textContent = [item.sender, item.time].filter(Boolean).join(" · ");
    countEl.textContent = (idx + 1) + " / " + items.length;
    dlLink.hidden = !primary;
    openLink.hidden = !primary;
    if (primary) {
      dlLink.href = primary;
      dlLink.setAttribute("download", item.name || "anh.jpg");
      openLink.href = primary;
    } else {
      dlLink.removeAttribute("href");
      openLink.removeAttribute("href");
    }
    if (item.caption) {
      capEl.hidden = false;
      capEl.textContent = item.caption;
    } else {
      capEl.hidden = true;
      capEl.textContent = "";
    }
  }
  function step(delta) {
    idx = (idx + delta + items.length) % items.length;
    zoom = 1;
    render();
  }

  _lbKeyHandler = (e) => {
    if (!_lbEl) return closeLightbox();
    dispatchShortcut("lightbox", e, {
      typing: false,
      items,
      step,
      setZoom,
      getZoom: () => zoom,
      closeLightbox,
    });
  };
  document.addEventListener("keydown", _lbKeyHandler);

  _lbEl = dlg;
  render();
  document.body.append(dlg);
  if (closeBtn.focus) closeBtn.focus();
}
function openPhotoFromClick(e, m) {
  if (e && (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button === 1)) return;
  if (e && e.preventDefault) e.preventDefault();
  const photos = collectThreadPhotos(S.msgs);
  const idx = photos.findIndex((p) => p.id && p.id === String((m && m._id) || ""));
  if (idx < 0) {
    const single = collectThreadPhotos([m]);
    if (!single.length) return;
    return openLightbox(single, 0);
  }
  openLightbox(photos, idx);
}

// Chỉ dùng khi hiển thị chú thích/fallback của ảnh không có đường dẫn (không dùng để đoán kind).
function stripPhotoPreviewPrefix(txt) {
  if (!txt) return { text: "", shift: 0 };
  const s = String(txt);
  if (s.trim() === "[Hình ảnh]") return { text: "", shift: s.length };
  const prefix = "[Hình ảnh] ";
  if (s.startsWith(prefix)) {
    const rest = s.slice(prefix.length).replace(/^\s+/, "");
    return { text: rest, shift: s.length - rest.length };
  }
  return { text: s, shift: 0 };
}
function shiftMentions(mentions, shift) {
  if (!shift || !Array.isArray(mentions) || !mentions.length) return mentions;
  const out = [];
  for (const men of mentions) {
    if (!men || men.uid === undefined || !Number.isInteger(men.pos) || !Number.isInteger(men.len) || men.len <= 0) continue;
    const end = men.pos + men.len - shift;
    if (end <= 0) continue;
    const start = Math.max(0, men.pos - shift);
    out.push(Object.assign({}, men, { pos: start, len: end - start }));
  }
  return out;
}
function photoCapEl(cap, mentions) {
  return cap ? h("div", { class: "photo-cap" }, typeof linkify === "function" ? linkify(cap, mentions) : cap) : null;
}
function mediaBoxSize(m, maxW, maxH) {
  if (!m || typeof m !== "object") return null;
  const content = (m.raw && m.raw.content && typeof m.raw.content === "object") ? m.raw.content : null;
  let params = content && content.params;
  if (typeof params === "string") {
    try { params = JSON.parse(params); } catch (e) { params = null; }
  }
  const cand = [
    [m.width, m.height],
    params && typeof params === "object" ? [params.width, params.height] : null,
    params && typeof params === "object" ? [params.thumbWidth, params.thumbHeight] : null,
    content ? [content.width, content.height] : null,
  ];
  for (const pair of cand) {
    if (!pair) continue;
    const w = Number(pair[0]), hVal = Number(pair[1]);
    if (Number.isFinite(w) && Number.isFinite(hVal) && w > 0 && hVal > 0) {
      const limW = Number(maxW) > 0 ? Number(maxW) : w;
      const limH = Number(maxH) > 0 ? Number(maxH) : hVal;
      const scale = Math.min(1, limW / w, limH / hVal);
      return {
        width: Math.max(48, Math.round(w * scale)),
        height: Math.max(48, Math.round(hVal * scale)),
        naturalWidth: Math.round(w),
        naturalHeight: Math.round(hVal),
      };
    }
  }
  return null;
}
function applyPhotoBoxAttrs(attrs, m) {
  const sz = mediaBoxSize(m, 340, 340);
  if (!sz) return attrs;
  return Object.assign({}, attrs, {
    width: String(sz.width),
    height: String(sz.height),
    style: "width:" + sz.width + "px;aspect-ratio:" + sz.width + "/" + sz.height + ";",
  });
}

// Một bong bóng lưới cho cả album (như Ralo PC): 2 ảnh = 2 cột; 3 ảnh = 2 ảnh trên + 1 ảnh to dưới; 4 = lưới 2x2; 5–9 = 3 cột; từ 10 = 4 cột.
// Gom theo gid KHÔNG phụ thuộc sender_id: album từ HA automation/thiết bị khác cùng tài khoản có sender_id khác nhau nhưng cùng group_layout_id.
function albumBody(m) {
  const mates = S.msgs.filter((x) => x._album && x._album.gid === m._album.gid && !S.deleted.has(x._id) && !S.recalled.has(x._id)).sort((a, b) => (a._album.idx - b._album.idx) || (a._t - b._t));
  const n = Math.max(mates.length, 1), cls = n >= 10 ? "n10" : n >= 5 ? "n5" : "n" + n;
  const wrap = h("div", {});
  const tiles = mates.map((x) => {
    const extFile = safeUrl(x.file_url), extThumb = safeUrl((x.raw && x.raw.content && x.raw.content.thumb) || x.thumb_url) || extFile;
    const full = safeUrl(photoSrc(x)) || extFile || "", thumb = safeUrl(localSrc(x)) || (msgHasThread(x) && x._id && (extFile || extThumb) ? viewUrl(x, true) : extThumb);
    const img = thumb ? h("img", { class: "photo", src: thumb, alt: x.file_name || "Ảnh", loading: "lazy" }) : null;
    if (img && thumb.indexOf("/api/file/view") >= 0) attachMediaViewRetry(img, x, { hostEl: wrap, fallbackUrl: thumb !== full && full ? full : "", isVideo: false });
    else if (img && thumb !== full && full) img.addEventListener("error", () => { if (!msgThreadIsCur(x)) return; if (img.src !== full) img.src = full; }, { once: true });
    const href = safeUrl(full || thumb);
    const tile = href ? h("a", { href, target: "_blank", rel: "noopener noreferrer", onclick: (e) => openPhotoFromClick(e, x) }, img) : img;
    if (tile && tile.dataset) {
      tile.dataset.tileId = String(x._id || "");
      tile.dataset.tileSrc = thumb || "";
    }
    return tile;
  });
  const cleanCapText = (msg) => (msg.text && msg.text !== msg.file_name && !(typeof isPhoneLocalPath === "function" && isPhoneLocalPath(msg.text))) ? msg.text : "";
  const capMsg = mates.find((x) => cleanCapText(x)) || m;
  const cap = cleanCapText(capMsg);
  const bodyEl = tiles.every((t) => !t)
    ? h("div", { class: "filecard media-unavail photo-unavail" }, h("span", { class: "ficon" }, typeof svg === "function" ? svg("image") : null), h("div", {}, h("div", { class: "fname" }, "Ảnh chỉ có trên điện thoại"), h("div", { class: "fmeta" }, "Chưa có đường dẫn tải ảnh")))
    : h("div", { class: "album " + cls }, tiles);
  wrap.append(bodyEl);
  if (cap) wrap.append(h("div", { class: "photo-cap" }, typeof linkify === "function" ? linkify(cap, capMsg.mentions || m.mentions) : cap));   // append(null) chèn chữ «null» — chỉ thêm khi có chú thích (28/11)
  return wrap;
}
function albumMates(gid) {
  return S.msgs.filter((x) => x._album && x._album.gid === gid && !S.deleted.has(x._id) && !S.recalled.has(x._id)).sort((a, b) => (a._album.idx - b._album.idx) || (a._t - b._t));
}
function buildAlbumTile(x, wrap) {
  const extFile = safeUrl(x.file_url), extThumb = safeUrl((x.raw && x.raw.content && x.raw.content.thumb) || x.thumb_url) || extFile;
  const full = safeUrl(photoSrc(x)) || extFile || "", thumb = safeUrl(localSrc(x)) || (msgHasThread(x) && x._id && (extFile || extThumb) ? viewUrl(x, true) : extThumb);
  const img = thumb ? h("img", { class: "photo", src: thumb, alt: x.file_name || "Ảnh", loading: "lazy" }) : null;
  if (img && thumb.indexOf("/api/file/view") >= 0) attachMediaViewRetry(img, x, { hostEl: wrap, fallbackUrl: thumb !== full && full ? full : "", isVideo: false });
  else if (img && thumb !== full && full) img.addEventListener("error", () => { if (!msgThreadIsCur(x)) return; if (img.src !== full) img.src = full; }, { once: true });
  const href = safeUrl(full || thumb);
  const tile = href ? h("a", { href, target: "_blank", rel: "noopener noreferrer", onclick: (e) => openPhotoFromClick(e, x) }, img) : img;
  if (tile && tile.dataset) {
    tile.dataset.tileId = String(x._id || "");
    tile.dataset.tileSrc = thumb || "";
  }
  return tile;
}
function bubbleBody(m) {
  if (isStickerMsg(m)) {
    const meta = stickerMeta(m);
    if (!meta) {
      return h("div", { class: "filecard media-unavail sticker-unavail" },
        h("span", { class: "ficon" }, svg("sticker")),
        h("div", {},
          h("div", { class: "fname" }, "Sticker"),
          h("div", { class: "fmeta" }, "Sticker chỉ có trên điện thoại")));
    }
    const cached = meta.id ? S.stickerUrls.get(meta.id) : null;
    const known = (meta.mode === "webp" || meta.mode === "gif" || (meta.mode === "sprite" && meta.totalFrames > 0))
      ? meta
      : (cached && cached.url ? stickerSpecFromObj(cached, meta) : (meta.url ? meta : null));
    const visOpts = (spec) => ({ alt: (spec && spec.text) || m.text || "Nhãn dán", fallbackText: m.text || "[Sticker]" });
    const needsUpgrade = stickerNeedsDetailUpgrade(known, meta);
    if (known && known.url && !needsUpgrade) {
      return h("div", { class: "sticker-msg" }, createStickerVisual(known, visOpts(known)));
    }
    const slot = (known && known.url)
      ? h("div", { class: "sticker-msg" }, createStickerVisual(known, visOpts(known)))
      : h("div", { class: "sticker-msg sticker-loading" }, h("span", { class: "sticker-fallback" }, m.text || "[Sticker]"));
    resolveStickerUrl(meta).then((hit) => {
      if (slot.classList && slot.classList.remove) slot.classList.remove("sticker-loading");
      if (!hit || !hit.url) return;
      if (typeof msgThreadIsCur === "function" && !msgThreadIsCur(m)) return;
      if (known && known.url && hit.mode === known.mode && hit.url === known.url && hit.totalFrames === known.totalFrames && hit.duration === known.duration && hit.ext === known.ext) return;
      slot.replaceChildren(createStickerVisual(hit, visOpts(hit)));
      if (typeof keepMsgsBottomIfSticking === "function") keepMsgsBottomIfSticking($("msgs"));
    }).catch(() => {
      if (slot.classList && slot.classList.remove) slot.classList.remove("sticker-loading");
    });
    return slot;
  }
  const rec = fileRecOf(m), dl = rec && rec.status === "downloaded";
  const safeFile = safeUrl(m.file_url), safeThumb = safeUrl(m.thumb_url);
  if (isImageMsg(m) && !localSrc(m) && safeThumb) {     // chưa tải về: hình nhỏ + bấm ra hình đủ, đều xem thẳng qua máy chủ (như Ralo Web)
    const imgAttrs = { class: "photo", src: (msgHasThread(m) && m._id) ? viewUrl(m, true) : safeThumb, alt: m.file_name || "Ảnh", loading: "lazy" };
    const ok = !!(msgHasThread(m) && m._id), img = h("img", typeof applyPhotoBoxAttrs === "function" ? applyPhotoBoxAttrs(imgAttrs, m) : imgAttrs);
    const href = safeUrl(ok && safeFile ? viewUrl(m) : (safeFile || safeThumb));
    const a = href ? h("a", { href, target: "_blank", rel: "noopener", onclick: (e) => openPhotoFromClick(e, m) }, img) : img;
    const capEl = photoCapEl((m.text && m.text !== m.file_name && !isPhoneLocalPath(m.text)) ? m.text : "", m.mentions);
    const wrap = capEl ? h("div", {}, a, capEl) : null;
    if (ok) attachMediaViewRetry(img, m, { hostEl: wrap, fallbackUrl: safeThumb, isVideo: false });
    return wrap || a; }
  if (isImageMsg(m) && !photoSrc(m) && safeFile && m.kind === "photo") {   // ảnh đến chưa có bản tải về: hiện thẳng từ địa chỉ Ralo (lỗi tải ảnh thì quay về thẻ thông báo ảnh)
    const imgAttrs = { class: "photo", src: safeFile, alt: m.file_name || "Ảnh", loading: "lazy" };
    const img = h("img", typeof applyPhotoBoxAttrs === "function" ? applyPhotoBoxAttrs(imgAttrs, m) : imgAttrs);
    const a = h("a", { href: safeFile, target: "_blank", rel: "noopener", onclick: (e) => openPhotoFromClick(e, m) }, img);
    const capEl = photoCapEl((m.text && m.text !== m.file_name && !isPhoneLocalPath(m.text)) ? m.text : "", m.mentions);
    const wrap = h("div", {}, a, capEl);
    img.addEventListener("error", () => { a.replaceWith(h("div", { class: "filecard media-unavail photo-unavail" }, h("span", { class: "ficon" }, svg("image")), h("div", {}, h("div", { class: "fname" }, cleanMediaLabel(m.file_name) || "Không tải được ảnh"), safeFile ? h("a", { class: "link", href: safeFile, target: "_blank", rel: "noopener" }, "Mở") : null))); });
    return wrap;
  }
  if (isImageMsg(m)) {
    const src = safeUrl(photoSrc(m));
    if (src) {
      const imgAttrs = { class: "photo", src, alt: m.file_name || "Ảnh" };
      const img = h("img", typeof applyPhotoBoxAttrs === "function" ? applyPhotoBoxAttrs(imgAttrs, m) : imgAttrs);
      const el = h("a", { href: src, target: "_blank", rel: "noopener", onclick: (e) => openPhotoFromClick(e, m) }, img);
      const capEl = photoCapEl((m.text && m.text !== m.file_name && !isPhoneLocalPath(m.text)) ? m.text : "", m.mentions);
      const wrap = capEl ? h("div", {}, el, capEl) : null;
      attachMediaViewRetry(img, m, { hostEl: wrap, isVideo: false });
      return wrap || el;
    }
    const rawCap = (m.text && m.text !== m.file_name && !isPhoneLocalPath(m.text)) ? m.text : "";
    const stripped = m.kind === "photo" ? stripPhotoPreviewPrefix(rawCap) : { text: rawCap, shift: 0 };
    const isE2ee = Boolean(m.e2ee || (m.raw && (m.raw.isE2EE === 1 || m.raw.isE2EE === true)));
    const e2eeLabel = "Ảnh mã hoá đầu cuối — xem trên điện thoại";
    const capText = (isE2ee && stripped.text === e2eeLabel) ? "" : stripped.text;
    const capEl = photoCapEl(capText, shiftMentions(m.mentions, stripped.shift));
    const cleanImgName = cleanMediaLabel(m.file_name);
    const card = isE2ee
      ? h("div", { class: "filecard media-unavail photo-unavail media-e2ee" }, h("span", { class: "ficon" }, svg("image")), h("div", {}, h("div", { class: "fname" }, e2eeLabel), h("div", { class: "fmeta" }, (cleanImgName && cleanImgName !== m.text) ? cleanImgName : "Ralo không giải mã được ảnh mã hoá đầu cuối")))
      : h("div", { class: "filecard media-unavail photo-unavail" }, h("span", { class: "ficon" }, svg("image")), h("div", {}, h("div", { class: "fname" }, "Ảnh chỉ có trên điện thoại"), h("div", { class: "fmeta" }, (cleanImgName && cleanImgName !== m.text) ? cleanImgName : "Chưa có đường dẫn tải ảnh")));
    return capEl ? h("div", {}, card, capEl) : card;
  }
  if (m.kind === "voice") {
    const vsrc = safeUrl(mediaSrc(m)) || safeFile;
    const vUnavail = !vsrc;
    return h("div", { class: "filecard" + (vUnavail ? " media-unavail voice-unavail" : "") }, h("span", { class: "ficon" }, svg("mic")), h("div", {}, h("div", { class: "fname" }, "Tin nhắn thoại"), vsrc ? h("audio", { controls: true, preload: "none", src: vsrc, style: "height:2rem;margin-top:.25rem;max-width:100%" }) : h("div", { class: "fmeta" }, [cleanMediaLabel(m.file_name), "Tin nhắn thoại chỉ có trên điện thoại"].filter(Boolean).join(" · "))));
  }
  if (isVideoMsg(m)) {   // video: phát ngay trong bong bóng (bản đã tải về, hoặc địa chỉ Ralo nếu chưa tải), kèm tên/cỡ/nút tải như Ralo PC
    const src = safeUrl(mediaSrc(m)) || (dl ? downloadUrl(m) : (safeFile ? viewUrl(m) : ""));
    const vcapText = (m.kind === "video" || isVideoMsg(m)) && m.text && m.text !== m.file_name && m.text !== "video" && m.text !== "[Video]" && !isPhoneLocalPath(m.text) ? m.text : "";
    const vcap = photoCapEl(vcapText, m.mentions);
    // Có hình để phát: CHỈ trình phát (+ chú thích); Tải/Mở/Tải lại nằm trong menu ba chấm. Không có gì để phát: giữ thẻ để còn bấm Mở/Tải lại.
    const rawThumb = m.thumb_url || (m.raw && m.raw.content && m.raw.content.thumb) || "";
    const poster = rawThumb ? ((m._id && msgHasThread(m)) ? viewUrl(m, true) : safeUrl(rawThumb)) : "";
    if (src) {
      const vsz = typeof mediaBoxSize === "function" ? mediaBoxSize(m, 416, 352) : null;
      const vid = h("video", { class: "vid", controls: true, preload: "metadata", playsinline: true, src, ...(poster ? { poster } : {}), ...(vsz ? { style: "aspect-ratio:" + vsz.width + "/" + vsz.height + ";" } : {}) });
      const wrap = h("div", { class: "vidwrap" }, vid, vcap);
      attachMediaViewRetry(vid, m, { hostEl: wrap, isVideo: true });
      return wrap;
    }
    const unavail = !safeFile && !dl && !(m && m.localUrl);
    const vTextTitle = (m.text === "video" || m.text === "[Video]") ? "" : cleanMediaLabel(m.text);
    const vTitle = cleanMediaLabel(rec && rec.file_name) || cleanMediaLabel(m.file_name) || vTextTitle || "Video";
    const vMeta = [fmtSize(m.file_size || (rec && rec.size_bytes)), unavail ? "Video chỉ có trên điện thoại" : ""].filter(Boolean).join(" · ");
    const card = h("div", { class: "filecard" + (unavail ? " media-unavail video-unavail" : "") }, h("span", { class: "ficon" }, svg("video")), h("div", {}, h("div", { class: "fname" }, vTitle), h("div", { class: "fmeta" }, vMeta),
      dl ? h("a", { class: "link", href: downloadUrl(m), download: (rec && rec.file_name) || m.file_name || "video.mp4" }, "Tải xuống") : (rec && rec.status === "failed" ? h("button", { class: "link", type: "button", onclick: () => redownload(m) }, "Tải lại") : (safeFile ? h("a", { class: "link", href: safeFile, target: "_blank", rel: "noopener" }, "Mở") : null))));
    return h("div", { class: "vidwrap" }, vcap, card);
  }
  if (m.kind === "file") {
    let act = null;
    if (dl) act = h("a", { class: "link", href: downloadUrl(m), download: (rec && rec.file_name) || m.file_name || "tep" }, "Tải xuống");
    else if (!m._out) {
      if (rec && rec.status === "failed") act = h("button", { class: "link", type: "button", onclick: () => redownload(m) }, "Tải lại");
      else if (safeFile) act = h("a", { class: "link", href: safeFile, target: "_blank", rel: "noopener" }, "Mở");
    }
    const fUnavail = !safeFile && !dl && !(m && m.localUrl);
    const fTitle = cleanMediaLabel(rec && rec.file_name) || cleanMediaLabel(m.file_name) || cleanMediaLabel(m.text) || "Tệp đính kèm";
    const fMeta = [fmtSize(m.file_size || (rec && rec.size_bytes)), fUnavail ? "Tệp chỉ có trên điện thoại" : ""].filter(Boolean).join(" · ");
    return h("div", { class: "filecard" + (fUnavail ? " media-unavail file-unavail" : "") }, h("span", { class: "ficon" }, svg("file")), h("div", {}, h("div", { class: "fname" }, fTitle), h("div", { class: "fmeta" }, fMeta), act));
  }
  if (m.kind === "contact") {   // danh thiếp tự gửi (P1-5): thẻ tên + avatar, xem chi tiết trên điện thoại
    const c = (m.raw && m.raw.content) || {};
    return h("div", { class: "filecard" }, h("span", { class: "ficon" }, svg("user")), h("div", {}, h("div", { class: "fname" }, c.title || m.text || "Danh thiếp"), h("div", { class: "fmeta" }, "Danh thiếp Zalo")));
  }
  return linkify(m.text, m.mentions);
}
async function redownload(m) {
  const cur = S.cur;
  const r = await api("/api/file/redownload", "POST", { thread_type: (m && m._tt) || typeParam(), thread_id: (m && m._tid) || (S.cur && S.cur.id) || "", msg_id: m._id });
  toast(r && r.status === 504 ? ("Tải lại lỗi: " + MEDIA_SLOW_MSG) : (r && r.error ? "Tải lại lỗi: " + r.error : "Đang tải lại tệp…"));
  setTimeout(async () => { if (S.cur !== cur) return; await loadFiles(); if (S.cur === cur) { if (typeof syncMsgsIncremental === "function") syncMsgsIncremental(); else renderMsgs(); } }, 2500);
}
// ---- Thẻ bình chọn nhóm (đúng Python: pollCardModel / renderPollCard / drawPollCard) -----------------------------------------------------
// Chuẩn hoá options của poll về mảng object {option_id, content, votes}.
// get_list_board chưa kiểm chứng nên options có thể là: mảng object (đúng dạng),
// mảng chuỗi, chuỗi CSV ("Cơm,Phở"), chuỗi JSON, hoặc dạng lạ khác.
// Mảng chuỗi/CSV không có id thật nên dùng chỉ số vị trí làm option_id để vote
// không gửi "undefined" (máy chủ có thể từ chối id vị trí — cần kiểm sống trên nhóm thử).
function normalizePollOptions(options) {
  if (typeof options === "string") {
    const s = options.trim();
    if (!s) return [];
    if (s[0] === "[") {
      try { return normalizePollOptions(JSON.parse(s)); } catch (e) { /* rơi xuống tách CSV */ }
    }
    return s.split(",").map((c) => c.trim()).filter(Boolean).map((content, i) => ({ option_id: String(i), content, votes: 0 }));
  }
  if (!Array.isArray(options)) return [];
  return options.map((o, i) => {
    if (typeof o === "string") return { option_id: String(i), content: o, votes: 0 };
    if (o && typeof o === "object") {
      const id = o.option_id !== undefined && o.option_id !== null && o.option_id !== "" ? o.option_id : (o.id !== undefined && o.id !== null && o.id !== "" ? o.id : i);
      return { option_id: String(id), content: String(o.content ?? o.text ?? o.name ?? ""), votes: Number(o.votes ?? o.vote_count ?? o.count ?? 0) || 0 };
    }
    return { option_id: String(i), content: "", votes: 0 };
  });
}
function pollCardModel(poll) {
  const opts = normalizePollOptions(poll && poll.options), total = opts.reduce((n, o) => n + (Number(o.votes) || 0), 0), top = opts.reduce((n, o) => Math.max(n, Number(o.votes) || 0), 0), flags = [];
  if (poll && poll.closed) flags.push("Đã đóng");
  if (poll && poll.anonymous) flags.push("Ẩn danh");
  if (poll && poll.multi) flags.push("Chọn nhiều phương án");
  return {
    question: (poll && poll.question) || "(không có câu hỏi)",
    summary: (poll && poll.num_vote !== undefined && Number(poll.num_vote) >= 0 ? Number(poll.num_vote) : total) + " người đã bình chọn",
    flags, canVote: !!poll && !poll.closed, multi: !!(poll && poll.multi),
    rows: opts.map((o) => ({ id: String(o.option_id), content: o.content || "", votes: Number(o.votes) || 0, pct: top > 0 ? Math.round(((Number(o.votes) || 0) / top) * 100) : 0, leader: top > 0 && (Number(o.votes) || 0) === top })),
  };
}
function lastPollEvent(msgs) { const last = {}; for (const m of msgs || []) if (m.kind === "system" && m.poll_id) last[m.poll_id] = m; return last; }
async function renderPollCard(card, gid, pollId) {
  card.textContent = "Đang tải bình chọn…";
  try {
    const r = await api("/api/group/" + encodeURIComponent(gid) + "/polls");
    if (r && r.error) { card.textContent = "Không tải được bình chọn: " + r.error; return; }
    const poll = ((r && r.polls) || []).find((p) => String(p.poll_id) === String(pollId));
    if (!poll) { card.textContent = "Không xem được chi tiết bình chọn này (đã bị xoá hoặc chưa tải được)."; return; }
    drawPollCard(card, gid, poll);
  } catch (e) { card.textContent = "Không tải được bình chọn: " + (e.message || e); }
}
function drawPollCard(card, gid, poll) {
  const mdl = pollCardModel(poll), title = h("div", { class: "poll-q" }, mdl.question);
  card.replaceChildren(title, h("div", { class: "poll-sub" }, [mdl.summary].concat(mdl.flags).join(" · ")),
    ...mdl.rows.map((row) => h("div", { class: "poll-opt" + (row.leader ? " leader" : "") },
      h("div", { class: "poll-bar", style: "width:" + row.pct + "%" }), h("span", { class: "poll-label" }, row.content), h("span", { class: "poll-count" }, String(row.votes)))));
  if (!mdl.canVote) { if (typeof keepMsgsBottomIfSticking === "function") keepMsgsBottomIfSticking($("msgs")); return; }
  card.append(h("button", { type: "button", class: "poll-change", onclick: () => {
    const form = h("div", { class: "poll-form" }, ...mdl.rows.map((row) => h("label", {}, h("input", { type: mdl.multi ? "checkbox" : "radio", name: "poll-" + poll.poll_id, value: row.id }), " " + row.content)));
    const msg = h("div", { class: "poll-sub" }), ok = h("button", { type: "button" }, "Gửi phiếu");
    ok.onclick = async () => {
      const ids = [...form.querySelectorAll("input")].filter((i) => i.checked).map((i) => i.value);
      if (!ids.length) { msg.textContent = "Hãy chọn ít nhất một phương án."; return; }
      ok.disabled = true; msg.textContent = "Đang gửi…";
      try {
        const res = await api("/api/svc/vote_poll", "POST", { poll_id: String(poll.poll_id), option_ids: ids.join(",") });
        if (res && res.error) { msg.textContent = res.error; ok.disabled = false; return; }
        renderPollCard(card, gid, poll.poll_id);
      } catch (e) { msg.textContent = "Lỗi: " + (e.message || e); ok.disabled = false; }
    };
    card.replaceChildren(title, form, ok, msg);
  } }, "Đổi bình chọn"));
  if (typeof keepMsgsBottomIfSticking === "function") keepMsgsBottomIfSticking($("msgs"));
}
function attachLongPress(el, onTrigger) {
  if (!el || typeof el.addEventListener !== "function") return;
  let timer = null, resetTimer = null, startX = 0, startY = 0, suppressClick = false;
  const clear = () => { if (timer) { clearTimeout(timer); timer = null; } };
  const clearSuppress = () => { if (resetTimer) { clearTimeout(resetTimer); resetTimer = null; } suppressClick = false; };
  el.addEventListener("touchstart", (e) => {
    clear();
    clearSuppress();
    const touches = e && e.touches;
    if (touches && touches.length > 1) return;
    const pt = (touches && touches[0]) || (e && e.changedTouches && e.changedTouches[0]) || e || {};
    startX = Number(pt.clientX) || 0;
    startY = Number(pt.clientY) || 0;
    timer = setTimeout(() => {
      timer = null;
      suppressClick = true;
      resetTimer = setTimeout(() => { resetTimer = null; suppressClick = false; }, 700);
      onTrigger(startX, startY);
    }, 500);
  }, { passive: true });
  el.addEventListener("touchmove", (e) => {
    if (!timer) return;
    const touches = e && e.touches;
    const pt = (touches && touches[0]) || (e && e.changedTouches && e.changedTouches[0]) || e || {};
    const dx = (Number(pt.clientX) || 0) - startX;
    const dy = (Number(pt.clientY) || 0) - startY;
    if (Math.hypot(dx, dy) > 10) clear();
  }, { passive: true });
  el.addEventListener("touchend", clear, { passive: true });
  el.addEventListener("touchcancel", clear, { passive: true });
  el.addEventListener("click", (e) => {
    if (!suppressClick) return;
    clearSuppress();
    if (e && typeof e.preventDefault === "function") e.preventDefault();
    if (e && typeof e.stopPropagation === "function") e.stopPropagation();
    if (e && typeof e.stopImmediatePropagation === "function") e.stopImmediatePropagation();
  }, true);
}
function reactSig(m) {
  return JSON.stringify(typeof reactionsForMsg === "function" ? reactionsForMsg(m) : {});
}
function patchOneMsgReactions(rowEl, m) {
  if (!rowEl || !m) return;
  const nextSig = reactSig(m);
  if (rowEl.dataset && rowEl.dataset.reactSig === nextSig) return;
  if (rowEl.dataset) rowEl.dataset.reactSig = nextSig;
  const col = rowEl.querySelector ? rowEl.querySelector(".mcol") : null;
  if (!col) return;
  const oldChips = col.querySelector ? col.querySelector(".rchips") : null;
  const nextChips = S.recalled.has(m._id) ? null : reactChips(m);
  if (oldChips && nextChips) {
    replaceDomNode(col, oldChips, nextChips);
  } else if (oldChips && !nextChips) {
    removeDomNode(col, oldChips);
  } else if (!oldChips && nextChips) {
    const acts = col.querySelector ? col.querySelector(".macts") : null;
    if (acts && canPatchDom(col)) col.insertBefore(nextChips, acts);
    else col.append(nextChips);
  }
}
function patchMsgReactions(changedKeys) {
  if (!S.cur) return;
  const box = $("msgs");
  if (!box || !canPatchDom(box) || !box.dataset || box.dataset.threadKey !== rowKey(S.cur)) {
    return renderMsgs();
  }
  const byId = new Map();
  for (const m0 of S.msgs) {
    if (!m0 || S.deleted.has(m0._id) || S.recalled.has(m0._id)) continue;
    byId.set(String(m0._id || ""), m0);
  }
  for (const child of [...box.children]) {
    const mid = (child.getAttribute && child.getAttribute("data-msg-id")) || (child.dataset && child.dataset.msgId) || "";
    if (!mid) continue;
    const m = byId.get(mid);
    if (!m) continue;
    if (changedKeys && changedKeys.size) {
      const ks = typeof reactKeys === "function" ? reactKeys(m) : [mid];
      if (!ks.some((k) => changedKeys.has(k))) continue;
    }
    patchOneMsgReactions(child, m);
  }
  if (typeof keepMsgsBottomIfSticking === "function") keepMsgsBottomIfSticking(box);
}
function msgContentSig(m, first) {
  const rec = fileRecOf(m);
  const safeFile = safeUrl(m.file_url), safeThumb = safeUrl(m.thumb_url);
  const hasMediaRendered = Boolean(
    (isImageMsg(m) && (safeThumb || safeFile || m.localUrl)) ||
    (isVideoMsg(m) && (safeFile || m.localUrl))
  );
  const recSig = (!hasMediaRendered || (rec && rec.status === "failed")) && rec
    ? (rec.status + ":" + (rec.file_name || "") + ":" + (rec.size_bytes || 0))
    : "";
  const menSig = Array.isArray(m.mentions) ? m.mentions.map((x) => (x ? (x.uid + ":" + x.pos + ":" + x.len) : "")).join(",") : "";
  const q = m.reply_to;
  const qSig = q ? [q.global_msg_id || "", q.client_id || "", q.owner || "", q.text || "", q.thumb || "", q.attach_kind || ""].join(":") : "";
  const stSig = isStickerMsg(m) ? JSON.stringify(stickerMeta(m) || {}) : "";
  let albSig = "";
  if (m._album && m.kind === "photo") {
    const mates = albumMates(m._album.gid);
    albSig = mates.map((x) => [x._id, x.file_url || "", x.thumb_url || "", x.localUrl || "", x.text || ""].join(":")).join(";");
  }
  return [
    first ? "1" : "0",
    m._out ? "1" : "0",
    String(m.sender_id || ""),
    String(m._t || 0),
    m.kind || "text",
    m.text || "",
    m.recalled ? "1" : "0",
    S.sel ? ("1:" + (S.sel.has(m._id) ? "1" : "0")) : "0",
    safeFile,
    safeThumb,
    m.localUrl || "",
    m.file_name || "",
    String(m.file_size || 0),
    m.file_ext || "",
    recSig,
    menSig,
    qSig,
    stSig,
    albSig,
  ].join("|");
}
function patchAlbumRow(rowEl, m, nextSig) {
  if (!rowEl || !m || !m._album || m.kind !== "photo") return false;
  const grid = rowEl.querySelector ? rowEl.querySelector(".album") : null;
  const wrap = grid ? grid.parentNode : null;
  if (!wrap || !grid || !canPatchDom(grid)) return false;
  const mates = albumMates(m._album.gid);
  if (!mates.length) return false;
  const n = Math.max(mates.length, 1), cls = n >= 10 ? "n10" : n >= 5 ? "n5" : "n" + n;
  grid.className = "album " + cls;
  const existing = new Map();
  for (const child of [...grid.children]) {
    const tid = child.dataset && child.dataset.tileId;
    if (tid) existing.set(tid, child);
  }
  const desiredIds = new Set(mates.map((x) => String(x._id || "")));
  for (const child of [...grid.children]) {
    const tid = child.dataset && child.dataset.tileId;
    if (!tid || !desiredIds.has(tid)) removeDomNode(grid, child);
  }
  for (let i = 0; i < mates.length; i++) {
    const x = mates[i], tid = String(x._id || "");
    const extFile = safeUrl(x.file_url), extThumb = safeUrl((x.raw && x.raw.content && x.raw.content.thumb) || x.thumb_url) || extFile;
    const thumb = safeUrl(localSrc(x)) || (msgHasThread(x) && x._id && (extFile || extThumb) ? viewUrl(x, true) : extThumb);
    let tile = existing.get(tid);
    if (!tile || (tile.dataset && tile.dataset.tileSrc !== (thumb || ""))) {
      const nextTile = buildAlbumTile(x, wrap);
      if (tile && nextTile) replaceDomNode(grid, tile, nextTile);
      tile = nextTile;
    }
    if (tile && grid.children[i] !== tile) grid.insertBefore(tile, grid.children[i] || null);
  }
  const capMsg = mates.find((x) => x.text && x.text !== x.file_name) || m;
  const cap = capMsg.text && capMsg.text !== capMsg.file_name ? capMsg.text : "";
  const oldCap = wrap.querySelector ? wrap.querySelector(".photo-cap") : null;
  if (cap) {
    const nextCap = h("div", { class: "photo-cap" }, typeof linkify === "function" ? linkify(cap, capMsg.mentions || m.mentions) : cap);
    if (oldCap) replaceDomNode(wrap, oldCap, nextCap);
    else wrap.append(nextCap);
  } else if (oldCap) {
    removeDomNode(wrap, oldCap);
  }
  rowEl.setAttribute("data-msg-id", m._id);
  if (rowEl.dataset) rowEl.dataset.msgSig = nextSig;
  patchOneMsgReactions(rowEl, m);
  return true;
}
function buildMsgRowEl(m, first, hit, curHit, sig) {
  const sender = personOf({ id: String(m.sender_id || ""), name: m.sender_name || (S.cur.type === "user" && !m._out ? S.cur.name : ""), avatar: m.sender_avatar || (S.cur.type === "user" && !m._out ? S.cur.avatar : "") }, S.cur);
  if (!m._out && S.cur.type === "group") queueProfiles([sender]);
  const isBareSticker = isStickerMsg(m) && Boolean(stickerMeta(m));
  const bodyEl = h("div", {
    class: isBareSticker ? "sticker-bare" : "bub",
    oncontextmenu: (e) => { e.preventDefault(); openMsgMenu(m, e.clientX, e.clientY); },
    onclick: (e) => {
      if (S.sel) { toggleSel(m); return; }
      if (window.matchMedia && window.matchMedia("(hover: none)").matches && !(e.target && e.target.closest && e.target.closest("a,button,audio"))) {
        const row = e.currentTarget && e.currentTarget.closest ? e.currentTarget.closest(".msg") : null;
        if (row && row.classList) row.classList.toggle("acts");
      }
    },
  }, quoteBlock(m), m._album && m.kind === "photo" ? albumBody(m) : bubbleBody(m), h("span", { class: isBareSticker ? "bt sticker-time" : "bt" }, fmtTime(m._t)));
  if (isBareSticker) attachLongPress(bodyEl, (x, y) => { if (!S.sel) openMsgMenu(m, x, y); });
  const domKey = m._album && m.kind === "photo" ? ("album:" + m._album.gid) : ("msg:" + m._id);
  const el = h("div", {
    "data-sender": sender.id,
    "data-msg-id": m._id,
    "data-dom-key": domKey,
    "data-msg-sig": sig || msgContentSig(m, first),
    "data-react-sig": reactSig(m),
    "data-album-gid": m._album && m.kind === "photo" ? m._album.gid : null,
    class: "msg " + (m._out ? "out" : "in") + (S.sel ? " selmode" + (S.sel.has(m._id) ? " picked" : "") : "") + (hit ? " search-hit" : "") + (curHit ? " search-cur" : "") + (isBareSticker ? " sticker-row" : ""),
  },
    m._out ? null : (first ? avatar(sender, "sm") : h("span", { class: "gap" })),
    h("div", { class: "mcol" },
      !m._out && S.cur.type === "group" && first && sender.id ? h("div", { class: "who" }, displayName(sender, { type: "user", id: sender.id, inGroup: true, groupRow: S.cur })) : null,
      bodyEl,
      reactChips(m),
      S.sel ? null : msgActions(m)),
    S.sel ? h("span", { class: "selbox" + (S.sel.has(m._id) ? " on" : ""), "aria-hidden": "true" }, S.sel.has(m._id) ? "✓" : "") : null);
  return el;
}
function collectMsgRenderItems() {
  const items = [];
  if (S.hasMore) {
    items.push({ kind: "top", key: "top", mode: "more", disabled: Boolean(S.loadingMore), label: S.loadingMore ? "Đang tải tin cũ…" : "Tải thêm tin nhắn cũ hơn" });
  } else if (isSpecialRow(S.cur)) {
    let syncLabel = "Tải thêm lịch sử từ máy chủ";
    if (S.syncingCloud) syncLabel = "Đang đồng bộ…";
    else if (isCloudRow(S.cur)) syncLabel = "Tải thêm từ máy chủ Cloud";
    items.push({ kind: "top", key: "top", mode: "cloud", disabled: Boolean(S.syncingCloud), label: syncLabel });
  }
  if (!S.msgs.length) items.push({ kind: "empty", key: "empty" });
  let day = "", prev = null;
  const albumDone = new Set();
  const pollLast = S.cur.type === "group" ? lastPollEvent(S.msgs) : null;
  for (const m0 of S.msgs) {
    if (S.deleted.has(m0._id)) continue;
    let m = m0;
    const recalled = S.recalled.has(m._id);
    if (recalled) m = Object.assign({}, m, { kind: "system", text: "Tin nhắn đã được thu hồi", reply_to: null, call_record: null, raw: null, _album: null });
    if (m._album) { const albKey = m._album.gid; if (albumDone.has(albKey)) continue; albumDone.add(albKey); }
    const d = m._t ? new Date(m._t * 1000).toDateString() : "";
    if (d && d !== day) { day = d; items.push({ kind: "day", key: "day:" + d, label: fmtDay(m._t) }); prev = null; }
    if (m.kind === "system" && m.text && !isStickerMsg(m)) {
      const cr = m.call_record;
      items.push({ kind: "sys", key: "sys:" + m._id, m, sig: (cr && cr.missed ? "1" : "0") + "|" + m.text + "|" + fmtTime(m._t) });
      if (m.poll_id && pollLast && pollLast[m.poll_id] === m) {
        items.push({ kind: "poll", key: "poll:" + m.poll_id, gid: S.cur.id, pollId: m.poll_id });
      }
      prev = null;
      continue;
    }
    const first = !(prev && prev._out === m._out && prev.sender_id === m.sender_id && m._t - prev._t < 120);
    const hit = S.chatSearch.open && S.chatSearch.matches.includes(m._id);
    const curHit = hit && S.chatSearch.matches[S.chatSearch.idx] === m._id;
    const domKey = m._album && m.kind === "photo" ? ("album:" + m._album.gid) : ("msg:" + m._id);
    items.push({ kind: "msg", key: domKey, m, first, hit, curHit, sig: msgContentSig(m, first) });
    prev = m;
  }
  return items;
}
function buildRenderItemEl(item) {
  if (item.kind === "top") {
    const fn = item.mode === "more" ? () => loadMoreHistory() : () => syncCloudHistory(S.cur, true);
    return h("div", { class: "load-more-wrap", "data-dom-key": item.key, "data-top-mode": item.mode },
      h("button", { class: "btn sm load-more-btn", type: "button", disabled: item.disabled, onclick: fn }, item.label));
  }
  if (item.kind === "empty") return h("div", { class: "empty", style: "margin:auto", "data-dom-key": item.key }, "Chưa có tin nhắn. Hãy gửi lời chào.");
  if (item.kind === "day") return h("div", { class: "day", "data-dom-key": item.key }, item.label);
  if (item.kind === "sys") {
    const cr = item.m.call_record;
    return h("div", { "data-dom-key": item.key, "data-msg-id": item.m._id, "data-msg-sig": item.sig, class: "sysmsg" + (cr && cr.missed ? " missed" : "") },
      cr ? h("span", { class: "sysico" }, svg("phone")) : null,
      h("span", {}, item.m.text), h("span", { class: "bt" }, fmtTime(item.m._t)));
  }
  if (item.kind === "poll") {
    const card = h("div", { class: "poll-card", "data-dom-key": item.key });
    renderPollCard(card, item.gid, item.pollId);
    return card;
  }
  return buildMsgRowEl(item.m, item.first, item.hit, item.curHit, item.sig);
}
function threadInfoRenderSig() {
  if (!S.cur) return "";
  return [
    rowKey(S.cur),
    S.infoSub || "",
    S.infoMediaTab || "",
    S.infoMediaAll ? "1" : "0",
    S.calls && S.calls.active ? "1" : "0",
    S.msgs.length,
    S.deleted.size,
    S.recalled.size,
    Object.keys(S.files || {}).length,
  ].join("|");
}
function syncMsgsIncremental(opts) {
  const box = $("msgs");
  if (!S.cur) {
    if (box && box.dataset) box.dataset.threadKey = "";
    box.replaceChildren();
    recordMsgsScrollMetrics(box);
    syncScrollDownBtn();
    return;
  }
  const tKey = rowKey(S.cur);
  if (!canPatchDom(box) || !box.dataset || box.dataset.threadKey !== tKey) {
    return renderMsgs(opts);
  }
  const shouldPin = evaluateStickBeforeRender(box, opts);
  const items = collectMsgRenderItems();
  const desired = new Set(items.map((it) => it.key));
  const byKey = new Map();
  for (const child of [...box.children]) {
    const dk = child.dataset && child.dataset.domKey;
    if (!dk || !desired.has(dk) || byKey.has(dk)) removeDomNode(box, child);
    else byKey.set(dk, child);
  }
  for (let i = 0; i < items.length; i++) {
    const it = items[i];
    let el = byKey.get(it.key);
    if (el) {
      if (it.kind === "top") {
        if (el.dataset && el.dataset.topMode !== it.mode) {
          const nextTop = buildRenderItemEl(it);
          replaceDomNode(box, el, nextTop);
          el = nextTop;
        } else {
          const btn = el.querySelector && el.querySelector(".load-more-btn");
          if (btn) {
            if (btn.disabled !== it.disabled) btn.disabled = it.disabled;
            if (btn.textContent !== it.label) btn.textContent = it.label;
          }
        }
      } else if (it.kind === "sys") {
        if (el.dataset && el.dataset.msgSig !== it.sig) {
          const nextSys = buildRenderItemEl(it);
          replaceDomNode(box, el, nextSys);
          el = nextSys;
        }
      } else if (it.kind === "msg") {
        if (el.dataset && el.dataset.msgSig !== it.sig) {
          if (!(it.m._album && it.m.kind === "photo" && el.dataset.albumGid === it.m._album.gid && patchAlbumRow(el, it.m, it.sig))) {
            const nextMsg = buildMsgRowEl(it.m, it.first, it.hit, it.curHit, it.sig);
            replaceDomNode(box, el, nextMsg);
            el = nextMsg;
          }
        } else {
          patchOneMsgReactions(el, it.m);
          if (el.classList && el.classList.toggle) {
            el.classList.toggle("search-hit", Boolean(it.hit));
            el.classList.toggle("search-cur", Boolean(it.curHit));
          }
        }
      }
      if (box.children[i] !== el) box.insertBefore(el, box.children[i] || null);
    } else {
      const created = buildRenderItemEl(it);
      byKey.set(it.key, created);
      box.insertBefore(created, box.children[i] || null);
    }
  }
  observeMsgsLayout(box);
  if (shouldPin) {
    if (S.msgs.length > 0) { msgsStick.forcePin = false; S.stick = false; }
    pinMsgsToBottom(box);
  } else if (!(opts && opts.preserveScroll)) {
    recordMsgsScrollMetrics(box);
    syncScrollDownBtn();
  }
  if (S.info) {
    const infoEl = $("info"), nextInfoSig = threadInfoRenderSig();
    if (!infoEl || !infoEl.dataset || infoEl.dataset.infoRenderSig !== nextInfoSig) syncInfo();
  }
}
function renderMsgs(opts) {
  const box = $("msgs");
  if (!S.cur) { if (box && box.dataset) box.dataset.threadKey = ""; box.replaceChildren(); recordMsgsScrollMetrics(box); syncScrollDownBtn(); return; }
  const shouldPin = evaluateStickBeforeRender(box, opts), frag = document.createDocumentFragment();
  let day = "", prev = null;
  const albumDone = new Set();
  const pollLast = S.cur.type === "group" ? lastPollEvent(S.msgs) : null;
  if (S.hasMore) frag.append(h("div", { class: "load-more-wrap", "data-dom-key": "top", "data-top-mode": "more" }, h("button", { class: "btn sm load-more-btn", type: "button", disabled: S.loadingMore, onclick: () => loadMoreHistory() }, S.loadingMore ? "Đang tải tin cũ…" : "Tải thêm tin nhắn cũ hơn")));
  else if (isSpecialRow(S.cur)) {
    let syncLabel = "Tải thêm lịch sử từ máy chủ";
    if (S.syncingCloud) syncLabel = "Đang đồng bộ…";
    else if (isCloudRow(S.cur)) syncLabel = "Tải thêm từ máy chủ Cloud";
    frag.append(h("div", { class: "load-more-wrap", "data-dom-key": "top", "data-top-mode": "cloud" }, h("button", { class: "btn sm load-more-btn", type: "button", disabled: !!S.syncingCloud, onclick: () => syncCloudHistory(S.cur, true) }, syncLabel)));
  }
  if (!S.msgs.length) frag.append(h("div", { class: "empty", style: "margin:auto", "data-dom-key": "empty" }, "Chưa có tin nhắn. Hãy gửi lời chào."));
  for (const m0 of S.msgs) {
    if (S.deleted.has(m0._id)) continue;            // tin da bi xoa (chat.delete): khong ve
    let m = m0;
    if (S.recalled.has(m._id)) m = Object.assign({}, m, { kind: "system", text: "Tin nhắn đã được thu hồi", reply_to: null, call_record: null, raw: null, _album: null });
    if (m._album) { const key = m._album.gid; if (albumDone.has(key)) continue; albumDone.add(key); }     // album: gom theo gid bất kể sender_id — tin tự gửi từ thiết bị khác cùng tài khoản hiện đúng lưới
    const d = m._t ? new Date(m._t * 1000).toDateString() : "";
    if (d && d !== day) { day = d; frag.append(h("div", { class: "day", "data-dom-key": "day:" + d }, fmtDay(m._t))); prev = null; }
    if (m.kind === "system" && m.text && !isStickerMsg(m)) {           // tin he thong / ban ghi cuoc goi: dai giua nhu Ralo PC, khong phai bong bong
      const cr = m.call_record;
      const sysSig = (cr && cr.missed ? "1" : "0") + "|" + m.text + "|" + fmtTime(m._t);
      frag.append(h("div", { "data-dom-key": "sys:" + m._id, "data-msg-id": m._id, "data-msg-sig": sysSig, class: "sysmsg" + (cr && cr.missed ? " missed" : "") },
        cr ? h("span", { class: "sysico" }, svg("phone")) : null,
        h("span", {}, m.text), h("span", { class: "bt" }, fmtTime(m._t))));
      if (m.poll_id && pollLast && pollLast[m.poll_id] === m) {          // mỗi bình chọn chỉ vẽ MỘT thẻ, ở sự kiện mới nhất (như Python)
        const card = h("div", { class: "poll-card", "data-dom-key": "poll:" + m.poll_id }); frag.append(card); renderPollCard(card, S.cur.id, m.poll_id);
      }
      prev = null;
      continue;
    }
    const first = !(prev && prev._out === m._out && prev.sender_id === m.sender_id && m._t - prev._t < 120);
    const hit = S.chatSearch.open && S.chatSearch.matches.includes(m._id);
    const curHit = hit && S.chatSearch.matches[S.chatSearch.idx] === m._id;
    frag.append(buildMsgRowEl(m, first, hit, curHit));
    prev = m;
  }
  if (box.dataset) box.dataset.threadKey = rowKey(S.cur);
  box.replaceChildren(frag);
  observeMsgsLayout(box);
  if (shouldPin) {
    if (S.msgs.length > 0) { msgsStick.forcePin = false; S.stick = false; }
    pinMsgsToBottom(box);
  } else if (!(opts && opts.preserveScroll)) {
    recordMsgsScrollMetrics(box);
    syncScrollDownBtn();
  }
  if (S.info) syncInfo();
}
function setNotice(text, bad) { const n = $("chat-notice"); n.hidden = !text; n.textContent = text || ""; n.className = "notice" + (bad ? " bad" : ""); }
// ---- Định dạng chữ trong ô soạn (B/I/U + màu): mượn nguyên khung xử lý DOM đã kiểm ở Tele (app.html, COMPOSER_*),
// gọn lại còn 3 kiểu toggle (bỏ gạch giữa/mã nguồn/ẩn chữ — Ralo không có) + thêm "color" (kiểu có GIÁ TRỊ, không phải chỉ bật/tắt).
const COMPOSER_FORMATS = { bold: "b", italic: "i", underline: "u" };
const COMPOSER_TAG_MAP = new Map([["b", "bold"], ["strong", "bold"], ["i", "italic"], ["em", "italic"], ["u", "underline"]]);
const COMPOSER_BLOCK_TAGS = new Set(["div", "p", "li", "blockquote", "h1", "h2", "h3", "h4", "h5", "h6"]);
const COMPOSER_SKIP_TAGS = new Set(["script", "style", "noscript", "template"]);
let isComposing = false, lastComposerRange = null, pendingColor = "", pendingClearColor = false, pendingColorAnchor = null;
function isUtf16Boundary(str, pos) { if (pos < 0 || pos > str.length) return false; if (pos === 0 || pos === str.length) return true; const c = str.charCodeAt(pos); return c < 0xDC00 || c > 0xDFFF; }
function nodeTagName(node) { return String((node && node.tagName) || "").toLowerCase(); }
function isTextLikeNode(node) { return node && node.nodeType === 3; }
function isElementLikeNode(node) { return Boolean(node && node.nodeType === 1); }
function nodeInlineFormats(node) {
  const out = [], st = node && node.style; if (!st) return out;
  const fw = String(st.fontWeight || "").toLowerCase(); if (fw === "bold" || fw === "bolder" || Number(fw) >= 600) out.push("bold");
  if (String(st.fontStyle || "").toLowerCase() === "italic") out.push("italic");
  if (String(st.textDecorationLine || st.textDecoration || "").toLowerCase().includes("underline")) out.push("underline");
  return out;
}
function collectNodeFormats(node, active) {
  const next = new Map(active); if (!isElementLikeNode(node)) return next;
  const tag = nodeTagName(node), mapped = COMPOSER_TAG_MAP.get(tag);
  if (mapped) next.set(mapped, { type: mapped });
  if (tag === "font" && node.color) next.set("color:" + node.color, { type: "color", value: node.color });
  for (const fmt of nodeInlineFormats(node)) if (!next.has(fmt)) next.set(fmt, { type: fmt });
  return next;
}
function isMentionTag(node) {
  return Boolean(node && node.nodeType === 1 && nodeTagName(node) === "span" && node.classList && node.classList.contains("mention-tag") && node.getAttribute && node.getAttribute("data-uid"));
}
function insideMentionTag(node, editor) {
  let cur = node;
  while (cur && cur !== editor) {
    if (isMentionTag(cur)) return cur;
    cur = cur.parentNode;
  }
  return null;
}
function createMentionTag(uid, name) {
  const cleanName = String(name || "").trim().replace(/^@+/, "");
  const span = document.createElement("span");
  span.className = "mention-tag";
  span.setAttribute("contenteditable", "false");
  span.setAttribute("data-uid", String(uid || ""));
  span.setAttribute("data-mention-name", cleanName);
  span.textContent = "@" + cleanName;
  return span;
}
function placeCaretAfterNode(ed, node) {
  try {
    if (typeof window === "undefined" || typeof window.getSelection !== "function") return;
    const sel = window.getSelection();
    if (!sel) return;
    const r = document.createRange();
    if (node && node.nodeType === 3) r.setStart(node, (node.nodeValue || "").length);
    else if (node) r.setStartAfter(node);
    else { r.selectNodeContents(ed); r.collapse(false); }
    r.collapse(true);
    sel.removeAllRanges();
    sel.addRange(r);
    saveComposerSelection(ed);
  } catch (e) { /* môi trường không có Selection */ }
}
function syncMentionsFromEditor(ed) {
  const target = ed || (typeof $ === "function" ? $("msg-in") : null);
  const { mentions } = extractComposerContent(target);
  if (typeof S !== "undefined" && S) {
    const seen = new Set(), next = [];
    for (const m of mentions) {
      if (!m || !m.uid || seen.has(m.uid)) continue;
      seen.add(m.uid);
      next.push({ uid: m.uid, name: m.name });
    }
    S.mentions = next;
  }
  return mentions;
}
function nodeHasMeaningfulContent(node) {
  if (isTextLikeNode(node)) return (node.nodeValue || "").replace(/\u200B/g, "").length > 0;
  if (!isElementLikeNode(node)) return false;
  if (isMentionTag(node)) return Boolean(String(node.textContent || "").replace(/\u200B/g, "").length);
  const tag = nodeTagName(node); if (COMPOSER_SKIP_TAGS.has(tag)) return false;
  if (tag === "br" || COMPOSER_BLOCK_TAGS.has(tag)) return true;
  return Array.from(node.childNodes || []).some(nodeHasMeaningfulContent);
}
function extractComposerContent(root) {
  if (!root) return { text: "", entities: [], mentions: [] };
  const parts = [], rawEntities = [], mentions = [], open = new Map(); let outLen = 0, blockEnded = false;
  const closeMissing = (activeMap) => {
    for (const [key, ent] of open.entries()) {
      if (!activeMap.has(key)) {
        const len = outLen - ent.offset;
        if (len > 0) { const item = { type: ent.type, offset: ent.offset, length: len }; if (ent.value) item.value = ent.value; rawEntities.push(item); }
        open.delete(key);
      }
    }
  };
  const emit = (chunk, activeMap) => {
    if (!chunk) return;
    closeMissing(activeMap);
    for (const [key, spec] of activeMap.entries()) if (!open.has(key)) open.set(key, { type: spec.type, offset: outLen, value: spec.value || "" });
    parts.push(chunk); outLen += chunk.length;
  };
  const walk = (node, active, inBlock) => {
    const children = Array.from(node.childNodes || []);
    for (let i = 0; i < children.length; i++) {
      const child = children[i];
      if (isTextLikeNode(child)) {
        const clean = String(child.nodeValue || "").replace(/\u200B/g, "").replace(/\r\n?/g, "\n");
        if (!clean) continue;
        if (blockEnded) { emit("\n", active); blockEnded = false; }
        emit(clean, active); continue;
      }
      if (!isElementLikeNode(child)) continue;
      if (isMentionTag(child)) {
        const clean = String(child.textContent || "").replace(/\u200B/g, "").replace(/\r\n?/g, "\n");
        if (!clean) continue;
        if (blockEnded) { emit("\n", active); blockEnded = false; }
        const pos = outLen;
        emit(clean, active);
        const uid = String(child.getAttribute("data-uid") || "").trim();
        const name = String(child.getAttribute("data-mention-name") || clean.replace(/^@/, "")).trim();
        if (uid) mentions.push({ uid, name, pos, len: clean.length });
        continue;
      }
      const tag = nodeTagName(child); if (COMPOSER_SKIP_TAGS.has(tag)) continue;
      if (tag === "br") {
        const hasAfter = children.slice(i + 1).some(nodeHasMeaningfulContent);
        if (!hasAfter && ((inBlock && node !== root) || (outLen === 0 && !blockEnded))) continue;
        if (blockEnded) { emit("\n", active); blockEnded = false; }
        emit("\n", active); continue;
      }
      const isBlock = COMPOSER_BLOCK_TAGS.has(tag);
      if (isBlock) {
        if (outLen > 0 || blockEnded) { emit("\n", active); blockEnded = false; }
        walk(child, collectNodeFormats(child, active), true); blockEnded = true;
      } else {
        if (blockEnded && nodeHasMeaningfulContent(child)) { emit("\n", active); blockEnded = false; }
        walk(child, collectNodeFormats(child, active), inBlock);
      }
    }
  };
  walk(root, new Map(), false); closeMissing(new Map());
  const text = parts.join("");
  const entities = rawEntities
    .filter((e) => e.length > 0 && e.offset >= 0 && e.offset + e.length <= text.length && isUtf16Boundary(text, e.offset) && isUtf16Boundary(text, e.offset + e.length))
    .sort((a, b) => a.offset - b.offset || b.length - a.length).slice(0, 100);
  return { text, entities, mentions };
}
function getSelectionInEditor(editor) {
  if (typeof window.getSelection !== "function") return null;
  const sel = window.getSelection(); if (!sel || !sel.rangeCount) return null;
  const range = sel.getRangeAt(0); if (!editor.contains(range.commonAncestorContainer)) return null;
  return { sel, range };
}
function saveComposerSelection(editor) { const info = getSelectionInEditor(editor || $("msg-in")); if (info) lastComposerRange = info.range.cloneRange(); }
function getActiveComposerFormats(editor) {
  const ed = editor || $("msg-in"), active = new Set(); if (!ed) return active;
  const info = getSelectionInEditor(ed); if (!info) return active;
  const collectAncestors = (startNode) => {
    const set = new Set(); let cur = startNode && startNode.nodeType === 3 ? startNode.parentNode : startNode;
    while (cur && cur !== ed) { for (const spec of collectNodeFormats(cur, new Map()).values()) set.add(spec.type); cur = cur.parentNode; }
    return set;
  };
  const { range } = info;
  if (range.collapsed) return collectAncestors(range.startContainer);
  const textNodes = collectRangeTextNodes(ed, range); if (!textNodes.length) return collectAncestors(range.startContainer);
  const first = collectAncestors(textNodes[0]);
  for (const fmt of first) if (textNodes.every((tn) => collectAncestors(tn).has(fmt))) active.add(fmt);
  return active;
}
function updateComposerToolbar(editor) {
  const ed = editor || $("msg-in"), active = getActiveComposerFormats(ed);
  for (const kind of ["bold", "italic", "underline"]) { const btn = $("fmt-" + kind); if (btn) btn.setAttribute("aria-pressed", String(active.has(kind))); }
  if (typeof document !== "undefined" && typeof document.querySelectorAll === "function") {
    for (const sw of document.querySelectorAll(".fmt-swatch[data-color]")) {
      const on = Boolean(pendingColor) && sw.dataset.color === pendingColor;
      sw.setAttribute("aria-pressed", String(on));
      sw.classList.toggle("pending", on);
    }
  }
}
function syncComposerEmpty(editor) {
  const ed = editor || $("msg-in"); if (!ed || isComposing) return;
  ed.classList.toggle("is-empty", !extractComposerContent(ed).text);
}
function nodeHasFormatKind(editor, node, kind) {
  let cur = node && node.nodeType === 3 ? node.parentNode : node;
  while (cur && cur !== editor) { for (const spec of collectNodeFormats(cur, new Map()).values()) if (kind === "clear" || spec.type === kind) return true; cur = cur.parentNode; }
  return false;
}
function findHighestFormatAncestor(editor, node, kind) {
  // So theo spec.type (không phải khoá Map): khoá của "color" mang theo giá trị hex (vd "color:#db342e") để extractComposerContent
  // phân biệt được hai màu liền kề, nên .has(kind) sẽ luôn sai cho color — phải duyệt .values() như nodeHasFormatKind().
  let cur = node && node.nodeType === 3 ? node.parentNode : node, found = null;
  while (cur && cur !== editor) {
    const fmts = Array.from(collectNodeFormats(cur, new Map()).values());
    if (kind === "clear" ? fmts.length > 0 : fmts.some((s) => s.type === kind)) found = cur;
    cur = cur.parentNode;
  }
  return found;
}
function fragmentHasContent(frag) { return Array.from(frag.childNodes || []).some((n) => (n.nodeType === 3 ? n.nodeValue !== "" : true)); }
function splitAncestorForNode(editor, anc, targetNode, kind) {
  const parent = anc.parentNode; if (!parent) return;
  const beforeRange = document.createRange(); beforeRange.setStart(anc, 0); beforeRange.setEndBefore(targetNode);
  const beforeFrag = beforeRange.extractContents();
  if (fragmentHasContent(beforeFrag)) { const bw = anc.cloneNode(false); bw.appendChild(beforeFrag); parent.insertBefore(bw, anc); }
  const afterRange = document.createRange(); afterRange.setStartAfter(targetNode); afterRange.setEnd(anc, anc.childNodes.length);
  const afterFrag = afterRange.extractContents();
  if (fragmentHasContent(afterFrag)) { const aw = anc.cloneNode(false); aw.appendChild(afterFrag); parent.insertBefore(aw, anc.nextSibling); }
  while (anc.firstChild) parent.insertBefore(anc.firstChild, anc);
  anc.remove();
}
function unwrapFormatAtTextNode(editor, textNode, kind) {
  let anc; while ((anc = findHighestFormatAncestor(editor, textNode, kind)) !== null) splitAncestorForNode(editor, anc, textNode, kind);
}
function collectRangeTextNodes(editor, range) {
  const nodes = [], walker = document.createTreeWalker(editor, 4); let node;
  while ((node = walker.nextNode())) {
    if (insideMentionTag(node, editor)) continue;
    if (node.nodeValue && (typeof range.intersectsNode !== "function" || range.intersectsNode(node))) nodes.push(node);
  }
  return nodes;
}
function splitRangeBoundaries(range) {
  if (range.endContainer.nodeType === 3 && range.endOffset > 0 && range.endOffset < range.endContainer.nodeValue.length) range.endContainer.splitText(range.endOffset);
  if (range.startContainer.nodeType === 3 && range.startOffset > 0 && range.startOffset < range.startContainer.nodeValue.length) {
    const next = range.startContainer.splitText(range.startOffset);
    if (range.startContainer === range.endContainer) { range.setStart(next, 0); range.setEnd(next, next.nodeValue.length); } else range.setStart(next, 0);
  }
}
function cleanEmptyFormatTags(editor) { for (const node of Array.from(editor.querySelectorAll("b,strong,em,i,u,font"))) if (!node.textContent) node.remove(); }
// Đậm/nghiêng/gạch chân: toggle nhị phân (có vùng chọn thì bọc/gỡ thẻ; con trỏ đứng yên thì chỉ đổi định dạng cho CHỮ GÕ TIẾP).
function applyComposerFormat(kind, target) {
  const ed = target || $("msg-in"); if (!ed || isComposing) return;
  if (kind !== "clear" && !COMPOSER_FORMATS[kind]) return;
  ed.focus();
  let info = getSelectionInEditor(ed);
  if (!info && lastComposerRange && ed.contains(lastComposerRange.commonAncestorContainer)) {
    const sel = window.getSelection(); sel.removeAllRanges(); sel.addRange(lastComposerRange); info = getSelectionInEditor(ed);
  }
  if (!info) return;
  const { sel, range } = info;
  if (range.collapsed) {
    const container = range.startContainer, offset = range.startOffset;
    const anchorFmt = container.nodeType === 3 && container.nodeValue === "​" ? container.parentNode : null;
    const currentFmts = [];
    let p = container.nodeType === 3 ? container.parentNode : container;
    while (p && p !== ed) { for (const spec of collectNodeFormats(p, new Map()).values()) if (!currentFmts.includes(spec.type)) currentFmts.push(spec.type); p = p.parentNode; }
    if (kind !== "clear" && !currentFmts.includes(kind)) {
      const wrapper = document.createElement(COMPOSER_FORMATS[kind]), zw = document.createTextNode("​");
      wrapper.appendChild(zw); range.insertNode(wrapper);
      const nr = document.createRange(); nr.setStart(zw, 1); nr.collapse(true); sel.removeAllRanges(); sel.addRange(nr);
    } else {
      const anc = findHighestFormatAncestor(ed, container, kind);
      if (anc) {
        if (anchorFmt && anchorFmt === anc && anchorFmt.textContent === "​") {
          const parent = anc.parentNode, nr = document.createRange(); nr.setStartBefore(anc); nr.collapse(true); anc.remove();
          if (parent) { sel.removeAllRanges(); sel.addRange(nr); }
        } else {
          let splitNode = container;
          const didSplit = container.nodeType === 3 && offset > 0 && offset < container.nodeValue.length;
          if (didSplit) splitNode = container.splitText(offset);
          const beforeRange = document.createRange(); beforeRange.setStart(anc, 0);
          if (container.nodeType === 3) beforeRange.setEnd(offset === 0 ? container : splitNode, didSplit || offset === 0 ? 0 : container.nodeValue.length);
          else beforeRange.setEnd(container, offset);
          const beforeFrag = beforeRange.extractContents();
          const afterRange = document.createRange(); afterRange.selectNodeContents(anc); const afterFrag = afterRange.extractContents();
          const parent = anc.parentNode;
          if (fragmentHasContent(beforeFrag)) { const bw = anc.cloneNode(false); bw.appendChild(beforeFrag); parent.insertBefore(bw, anc); }
          const remaining = kind === "clear" ? [] : currentFmts.filter((f) => f !== kind && COMPOSER_FORMATS[f]).reverse();
          let leaf = document.createTextNode("​"); const caretNode = leaf;
          for (const f of remaining) { const w = document.createElement(COMPOSER_FORMATS[f]); w.appendChild(leaf); leaf = w; }
          parent.insertBefore(leaf, anc);
          if (fragmentHasContent(afterFrag)) { const aw = anc.cloneNode(false); aw.appendChild(afterFrag); parent.insertBefore(aw, anc); }
          anc.remove();
          const nr = document.createRange(); nr.setStart(caretNode, 1); nr.collapse(true); sel.removeAllRanges(); sel.addRange(nr);
        }
      }
    }
    cleanEmptyFormatTags(ed); saveComposerSelection(ed); syncComposerEmpty(ed); updateComposerToolbar(ed); return;
  }
  splitRangeBoundaries(range);
  const textNodes = collectRangeTextNodes(ed, range); if (!textNodes.length) return;
  if (kind === "clear") { for (const tn of textNodes) unwrapFormatAtTextNode(ed, tn, "clear"); }
  else {
    const allFormatted = textNodes.every((tn) => nodeHasFormatKind(ed, tn, kind));
    if (allFormatted) { for (const tn of textNodes) unwrapFormatAtTextNode(ed, tn, kind); }
    else for (const tn of textNodes) { if (nodeHasFormatKind(ed, tn, kind)) continue; const wrap = document.createElement(COMPOSER_FORMATS[kind]); tn.parentNode.insertBefore(wrap, tn); wrap.appendChild(tn); }
  }
  cleanEmptyFormatTags(ed);
  const nr = document.createRange(); nr.setStart(textNodes[0], 0); const last = textNodes[textNodes.length - 1]; nr.setEnd(last, last.nodeValue.length);
  sel.removeAllRanges(); sel.addRange(nr); saveComposerSelection(ed); syncComposerEmpty(ed); updateComposerToolbar(ed);
}
// Màu chữ: có vùng chọn thì tô/gỡ ngay; con trỏ đứng yên (không vùng chọn) thì đặt màu chờ (pendingColor) để bọc chữ gõ kế tiếp.
// Bấm lại cùng màu hoặc bấm "✕" thì tắt màu chờ; bấm màu khác khi đang chờ thì chuyển sang màu mới.
function snapshotPendingColorAnchor(ed) {
  const info = getSelectionInEditor(ed);
  if (!info || !info.range.collapsed) { pendingColorAnchor = null; return; }
  pendingColorAnchor = { node: info.range.startContainer, offset: info.range.startOffset, wasEmpty: !extractComposerContent(ed).text };
}
function applyPendingColorOnInput(ed, ev) {
  if (!ed || isComposing || (!pendingColor && !pendingClearColor)) return;
  const it = ev && ev.inputType;
  if (it && (!it.startsWith("insert") || it === "insertLineBreak" || it === "insertParagraph")) return;
  if (ev && typeof ev.data === "string" && !ev.data.length) return;
  const info = getSelectionInEditor(ed), dataLen = ev && typeof ev.data === "string" ? ev.data.length : 0;
  let tn = null, start = 0, end = 0;
  if (info && info.range.collapsed) {
    const sc = info.range.startContainer, so = info.range.startOffset;
    if (sc.nodeType === 3) {
      tn = sc; end = so;
      if (dataLen > 0 && end >= dataLen) start = end - dataLen;
      else if (pendingColorAnchor && pendingColorAnchor.node === tn) { if (end <= pendingColorAnchor.offset) return; start = pendingColorAnchor.offset; }
      else if (!pendingColorAnchor || pendingColorAnchor.wasEmpty) start = 0;
      else start = Math.max(0, end - 1);
    } else if (sc.nodeType === 1 && so > 0) {
      const prev = sc.childNodes[so - 1];
      if (prev && prev.nodeType === 3 && prev.nodeValue.length > 0) {
        tn = prev; end = prev.nodeValue.length; start = dataLen > 0 ? Math.max(0, end - dataLen) : 0;
      }
    }
  } else if (!info && ed.childNodes.length === 1 && ed.firstChild.nodeType === 3) {
    tn = ed.firstChild; end = tn.nodeValue.length; start = dataLen > 0 ? Math.max(0, end - dataLen) : 0;
  }
  if (!tn || end <= start) return;
  if (end < tn.nodeValue.length) tn.splitText(end);
  const targetNode = start > 0 ? tn.splitText(start) : tn;
  unwrapFormatAtTextNode(ed, targetNode, "color");
  if (pendingColor) {
    const wrap = document.createElement("font");
    wrap.color = pendingColor;
    targetNode.parentNode.insertBefore(wrap, targetNode);
    wrap.appendChild(targetNode);
  }
  cleanEmptyFormatTags(ed);
  if (typeof window.getSelection === "function") {
    const sel = window.getSelection(), nr = document.createRange();
    nr.setStart(targetNode, targetNode.nodeValue.length); nr.collapse(true);
    sel.removeAllRanges(); sel.addRange(nr);
  }
  pendingColor = ""; pendingClearColor = false; pendingColorAnchor = null;
  updateComposerToolbar(ed);
}
function applyComposerColor(hex, target) {
  const ed = target || $("msg-in"); if (!ed || isComposing) return;
  ed.focus();
  let info = getSelectionInEditor(ed);
  if (!info && lastComposerRange && ed.contains(lastComposerRange.commonAncestorContainer)) {
    const sel = window.getSelection(); sel.removeAllRanges(); sel.addRange(lastComposerRange); info = getSelectionInEditor(ed);
  }
  if (!info || info.range.collapsed) {
    if (!hex) {
      pendingClearColor = Boolean(info && findHighestFormatAncestor(ed, info.range.startContainer, "color"));
      pendingColor = "";
    } else {
      pendingClearColor = false;
      pendingColor = pendingColor === hex ? "" : hex;
    }
    if (pendingColor || pendingClearColor) snapshotPendingColorAnchor(ed); else pendingColorAnchor = null;
    saveComposerSelection(ed); updateComposerToolbar(ed); return;
  }
  pendingColor = ""; pendingClearColor = false; pendingColorAnchor = null;
  const { sel, range } = info;
  splitRangeBoundaries(range);
  const textNodes = collectRangeTextNodes(ed, range); if (!textNodes.length) return;
  for (const tn of textNodes) unwrapFormatAtTextNode(ed, tn, "color");
  if (hex) for (const tn of textNodes) { const wrap = document.createElement("font"); wrap.color = hex; tn.parentNode.insertBefore(wrap, tn); wrap.appendChild(tn); }
  cleanEmptyFormatTags(ed);
  const nr = document.createRange(); nr.setStart(textNodes[0], 0); const last = textNodes[textNodes.length - 1]; nr.setEnd(last, last.nodeValue.length);
  sel.removeAllRanges(); sel.addRange(nr); saveComposerSelection(ed); syncComposerEmpty(ed); updateComposerToolbar(ed);
}
// {text, entities} (offset/length kiểu Tele) → styles Ralo {start,len,st}: gộp theo ĐIỂM MỐC (mọi offset/offset+length), mỗi đoạn ghép
// các mã đang hiệu lực (b/i/u/c_hex) bằng dấu phẩy, khớp đúng ví dụ thật đo ở src/rest/send_tests.rs ("c_db342e,b").
function entitiesToZaloStyles(text, entities) {
  if (!entities.length) return null;
  const bounds = new Set([0, text.length]);
  for (const e of entities) { bounds.add(e.offset); bounds.add(e.offset + e.length); }
  const points = Array.from(bounds).sort((a, b) => a - b), styles = [];
  for (let i = 0; i < points.length - 1; i++) {
    const start = points[i], end = points[i + 1]; if (end <= start) continue;
    const codes = [];
    for (const e of entities) if (e.offset <= start && e.offset + e.length >= end) codes.push(e.type === "color" ? "c_" + String(e.value || "").replace("#", "") : e.type[0]);
    if (codes.length) styles.push({ start, len: end - start, st: codes.join(",") });
  }
  return styles.length ? styles : null;
}
function clearComposer() { pendingColor = ""; pendingClearColor = false; pendingColorAnchor = null; const ed = $("msg-in"); if (ed) { ed.replaceChildren(); ed.classList.add("is-empty"); updateComposerToolbar(ed); } }
// Văn bản THUẦN từ đầu ô soạn tới vị trí con trỏ hiện tại (bỏ qua thẻ định dạng) — dùng để dò @tên đang gõ dở, như .value.slice(0, selectionStart) của textarea cũ.
function textBeforeCursor(ed, opts) {
  const info = getSelectionInEditor(ed); if (!info) return "";
  const { endContainer, endOffset } = info.range;
  if (!(opts && opts.maskMentionTags) && typeof document.createRange === "function") {
    const r = document.createRange();
    if (typeof r.toString === "function") {
      r.selectNodeContents(ed); r.setEnd(endContainer, endOffset);
      return r.toString();
    }
  }
  const mask = Boolean(opts && opts.maskMentionTags);
  const parts = [];
  let blockEnded = false;
  const walk = (node) => {
    if (node === endContainer && isTextLikeNode(node)) {
      const s = String(node.nodeValue || "").slice(0, endOffset).replace(/\u200B/g, "");
      if (s) { if (blockEnded) { parts.push("\n"); blockEnded = false; } parts.push(s); }
      return false;
    }
    const children = Array.from(node.childNodes || []);
    const limit = node === endContainer ? Math.min(endOffset, children.length) : children.length;
    for (let i = 0; i < limit; i++) {
      const child = children[i];
      if (isTextLikeNode(child)) {
        const raw = String(child.nodeValue || "");
        const s = (child === endContainer ? raw.slice(0, endOffset) : raw).replace(/\u200B/g, "");
        if (s) { if (blockEnded) { parts.push("\n"); blockEnded = false; } parts.push(s); }
        if (child === endContainer) return false;
        continue;
      }
      if (!isElementLikeNode(child)) continue;
      if (isMentionTag(child)) {
        if (blockEnded) { parts.push("\n"); blockEnded = false; }
        parts.push(mask ? "\u0000" : String(child.textContent || "").replace(/\u200B/g, ""));
        if (child === endContainer || (typeof child.contains === "function" && child.contains(endContainer))) return false;
        continue;
      }
      const tag = nodeTagName(child); if (COMPOSER_SKIP_TAGS.has(tag)) continue;
      if (tag === "br") {
        if (blockEnded) { parts.push("\n"); blockEnded = false; }
        parts.push("\n");
        if (child === endContainer) return false;
        continue;
      }
      const isBlock = COMPOSER_BLOCK_TAGS.has(tag);
      if (isBlock && (parts.length > 0 || blockEnded)) { parts.push("\n"); blockEnded = false; }
      if (!walk(child)) return false;
      if (isBlock) blockEnded = true;
    }
    if (node === endContainer) return false;
    return true;
  };
  walk(ed);
  return parts.join("");
}
// Chèn CHỮ THƯỜNG (không định dạng) tại vị trí con trỏ — dùng cho @tên và emoji, execCommand vẫn là cách đáng tin cậy nhất để chèn đúng-tại-con-trỏ trong contenteditable.
function insertPlainTextAtCursor(ed, text) {
  if (!ed) return;
  if (typeof ed.focus === "function") ed.focus();
  const val = String(text || "");
  let info = getSelectionInEditor(ed);
  if (!info && typeof window !== "undefined" && typeof window.getSelection === "function" && typeof document.createRange === "function") {
    try {
      const sel = window.getSelection(), r = document.createRange();
      r.selectNodeContents(ed); r.collapse(false);
      sel.removeAllRanges(); sel.addRange(r);
      info = getSelectionInEditor(ed);
    } catch (e) { /* bỏ qua */ }
  }
  const usedExec = typeof document.execCommand === "function" && document.execCommand("insertText", false, val);
  if (!usedExec) {
    if (info && info.range && typeof info.range.insertNode === "function") {
      if (!info.range.collapsed && typeof info.range.deleteContents === "function") info.range.deleteContents();
      const tn = document.createTextNode(val);
      info.range.insertNode(tn);
      try {
        const nr = document.createRange();
        nr.setStart(tn, tn.nodeValue.length); nr.collapse(true);
        info.sel.removeAllRanges(); info.sel.addRange(nr);
      } catch (e) { /* bỏ qua */ }
    } else {
      ed.appendChild(document.createTextNode(val));
    }
  }
  saveComposerSelection(ed); syncComposerEmpty(ed); updateSendButtons();
}
function isEmptyOrZwspText(node) {
  return Boolean(node && node.nodeType === 3 && !(node.nodeValue || "").replace(/\u200B/g, "").length);
}
function isBlockElement(node) {
  return Boolean(node && node.nodeType === 1 && (nodeTagName(node) === "br" || COMPOSER_BLOCK_TAGS.has(nodeTagName(node))));
}
function findAdjacentMentionTag(ed, range, dir) {
  if (!ed || !range || !range.collapsed) return null;
  const sc = range.startContainer, so = range.startOffset;
  const enc = insideMentionTag(sc, ed);
  if (enc) return enc;

  const pickEdgeFrom = (node) => {
    let cur = node;
    while (cur) {
      if (isEmptyOrZwspText(cur)) {
        cur = dir === "back" ? cur.previousSibling : cur.nextSibling;
        continue;
      }
      if (isMentionTag(cur)) return cur;
      if (cur.nodeType === 1 && !isBlockElement(cur) && !COMPOSER_SKIP_TAGS.has(nodeTagName(cur))) {
        const edge = dir === "back" ? cur.lastChild : cur.firstChild;
        if (edge) {
          const inner = pickEdgeFrom(edge);
          if (inner) return inner;
          if (!nodeHasMeaningfulContent(cur)) {
            cur = dir === "back" ? cur.previousSibling : cur.nextSibling;
            continue;
          }
        } else {
          cur = dir === "back" ? cur.previousSibling : cur.nextSibling;
          continue;
        }
      }
      return null;
    }
    return null;
  };

  let cur = null;
  if (sc.nodeType === 3) {
    const val = sc.nodeValue || "";
    const rem = dir === "back" ? val.slice(0, so) : val.slice(so);
    if (rem.replace(/\u200B/g, "").length > 0) return null;
    cur = sc;
  } else if (sc.nodeType === 1) {
    const kids = sc.childNodes || [];
    if (dir === "back") {
      if (so > 0) {
        const found = pickEdgeFrom(kids[so - 1]);
        if (found) return found;
        for (let i = so - 1; i >= 0; i--) {
          if (!isEmptyOrZwspText(kids[i])) return null;
        }
      }
    } else {
      if (so < kids.length) {
        const found = pickEdgeFrom(kids[so]);
        if (found) return found;
        for (let i = so; i < kids.length; i++) {
          if (!isEmptyOrZwspText(kids[i])) return null;
        }
      }
    }
    cur = sc;
  } else {
    return null;
  }

  while (cur && cur !== ed) {
    let sib = dir === "back" ? cur.previousSibling : cur.nextSibling;
    while (sib) {
      if (isEmptyOrZwspText(sib)) { sib = dir === "back" ? sib.previousSibling : sib.nextSibling; continue; }
      const found = pickEdgeFrom(sib);
      if (found) return found;
      return null;
    }
    const parent = cur.parentNode;
    if (!parent || parent === ed || isBlockElement(parent)) return null;
    cur = parent;
  }
  return null;
}
function handleMentionKeydown(e, ed) {
  if (!e || !ed || e.ctrlKey || e.metaKey || e.altKey) return false;
  if (e.key !== "Backspace" && e.key !== "Delete") return false;
  const info = getSelectionInEditor(ed);
  if (!info || !info.range.collapsed) return false;
  const dir = e.key === "Backspace" ? "back" : "fwd";
  const tag = findAdjacentMentionTag(ed, info.range, dir);
  if (!tag) return false;
  e.preventDefault();
  const parent = tag.parentNode, prevSib = tag.previousSibling, nextSib = tag.nextSibling;
  const idx = parent ? Array.prototype.indexOf.call(parent.childNodes || [], tag) : -1;
  tag.remove();
  try {
    if (typeof window !== "undefined" && typeof window.getSelection === "function" && typeof document.createRange === "function" && parent) {
      const r = document.createRange();
      if (prevSib && prevSib.nodeType === 3) {
        r.setStart(prevSib, (prevSib.nodeValue || "").length);
      } else if (nextSib && nextSib.nodeType === 3) {
        r.setStart(nextSib, 0);
      } else if (nextSib && nextSib.parentNode === parent) {
        r.setStartBefore(nextSib);
      } else if (idx >= 0) {
        r.setStart(parent, Math.min(idx, (parent.childNodes || []).length));
      } else {
        r.selectNodeContents(ed); r.collapse(false);
      }
      r.collapse(true);
      info.sel.removeAllRanges(); info.sel.addRange(r);
    }
  } catch (err) { /* môi trường không có Selection */ }
  syncMentionsFromEditor(ed);
  saveComposerSelection(ed);
  syncComposerEmpty(ed);
  updateSendButtons();
  if (typeof updateMentions === "function") updateMentions();
  return true;
}
function insertMentionChipAtCursor(ed, uid, name, replaceChars) {
  if (!ed) return;
  const chip = createMentionTag(uid, name);
  const n = Math.max(0, Number(replaceChars) || 0);
  let info = getSelectionInEditor(ed);
  const nextTextAfter = (node) => {
    let sib = node ? node.nextSibling : null;
    while (sib && isEmptyOrZwspText(sib)) sib = sib.nextSibling;
    return sib && sib.nodeType === 3 ? sib : null;
  };
  if (info) {
    if (!info.range.collapsed && typeof info.range.deleteContents === "function") {
      info.range.deleteContents();
      info = getSelectionInEditor(ed);
    }
    const sc = info && info.range.startContainer, so = info && info.range.startOffset;
    if (sc && sc.nodeType === 3 && so >= n && sc.parentNode) {
      const val = sc.nodeValue || "";
      const before = val.slice(0, so - n);
      const after = val.slice(so);
      const parent = sc.parentNode;
      let caretNode = null, caretOff = 0;
      if (before) {
        sc.nodeValue = before;
        parent.insertBefore(chip, sc.nextSibling);
        if (after) {
          const afterNode = document.createTextNode(after.startsWith(" ") ? after : " " + after);
          parent.insertBefore(afterNode, chip.nextSibling);
          caretNode = afterNode; caretOff = 1;
        } else {
          const nt = nextTextAfter(chip);
          if (nt && (nt.nodeValue || "").startsWith(" ")) {
            caretNode = nt; caretOff = 1;
          } else {
            const sp = document.createTextNode(" ");
            parent.insertBefore(sp, chip.nextSibling);
            caretNode = sp; caretOff = 1;
          }
        }
      } else {
        parent.insertBefore(chip, sc);
        if (after) {
          if (!after.startsWith(" ")) sc.nodeValue = " " + after;
          else sc.nodeValue = after;
          caretNode = sc; caretOff = 1;
        } else {
          const nt = nextTextAfter(sc);
          if (nt && (nt.nodeValue || "").startsWith(" ")) {
            sc.remove();
            caretNode = nt; caretOff = 1;
          } else {
            sc.nodeValue = " ";
            caretNode = sc; caretOff = 1;
          }
        }
      }
      try {
        const r = document.createRange();
        r.setStart(caretNode, caretOff);
        r.collapse(true);
        info.sel.removeAllRanges(); info.sel.addRange(r);
      } catch (err) { /* môi trường không có Selection */ }
    } else if (info) {
      if (n > 0) {
        if (typeof info.sel.modify === "function") {
          for (let i = 0; i < n; i++) info.sel.modify("extend", "backward", "character");
          const delRange = info.sel.getRangeAt(0);
          delRange.deleteContents();
          info = getSelectionInEditor(ed);
        } else if (sc) {
          let rem = n;
          const trimBack = (node) => {
            if (!node || rem <= 0) return;
            if (node.nodeType === 3) {
              const len = (node.nodeValue || "").length;
              const cut = Math.min(rem, len);
              node.nodeValue = (node.nodeValue || "").slice(0, len - cut);
              rem -= cut;
              if (!node.nodeValue) node.remove();
              return;
            }
            if (node.nodeType === 1 && !isMentionTag(node) && !isBlockElement(node)) {
              const kids = Array.from(node.childNodes || []);
              for (let i = kids.length - 1; i >= 0 && rem > 0; i--) trimBack(kids[i]);
            }
          };
          if (sc.nodeType === 1) {
            const kids = Array.from(sc.childNodes || []);
            for (let i = Math.min(so, kids.length) - 1; i >= 0 && rem > 0; i--) trimBack(kids[i]);
          } else {
            let cur = sc;
            if (cur.nodeType === 3 && so > 0) {
              const val = cur.nodeValue || "", cut = Math.min(rem, so);
              cur.nodeValue = val.slice(0, so - cut) + val.slice(so);
              rem -= cut;
            }
            while (cur && cur !== ed && rem > 0) {
              let sib = cur.previousSibling;
              while (sib && rem > 0) {
                const prev = sib.previousSibling;
                if (isBlockElement(sib) || isMentionTag(sib)) { rem = 0; break; }
                trimBack(sib);
                sib = prev;
              }
              cur = cur.parentNode;
            }
          }
        }
      }
      const r = (info && info.sel && info.sel.rangeCount) ? info.sel.getRangeAt(0) : document.createRange();
      if (typeof r.insertNode === "function") {
        r.insertNode(chip);
        const nt = nextTextAfter(chip);
        if (nt && (nt.nodeValue || "").startsWith(" ")) {
          try {
            const nr = document.createRange();
            nr.setStart(nt, 1); nr.collapse(true);
            info.sel.removeAllRanges(); info.sel.addRange(nr);
          } catch (err) { /* bỏ qua */ }
        } else {
          const sp = document.createTextNode(" ");
          if (chip.parentNode) chip.parentNode.insertBefore(sp, chip.nextSibling);
          placeCaretAfterNode(ed, sp);
        }
      } else {
        ed.appendChild(chip);
        ed.appendChild(document.createTextNode(" "));
      }
    }
  } else {
    let rem = n;
    while (rem > 0 && ed.lastChild && ed.lastChild.nodeType === 3) {
      const lc = ed.lastChild, val = lc.nodeValue || "";
      const cut = Math.min(rem, val.length);
      lc.nodeValue = val.slice(0, val.length - cut);
      rem -= cut;
      if (!lc.nodeValue) lc.remove();
    }
    ed.appendChild(chip);
    ed.appendChild(document.createTextNode(" "));
  }
  ed.classList.remove("is-empty");
  syncMentionsFromEditor(ed);
  saveComposerSelection(ed);
  syncComposerEmpty(ed);
  if (typeof autosize === "function") autosize();
}
function mentionCandidates() {
  if (typeof groupMembers !== "function" || typeof displayName !== "function") return [];
  const seen = new Set(), out = [];
  const raw = [{ uid: "-1", name: "All" }].concat(
    groupMembers().map((m) => ({
      uid: String(m.id),
      name: String(displayName(m, { type: "user", id: m.id }) || "").trim()
    }))
  );
  for (const c of raw) {
    if (!c.uid || !c.name || seen.has(c.uid)) continue;
    seen.add(c.uid);
    out.push(c);
  }
  return out.sort((a, b) => b.name.length - a.name.length);
}
function convertTypedMentions(ed, opts) {
  if (!ed || isComposing || typeof S === "undefined" || !S || !S.cur || S.cur.type !== "group") return false;
  const finalize = Boolean(opts && opts.finalize);
  const cands = mentionCandidates();
  if (!cands.length) return false;
  const textNodes = [];
  const collectTexts = (node) => {
    for (const child of Array.from(node.childNodes || [])) {
      if (isTextLikeNode(child)) { textNodes.push(child); continue; }
      if (!isElementLikeNode(child)) continue;
      if (isMentionTag(child) || COMPOSER_SKIP_TAGS.has(nodeTagName(child))) continue;
      collectTexts(child);
    }
  };
  collectTexts(ed);
  if (!textNodes.length) return false;

  const info = getSelectionInEditor(ed);
  let hasCaret = Boolean(info && info.range.collapsed);
  let caretNode = hasCaret ? info.range.startContainer : null;
  let caretOffset = hasCaret ? info.range.startOffset : 0;
  let caretRef = (hasCaret && caretNode && caretNode.nodeType === 1) ? ((caretNode.childNodes || [])[caretOffset] || null) : null;

  const prevCharOfNode = (node) => {
    let cur = node;
    while (cur && cur !== ed) {
      let sib = cur.previousSibling;
      while (sib) {
        if (sib.nodeType === 3) {
          const s = String(sib.nodeValue || "").replace(/\u200B/g, "");
          if (s.length) return s.charAt(s.length - 1);
          sib = sib.previousSibling; continue;
        }
        if (sib.nodeType === 1) {
          if (isBlockElement(sib)) return "\n";
          const s = String(sib.textContent || "").replace(/\u200B/g, "");
          if (s.length) return s.charAt(s.length - 1);
        }
        sib = sib.previousSibling;
      }
      const p = cur.parentNode;
      if (!p || p === ed || isBlockElement(p)) return p && isBlockElement(p) ? "\n" : "";
      cur = p;
    }
    return "";
  };
  const nextCharAfterNode = (node) => {
    let cur = node;
    while (cur && cur !== ed) {
      let sib = cur.nextSibling;
      while (sib) {
        if (sib.nodeType === 3) {
          const s = String(sib.nodeValue || "").replace(/\u200B/g, "");
          if (s.length) return s.charAt(0);
          sib = sib.nextSibling; continue;
        }
        if (sib.nodeType === 1) {
          if (isBlockElement(sib)) return "\n";
          const s = String(sib.textContent || "").replace(/\u200B/g, "");
          if (s.length) return s.charAt(0);
        }
        sib = sib.nextSibling;
      }
      const p = cur.parentNode;
      if (!p || p === ed || isBlockElement(p)) return p && isBlockElement(p) ? "\n" : "";
      cur = p;
    }
    return "";
  };

  const wordRe = /[\p{L}\p{N}_]/u;
  let changed = false;

  for (let tn of textNodes) {
    while (tn && tn.parentNode) {
      const str = String(tn.nodeValue || "");
      if (!str.includes("@")) break;
      let best = null;
      for (const c of cands) {
        const needle = "@" + c.name;
        let at = str.indexOf(needle);
        while (at >= 0) {
          if (best && at > best.at) break;
          const end = at + needle.length;
          const prevCh = at > 0 ? str.charAt(at - 1) : prevCharOfNode(tn);
          const leftOk = !prevCh || !wordRe.test(prevCh);
          const nextCh = end < str.length ? str.charAt(end) : nextCharAfterNode(tn);
          const rightOk = finalize
            ? (!nextCh || !wordRe.test(nextCh))
            : (end < str.length && !wordRe.test(nextCh));
          let prefixAmbiguous = false;
          if (!finalize && nextCh === " ") {
            const afterAt = str.slice(at + 1);
            prefixAmbiguous = cands.some((o) => o.name.length > c.name.length && o.name.startsWith(c.name + " ") && o.name.startsWith(afterAt));
          }
          if (leftOk && rightOk && !prefixAmbiguous) {
            if (!best || at < best.at || (at === best.at && c.name.length > best.c.name.length)) {
              best = { c, at, end };
            }
            break;
          }
          at = str.indexOf(needle, at + 1);
        }
      }
      if (!best) break;
      const { c, at, end } = best;
      const beforeText = str.slice(0, at);
      const afterText = str.slice(end);
      const chip = createMentionTag(c.uid, c.name);
      const parent = tn.parentNode;
      let afterNode = null;
      if (beforeText) {
        tn.nodeValue = beforeText;
        parent.insertBefore(chip, tn.nextSibling);
        if (afterText) {
          afterNode = document.createTextNode(afterText);
          parent.insertBefore(afterNode, chip.nextSibling);
        }
      } else {
        parent.insertBefore(chip, tn);
        if (afterText) {
          tn.nodeValue = afterText;
          afterNode = tn;
        } else {
          if (caretRef === tn) caretRef = chip;
          tn.remove();
        }
      }
      if (hasCaret && caretNode === tn) {
        if (caretOffset >= end) {
          if (afterNode) { caretNode = afterNode; caretOffset = caretOffset - end; }
          else { caretNode = chip; caretOffset = -1; }
        } else if (caretOffset > at) {
          caretNode = chip; caretOffset = -1;
        } else if (!beforeText) {
          caretNode = chip; caretOffset = -2;
        }
      }
      changed = true;
      if (afterNode && afterNode.nodeValue) {
        tn = afterNode;
        continue;
      }
      break;
    }
  }

  if (changed) {
    if (hasCaret && caretNode && typeof window !== "undefined" && typeof window.getSelection === "function" && typeof document.createRange === "function") {
      try {
        const r = document.createRange();
        if (caretNode.nodeType === 1 && caretNode !== ed && isMentionTag(caretNode)) {
          if (caretOffset === -2) r.setStartBefore(caretNode);
          else r.setStartAfter(caretNode);
        } else if (caretNode.nodeType === 1) {
          if (caretRef && caretRef.parentNode === caretNode) r.setStartBefore(caretRef);
          else r.setStart(caretNode, (caretNode.childNodes || []).length);
        } else {
          r.setStart(caretNode, Math.max(0, Math.min(caretOffset, (caretNode.nodeValue || "").length)));
        }
        r.collapse(true);
        info.sel.removeAllRanges(); info.sel.addRange(r);
      } catch (err) { /* môi trường không có Selection */ }
    }
    syncMentionsFromEditor(ed);
    saveComposerSelection(ed);
    syncComposerEmpty(ed);
    updateSendButtons();
  }
  return changed;
}
function prepareMentionsForSend(text, rawMentions, willTrim) {
  const raw = String(text || "");
  const sendMsg = willTrim ? raw.trim() : raw;
  const leadTrim = willTrim ? raw.length - raw.trimStart().length : 0;
  const mentions = [];
  for (const x of rawMentions || []) {
    if (!x || !x.uid) continue;
    if (Number.isInteger(x.pos) && Number.isInteger(x.len)) {
      const pos = x.pos - leadTrim;
      if (pos >= 0 && x.len > 0 && pos + x.len <= sendMsg.length) {
        mentions.push({ uid: String(x.uid), name: x.name, pos, len: x.len });
      }
    } else {
      mentions.push({ uid: String(x.uid), name: x.name });
    }
  }
  return { text: sendMsg, mentions };
}
function autosize() { updateSendButtons(); }
function updateSendButtons() { const has = $("msg-in").textContent.trim() !== "" || S.pending.length > 0; $("btn-send").hidden = !has; $("btn-like").hidden = has; }
function touchConv(type, id, msg, opts) {   // cập nhật dòng hội thoại ngay, không chờ gọi lại máy chủ
  const key = type + "|" + id;
  const c = S.conv[key] || (S.conv[key] = { thread_type: type, thread_id: String(id), count: 0, incoming_count: 0, unread: 0, name: "", stranger: false });
  c._localAt = Date.now();
  if (S.removedThreads) S.removedThreads.delete(key);
  const m = normMsg(msg, { type, id });
  c.count++; c.last_ts = m._t || Date.now() / 1000; c.last_out = m._out;
  c.last_text = m.kind === "photo" ? "[Ảnh]" : m.kind === "voice" ? "[Tin nhắn thoại]" : m.kind === "file" ? "[Tệp] " + (m.file_name || "") : (m.text || (m.kind && m.kind !== "text" ? "[" + (m.kind === "video" ? "Video" : m.kind === "sticker" ? "Nhãn dán" : "Tin đính kèm") + "]" : ""));
  c.last_sender_name = m.sender_name || c.last_sender_name || "";
  if (!m._out) { c.incoming_count++; if (m.sender_name && type === "user") c.name = m.sender_name; if (!(opts && opts.open)) c.unread++; }
  if (opts && opts.stranger != null) c.stranger = !!opts.stranger;
  return c;
}
async function sendRaw(text, extra, opts) {
  const cur = S.cur; if (!text || !cur) return;
  const tt = cur.type === "group" ? "group" : "user";
  let r;
  try { r = await api("/api/thread/" + encodeURIComponent(cur.id) + "/send", "POST", Object.assign({ type: tt, message: text }, extra || {})); } catch (e) { r = sendNetworkError(e); }
  if (!r || r.error) {
    const errText = (r && r.error) || NETWORK_ERR_MSG;
    if (r && r.partial) {
      const sentMsgs = Array.isArray(r.sent) ? r.sent.filter(Boolean) : [];
      for (const m of sentMsgs) touchConv(tt, cur.id, m, { open: S.cur === cur });
      if (sentMsgs.length) {
        if (S.cur === cur) { mergeMsgs(sentMsgs, cur); setStickBottom(true, { force: true }); if (typeof syncMsgsIncremental === "function") syncMsgsIncremental(); else renderMsgs(); if (isActivelyViewingBottom($("msgs"))) flushPendingSeen(); }
        renderList();
      }
      const sentParts = Number(r.sent_parts) || sentMsgs.length;
      const totalParts = Number(r.parts) || 0;
      const partLabel = totalParts > 0 ? ("Đã gửi " + sentParts + "/" + totalParts + " đoạn, phần còn lại bị lỗi: ") : "Đã gửi một phần, phần còn lại bị lỗi: ";
      setNotice(partLabel + errText, true);
      toast(partLabel + errText, 6000);
      if (opts && typeof opts === "object") {
        opts.partial = {
          remaining: typeof r.remaining === "string" ? r.remaining : "",
          sent: sentMsgs,
          sent_parts: sentParts,
          parts: totalParts,
          error: errText,
        };
      }
      return false;
    }
    setNotice("Lỗi gửi tin: " + errText, true); toast("Lỗi gửi tin: " + errText, 5000); return false;
  }
  setNotice("");
  if (r.message) {
    touchConv(tt, cur.id, r.message, { open: S.cur === cur });
    if (S.cur === cur) { mergeMsgs([r.message], cur); setStickBottom(true, { force: true }); if (typeof syncMsgsIncremental === "function") syncMsgsIncremental(); else renderMsgs(); if (isActivelyViewingBottom($("msgs"))) flushPendingSeen(); }
    renderList();
  }
  return true;
}
function mergeComposerMentions(ed, extraMentions) {
  const prev = (typeof S !== "undefined" && S && Array.isArray(S.mentions)) ? S.mentions.slice() : [];
  const synced = syncMentionsFromEditor(ed);
  if (typeof S === "undefined" || !S) return synced;
  const seen = new Set(S.mentions.map((m) => String(m.uid)));
  const merged = S.mentions.slice();
  for (const list of [extraMentions, prev]) {
    for (const m of list || []) {
      if (!m || !m.uid) continue;
      const uid = String(m.uid);
      if (seen.has(uid)) continue;
      seen.add(uid);
      merged.push({ uid, name: m.name });
    }
  }
  S.mentions = merged;
  return merged;
}
function restoreComposerDraft(ed, sourceNode, extraMentions) {
  if (!ed || !sourceNode) return;
  const nodes = Array.from(sourceNode.childNodes || [])
    .map((n) => (n && typeof n.cloneNode === "function" ? n.cloneNode(true) : n))
    .filter(Boolean);
  const draftText = extractComposerContent(sourceNode).text || String(sourceNode.textContent || "");
  const cleanDraft = draftText.replace(/\u200B/g, "").trim();
  const existingText = extractComposerContent(ed).text || String(ed.textContent || "");
  const hasExisting = existingText.replace(/\u200B/g, "").trim().length > 0;
  if (!nodes.length || !cleanDraft) {
    ed.classList.toggle("is-empty", !hasExisting);
    autosize();
    return;
  }
  if (!hasExisting) {
    ed.replaceChildren(...nodes);
  } else {
    const firstExisting = (ed.childNodes && ed.childNodes[0]) || ed.firstChild || null;
    const lastDraftNode = nodes[nodes.length - 1];
    const lastDraftIsBlock = isElementLikeNode(lastDraftNode) && COMPOSER_BLOCK_TAGS.has(nodeTagName(lastDraftNode));
    const firstIsBlock = isElementLikeNode(firstExisting) && COMPOSER_BLOCK_TAGS.has(nodeTagName(firstExisting));
    const needSep = !draftText.endsWith("\n") && !existingText.startsWith("\n") && !firstIsBlock && !lastDraftIsBlock;
    if (typeof ed.insertBefore === "function") {
      for (const n of nodes) ed.insertBefore(n, firstExisting);
      if (needSep) ed.insertBefore(document.createTextNode("\n"), firstExisting);
    } else {
      const existingNodes = Array.from(ed.childNodes || []);
      ed.replaceChildren(...nodes, ...(needSep ? [document.createTextNode("\n")] : []), ...existingNodes);
    }
  }
  const finalText = extractComposerContent(ed).text || String(ed.textContent || "");
  ed.classList.toggle("is-empty", !finalText.replace(/\u200B/g, "").trim());
  mergeComposerMentions(ed, extraMentions);
  autosize();
}
async function sendText() {
  const cur = S.cur, input = $("msg-in");
  if (cur && cur.type === "group") convertTypedMentions(input, { finalize: true });
  const { text, entities, mentions: chipMentions } = extractComposerContent(input), styles = entitiesToZaloStyles(text, entities);
  if (S.pending.length) {
    if (!cur) return toast("Hãy mở một cuộc trò chuyện trước.");
    // Chú thích kèm tệp/ảnh có @: gửi thẻ thật (mentions tính trên chú thích đã trim, UTF-16) — thiếu thì điện thoại hiện chữ đen thường.
    const keep = S.mentions.slice(), saved = input.cloneNode(true);
    const cap = prepareMentionsForSend(text, cur && cur.type === "group" ? autoMentions(text, chipMentions.length ? chipMentions : keep) : [], true);
    const list = S.pending; S.pending = []; S.mentions = []; renderTray(); clearComposer(); autosize(); $("mentions").hidden = true;
    const res = await sendFiles(list, cap.text, cap.mentions, { skipComposerRestore: true });
    if (res && res.ok === 0 && res.failedCount > 0 && S.cur === cur && text.trim()) {
      restoreComposerDraft(input, saved, keep);
    }
    return;
  }
  if (!text.trim() || !cur) return;
  const reply = S.replyTo, keep = S.mentions.slice(), saved = input.cloneNode(true);
  const rawMents = cur.type === "group" ? autoMentions(text, chipMentions.length ? chipMentions : keep) : [];
  const willTrim = Boolean(reply || !styles);
  const { text: sendMsg, mentions: ments } = prepareMentionsForSend(text, rawMents, willTrim);
  clearComposer(); autosize(); S.mentions = []; $("mentions").hidden = true;
  const qm = $("quick-msgs"); if (qm) qm.hidden = true;
  const extra = Object.assign({}, ments.length ? { mentions: ments } : null, styles ? { styles } : null);
  const rawResult = {};
  const ok = reply ? await sendReply(sendMsg, reply, ments) : await sendRaw(sendMsg, Object.keys(extra).length ? extra : null, rawResult);
  if (!ok && S.cur === cur) {
    if (!reply && rawResult.partial) {
      if (rawResult.partial.remaining) {
        const rebased = rebasePartialComposerState(sendMsg, rawResult.partial.remaining, ments, entities);
        restoreComposerFromRebased(input, rebased.text, rebased.mentions, rebased.entities);
      } else {
        if (!input.textContent.trim()) S.mentions = [];
        else syncMentionsFromEditor(input);
        autosize();
      }
    } else {
      restoreComposerDraft(input, saved, keep);
    }
  }
}
function rebasePartialComposerState(sendMsg, remaining, mentions, entities) {
  const msg = String(sendMsg || "");
  const rem = String(remaining || "");
  if (!rem) return { text: "", mentions: [], entities: [] };
  const cut = msg.endsWith(rem) ? msg.length - rem.length : msg.lastIndexOf(rem);
  if (cut < 0 || !isUtf16Boundary(msg, cut) || !isUtf16Boundary(msg, cut + rem.length)) {
    return { text: rem, mentions: [], entities: [] };
  }
  const remEnd = cut + rem.length;
  const nextMentions = [];
  for (const m of mentions || []) {
    if (!m || !m.uid) continue;
    if (Number.isInteger(m.pos) && Number.isInteger(m.len)) {
      if (m.pos >= cut && m.pos + m.len <= remEnd) {
        const relPos = m.pos - cut;
        if (isUtf16Boundary(rem, relPos) && isUtf16Boundary(rem, relPos + m.len)) {
          nextMentions.push({ uid: String(m.uid), name: m.name, pos: relPos, len: m.len });
        }
      }
    } else if (m.name && rem.includes("@" + m.name)) {
      nextMentions.push({ uid: String(m.uid), name: m.name });
    }
  }
  const nextEntities = [];
  for (const e of entities || []) {
    if (!e || !Number.isInteger(e.offset) || !Number.isInteger(e.length) || e.length <= 0) continue;
    const start = Math.max(e.offset, cut);
    const end = Math.min(e.offset + e.length, remEnd);
    if (end <= start) continue;
    const relOffset = start - cut;
    const relLength = end - start;
    if (!isUtf16Boundary(rem, relOffset) || !isUtf16Boundary(rem, relOffset + relLength)) continue;
    const item = { type: e.type, offset: relOffset, length: relLength };
    if (e.value) item.value = e.value;
    nextEntities.push(item);
  }
  return { text: rem, mentions: nextMentions, entities: nextEntities };
}
function restoreComposerFromRebased(ed, text, mentions, entities) {
  if (!ed) return;
  const str = String(text || "");
  const validMentions = (mentions || [])
    .filter((m) => m && m.uid && Number.isInteger(m.pos) && Number.isInteger(m.len) && m.pos >= 0 && m.len > 0 && m.pos + m.len <= str.length)
    .sort((a, b) => a.pos - b.pos);
  const validEntities = (entities || [])
    .filter((e) => e && Number.isInteger(e.offset) && Number.isInteger(e.length) && e.length > 0 && e.offset >= 0 && e.offset + e.length <= str.length);
  const bounds = new Set([0, str.length]);
  for (const m of validMentions) { bounds.add(m.pos); bounds.add(m.pos + m.len); }
  const insideMention = (p) => validMentions.some((m) => p > m.pos && p < m.pos + m.len);
  for (const e of validEntities) {
    if (!insideMention(e.offset)) bounds.add(e.offset);
    if (!insideMention(e.offset + e.length)) bounds.add(e.offset + e.length);
  }
  const points = Array.from(bounds).sort((a, b) => a - b);
  const frag = document.createDocumentFragment();
  for (let i = 0; i < points.length - 1; i++) {
    const start = points[i], end = points[i + 1];
    if (end <= start) continue;
    const mention = validMentions.find((m) => m.pos === start && m.pos + m.len === end);
    let node = mention ? createMentionTag(mention.uid, mention.name) : document.createTextNode(str.slice(start, end));
    for (let j = validEntities.length - 1; j >= 0; j--) {
      const ent = validEntities[j];
      if (ent.offset > start || ent.offset + ent.length < end) continue;
      const tag = ent.type === "color" ? "font" : COMPOSER_FORMATS[ent.type];
      if (!tag) continue;
      const el = document.createElement(tag);
      if (tag === "font" && ent.value) {
        el.color = ent.value;
        el.setAttribute("color", ent.value);
      }
      el.appendChild(node);
      node = el;
    }
    frag.appendChild(node);
  }
  restoreComposerDraft(ed, frag, validMentions);
}
// ---- thao tác trên tin: trả lời, cảm xúc, thu hồi, sao chép (dùng dịch vụ có sẵn của app) ----
const msgRaw = (m) => (m && m.raw && typeof m.raw === "object") ? m.raw : {};
// Toàn bộ cảm xúc Ralo hỗ trợ (khớp bảng ở src/zalo/rich_text.rs REACTION_ICONS): key = tên gửi cho máy chủ, code = mã Ralo dùng khi nhận về.
const REACTIONS = [
  { key: "haha", code: ":>", emoji: "😆", label: "Haha" },
  { key: "like", code: "/-strong", emoji: "👍", label: "Thích" },
  { key: "heart", code: "/-heart", emoji: "❤️", label: "Yêu thích" },
  { key: "wow", code: ":o", emoji: "😮", label: "Ngạc nhiên" },
  { key: "cry", code: ":-((", emoji: "😭", label: "Buồn" },
  { key: "angry", code: ":-h", emoji: "😡", label: "Phẫn nộ" },
  { key: "kiss", code: ":-*", emoji: "😘", label: "Hôn" },
  { key: "tears_of_joy", code: ":')", emoji: "😂", label: "Cười ra nước mắt" },
  { key: "shit", code: "/-shit", emoji: "💩", label: "Phân" },
  { key: "rose", code: "/-rose", emoji: "🌹", label: "Hoa hồng" },
  { key: "broken_heart", code: "/-break", emoji: "💔", label: "Tan vỡ" },
  { key: "dislike", code: "/-weak", emoji: "👎", label: "Không thích" },
  { key: "love", code: ";xx", emoji: "😍", label: "Mê" },
  { key: "confused", code: ";-/", emoji: "😕", label: "Bối rối" },
  { key: "wink", code: ";-)", emoji: "😉", label: "Nháy mắt" },
  { key: "fade", code: "/-fade", emoji: "😶", label: "Lặng đi" },
  { key: "sun", code: "/-li", emoji: "☀️", label: "Mặt trời" },
  { key: "birthday", code: "/-bd", emoji: "🎂", label: "Sinh nhật" },
  { key: "bomb", code: "/-bome", emoji: "💣", label: "Bom" },
  { key: "ok", code: "/-ok", emoji: "👌", label: "OK" },
  { key: "peace", code: "/-v", emoji: "✌️", label: "Hòa bình" },
  { key: "thanks", code: "/-thanks", emoji: "🙇", label: "Cảm ơn" },
  { key: "punch", code: "/-punch", emoji: "👊", label: "Đấm" },
  { key: "share", code: "/-share", emoji: "🤝", label: "Chia sẻ" },
  { key: "pray", code: "_()_", emoji: "🙏", label: "Cầu nguyện" },
  { key: "no", code: "/-no", emoji: "🙅", label: "Không" },
  { key: "bad", code: "/-bad", emoji: "😤", label: "Tệ" },
  { key: "love_you", code: "/-loveu", emoji: "🤟", label: "Yêu bạn" },
  { key: "sad", code: "--b", emoji: "😞", label: "Buồn bã" },
  { key: "very_sad", code: ":((", emoji: "😢", label: "Rất buồn" },
  { key: "cool", code: "x-)", emoji: "😏", label: "Ngầu" },
  { key: "nerd", code: "8-)", emoji: "🤓", label: "Mọt sách" },
  { key: "big_smile", code: ";-d", emoji: "😄", label: "Cười tươi" },
  { key: "sunglasses", code: "b-)", emoji: "😎", label: "Kính râm" },
  { key: "neutral", code: ":--|", emoji: "😐", label: "Bình thường" },
  { key: "sad_face", code: "p-(", emoji: "😔", label: "Ủ rũ" },
  { key: "bye", code: ":-bye", emoji: "👋", label: "Tạm biệt" },
  { key: "sleepy", code: "|-)", emoji: "😴", label: "Buồn ngủ" },
  { key: "wipe", code: ":wipe", emoji: "😅", label: "Lau mồ hôi" },
  { key: "dig", code: ":-dig", emoji: "👃", label: "Ngoáy mũi" },
  { key: "anguish", code: "&-(", emoji: "😣", label: "Đau khổ" },
  { key: "handclap", code: ":handclap", emoji: "👏", label: "Vỗ tay" },
  { key: "angry_face", code: ">-|", emoji: "😠", label: "Giận" },
  { key: "f_chair", code: ":-f", emoji: "💺", label: "Ghế trước" },
  { key: "l_chair", code: ":-l", emoji: "💺", label: "Ghế trái" },
  { key: "r_chair", code: ":-r", emoji: "💺", label: "Ghế phải" },
  { key: "silent", code: ";-x", emoji: "🤐", label: "Im lặng" },
  { key: "surprise", code: ":-o", emoji: "😲", label: "Bất ngờ" },
  { key: "embarrassed", code: ";-s", emoji: "😳", label: "Ngượng" },
  { key: "afraid", code: ";-a", emoji: "😨", label: "Sợ" },
  { key: "sad2", code: ":-<", emoji: "😟", label: "Lo lắng" },
  { key: "big_laugh", code: ":))", emoji: "😁", label: "Cười lớn" },
  { key: "rich", code: "$-)", emoji: "🤑", label: "Giàu" },
  { key: "beer", code: "/-beer", emoji: "🍺", label: "Bia" },
];
const QUICK_KEYS = ["heart", "like", "haha", "wow", "cry", "angry"];
const MAIN_REACT_SVG = Object.assign(Object.create(null), {
  heart: "heart.svg", "/-heart": "heart.svg", "❤️": "heart.svg", "❤": "heart.svg",
  like: "like.svg", "/-strong": "like.svg", "👍": "like.svg",
  haha: "smile.svg", ":>": "smile.svg", "😆": "smile.svg",
  wow: "surprised.svg", ":o": "surprised.svg", "😮": "surprised.svg",
  cry: "cry.svg", ":-((" : "cry.svg", "😭": "cry.svg",
  angry: "rage.svg", ":-h": "rage.svg", "😡": "rage.svg",
});
const REACT_TILE_BY_CODE = Object.assign(Object.create(null), {
  ":>": "4-42", "/-strong": "34-43", "/-heart": "30-43", ":o": "9-43", ":-((" : "2-43", ":-h": "3-43",
  ":-*": "14-42", ":')": "3-42", "/-shit": "32-43", "/-rose": "25-43", "/-break": "31-43", "/-weak": "35-43",
  ";xx": "6-43", ";-/": "7-43", ";-)": "21-42", "/-fade": "26-43", "/-li": "33-43", "/-bd": "27-43",
  "/-bome": "28-43", "/-ok": "36-43", "/-v": "37-43", "/-thanks": "38-43", "/-punch": "39-43", "/-share": "40-43",
  "_()_": "41-43", "/-no": "1-44", "/-bad": "2-44", "/-loveu": "3-44", "--b": "13-43", ":((": "39-42",
  "x-)": "22-42", "8-)": "19-42", ";-d": "12-42", "b-)": "2-42", ":--|": "38-42", "p-(": "37-42",
  ":-bye": "6-42", "|-)": "19-43", ":wipe": "14-43", ":-dig": "33-42", "&-(": "15-43", ":handclap": "32-42",
  ">-|": "34-42", ":-f": "17-43", ":-l": "26-42", ":-r": "30-42", ";-x": "31-42", ":-o": "20-43",
  ";-s": "4-43", ";-a": "10-43", ":-<": "27-42", ":))": "5-42", "$-)": "7-42", "/-beer": "23-43",
});
const ownProp = (obj, k) => (k && Object.prototype.hasOwnProperty.call(obj, k)) ? obj[k] : "";
REACTIONS.forEach((r) => {
  const tile = ownProp(REACT_TILE_BY_CODE, r.code);
  if (tile) r.tile = tile;
});
function reactionIconUrl(info) {
  const o = info && typeof info === "object" ? info : { key: String(info || ""), code: String(info || ""), emoji: String(info || "") };
  const svgFile = ownProp(MAIN_REACT_SVG, o.key) || ownProp(MAIN_REACT_SVG, o.code) || ownProp(MAIN_REACT_SVG, o.emoji);
  if (svgFile) {
    const rxBase = (typeof window !== "undefined" && window.EmojiData && window.EmojiData.reactionBaseUrl) || "/ui/zalo-pc/reactions/";
    return rxBase + svgFile;
  }
  if (typeof window !== "undefined" && window.Emoji && typeof window.Emoji.reactionIconUrl === "function") {
    const u = window.Emoji.reactionIconUrl(o);
    if (u) return u;
  }
  const tile = o.tile || ownProp(REACT_TILE_BY_CODE, o.code);
  if (tile && /^\d+-\d+$/.test(tile)) {
    const parts = tile.split("-");
    const base = (typeof window !== "undefined" && window.EmojiData && window.EmojiData.baseUrl) || "/ui/zalo-pc/emoji-64/";
    return base + "row-" + parts[0] + "-column-" + parts[1] + ".png";
  }
  return "";
}
function reactionIconEl(info, cls) {
  const o = info && typeof info === "object" ? info : { emoji: String(info || "") };
  const url = reactionIconUrl(o);
  const alt = o.emoji || o.label || o.key || "";
  return h("span", { class: cls || "rx-e", "aria-hidden": "true", "data-key": o.key || "", "data-emoji": o.emoji || "" },
    url ? h("img", { class: "rx-img", src: url, alt, loading: "lazy", decoding: "async", draggable: "false" }) : alt);
}
const REACT_BY_KEY = Object.fromEntries(REACTIONS.map((r) => [r.key, r])), REACT_BY_CODE = Object.fromEntries(REACTIONS.map((r) => [r.code, r]));
const QUICK_REACTIONS = QUICK_KEYS.map((k) => [k, REACT_BY_KEY[k].emoji + " " + REACT_BY_KEY[k].label]);
function normalizeReaction(ic) {
  const s = String(ic == null ? "" : ic);
  if (Object.prototype.hasOwnProperty.call(REACT_BY_CODE, s)) return REACT_BY_CODE[s];
  if (Object.prototype.hasOwnProperty.call(REACT_BY_KEY, s)) return REACT_BY_KEY[s];
  const byEmoji = REACTIONS.find((r) => r.emoji === s);
  if (byEmoji) return byEmoji;
  return { key: s, code: s, emoji: s, label: s };
}
const myReactionKey = (m) => {
  const raw = reactionsForMsg(m)[String(S.uid || "")];
  const code = raw && typeof raw === "object" ? (Number(raw.count) > 0 ? raw.icon : "") : raw;
  if (!code) return "";
  if (Object.prototype.hasOwnProperty.call(REACT_BY_CODE, code)) return REACT_BY_CODE[code].key;
  if (Object.prototype.hasOwnProperty.call(REACT_BY_KEY, code)) return REACT_BY_KEY[code].key;
  const byEmoji = REACTIONS.find((r) => r.emoji === code);
  return byEmoji ? byEmoji.key : "";
};
function summarizeReactions(m) {
  const r = reactionsForMsg(m), me = String(S.uid || "");
  const groupMap = new Map(), items = [];
  let total = 0, myKey = "";
  for (const [rawUid, val] of Object.entries(r)) {
    let ic = "", cnt = 1;
    if (val && typeof val === "object") {
      ic = val.icon;
      cnt = Number(val.count);
      if (!ic || !(cnt > 0)) continue;
    } else {
      ic = val;
      if (!ic) continue;
    }
    const uid = String(rawUid), mine = Boolean(me && uid === me), info = normalizeReaction(ic);
    total += cnt;
    if (mine && !myKey) myKey = info.key;
    const prev = groupMap.get(info.key);
    if (prev) {
      prev.count += cnt;
      if (mine) prev.mine = true;
    } else {
      groupMap.set(info.key, { key: info.key, code: info.code, emoji: info.emoji, label: info.label, count: cnt, mine });
    }
    items.push({ uid, key: info.key, code: info.code, emoji: info.emoji, label: info.label, count: cnt, mine });
  }
  const quickRank = (k) => {
    const idx = QUICK_KEYS.indexOf(k);
    return idx === -1 ? QUICK_KEYS.length : idx;
  };
  const groups = [...groupMap.values()].map((g, idx) => ({ g, idx })).sort((a, b) => {
    if (b.g.count !== a.g.count) return b.g.count - a.g.count;
    const qa = quickRank(a.g.key), qb = quickRank(b.g.key);
    if (qa !== qb) return qa - qb;
    return a.idx - b.idx;
  }).map((x) => x.g);
  items.sort((a, b) => (a.mine === b.mine ? 0 : (a.mine ? -1 : 1)));
  return { total, groups, items, mine: Boolean(myKey), myKey };
}
function reactionBarFor(m, after) {
  if (typeof window !== "undefined" && window.Emoji && typeof window.Emoji.reactionBar === "function") {
    return window.Emoji.reactionBar({
      quick: QUICK_KEYS.map((k) => REACT_BY_KEY[k]),
      all: REACTIONS,
      mine: myReactionKey(m),
      moreIcon: "plus",
      onPick: (key) => { if (after) after(); reactTo(m, key); },
      onRemove: () => { if (after) after(); removeReaction(m); },
    });
  }
  const mine = myReactionKey(m);
  const allBox = h("div", { class: "rx-all", hidden: true },
    REACTIONS.map((r) => h("button", {
      type: "button",
      class: "rx-b" + (mine === r.key ? " mine" : ""),
      "data-key": r.key,
      title: r.label,
      "aria-label": r.label,
      onclick: () => { if (after) after(); reactTo(m, r.key); },
    }, reactionIconEl(r))));
  const moreBtn = h("button", {
    type: "button",
    class: "rx-more",
    title: "Xem thêm cảm xúc",
    "aria-label": "Xem thêm cảm xúc",
    "aria-expanded": "false",
    onclick: (e) => {
      if (e && e.stopPropagation) e.stopPropagation();
      const open = allBox.hidden;
      allBox.hidden = !open;
      moreBtn.setAttribute("aria-expanded", String(open));
    },
  }, typeof svg === "function" ? svg("plus") : "+");
  const removeBtn = mine ? h("button", {
    type: "button",
    class: "rx-remove",
    title: "Gỡ cảm xúc của tôi",
    "aria-label": "Gỡ cảm xúc của tôi",
    onclick: () => { if (after) after(); removeReaction(m); },
  }, typeof svg === "function" ? svg("heart_off") : "✕") : null;
  const row = h("div", { class: "rx-row" },
    QUICK_KEYS.map((k) => REACT_BY_KEY[k]).filter(Boolean).map((r) => h("button", {
      type: "button",
      class: "rx-b" + (mine === r.key ? " mine" : ""),
      "data-key": r.key,
      title: r.label,
      "aria-label": r.label,
      onclick: () => { if (after) after(); reactTo(m, r.key); },
    }, reactionIconEl(r))),
    moreBtn,
    removeBtn);
  return h("div", { class: "rx" }, row, allBox);
}
const canReply = (m) => !!(m && m.id && m.kind !== "system" && msgRaw(m).cliMsgId && (msgRaw(m).uidFrom || m.sender_id));
const isGifMsg = (m) => Boolean(m && ((m.raw && m.raw.msgType === "chat.gif") || (isImageMsg(m) && /\.gif(\?|$)/i.test(m.file_name || m.file_url || ""))));
const msgPreview = (m) => !m ? "" : (m.kind || "text") === "text" ? String(m.text || "") : isStickerMsg(m) ? "[Sticker]" : isVideoMsg(m) ? "[Video]" + (m.file_name ? " " + m.file_name : "") : isGifMsg(m) ? "[GIF]" : isImageMsg(m) ? "[Hình ảnh]" + (m.file_name ? " " + m.file_name : "") : m.kind === "voice" ? "[Tin nhắn thoại]" : "[Tệp]" + (m.file_name ? " " + m.file_name : "");
const canReact = (m) => !!(m && m.kind !== "system" && msgRaw(m).msgId && msgRaw(m).cliMsgId);
const canUndo = (m) => !!(m && m._out && m.kind !== "system" && msgRaw(m).msgId && msgRaw(m).cliMsgId);
const threadBody = () => ({ thread_id: String(S.cur.id), type: typeParam() });
function msgThumbSrc(m) {
  if (!m) return "";
  if (isStickerMsg(m)) {
    const meta = stickerMeta(m);
    const cached = meta && meta.id && S.stickerUrls ? S.stickerUrls.get(meta.id) : null;
    for (const u of [cached && cached.staticUrl, cached && cached.webpUrl, cached && cached.url, meta && meta.staticUrl, meta && meta.webpUrl, meta && meta.url]) {
      const s = safeUrl(u);
      if (s && !looksLikeSpriteUrl(s)) return s;
    }
    return "";
  }
  if (isImageMsg(m) || isGifMsg(m)) {
    const loc = safeUrl(localSrc(m));
    if (loc) return loc;
    const rawThumb = m.thumb_url || (m.raw && m.raw.content && m.raw.content.thumb) || "";
    if (msgHasThread(m) && m._id) {
      if (safeUrl(rawThumb)) return safeUrl(viewUrl(m, true));
      if (safeUrl(m.file_url)) return safeUrl(viewUrl(m));
    }
    return safeUrl(rawThumb || m.file_url || (m.raw && m.raw.content && m.raw.content.href) || "");
  }
  if (isVideoMsg(m)) {
    const rawThumb = m.thumb_url || (m.raw && m.raw.content && m.raw.content.thumb) || "";
    if (safeUrl(rawThumb)) return (msgHasThread(m) && m._id) ? safeUrl(viewUrl(m, true)) : safeUrl(rawThumb);
    return "";
  }
  return "";
}
function findQuotedMsg(q) {
  const keys = [q && q.global_msg_id, q && q.client_id].filter(Boolean).map(String);
  if (!keys.length) return null;
  return S.msgs.find((m) => {
    const r = msgRaw(m);
    return keys.includes(String(m._id)) || keys.includes(String(m.global_msg_id)) || keys.includes(String(m.client_id)) || keys.includes(String(r.msgId || "")) || keys.includes(String(r.cliMsgId || ""));
  }) || null;
}
function quoteThumbSrc(q, target) {
  if (target) { const t = msgThumbSrc(target); if (t) return t; }
  if (q && q.thumb) { const d = safeUrl(q.thumb); if (d && !looksLikeSpriteUrl(d)) return d; }
  if (q && q.sticker_id && S.stickerUrls) {
    const st = S.stickerUrls.get(String(q.sticker_id));
    if (st) {
      for (const u of [st.staticUrl, st.webpUrl, st.url]) {
        const s = safeUrl(u);
        if (s && !looksLikeSpriteUrl(s)) return s;
      }
    }
  }
  return "";
}
function quoteMsgTypeOf(m) {
  const raw = msgRaw(m);
  if (raw.msgType && typeof raw.msgType === "string") return raw.msgType;
  if (isStickerMsg(m)) return "chat.sticker";
  if (isVideoMsg(m)) return "chat.video.msg";
  if (isGifMsg(m)) return "chat.gif";
  if (isImageMsg(m)) return "chat.photo";
  if (m && m.kind === "voice") return "chat.voice";
  if (m && (m.kind === "file" || m.file_url || m.file_name)) return "share.file";
  return "webchat";
}
function quoteContentOf(m, msgType) {
  const raw = msgRaw(m);
  if (msgType === "webchat") {
    if (typeof raw.content === "string") return raw.content;
    if (raw.content && typeof raw.content === "object" && typeof raw.content.msg === "string") return raw.content.msg;
    return String((m && m.text) || "");
  }
  let c = raw.content;
  if (typeof c === "string" && c.trim().startsWith("{")) {
    try { c = JSON.parse(c); } catch (e) { /* giữ chuỗi gốc nếu không phải JSON */ }
  }
  if (c && typeof c === "object") {
    const needHref = !c.href && m && m.file_url;
    const needThumb = !c.thumb && m && m.thumb_url;
    if (needHref || needThumb) {
      return Object.assign({}, c, needHref ? { href: m.file_url } : null, needThumb ? { thumb: m.thumb_url } : null);
    }
    return c;
  }
  if (m && (m.file_url || m.thumb_url || m.file_name)) {
    return Object.assign({ title: m.file_name || "", description: "" }, m.file_url ? { href: m.file_url } : null, m.thumb_url ? { thumb: m.thumb_url } : null);
  }
  return typeof c === "string" ? c : "";
}
// Trả lời tin của NGƯỜI KHÁC trong nhóm: tự gắn «@Tên » vào đầu ô soạn như app điện thoại (chủ máy 28/11); 1-1 và tin của chính mình thì không.
function replyAutoTag(m) {
  if (!m || m._out || !S.cur || S.cur.type !== "group") return;
  const uid = String(m.sender_id || (m.raw && m.raw.uidFrom) || ""), name = String(m.sender_name || "").trim();
  if (!uid || !name || uid === String(S.uid || "")) return;
  const ed = $("msg-in"); if (!ed) return;
  const tag = "@" + name;
  const first = ed.firstChild || null;
  const firstIsSameChip = Boolean(first && first.nodeType === 1 && first.getAttribute && first.getAttribute("data-uid") === uid);
  if (!firstIsSameChip && !(ed.textContent || "").startsWith(tag)) {
    let chip = null;
    if (typeof createMentionTag === "function") {
      chip = createMentionTag(uid, name);
    } else if (typeof document.createElement === "function") {
      chip = document.createElement("span");
      chip.className = "mention-tag";
      chip.setAttribute("contenteditable", "false");
      chip.setAttribute("data-uid", uid);
      chip.setAttribute("data-mention-name", name.replace(/^@+/, ""));
      chip.textContent = tag;
    } else {
      chip = document.createTextNode(tag);
    }
    const space = document.createTextNode(" ");
    ed.insertBefore(chip, first);
    ed.insertBefore(space, first);
    ed.classList.remove("is-empty");
    try {
      const r = document.createRange(), sel = window.getSelection();
      if (!first) { r.setStart(space, 1); r.collapse(true); }
      else { r.selectNodeContents(ed); r.collapse(false); }
      sel.removeAllRanges(); sel.addRange(r);
    } catch (e) { /* môi trường không có Selection */ }
  } else {
    try { const r = document.createRange(); r.selectNodeContents(ed); r.collapse(false); const sel = window.getSelection(); sel.removeAllRanges(); sel.addRange(r); } catch (e) { /* môi trường không có Selection */ }
  }
  if (!S.mentions.some((x) => x.uid === uid)) S.mentions.push({ uid, name });
  if (typeof autosize === "function") autosize();
}
function setReply(m) {
  S.replyTo = m || null; const bar = $("reply-bar"); if (!bar) return;
  if (!m) { bar.hidden = true; bar.replaceChildren(); return; }
  const who = m._out ? "chính mình" : (m.sender_name || (S.cur && S.cur.type === "user" ? S.cur.name : "") || "");
  const thumb = msgThumbSrc(m);
  const thumbEl = thumb ? h("img", { class: "rb-thumb", src: thumb, alt: "", onerror: (e) => { if (e && e.currentTarget && e.currentTarget.remove) e.currentTarget.remove(); } }) : null;
  put(bar, h("div", { class: "rb-main" }, thumbEl, h("div", { class: "rb-body" }, h("div", { class: "rb-t" }, "Trả lời" + (who ? " " + who : "")), h("div", { class: "rb-x" }, msgPreview(m).slice(0, 120)))),
    h("button", { class: "icon-btn", type: "button", "aria-label": "Bỏ trả lời", onclick: () => setReply(null) }, "✕"));
  bar.hidden = false; $("msg-in").focus();
  replyAutoTag(m);
}
async function sendReply(text, m, mentions) {
  const cur = S.cur; if (!cur) return false;
  const tb = { thread_id: String(cur.id), type: cur.type === "group" ? "group" : "user" };
  const raw = msgRaw(m);
  const qmsgMsgType = quoteMsgTypeOf(m);
  const qmsgContent = quoteContentOf(m, qmsgMsgType);
  const body = Object.assign({}, tb, {
    text,
    msg_id: String(m.id || raw.msgId || ""),
    qmsg_owner: String(raw.uidFrom || m.sender_id),
    qmsg_cli_id: String(raw.cliMsgId),
    qmsg_ts: Number(raw.ts || 0) || 0,
    qmsg_msg_type: qmsgMsgType,
    qmsg_content: qmsgContent,
  }, (typeof qmsgContent === "string" && raw.propertyExt && typeof raw.propertyExt === "object") ? { qmsg_property_ext: raw.propertyExt } : null, mentions && mentions.length ? { mentions } : null);
  let r;
  try { r = await api("/api/svc/quote_message", "POST", body); } catch (e) { r = sendNetworkError(e); }
  if (!r || r.error) { const errText = (r && r.error) || NETWORK_ERR_MSG; if (S.cur === cur) setNotice("Lỗi trả lời: " + errText, true); toast("Lỗi trả lời: " + errText, 5000); return false; }
  if (S.cur === cur) { setReply(null); setNotice(""); await loadHistory(); }
  return true;
}
async function reactTo(m, icon) {
  const cur = S.cur, tt = cur ? (cur.type === "group" ? "group" : "user") : typeParam();
  const raw = msgRaw(m), r = await api("/api/svc/add_reaction", "POST", Object.assign(threadBody(), { icon, msg_id: String(raw.msgId || m.id || ""), cli_msg_id: String(raw.cliMsgId || "") }));
  if (!r.error) {
    if (cur && S.cur === cur) {
      if (typeof applyReactionEvent === "function") {
        applyReactionEvent({
          thread_type: tt,
          thread_id: String(cur.id),
          message_id: reactKey(m),
          cli_msg_id: String(raw.cliMsgId || ""),
          sender_id: String(S.uid || ""),
          icon: (REACT_BY_KEY[icon] && REACT_BY_KEY[icon].code) || icon,
        });
      }
      refreshReactionSheet();
      if (typeof loadReactions === "function") loadReactions();
    }
  }
  toast(r.error ? "Lỗi thả cảm xúc: " + r.error : "Đã thả cảm xúc", r.error ? 5000 : 2000);
}
async function removeReaction(m) {
  if (!S.cur || !canReact(m)) return;
  const cur = S.cur, tt = cur.type === "group" ? "group" : "user";
  const raw = msgRaw(m), r = await api("/api/svc/add_reaction", "POST", Object.assign(threadBody(), { icon: "none", r_type: -1, r_icon: "", msg_id: String(raw.msgId || m.id || ""), cli_msg_id: String(raw.cliMsgId || "") }));
  if (!r.error) {
    if (cur && S.cur === cur) {
      if (typeof applyReactionEvent === "function") {
        applyReactionEvent({
          thread_type: tt,
          thread_id: String(cur.id),
          message_id: reactKey(m),
          cli_msg_id: String(raw.cliMsgId || ""),
          sender_id: String(S.uid || ""),
          icon: "",
        });
      }
      refreshReactionSheet();
      if (typeof loadReactions === "function") loadReactions();
    }
  }
  toast(r.error ? "Lỗi gỡ cảm xúc: " + r.error : "Đã gỡ cảm xúc", r.error ? 5000 : 2000);
}
async function undoMsg(m) {
  const cur = S.cur; if (!cur) return;
  const tb = { thread_id: String(cur.id), type: cur.type === "group" ? "group" : "user" };
  if (!(await uiConfirm("Thu hồi tin này? Người nhận sẽ thấy tin đã bị thu hồi."))) return;
  const raw = msgRaw(m), r = await api("/api/svc/undo_message", "POST", Object.assign({}, tb, { msg_id: String(raw.msgId), cli_msg_id: String(raw.cliMsgId) }));
  if (r.error) return toast("Lỗi thu hồi: " + r.error, 5000);
  addCapped(S.recalled, m._id, CAP_MSG_FLAGS); if (S.cur === cur) { if (typeof syncMsgsIncremental === "function") syncMsgsIncremental(); else renderMsgs(); } toast("Đã thu hồi tin nhắn");
}
// ---- thu hồi nhiều tin đã chọn (P1-6, theo B1: chỉ UI, gọi undo_multi_message hiện có;
// đường gọi /api/group/undomulti và /api/message/undomulti KHÔNG đổi khi chưa có bằng chứng sống) ----
async function undoMulti(list) {
  const cur = S.cur; if (!cur) return;
  const items = list.filter((m) => canUndo(m));
  if (!items.length) return toast("Không có tin nào thu hồi được.", 3500);
  if (!(await uiConfirm("Thu hồi " + items.length + " tin đã chọn? Người nhận sẽ thấy tin đã bị thu hồi."))) return;
  const msgs = items.map((m) => { const raw = msgRaw(m); return { msg_id: String(raw.msgId), cli_msg_id: String(raw.cliMsgId) }; });
  const r = await api("/api/svc/undo_multi_message", "POST", Object.assign({}, threadBody(), { msgs }));
  if (r.error) return toast("Lỗi thu hồi: " + r.error, 5000);
  for (const m of items) addCapped(S.recalled, m._id, CAP_MSG_FLAGS);
  exitSelect();
  toast("Đã thu hồi " + items.length + " tin nhắn");
}
// ---- cảm xúc hiện dưới tin, menu chuột phải / «⋯», chuyển tiếp, lưu về máy, chọn nhiều, xóa phía tôi (như Ralo PC) ----
const REACT_EMOJI = new Proxy({}, {
  get: (_, code) => {
    if (typeof code !== "string") return undefined;
    const hit = Object.prototype.hasOwnProperty.call(REACT_BY_CODE, code)
      ? REACT_BY_CODE[code]
      : (Object.prototype.hasOwnProperty.call(REACT_BY_KEY, code) ? REACT_BY_KEY[code] : null);
    return hit ? hit.emoji : undefined;
  },
});      // mã Ralo / tên khoá → emoji (đủ 54 loại)
function reactKeys(m) {
  if (!m) return [];
  const raw = msgRaw(m), out = [], seen = new Set();
  for (const v of [raw.msgId, raw.globalMsgId, m.global_msg_id, m.id, raw.cliMsgId, m.client_id]) {
    const k = v == null ? "" : String(v);
    if (!k || k === "0" || seen.has(k)) continue;
    seen.add(k);
    out.push(k);
  }
  return out;
}
const reactKey = (m) => reactKeys(m)[0] || String(msgRaw(m).msgId || msgRaw(m).globalMsgId || (m && m.global_msg_id) || (m && m.id) || msgRaw(m).cliMsgId || (m && m.client_id) || "");
function reactionsForMsg(m) {
  const out = {}, reacts = (S.reacts && typeof S.reacts === "object") ? S.reacts : {};
  for (const k of reactKeys(m)) {
    const r = reacts[k];
    if (!r || typeof r !== "object") continue;
    for (const [uid, ic] of Object.entries(r)) {
      if (ic && !out[uid]) out[uid] = ic;
    }
  }
  return out;
}
function reactChips(m) {
  const summary = summarizeReactions(m);
  if (!summary.total) return null;
  const pill = h("button", {
    type: "button",
    class: "rpill" + (summary.mine ? " mine" : ""),
    "data-pop": "1",
    "data-total": String(summary.total),
    "aria-label": "Xem " + summary.total + " cảm xúc",
    title: summary.total + " cảm xúc",
    onclick: (e) => {
      if (e && e.stopPropagation) e.stopPropagation();
      if (S.sel) return;
      openReactionSheet(m, e && e.currentTarget);
    },
  },
    h("span", { class: "rpill-icons" }, summary.groups.slice(0, 3).map((g) => reactionIconEl(g))),
    summary.total > 1 ? h("b", { class: "rpill-n" }, String(summary.total)) : null
  );
  const quickBtn = canReact(m) ? h("button", {
    type: "button",
    class: "rquick",
    "data-pop": "1",
    "aria-label": "Thả cảm xúc",
    title: "Thả cảm xúc",
    onclick: (e) => {
      if (e && e.stopPropagation) e.stopPropagation();
      const r = e.currentTarget.getBoundingClientRect();
      const hidePop = () => { if (typeof closePop === "function") closePop(); else el.remove(); };
      if (typeof closePop === "function") closePop();
      const el = h("div", { class: "pop rxpop", role: "menu" }, reactionBarFor(m, hidePop));
      document.body.append(el);
      if (typeof popEl !== "undefined") popEl = el;
      el.style.left = Math.max(8, Math.min(r.left, window.innerWidth - el.offsetWidth - 8)) + "px";
      el.style.top = Math.max(8, r.top - el.offsetHeight - 6) + "px";
    },
  }, typeof svg === "function" ? svg("heart") : "♡") : null;
  return h("div", { class: "rchips" }, pill, quickBtn);
}
let rxSheetState = null;
function closeReactionSheet() {
  if (!rxSheetState) return;
  if (rxSheetState.onKey && typeof document !== "undefined" && document.removeEventListener) {
    document.removeEventListener("keydown", rxSheetState.onKey);
  }
  if (rxSheetState.bg && typeof rxSheetState.bg.remove === "function") rxSheetState.bg.remove();
  rxSheetState = null;
}
function rxPerson(uid) {
  const id = String(uid || "");
  if (typeof personOf === "function") return personOf({ id }, S.cur);
  const cached = S.people && typeof S.people.get === "function" ? S.people.get(id) : null;
  if (cached && typeof cached === "object") return Object.assign({ id, name: "", avatar: "" }, cached);
  return { id, name: id === String(S.uid || "") ? "Bạn" : "", avatar: "" };
}
function rxName(p) {
  const id = String((p && p.id) || "");
  const me = String(S.uid || "");
  const rawName = String((p && p.name) || "").trim();
  const real = typeof isRealName === "function" ? isRealName(rawName, id) : Boolean(rawName && rawName !== id);
  if (me && id === me) return real ? rawName + " (Bạn)" : "Bạn";
  if (typeof displayName === "function") {
    return displayName(p, { type: "user", id, inGroup: Boolean(S.cur && S.cur.type === "group"), groupRow: S.cur });
  }
  return real ? rawName : (S.cur && S.cur.type === "group" ? "Thành viên nhóm" : "Người dùng Ralo");
}
function rxAvatar(p) {
  if (typeof avatar === "function") return avatar(p, "sm");
  return h("span", { class: "av sm" }, (p && p.name ? p.name : "?").slice(0, 1));
}
function renderReactionSheetBody() {
  if (!rxSheetState) return;
  const msg = (Array.isArray(S.msgs) ? S.msgs.find((x) => reactKey(x) === rxSheetState.msgKey) : null) || rxSheetState.msg;
  rxSheetState.msg = msg;
  const summary = summarizeReactions(msg);
  if (!summary.total) { closeReactionSheet(); return; }
  if (rxSheetState.filter !== "all" && !summary.groups.some((g) => g.key === rxSheetState.filter)) {
    rxSheetState.filter = "all";
  }
  const filter = rxSheetState.filter;
  const people = summary.items.map((it) => ({ it, p: rxPerson(it.uid) }));
  if (typeof queueProfiles === "function") {
    const missing = people.map((x) => x.p).filter((p) => p && p.id && (!p.name || !p.avatar));
    if (missing.length) queueProfiles(missing);
  }
  const handle = h("div", { class: "rxsheet-handle", "aria-hidden": "true" });
  const head = canReact(msg) ? h("div", { class: "rxsheet-head" }, reactionBarFor(msg, null)) : null;
  const tabs = h("div", { class: "rxsheet-tabs", role: "tablist", "aria-label": "Lọc cảm xúc" },
    h("button", {
      type: "button",
      class: "rxtab" + (filter === "all" ? " on" : ""),
      role: "tab",
      "aria-selected": String(filter === "all"),
      "data-filter": "all",
      onclick: () => { if (!rxSheetState) return; rxSheetState.filter = "all"; renderReactionSheetBody(); },
    }, "Tất cả " + summary.total),
    summary.groups.map((g) => h("button", {
      type: "button",
      class: "rxtab" + (filter === g.key ? " on" : ""),
      role: "tab",
      "aria-selected": String(filter === g.key),
      "data-filter": g.key,
      onclick: () => { if (!rxSheetState) return; rxSheetState.filter = g.key; renderReactionSheetBody(); },
    }, reactionIconEl(g), h("span", { class: "rxtab-n" }, String(g.count))))
  );
  const rows = people.filter((x) => filter === "all" || x.it.key === filter).map(({ it, p }) =>
    h("div", { class: "rxrow" + (it.mine ? " mine" : ""), role: "listitem", "data-uid": it.uid, "data-key": it.key },
      rxAvatar(p),
      h("div", { class: "rxrow-info" }, h("span", { class: "rxrow-name" }, rxName(p))),
      h("div", { class: "rxrow-right" },
        (it.mine && canReact(msg)) ? h("button", { type: "button", class: "rxrow-rm", onclick: () => removeReaction(msg) }, "Gỡ") : null,
        h("span", { class: "rxrow-react" }, reactionIconEl(it), h("b", { class: "rxrow-cnt" }, String(it.count)))
      )
    )
  );
  const list = h("div", { class: "rxsheet-list", role: "list" }, rows);
  rxSheetState.sheet.replaceChildren(...[handle, head, tabs, list].filter(Boolean));
}
function openReactionSheet(m) {
  if (typeof closePop === "function") closePop();
  closeReactionSheet();
  const sheet = h("div", { class: "rxsheet" });
  const bg = h("div", {
    class: "rxsheet-bg",
    id: "rx-sheet",
    role: "dialog",
    "aria-modal": "true",
    "aria-label": "Cảm xúc tin nhắn",
    onclick: (e) => { if (e && e.target === bg) closeReactionSheet(); },
  }, sheet);
  const onKey = (e) => { if (e && e.key === "Escape") closeReactionSheet(); };
  document.addEventListener("keydown", onKey);
  rxSheetState = { msg: m, msgKey: reactKey(m), filter: "all", bg, sheet, onKey };
  document.body.append(bg);
  renderReactionSheetBody();
}
function refreshReactionSheet() {
  if (rxSheetState) renderReactionSheetBody();
}
async function loadReactions() {
  if (!S.cur) return; const cur = S.cur;
  try {
    const d = await api("/api/reaction/list?thread_type=" + typeParam() + "&thread_id=" + encodeURIComponent(cur.id));
    if (S.cur !== cur || d.error) return;
    const nextReacts = d.reactions || {};
    const now = JSON.stringify(nextReacts);
    if (now !== S._reactsJson) {
      const prevReacts = (S.reacts && typeof S.reacts === "object") ? S.reacts : {};
      const changedKeys = new Set();
      for (const k of new Set([...Object.keys(prevReacts), ...Object.keys(nextReacts)])) {
        if (JSON.stringify(prevReacts[k] || null) !== JSON.stringify(nextReacts[k] || null)) changedKeys.add(k);
      }
      S._reactsJson = now; S.reacts = nextReacts;
      if (typeof patchMsgReactions === "function") patchMsgReactions(changedKeys);
      else renderMsgs();
      refreshReactionSheet();
    }
  } catch (e) { /* lần sau */ }
}
setInterval(noOverlap(() => { if (S.cur && !document.hidden) return loadReactions(); }), 4000);
async function saveToDevice(m) {
  const frec = fileRecOf(m);
  let downloaded = !!(frec && frec.status === "downloaded"), savedName = "";
  // Tệp thường chưa có trên máy chủ: /api/file/view không phục vụ (415), địa chỉ gốc Zalo khác nguồn (download bị bỏ qua, macOS fetch bị CORS)
  // ⇒ nhờ Ralo tải về trước (redownload chờ tới khi xong) rồi lưu từ /api/file/download — chạy như nhau trên web, add-on và macOS.
  if (!downloaded && !viewableMsg(m) && m && m._id && msgHasThread(m) && safeUrl(m.file_url)) {
    toast("Đang lấy tệp…", 2000);
    const r = await api("/api/file/redownload", "POST", { thread_type: m._tt || typeParam(), thread_id: m._tid || (S.cur && S.cur.id) || "", msg_id: m._id });
    if (!r || r.error) return toast(r && r.status === 503 ? MEDIA_PROCESSING_MSG : (r && r.status === 504 ? MEDIA_SLOW_MSG : ("Không lấy được tệp: " + ((r && r.error) || "lỗi"))), 4000);
    downloaded = true; savedName = r.file_name || "";
    if (typeof loadFiles === "function") loadFiles();
  }
  const src = safeUrl((downloaded ? downloadUrl(m) : "") || mediaSrc(m) || (!m._out && m.file_url) || "");
  if (!src) return toast("Tệp chưa có trên máy chủ để lưu.", 3000);
  const fname = savedName || (frec && frec.file_name) || m.file_name || "tep";
  const trigger = (href, blank) => {
    const props = { href, download: fname };
    if (blank) { props.target = "_blank"; props.rel = "noopener"; }
    const a = h("a", props); document.body.append(a); a.click(); a.remove();
  };
  if (isMacDesktop() && !downloaded && !src.startsWith("blob:")) {
    try {
      const r = await fetch(src);
      if (!r.ok) return toast(r.status === 503 ? MEDIA_PROCESSING_MSG : (r.status === 504 ? MEDIA_SLOW_MSG : ("Không tải được tệp (HTTP " + r.status + ").")), 4000);
      const bUrl = URL.createObjectURL(await r.blob());
      trigger(bUrl, false);
      setTimeout(() => URL.revokeObjectURL(bUrl), 10000);
    } catch (e) { toast("Không tải được tệp: " + ((e && e.message) || e), 4000); }
    return;
  }
  trigger(src, !src.startsWith("/") && !isMacDesktop());
}
async function deleteMine(list) {
  const cur = S.cur; if (!cur) return;
  const tb = { thread_id: String(cur.id), type: cur.type === "group" ? "group" : "user" };
  const items = list.filter((m) => msgRaw(m).msgId && msgRaw(m).cliMsgId);
  if (!items.length) return toast("Tin này chưa có mã để xóa phía mình.", 3500);
  if (!(await uiConfirm("Xóa " + items.length + " tin chỉ ở phía bạn? Người kia vẫn còn thấy."))) return;
  let ok = 0, err = "";
  for (const m of items) {
    const raw = msgRaw(m), r = await api("/api/svc/delete_message", "POST", Object.assign({}, tb, { msg_id: String(raw.msgId), cli_msg_id: String(raw.cliMsgId), owner_id: String(raw.uidFrom || m.sender_id || ""), only_me: true }));
    if (r.error) err = r.error; else { ok++; addCapped(S.deleted, m._id, CAP_MSG_FLAGS); }
  }
  if (S.cur === cur) { if (typeof syncMsgsIncremental === "function") syncMsgsIncremental(); else renderMsgs(); }
  toast(ok ? "Đã xóa " + ok + " tin ở phía bạn" + (err ? " (một số lỗi: " + err + ")" : "") : "Lỗi xóa: " + err, ok ? 2500 : 5000);
}
function msgMenuItems(m) {
  const it = [];
  if (canReply(m)) it.push({ label: "Trả lời", icon: "reply", run: () => setReply(m) });
  it.push({ label: "Chuyển tiếp", icon: "share", run: () => openForward([m]) });
  const openUrl = safeUrl(mediaSrc(m) || m.file_url);
  if ((m.kind || "text") !== "text" && (mediaSrc(m) || (!m._out && safeUrl(m.file_url)))) {
    it.push({ label: "Lưu về máy", icon: "file", run: () => saveToDevice(m) });
    if (openUrl) {
      if (isMacDesktop()) {
        if (isImageMsg(m)) it.push({ label: "Mở trong tab mới", icon: "file", run: () => openPhotoFromClick(null, m) });
        else if (/^https?:\/\//i.test(openUrl) && !/^https?:\/\/127\.0\.0\.1(?::|\/|$)/i.test(openUrl)) {
          it.push({ label: "Mở trong tab mới", icon: "file", run: () => window.open(openUrl, "_blank", "noopener,noreferrer") });
        }
      } else {
        it.push({ label: "Mở trong tab mới", icon: "file", run: () => window.open(openUrl, "_blank", "noopener,noreferrer") });
      }
    }
  }
  const frec = fileRecOf(m);
  if ((m.kind || "text") !== "text" && frec && frec.status === "failed") it.push({ label: "Tải lại", icon: "file", run: () => redownload(m) });
  if ((m.kind || "text") === "text" && m.text) it.push({ label: "Chép", icon: "copy", run: () => copyText(m.text, "tin nhắn") });
  it.push({ label: "Chọn nhiều tin", icon: "check", run: () => enterSelect(m) });
  const msgSvcOk = (act) => {
    if (SVC_KNOWN_DEAD_404.has(act)) return false;
    const s = S.catalog && S.catalog.byAction && S.catalog.byAction.get(act);
    return !s || isChatSvcAvailable(s);
  };
  if (!S.catalog && typeof ensureCatalog === "function") ensureCatalog().catch(() => {});
  const raw = msgRaw(m);
  const pinAct = (S.cur && S.cur.type === "group") ? "pin_board_topic" : "pin_friend_message";
  if ((raw.msgId || m._id) && msgSvcOk(pinAct)) {
    it.push({ label: "Ghim tin nhắn", icon: "pin", svcAction: pinAct, run: () => openChatSvcPanel({ mode: "message", action: pinAct, msg: m }) });
  }
  if ((m.kind || "text") === "text" && m.text && msgSvcOk("translate_message")) {
    it.push({ label: "Dịch tin nhắn", icon: "globe", svcAction: "translate_message", run: () => openChatSvcPanel({ mode: "message", action: "translate_message", msg: m }) });
  }
  if (typeof findCloudRow === "function" && findCloudRow() && !(S.cur && isCloudRow(S.cur))) {
    it.push({ label: "Lưu Cloud của tôi", icon: "cloud_folder", svcAction: "save_cloud", run: () => saveMsgToCloud(m) });
  }
  it.push({ label: "Dịch vụ cho tin này…", icon: "grid", svcAction: "msg_services", run: () => openChatSvcPanel({ mode: "message", msg: m }) });
  if (typeof window !== "undefined" && window.RaloAiChat && typeof window.RaloAiChat.msgMenuItems === "function") {
    const aiItems = window.RaloAiChat.msgMenuItems({ h, svg, api, toast, S, openSettings, fillDraft: fillComposerDraft, closePop }, m);
    if (Array.isArray(aiItems) && aiItems.length) {
      it.push("-");
      for (const aiIt of aiItems) it.push(aiIt);
    }
  }
  it.push("-");
  if (raw.msgId && raw.cliMsgId) it.push({ label: "Xóa", sub: "Chỉ ở phía bạn", icon: "trash", red: true, run: () => deleteMine([m]) });
  if (canUndo(m)) it.push({ label: "Thu hồi", sub: "Người nhận thấy tin đã thu hồi", icon: "trash", red: true, run: () => undoMsg(m) });
  return it;
}
function openMsgMenu(m, x, y) {
  closePop();
  // Bố cục như Telegram: viên thuốc cảm xúc NỔI tách riêng phía trên, rồi thẻ menu bo tròn nền mờ có biểu tượng, chữ lớn, dòng phụ.
  const bar = canReact(m) ? h("div", { class: "rxpill" }, reactionBarFor(m, closePop)) : null;
  const menu = h("div", { class: "pop msgmenu tg", role: "menu" }, msgMenuItems(m).map((it) => it === "-" ? h("hr") :
    h("button", { type: "button", role: "menuitem", class: it.red ? "red" : "", onclick: () => { closePop(); it.run(); } }, it.icon ? svg(it.icon) : null,
      it.sub ? h("span", { class: "mi-t" }, it.label, h("small", {}, it.sub)) : it.label)));
  const el = h("div", { class: "mm" }, bar, menu);
  document.body.append(el); popEl = el;
  const w = el.offsetWidth, hgt = el.offsetHeight;
  el.style.left = Math.max(8, Math.min(x, window.innerWidth - w - 8)) + "px"; el.style.top = Math.max(8, Math.min(y, window.innerHeight - hgt - 8)) + "px";
  const first = el.querySelector(".msgmenu button"); if (first) first.focus();
}
function enterSelect(m) { S.sel = new Set(m ? [m._id] : []); renderSelBar(); renderMsgs(); }
function exitSelect() { S.sel = null; renderSelBar(); renderMsgs(); }
function toggleSel(m) { if (!S.sel) return; if (S.sel.has(m._id)) S.sel.delete(m._id); else S.sel.add(m._id); renderSelBar(); renderMsgs(); }
const selectedMsgs = () => S.msgs.filter((m) => S.sel && S.sel.has(m._id));
function renderSelBar() {
  const bar = $("selbar"); if (!bar) return;
  if (!S.sel) { bar.hidden = true; bar.replaceChildren(); return; }
  const n = S.sel.size;
  put(bar, h("span", { class: "sel-n" }, "Đã chọn " + n + " tin"),
    h("button", { class: "link", type: "button", disabled: !n, onclick: () => openForward(selectedMsgs()) }, "Chuyển tiếp"),
    h("button", { class: "link red", type: "button", disabled: !selectedMsgs().some((m) => canUndo(m)), onclick: async () => { await undoMulti(selectedMsgs()); } }, "Thu hồi"),
    h("button", { class: "link red", type: "button", disabled: !n, onclick: async () => { await deleteMine(selectedMsgs()); exitSelect(); } }, "Xóa phía tôi"),
    h("button", { class: "link", type: "button", onclick: exitSelect }, "Hủy"));
  bar.hidden = false;
}
function openForward(list) {
  if (!list.length) return;
  const old = document.getElementById("fwd-dlg"); if (old) old.remove();
  const rows = Object.values(S.conv).filter((c) => c.thread_id && !(S.cur && c.thread_type === S.cur.type && String(c.thread_id) === String(S.cur.id))).sort((a, b) => (b.last_ts || 0) - (a.last_ts || 0));
  const box = h("div", { class: "fwd-list" });
  const q = h("input", { type: "search", placeholder: "Tìm hội thoại…", "aria-label": "Tìm hội thoại để chuyển tiếp" });
  let sending = false;
  const draw = () => { const k = plain(q.value); put(box, rows.filter((c) => !k || plain(convName(c)).includes(k)).slice(0, 60).map((c) =>
    h("button", { type: "button", class: "fwd-row", onclick: async () => { if (sending) return; sending = true; try { await doForward(list, c, dlg); } finally { sending = false; } } }, avatar({ id: c.thread_id, name: convName(c), avatar: c.avatar }, "sm"), h("span", {}, convName(c))))); };
  q.addEventListener("input", draw);
  const dlg = h("div", { class: "fwd-dlg", id: "fwd-dlg", role: "dialog", "aria-label": "Chuyển tiếp tin nhắn" },
    h("div", { class: "fwd-box" }, h("div", { class: "fwd-t" }, "Chuyển tiếp " + list.length + " tin"), q, box, h("button", { class: "link", type: "button", onclick: () => dlg.remove() }, "Đóng")));
  document.body.append(dlg); draw(); q.focus();
}
async function doForward(list, conv, dlg) {
  let ok = 0, err = "";
  for (const m of list) {
    let r;
    const frec = fileRecOf(m);
    try {
      if ((m.kind || "text") === "text") r = await api("/api/thread/" + encodeURIComponent(conv.thread_id) + "/send", "POST", { type: conv.thread_type, message: m.text || "" });
      else if ((frec && frec.status === "downloaded") || m.file_url) r = await api("/api/file/forward", "POST", { thread_type: (m && m._tt) || typeParam(), thread_id: String((m && m._tid) || (S.cur && S.cur.id) || ""), msg_id: m._id, to_thread_type: conv.thread_type, to_thread_id: String(conv.thread_id) });
      else r = { error: "tệp chưa tải về máy chủ" };
    } catch (e) { r = sendNetworkError(e); }
    if (!r || r.error) err = (r && r.error) || NETWORK_ERR_MSG; else ok++;
  }
  dlg.remove(); if (S.sel) exitSelect();
  toast(ok ? "Đã chuyển tiếp " + ok + " tin tới " + convName(conv) + (err ? " (một số lỗi: " + err + ")" : "") : "Lỗi chuyển tiếp: " + err, ok ? 2500 : 5000);
}
// ---- bao-cao-vi-pham (P1-4) BEGIN ----
// Dung API send_report DA CO (POST /api/svc/send_report, src/rest/svc_native.rs),
// KHONG tao route moi, KHONG goi thang endpoint abuse-v2 cua Zalo tu webui.
// Luong 3 buoc: (1) chon ly do -> (2) xem lai -> (3) xac nhan.
// Mac dinh BAT che do thu (mock): chi xem truoc payload, KHONG goi mang,
// KHONG gui gi len he thong kiem duyet that. Muon gui that phai tat mock
// roi bam xac nhan o buoc 3.
const REPORT_REASONS = [
  { code: 0, label: "Khác — cần ghi rõ nội dung bên dưới" },
  { code: 1, label: "Lý do 1" },
  { code: 2, label: "Lý do 2" },
  { code: 3, label: "Lý do 3" },
  { code: 4, label: "Lý do 4" },
  { code: 5, label: "Lý do 5" },
  { code: 6, label: "Lý do 6" },
  { code: 7, label: "Lý do 7" },
  { code: 8, label: "Lý do 8" },
  { code: 9, label: "Lý do 9" },
  { code: 10, label: "Lý do 10" },
];
function reportReasonLabel(code) {
  const r = REPORT_REASONS.find((x) => x.code === code);
  return r ? r.label : ("Lý do " + code);
}
// Thuan: kiem tra dau vao. Tra "" khi hop le, nguoc lai tra thong bao loi.
// Server cung kiem tra lai (thieu reason, reason ngoai 0..=10, reason=0 ma
// thieu content deu 400) — UI chi chan som de khoi goi mang vo ich.
function reportValidate(reason, content) {
  if (!Number.isInteger(reason) || reason < 0 || reason > 10) return "Lý do phải trong khoảng 0–10.";
  if (reason === 0 && !String(content || "").trim()) return "Lý do “Khác” cần ghi rõ nội dung.";
  return "";
}
// Thuan: body gui dung POST /api/svc/send_report.
// thread_id + type bat buoc; reason la so nguyen 0..=10; content chi gui
// khi co chu (server mac dinh "" va tu suy obj_id theo loai thread).
function reportPayload(threadId, type, reason, content) {
  const body = { thread_id: String(threadId), type: type === "group" ? "group" : "user", reason: reason };
  const c = String(content || "");
  if (c.trim()) body.content = c;
  return body;
}
function openReportDialog() {
  if (!S.cur) { toast("Mở một cuộc trò chuyện trước đã.", 3000); return; }
  const old = document.getElementById("report-dlg");
  if (old) old.remove();
  const cur = S.cur;
  const targetName = displayName(cur) || String(cur.id || "");
  const type = typeParam();
  const st = { step: 1, reason: 0, content: "", mock: true, sending: false };
  const err = h("div", { class: "report-err", id: "report-error" });
  const bodyBox = h("div", { class: "report-body" });
  const actions = h("div", { class: "wp-actions" });
  const onKey = (e) => { if (e.key === "Escape") { e.preventDefault(); close(); } };
  const close = () => { document.removeEventListener("keydown", onKey); dlg.remove(); };
  const dlg = h("div", { class: "fwd-dlg report-dlg", id: "report-dlg", role: "dialog", "aria-modal": "true", "aria-label": "Báo cáo vi phạm" },
    h("div", { class: "fwd-box" },
      h("div", { class: "fwd-t" }, "Báo cáo vi phạm"),
      h("div", { class: "row-sub" }, (type === "group" ? "Nhóm: " : "Cá nhân: ") + targetName),
      bodyBox, err, actions));
  const payload = () => reportPayload(cur.id, type, st.reason, st.content);
  const render = () => {
    err.textContent = "";
    put(bodyBox);
    put(actions);
    if (st.step === 1) {
      const sel = h("select", { id: "report-reason", "aria-label": "Lý do báo cáo" },
        REPORT_REASONS.map((r) => h("option", { value: String(r.code), selected: r.code === st.reason ? true : null }, r.code + " — " + r.label)));
      sel.addEventListener("change", () => { st.reason = parseInt(sel.value, 10); });
      const ta = h("textarea", { id: "report-content", rows: "3", placeholder: "Nội dung bổ sung — bắt buộc khi chọn “Khác”", "aria-label": "Nội dung bổ sung" }, st.content);
      ta.addEventListener("input", () => { st.content = ta.value; });
      const mock = h("input", { type: "checkbox", id: "report-mock", checked: st.mock ? true : null });
      mock.addEventListener("change", () => { st.mock = !!mock.checked; });
      put(bodyBox,
        h("p", { class: "report-warn" }, "Báo cáo được gửi tới hệ thống kiểm duyệt của Zalo. Đây không phải thao tác nhẹ — chỉ báo cáo khi thật sự vi phạm."),
        h("label", { class: "fld" }, h("span", {}, "Lý do"), sel),
        h("p", { class: "report-note" }, "Mã lý do (0–10) được gửi nguyên văn tới hệ thống kiểm duyệt. Chưa có bảng tên lý do chính thức trong kho — ghi rõ nội dung bổ sung để kiểm duyệt hiểu."),
        h("label", { class: "fld" }, h("span", {}, "Nội dung bổ sung"), ta),
        h("label", { class: "fld-check" }, mock, h("span", {}, " Chế độ thử (mock) — chỉ xem trước, không gửi thật")),
        h("p", { class: "report-note" }, "Mặc định bật: bấm qua các bước sẽ KHÔNG gửi gì lên Zalo. Muốn gửi thật thì tắt chế độ thử rồi xác nhận ở bước 3."));
      put(actions,
        h("button", { type: "button", class: "btn", onclick: close }, "Hủy"),
        h("button", { type: "button", class: "btn primary", onclick: () => {
          const e = reportValidate(st.reason, st.content);
          if (e) { err.textContent = e; return; }
          st.step = 2; render();
        } }, "Tiếp tục →"));
      sel.focus();
    } else if (st.step === 2) {
      const p = payload();
      put(bodyBox,
        h("p", { class: "report-note" }, "Xem lại trước khi xác nhận. " + (st.mock ? "Đang ở chế độ thử — sẽ KHÔNG gửi lên Zalo." : "Đang ở chế độ gửi thật.")),
        h("dl", { class: "kv" },
          h("dt", {}, "Đối tượng"), h("dd", {}, targetName),
          h("dt", {}, "Loại"), h("dd", {}, type === "group" ? "Nhóm" : "Cá nhân"),
          h("dt", {}, "Thread ID"), h("dd", { class: "mono" }, String(cur.id)),
          h("dt", {}, "Lý do"), h("dd", {}, st.reason + " — " + reportReasonLabel(st.reason)),
          h("dt", {}, "Nội dung"), h("dd", {}, st.content.trim() ? st.content : "—"),
          h("dt", {}, "Chế độ"), h("dd", {}, st.mock ? "Thử (mock)" : "Gửi thật")),
        h("p", { class: "report-note" }, "Payload sẽ gửi tới POST /api/svc/send_report:"),
        h("pre", { class: "report-payload mono" }, JSON.stringify(p, null, 2)));
      put(actions,
        h("button", { type: "button", class: "btn", onclick: () => { st.step = 1; render(); } }, "← Quay lại"),
        h("button", { type: "button", class: "btn primary", onclick: () => { st.step = 3; render(); } }, "Tiếp tục →"));
    } else {
      put(bodyBox,
        h("p", { class: "report-warn" }, st.mock
          ? "Chế độ thử: bấm “Chạy thử” chỉ mô phỏng — không gọi mạng, không gửi gì lên Zalo."
          : "Bạn sắp gửi báo cáo vi phạm tới hệ thống kiểm duyệt Zalo đối với “" + targetName + "”. Hành động này không thể hoàn tác."));
      const goBtn = h("button", { type: "button", class: st.mock ? "btn primary" : "btn danger", onclick: async () => {
        if (st.sending) return;
        if (st.mock) {
          put(bodyBox,
            h("p", {}, "Chạy thử xong (mock): đã xem trước đầy đủ, chưa gửi gì lên Zalo."),
            h("pre", { class: "report-payload mono" }, JSON.stringify(payload(), null, 2)));
          put(actions, h("button", { type: "button", class: "btn primary", onclick: close }, "Đóng"));
          toast("Chạy thử báo cáo xong (mock) — chưa gửi gì.", 3000);
          return;
        }
        st.sending = true;
        goBtn.disabled = true;
        err.textContent = "";
        let r;
        try {
          r = await api("/api/svc/send_report", "POST", payload());
        } catch (e) {
          err.textContent = "Gửi báo cáo lỗi: " + ((e && e.message) || "lỗi mạng");
          st.sending = false; goBtn.disabled = false;
          return;
        }
        st.sending = false; goBtn.disabled = false;
        if (r && r.error) { err.textContent = "Gửi báo cáo lỗi: " + r.error; return; }
        close();
        toast("Đã gửi báo cáo vi phạm.");
      } }, st.mock ? "Chạy thử (mock)" : "Gửi báo cáo");
      put(actions,
        h("button", { type: "button", class: "btn", onclick: () => { st.step = 2; render(); } }, "← Quay lại"),
        goBtn);
    }
  };
  document.addEventListener("keydown", onKey);
  document.body.append(dlg);
  render();
}
// ---- bao-cao-vi-pham (P1-4) END ----
// ---- gửi danh thiếp (P1-5, như Zalo PC _sendContact: chọn liên hệ rồi gửi dạng tin MSG_CONTACT) ----
function openContactDialog() {
  const cur = S.cur; if (!cur) return;
  const old = document.getElementById("contact-dlg"); if (old) old.remove();
  const friends = (S.friends || []).filter((f) => f.id && String(f.id) !== String(S.uid));
  const box = h("div", { class: "fwd-list" });
  const q = h("input", { type: "search", placeholder: "Tìm liên hệ…", "aria-label": "Tìm liên hệ để gửi danh thiếp" });
  let sending = false;
  const draw = () => {
    const k = plain(q.value);
    const rows = friends.filter((f) => !k || plain(f.name || "").includes(k)).slice(0, 60);
    put(box, rows.length ? rows.map((f) =>
      h("button", { type: "button", class: "fwd-row", onclick: async () => { if (sending) return; sending = true; try { await sendContact(f, dlg); } finally { sending = false; } } }, avatar({ id: f.id, name: f.name, avatar: f.avatar }, "sm"), h("span", {}, displayName(f))))
      : h("div", { style: "padding:.5rem .25rem;opacity:.7" }, "Chưa có liên hệ nào"));
  };
  q.addEventListener("input", draw);
  const dlg = h("div", { class: "fwd-dlg", id: "contact-dlg", role: "dialog", "aria-label": "Gửi danh thiếp" },
    h("div", { class: "fwd-box" }, h("div", { class: "fwd-t" }, "Gửi danh thiếp"), q, box, h("button", { class: "link", type: "button", onclick: () => dlg.remove() }, "Đóng")));
  document.body.append(dlg); draw(); q.focus();
}
async function sendContact(f, dlg) {
  const cur = S.cur; if (!cur) return;
  const tt = cur.type === "group" ? "group" : "user";
  const r = await api("/api/thread/" + encodeURIComponent(cur.id) + "/sendcontact", "POST", { type: tt, contact_id: String(f.id), name: f.name || "", avatar: f.avatar || "" });
  dlg.remove();
  if (r.error) return toast("Lỗi gửi danh thiếp: " + r.error, 5000);
  if (r.message) {
    touchConv(tt, cur.id, r.message, { open: S.cur === cur });
    if (S.cur === cur) { mergeMsgs([r.message], cur); setStickBottom(true, { force: true }); if (typeof syncMsgsIncremental === "function") syncMsgsIncremental(); else renderMsgs(); if (isActivelyViewingBottom($("msgs"))) flushPendingSeen(); }
    renderList();
  }
  toast("Đã gửi danh thiếp " + displayName(f));
}
function msgActions(m) {
  const b = [];
  if (canReact(m)) b.push(h("button", { class: "mact mact-rx", type: "button", "data-pop": "1", "aria-label": "Thả cảm xúc", title: "Thả cảm xúc", onclick: (e) => { const r = e.currentTarget.getBoundingClientRect(); closePop(); const el = h("div", { class: "pop rxpop", role: "menu" }, reactionBarFor(m, closePop)); document.body.append(el); popEl = el;
    el.style.left = Math.max(8, Math.min(r.left, window.innerWidth - el.offsetWidth - 8)) + "px"; el.style.top = Math.max(8, r.top - el.offsetHeight - 6) + "px"; } }, svg("heart")));
  if (canReply(m)) b.push(h("button", { class: "mact", type: "button", onclick: () => setReply(m) }, "Trả lời"));
  if ((m.kind || "text") === "text" && m.text) b.push(h("button", { class: "mact", type: "button", onclick: () => copyText(m.text, "tin nhắn") }, "Sao chép"));
  if (canUndo(m)) b.push(h("button", { class: "mact red", type: "button", onclick: () => undoMsg(m) }, "Thu hồi"));
  b.push(h("button", { class: "mact more", type: "button", "aria-label": "Thêm", title: "Thêm", "data-pop": "1", onclick: (e) => { const r = e.currentTarget.getBoundingClientRect(); openMsgMenu(m, r.left, r.bottom + 4); } }, "⋯"));
  return h("div", { class: "macts" }, b);
}
// Bấm vào trích dẫn (nằm trong vùng tin đang tải) ⇒ cuộn tới + nháy sáng tin gốc. Tin gốc đã cuộn ra ngoài vùng lịch sử đã tải
// (lướt lên quá xa) thì báo ngắn, không tự tải thêm lịch sử chỉ để tìm — việc hiếm, không đáng thêm độ phức tạp tải trang.
function scrollToMessage(q) {
  const target = findQuotedMsg(q);
  if (!target) return toast("Tin gốc không còn trong lịch sử đã tải.", 3000);
  const el = document.querySelector('[data-msg-id="' + CSS.escape(target._id) + '"]'); if (!el) return;
  if (typeof setStickBottom === "function") setStickBottom(false, { cancelSmooth: true });
  el.scrollIntoView({ block: "center", behavior: "smooth" });
  el.classList.add("flash"); setTimeout(() => el.classList.remove("flash"), 1200);
}
const REPLY_KIND = { photo: "Hình ảnh", gif: "GIF", sticker: "Sticker", file: "Tệp", voice: "Tin nhắn thoại", video: "Video", link: "Liên kết", location: "Vị trí" };
function quoteBlock(m) {
  const q = m.reply_to; if (!q) return null;
  const member = groupMembers().find((x) => x.id === String(q.owner)), friend = rowOf("user", q.owner);
  const who = q.owner && String(q.owner) === S.uid ? "Bạn" : displayName({ id: String(q.owner || ""), name: (S.cur && S.cur.type === "user" ? S.cur.name : "") || (member && member.name) || (friend && friend.name) || "" }, { type: "user", id: String(q.owner || "") });
  const target = findQuotedMsg(q);
  const txt = q.text || (q.attach_kind ? "[" + (REPLY_KIND[q.attach_kind] || "Tệp") + "]" + (q.attach_name ? " " + q.attach_name : "") : (target ? msgPreview(target) : ""));
  const thumb = quoteThumbSrc(q, target);
  const thumbEl = thumb ? h("img", { class: "qthumb", src: thumb, alt: "", loading: "lazy", onerror: (e) => { if (e && e.currentTarget && e.currentTarget.remove) e.currentTarget.remove(); } }) : null;
  return h("div", { class: "quote" + (thumbEl ? " has-thumb" : ""), role: "button", tabindex: "0", onclick: () => scrollToMessage(q), onkeydown: (e) => { if (e.key === "Enter") scrollToMessage(q); } }, thumbEl, h("div", { class: "qbody" }, h("div", { class: "qwho" }, who), h("div", { class: "qtxt" }, txt.slice(0, 160))));
}
// ---- nhắc tên (@) trong nhóm ----
function personOf(value, row) {
  const raw = typeof value === "object" && value ? value : { id: String(value || "") };
  const id = String(raw.id || raw.userId || raw.uid || "");
  const top = ((row && row.top_members) || []).find((m) => String(m.id) === id) || {};
  const friend = rowOf("user", id) || {}, cached = (S.profileUntil.get(id) || 0) > Date.now() ? S.people.get(id) || {} : {}, me = id === S.uid ? S.me : {};
  return { id, name: friend.name || top.name || cached.name || raw.name || raw.dName || raw.displayName || raw.zaloName || me.name || "", avatar: friend.avatar || top.avatar || cached.avatar || raw.avatar || me.avatar || "" };
}
function memberRows(row) {
  if (!row) return [];
  const members = [...(row.member_ids || []), ...(row.members || []), ...(row.top_members || [])];
  const unique = new Map();
  for (const member of members) {
    const person = personOf(member, row), previous = unique.get(person.id);
    if (person.id) unique.set(person.id, previous ? { id: person.id, name: previous.name || person.name, avatar: previous.avatar || person.avatar } : person);
  }
  return [...unique.values()];
}
const profilePending = new Map();
let profileTimer = null, profileBusy = false;
function queueProfiles(members) {
  const now = Date.now();
  for (const member of members) {
    if (!member.id || (member.name && member.avatar) || (S.profileUntil.get(member.id) || 0) > now || profilePending.has(member.id)) continue;
    if (profilePending.size >= 5000) break;
    profilePending.set(member.id, { tries: 0, at: now });
  }
  scheduleProfiles();
}
function scheduleProfiles() {
  if (profileBusy || profileTimer || !profilePending.size) return;
  const next = Math.min(...[...profilePending.values()].map((v) => v.at));
  profileTimer = setTimeout(drainProfiles, Math.max(1000, next - Date.now()));
}
async function drainProfiles() {
  profileTimer = null;
  const uid = S.uid, now = Date.now(), batch = [...profilePending].filter(([, v]) => v.at <= now).slice(0, 50);
  if (!batch.length) return scheduleProfiles();
  profileBusy = true;
  for (const [id] of batch) { profilePending.delete(id); S.profileUntil.set(id, now + 60000); }
  let data;
  try { data = await api("/api/contacts/profiles", "POST", { ids: batch.map(([id]) => id) }); } catch (e) { data = { retry_after_seconds: 15 }; }
  if (S.uid === uid) {
    const found = new Set();
    for (const row of data.rows || []) {
      const id = String(row.id); if (!batch.some(([requested]) => requested === id)) continue;
      S.people.delete(id); S.people.set(id, row); S.profileUntil.set(id, Date.now() + 600000); found.add(id);
    }
    const retry = Math.max(0, Math.min(60, Number(data.retry_after_seconds) || (data.error ? 15 : 0)));
    for (const [id, entry] of batch) {
      if (!found.has(id) && retry && entry.tries < 2) profilePending.set(id, { tries: entry.tries + 1, at: Date.now() + retry * 1000 });
    }
    trimPeople();
    if (found.size) refreshPeople();
  }
  profileBusy = false; scheduleProfiles();
}
function trimPeople() {   // trần cho danh bạ nhớ tạm: people ≤ 5000 mục, profileUntil bỏ mục hết hạn rồi cũng ≤ 5000
  while (S.people.size > CAP_PEOPLE) S.people.delete(S.people.keys().next().value);
  for (const [id, until] of S.profileUntil) if (until < Date.now()) S.profileUntil.delete(id);
  while (S.profileUntil.size > CAP_PEOPLE) S.profileUntil.delete(S.profileUntil.keys().next().value);
}
function refreshPeople() {
  renderList(); if (S.tab === "contacts") renderContactsPage();
  if (S.calls.active) renderCallCard();
  if (S.tab === "calls") { renderCallRows($("list")); renderCallsPage(); }
  if (!S.cur) return;
  const sources = [
    S.conv[rowKey(S.cur)],
    S.cur.type === "user" ? S.people.get(String(S.cur.id)) : null,
    rowOf(S.cur.type, S.cur.id),
  ].filter(Boolean);
  for (const src of sources) {
    if (isRealName(src.name, S.cur.id)) S.cur.name = String(src.name).trim();
    if (src.avatar && !S.cur.avatar) S.cur.avatar = src.avatar;
    for (const k of ["account_kind", "is_cloud", "is_oa", "is_bot", "verified", "description", "pinned_default"]) {
      if (src[k] && !S.cur[k]) S.cur[k] = src[k];
    }
  }
  const special = isSpecialRow(S.cur);
  if ($("btn-call")) $("btn-call").hidden = isWebSession() || S.cur.type === "group" || special;
  if ($("btn-video")) $("btn-video").hidden = isWebSession() || special;
  syncCallButtons();
  const nextChatName = displayName(S.cur);
  if ($("chat-name").textContent !== nextChatName) $("chat-name").textContent = nextChatName;
  const subEl = $("chat-sub");
  if (subEl) {
    const subSig = threadKindLabel(S.cur) + "|" + String(S.cur.id || "");
    if (!subEl.dataset || subEl.dataset.subSig !== subSig || !(subEl.children && subEl.children.length)) {
      if (subEl.dataset) subEl.dataset.subSig = subSig;
      subEl.replaceChildren(threadKindLabel(S.cur) + " · ", h("button", { class: "link mono", type: "button", title: "Sao chép threadId", onclick: () => copyText(S.cur.id, "threadId") }, S.cur.id));
    }
  }
  const chatAv = $("chat-av");
  if (chatAv) syncAvatarEl(chatAv, S.cur, "");
  // Chỉ cập nhật tên/ảnh khi thực sự đổi: không dựng lại bong bóng hay thay <img> giống hệt, không ngắt audio/video đang phát.
  let msgPeopleChanged = false;
  for (const el of document.querySelectorAll("#msgs .msg.in[data-sender]")) {
    const person = personOf(el.dataset.sender, S.cur), who = el.querySelector(".who"), av = el.querySelector(":scope > .av");
    if (who) {
      const nextWho = displayName(person, { type: "user", id: person.id });
      if (who.textContent !== nextWho) { who.textContent = nextWho; msgPeopleChanged = true; }
    }
    if (av) {
      const avPerson = { ...person, name: person.name || (who && isRealName(who.textContent, person.id) ? who.textContent : "") };
      const replaced = syncAvatarEl(av, avPerson, "sm");
      if (replaced !== av) msgPeopleChanged = true;
    }
  }
  if (S.xm && S.xm.key === rowKey(S.cur) && S.xm.refresh) S.xm.refresh();
  const infoOpen = (S.info && S.tab === "chats" && root.dataset.bp !== "phone") || S.infoPage;
  if (infoOpen && (msgPeopleChanged || !$("info").children || !$("info").children.length || $("info").dataset.infoRenderSig !== threadInfoRenderSig())) {
    const list = $("info").querySelector(".imembers"), scroll = list ? list.scrollTop : 0;
    syncInfo(); const updated = $("info").querySelector(".imembers"); if (updated) updated.scrollTop = scroll;
  }
  if (typeof refreshReactionSheet === "function") refreshReactionSheet();
  const mentionsBox = $("mentions");
  if (mentionsBox && !mentionsBox.hidden) updateMentions();
}
function groupMembers() {
  return memberRows(S.cur).filter((m) => m.id !== S.uid);
}
// Zalo dùng chữ «@All» cho thẻ cả nhóm; giao thức zca-js đặt uid="-1" và type:1.
// Nhãn không phải «@Tất cả». Gõ «tất cả»/«tat ca» vẫn tìm ra mục All.
const ALL_MENTION = { id: "-1", name: "All" }, ALL_MENTION_ALIASES = ["tat ca", "moi nguoi", "ca nhom"], ALL_MENTION_HINT = "Báo cho cả nhóm";
function updateMentions() {
  const box = $("mentions"), ta = $("msg-in"); if (!box) return;
  if (!S.cur || S.cur.type !== "group") { box.hidden = true; return; }
  const mt = /(^|\s)@([^\s@]*)$/.exec(textBeforeCursor(ta, { maskMentionTags: true })); if (!mt) { box.hidden = true; return; }
  const members = groupMembers(); queueProfiles(members);
  const labelOf = (m) => m.id === ALL_MENTION.id ? ALL_MENTION.name : displayName(m, { type: "user", id: m.id });
  const q = plain(mt[2]);
  const allMatches = !q || plain(ALL_MENTION.name).includes(q) || ALL_MENTION_ALIASES.some((a) => a.includes(q));
  const list = (allMatches ? [ALL_MENTION] : []).concat(members.filter((m) => !q || plain(labelOf(m)).includes(q))).slice(0, 8);
  if (!list.length) { box.hidden = true; return; }
  const tokenLen = mt[0].length - mt[1].length;
  put(box, list.map((m) => h("button", { type: "button", role: "option", onmousedown: (e) => e.preventDefault(), onclick: () => pickMention({ ...m, name: labelOf(m) }, tokenLen) }, avatar(m, "sm"), h("span", {}, labelOf(m)), m.id === ALL_MENTION.id ? h("span", { class: "mention-hint" }, " · " + ALL_MENTION_HINT) : null)));
  box.hidden = false;
}
// Nhắc tên khi GỬI: tên đã chọn từ gợi ý + mọi «@Tên» gõ tay khớp ĐÚNG tên hiển thị của một thành viên nhóm (dữ liệu thật của nhóm,
// không đoán). Tên dài khớp trước để «@Lan Anh» không bị «@Lan» cướp; mỗi người một lần. Thiếu thẻ thì điện thoại không báo người đó (27/11).
function autoMentions(text, picked) {
  const out = [], taken = new Set(), used = [];
  for (const x of picked || []) {
    if (!x || !x.uid) continue;
    const uid = String(x.uid);
    if (taken.has(uid)) continue;
    if (Number.isInteger(x.pos) && Number.isInteger(x.len) && x.len > 0 && x.pos >= 0 && x.pos + x.len <= text.length) {
      out.push({ uid, name: x.name, pos: x.pos, len: x.len });
      taken.add(uid);
      used.push([x.pos, x.pos + x.len]);
    } else if (x.name) {
      const needle = "@" + x.name, at = text.indexOf(needle);
      if (at >= 0) {
        out.push({ uid, name: x.name, pos: at, len: needle.length });
        taken.add(uid);
        used.push([at, at + needle.length]);
      }
    }
  }
  // Giữ thẻ cả nhóm khi dò văn bản gõ tay, kể cả khi chưa chuyển thành chip.
  const cands = [{ uid: "-1", name: "All" }].concat(groupMembers().map((m) => ({ uid: String(m.id), name: displayName(m, { type: "user", id: m.id }) })))
    .filter((c) => c.name && !taken.has(c.uid)).sort((a, b) => b.name.length - a.name.length);
  for (const c of cands) {
    const needle = "@" + c.name; let at = text.indexOf(needle);
    while (at >= 0) {
      const end = at + needle.length, next = text.charAt(end);
      const prev = at > 0 ? text.charAt(at - 1) : "", word = /[\p{L}\p{N}_]/u;
      const free = !used.some(([a, b]) => at < b && end > a), boundary = (!next || !word.test(next)) && (!prev || !word.test(prev));
      if (free && boundary) { out.push({ uid: c.uid, name: c.name, pos: at, len: needle.length }); taken.add(c.uid); used.push([at, end]); break; }
      at = text.indexOf(needle, at + 1);
    }
  }
  // máy chủ (chat.rs::mentions) dò «@Tên» lần lượt từ trái sang ⇒ gửi theo đúng thứ tự xuất hiện trong tin
  return out.sort((a, b) => a.pos - b.pos);
}
function pickMention(m, tokenLen) {
  const ta = $("msg-in"); ta.focus();
  insertMentionChipAtCursor(ta, m.id, m.name, tokenLen);
  if (!S.mentions.some((x) => x.uid === String(m.id))) S.mentions.push({ uid: String(m.id), name: m.name });
  $("mentions").hidden = true; autosize();
}

// ---- tin nhắn nhanh (/ Quick Messages + CRUD đồng bộ Zalo) ----
function normalizeQuickMessages(data) {
  const raw = Array.isArray(data)
    ? data
    : (data && (Array.isArray(data.items)
      ? data.items
      : (data.data && Array.isArray(data.data.items)
        ? data.data.items
        : (Array.isArray(data.list) ? data.list : [])))) || [];
  const out = [];
  for (const it of raw) {
    if (!it || typeof it !== "object" || Array.isArray(it)) continue;
    const id = String(it.id ?? it.itemId ?? it.item_id ?? "");
    const keyword = String(it.keyword ?? "").trim().replace(/^\/+/, "").trim();
    const title = String(typeof it.message === "string"
      ? it.message
      : ((it.message && (it.message.title ?? it.message.text)) ?? it.title ?? "")).trim();
    if (keyword && title) out.push({ id, keyword, title });
  }
  return out;
}
let _qmPending = null;
let _qmDlgEl = null;
function closeQuickMsgModal() {
  if (_qmDlgEl && _qmDlgEl.remove) _qmDlgEl.remove();
  _qmDlgEl = null;
}
async function loadQuickMessages(force) {
  const uid = S.uid;
  if (!force && S.quickMsgs !== null && S.quickMsgsUid === uid) return S.quickMsgs;
  if (!force && _qmPending && _qmPending.uid === uid) return _qmPending.promise;
  const promise = (async () => {
    try {
      const data = await svcRead("get_quick_message");
      if (S.uid !== uid) return [];
      S.quickMsgs = normalizeQuickMessages(data);
      S.quickMsgsUid = uid;
      S.quickMsgsErr = "";
      return S.quickMsgs;
    } catch (e) {
      if (S.uid === uid) {
        S.quickMsgsErr = (e && e.message) || String(e);
        if (S.quickMsgs === null) S.quickMsgs = [];
        return S.quickMsgs;
      }
      return [];
    } finally {
      if (_qmPending && _qmPending.promise === promise) _qmPending = null;
    }
  })();
  _qmPending = { uid, promise };
  return promise;
}
function matchedQuickMsgs(rawQuery) {
  const q = plain((rawQuery || "").replace(/^\/+/, "").trim());
  return (S.quickMsgs || []).filter((x) => !q || plain(x.keyword).includes(q) || plain(x.title).includes(q)).slice(0, 8);
}
function updateQuickMsgSuggest() {
  const box = $("quick-msgs"), ta = $("msg-in"); if (!box || !ta) return;
  if (!S.cur) { box.hidden = true; return; }
  const before = typeof window.getSelection === "function" ? textBeforeCursor(ta) : String(ta.textContent || "");
  const mt = /^\/([^\s/]*)$/.exec(before);
  if (!mt) { box.hidden = true; return; }
  if (S.quickMsgs === null || S.quickMsgsUid !== S.uid) {
    loadQuickMessages(false).then(() => { if ($("quick-msgs")) updateQuickMsgSuggest(); });
  }
  if (!S.catalog && typeof ensureCatalog === "function") {
    ensureCatalog().then(() => { const b = $("quick-msgs"); if (b && !b.hidden) updateQuickMsgSuggest(); }).catch(() => {});
  }
  const list = matchedQuickMsgs(mt[1]);
  const slashSvcs = typeof matchedSlashServices === "function" ? matchedSlashServices(mt[1]) : [];
  const combined = list.concat(slashSvcs.map((x) => Object.assign({ _kind: "svc" }, x)));
  S.qmIdx = Math.max(0, Math.min(S.qmIdx || 0, Math.max(0, combined.length - 1)));
  box._items = combined;
  box._tokenLen = mt[0].length;
  const rows = list.map((item, i) => h("button", {
    type: "button",
    class: "qm-item" + (i === S.qmIdx ? " active" : ""),
    role: "option",
    "aria-selected": String(i === S.qmIdx),
    onmousedown: (e) => e.preventDefault(),
    onclick: () => pickQuickMessage(item, mt[0].length),
  }, h("span", { class: "qm-kw" }, "/" + item.keyword), h("span", { class: "qm-txt" }, item.title)));
  if (!list.length && !slashSvcs.length) {
    rows.push(h("div", { class: "qm-empty" }, S.quickMsgsErr ? ("Lỗi tải tin nhắn nhanh: " + S.quickMsgsErr) : "Chưa có tin nhắn nhanh phù hợp"));
  }
  if (slashSvcs.length) {
    rows.push(h("div", { class: "qm-sec" }, "Dịch vụ gửi vào hội thoại"));
    slashSvcs.forEach((svc, j) => {
      const idx = list.length + j;
      rows.push(h("button", {
        type: "button",
        class: "qm-svc-item" + (idx === S.qmIdx ? " active" : ""),
        role: "option",
        "aria-selected": String(idx === S.qmIdx),
        "data-slash-svc": svc.action,
        onmousedown: (e) => e.preventDefault(),
        onclick: () => pickQuickMessage(Object.assign({ _kind: "svc" }, svc), mt[0].length),
      }, h("span", { class: "qm-kw" }, "/" + svc.keyword), h("span", { class: "qm-txt" }, svc.label)));
    });
  }
  rows.push(h("button", {
    type: "button",
    class: "qm-foot",
    onmousedown: (e) => e.preventDefault(),
    onclick: () => { box.hidden = true; openQuickMsgModal(); },
  }, "Quản lý tin nhắn nhanh…"));
  put(box, ...rows);
  box.hidden = false;
}
function pickQuickMessage(item, tokenLen) {
  const ta = $("msg-in"); if (!ta || !item) return;
  const isSvc = item._kind === "svc";
  const replacement = isSvc ? "" : item.title;
  ta.focus();
  const sel = typeof window.getSelection === "function" ? window.getSelection() : null;
  if (sel && typeof sel.modify === "function" && typeof document.execCommand === "function") {
    for (let i = 0; i < (tokenLen || 0); i++) sel.modify("extend", "backward", "character");
    insertPlainTextAtCursor(ta, replacement);
  } else {
    const cur = String(ta.textContent || "");
    const next = tokenLen > 0 && cur.startsWith("/") ? replacement + cur.slice(tokenLen) : (cur + replacement);
    ta.textContent = next;
    if (ta.classList && typeof ta.classList.toggle === "function") ta.classList.toggle("is-empty", !next.trim());
  }
  const box = $("quick-msgs"); if (box) box.hidden = true;
  S.qmIdx = 0;
  autosize();
  if (isSvc && typeof openComposerSvcForm === "function") openComposerSvcForm(item.action);
}
async function saveQuickMessage(payload) {
  const { id, keyword, title } = payload || {};
  const kw = String(keyword || "").trim().replace(/^\/+/, "").trim();
  const msg = String(title || "").trim();
  if (!kw || !msg) throw new Error("Cần nhập cả từ khóa và nội dung.");
  if (id) await svcRead("update_quick_message", { item_id: String(id), keyword: kw, title: msg });
  else await svcRead("add_quick_message", { keyword: kw, title: msg });
  return loadQuickMessages(true);
}
async function deleteQuickMessage(itemId) {
  await svcRead("remove_quick_message", { item_ids: String(itemId) });
  return loadQuickMessages(true);
}
async function openQuickMsgModal() {
  closeQuickMsgModal();
  const old = document.getElementById("qm-dlg"); if (old && old.remove) old.remove();
  let editId = "";
  const kwIn = h("input", { type: "text", placeholder: "Từ khóa (vd: stk, chao…)", "aria-label": "Từ khóa tin nhắn nhanh" });
  const msgIn = h("textarea", { rows: 3, placeholder: "Nội dung tin nhắn nhanh…", "aria-label": "Nội dung tin nhắn nhanh" });
  const errEl = h("div", { class: "notice bad", hidden: true });
  const saveBtn = h("button", { class: "btn primary", type: "submit" }, "Thêm");
  const cancelBtn = h("button", { class: "btn", type: "button", hidden: true }, "Hủy sửa");
  const listBox = h("div", { class: "qm-list" }, h("div", { class: "qm-empty" }, "Đang tải…"));
  const resetForm = () => {
    editId = "";
    kwIn.value = "";
    msgIn.value = "";
    saveBtn.textContent = "Thêm";
    cancelBtn.hidden = true;
    errEl.hidden = true;
    errEl.textContent = "";
  };
  cancelBtn.addEventListener("click", resetForm);
  const drawList = () => {
    if (S.quickMsgsErr && !(S.quickMsgs && S.quickMsgs.length)) {
      put(listBox, h("div", { class: "qm-empty" }, "Lỗi tải tin nhắn nhanh: " + S.quickMsgsErr));
      return;
    }
    const items = S.quickMsgs || [];
    if (!items.length) {
      put(listBox, h("div", { class: "qm-empty" }, "Chưa có tin nhắn nhanh nào."));
      return;
    }
    put(listBox, items.map((item) => h("div", { class: "qm-row" },
      h("div", { class: "qm-row-main" },
        h("div", { class: "qm-kw" }, "/" + item.keyword),
        h("div", { class: "qm-txt" }, item.title)),
      h("div", { class: "qm-acts" },
        h("button", {
          type: "button",
          class: "btn sm",
          onclick: () => {
            if (!S.cur) return toast("Hãy mở một cuộc trò chuyện trước.");
            closeQuickMsgModal();
            pickQuickMessage(item, 0);
          },
        }, "Chèn"),
        h("button", {
          type: "button",
          class: "btn sm",
          onclick: () => {
            editId = item.id;
            kwIn.value = item.keyword;
            msgIn.value = item.title;
            saveBtn.textContent = "Lưu";
            cancelBtn.hidden = false;
            errEl.hidden = true;
            kwIn.focus();
          },
        }, "Sửa"),
        h("button", {
          type: "button",
          class: "btn sm",
          onclick: async () => {
            if (!(await uiConfirm("Xóa tin nhắn nhanh /" + item.keyword + "?"))) return;
            if (dlg.isConnected === false) return;
            errEl.hidden = true;
            try {
              await deleteQuickMessage(item.id);
              if (dlg.isConnected === false) return;
              if (editId === item.id) resetForm();
              drawList();
              toast("Đã xóa tin nhắn nhanh");
            } catch (e) {
              if (dlg.isConnected === false) return;
              errEl.textContent = (e && e.message) || String(e);
              errEl.hidden = false;
            }
          },
        }, "Xóa")))));
  };
  const form = h("form", { class: "qm-form" },
    kwIn,
    msgIn,
    errEl,
    h("div", { class: "qm-form-acts" }, saveBtn, cancelBtn));
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    errEl.hidden = true;
    saveBtn.disabled = true;
    try {
      const wasEdit = !!editId;
      await saveQuickMessage({ id: editId, keyword: kwIn.value, title: msgIn.value });
      if (dlg.isConnected === false) return;
      resetForm();
      drawList();
      toast(wasEdit ? "Đã cập nhật tin nhắn nhanh" : "Đã thêm tin nhắn nhanh");
    } catch (err) {
      if (dlg.isConnected === false) return;
      errEl.textContent = (err && err.message) || String(err);
      errEl.hidden = false;
    } finally {
      saveBtn.disabled = false;
    }
  });
  const dlg = h("div", {
    class: "fwd-dlg",
    id: "qm-dlg",
    role: "dialog",
    "aria-label": "Tin nhắn nhanh",
    onclick: (e) => { if (e.target === dlg) closeQuickMsgModal(); },
  }, h("div", { class: "fwd-box qm-box" },
    h("div", { class: "fwd-t" }, "Tin nhắn nhanh"),
    form,
    listBox,
    h("button", { class: "link", type: "button", onclick: closeQuickMsgModal }, "Đóng")));
  _qmDlgEl = dlg;
  document.body.append(dlg);
  await loadQuickMessages(true);
  if (dlg.isConnected === false || _qmDlgEl !== dlg) return;
  drawList();
}
function imageDims(file) {
  return new Promise((resolve) => {
    const url = URL.createObjectURL(file), img = new Image(), done = (w, hh) => { URL.revokeObjectURL(url); resolve({ w, h: hh }); }, t = setTimeout(() => done(0, 0), 5000);
    img.onload = () => { clearTimeout(t); done(img.naturalWidth, img.naturalHeight); }; img.onerror = () => { clearTimeout(t); done(0, 0); }; img.src = url;
  });
}
const PHOTO = /^image\/(jpeg|png|webp)$/;
// Khay «chờ gửi» (như Ralo PC): chọn/dán/thả ảnh thì xếp vào khay, người dùng gõ chú thích rồi mới bấm Gửi.
function stageFiles(files) {
  if (!S.cur) return toast("Hãy mở một cuộc trò chuyện trước.");
  S.pending = S.pending.concat([...files]).slice(0, 20); renderTray(); updateSendButtons(); $("msg-in").focus();
}
let trayUrls = [];
function renderTray() {
  const tray = $("attach-tray"); if (!tray) return;
  for (const u of trayUrls) { try { URL.revokeObjectURL(u); } catch (e) {} }
  trayUrls = [];
  tray.hidden = !S.pending.length;
  put(tray, S.pending.map((f, i) => {
    let media = null;
    if (PHOTO.test(f.type) || /^image\//.test(f.type)) { const u = URL.createObjectURL(f); trayUrls.push(u); media = h("img", { src: u, alt: f.name }); }
    else if (isVideoFile(f)) { const u = URL.createObjectURL(f); trayUrls.push(u); media = h("video", { src: u, muted: true, playsinline: true, preload: "metadata" }); }
    else media = h("span", { class: "tray-file" }, svg("file"), h("span", {}, f.name.slice(0, 18)));
    return h("div", { class: "tray-item" }, media,
      h("button", { class: "tray-x", type: "button", "aria-label": "Bỏ " + f.name, onclick: () => { S.pending.splice(i, 1); renderTray(); updateSendButtons(); } }, "✕"));
  }),
    S.pending.length ? h("div", { class: "tray-hint" }, S.pending.length + " tệp · gõ chú thích rồi bấm Gửi") : null);
}
// Gửi: nhiều ảnh (không phải GIF) gắn chung một nhóm để bên nhận thấy thành MỘT album; ảnh đơn kèm chú thích thì chú thích đi cùng ảnh
// (desc), còn nhiều ảnh/tệp thì chú thích gửi thành tin chữ riêng (cách zca-js làm).
async function sendFiles(files, caption, mentions, opts) {
  mentions = Array.isArray(mentions) ? mentions : [];
  const cur = S.cur; if (!cur) return toast("Hãy mở một cuộc trò chuyện trước.");
  const tt = cur.type === "group" ? "group" : "user";
  const list = [...files]; let ok = 0; const failed = []; let lastErr = "";
  const photoIdx = list.map((f, i) => (PHOTO.test(f.type) ? i : -1)).filter((i) => i >= 0), nPhoto = photoIdx.length, layoutId = String(Date.now());
  const single = list.length === 1 && nPhoto === 1;
  const singleVideo = list.length === 1 && isVideoFile(list[0]);
  // zca-js chỉ gắn mentionInfo vào ảnh; chú thích video có @ đi thành tin chữ riêng kèm mentions.
  const inlineCaption = single || (singleVideo && !mentions.length);
  const wireMentions = mentions.map((x) => ({ uid: x.uid, pos: x.pos, len: x.len }));
  for (let i = 0; i < list.length; i++) {
    const f = list[i]; toast("Đang gửi " + (i + 1) + "/" + list.length + ": " + f.name, 30000);
    const form = new FormData(); form.append("type", tt);
    const photo = PHOTO.test(f.type), video = isVideoFile(f);
    form.append("kind", photo ? "photo" : (video ? "video" : "file"));
    if (photo) { const d = await imageDims(f); form.append("width", d.w); form.append("height", d.h); }
    if (photo && nPhoto > 1) { form.append("groupLayoutId", layoutId); form.append("totalItemInGroup", String(nPhoto)); form.append("isGroupLayout", "1"); form.append("idInGroup", String(photoIdx.indexOf(i))); }
    if (caption && inlineCaption && (photo || singleVideo)) {
      form.append("desc", caption);      // ảnh đơn / video đơn: chú thích đi cùng tin
      if (photo && wireMentions.length) form.append("mentions", JSON.stringify(wireMentions));   // thẻ @ trong chú thích ảnh (mentionInfo của sendpt)
    }
    let fname = f.name || (video ? "video.mp4" : "file");
    if (video && !VIDEO_EXT.test(fname)) {
      const ext = (f.type || "").split("/")[1] || "mp4";
      fname = fname + "." + (ext === "quicktime" ? "mov" : ext);
    }
    form.append("file", f, fname);
    let r;
    try { r = await apiForm("/api/thread/" + encodeURIComponent(cur.id) + "/sendfile", form); } catch (e) { r = sendNetworkError(e); }
    if (!r || r.error) {
      const errText = (r && r.error) || NETWORK_ERR_MSG;
      lastErr = errText;
      setNotice("Không gửi được “" + f.name + "”: " + errText, true);
      if (!r || r.network) { failed.push(...list.slice(i)); break; }
      failed.push(f);
      continue;
    }
    ok++;
    if (r.message) {
      if ((photo || video) && S.cur === cur) r.message.localUrl = URL.createObjectURL(f);
      touchConv(tt, cur.id, r.message, { open: S.cur === cur });
      if (S.cur === cur) { mergeMsgs([r.message], cur); setStickBottom(true, { force: true }); if (typeof syncMsgsIncremental === "function") syncMsgsIncremental(); else renderMsgs(); if (isActivelyViewingBottom($("msgs"))) flushPendingSeen(); }
      renderList();
    }
  }
  if (failed.length && S.cur === cur) {
    S.pending = failed.concat(S.pending).slice(0, 20);
    renderTray();
    updateSendButtons();
  }
  const buildMentionMeta = () => mentions.map((m) => (m && m.uid && !m.name && Number.isInteger(m.pos) && Number.isInteger(m.len) && m.pos >= 0 && m.len > 0 && m.pos + m.len <= caption.length
    ? Object.assign({}, m, { name: caption.slice(m.pos, m.pos + m.len).replace(/^@+/, "") })
    : m));
  let captionSent = !!(caption && inlineCaption && ok);
  if (caption && !inlineCaption && ok && S.cur === cur) {
    const rawResult = {};
    const sent = await sendRaw(caption, wireMentions.length ? { mentions: wireMentions } : null, rawResult);
    if (sent) {
      captionSent = true;
    } else {
      if (S.cur === cur) {
        const mentionMeta = buildMentionMeta();
        if (rawResult.partial) {
          if (rawResult.partial.remaining) {
            if (typeof rebasePartialComposerState === "function" && typeof restoreComposerFromRebased === "function") {
              const rebased = rebasePartialComposerState(caption, rawResult.partial.remaining, mentionMeta, []);
              restoreComposerFromRebased($("msg-in"), rebased.text, rebased.mentions, rebased.entities);
            }
          } else {
            if (!$("msg-in") || !$("msg-in").textContent.trim()) S.mentions = [];
            else syncMentionsFromEditor($("msg-in"));
            if (typeof autosize === "function") autosize();
          }
        } else if (typeof restoreComposerFromRebased === "function") {
          restoreComposerFromRebased($("msg-in"), caption, mentionMeta, []);
        }
      }
      toast(failed.length ? ("Đã gửi " + ok + "/" + list.length + " tệp, còn " + failed.length + " tệp lỗi và chưa gửi được chú thích.") : ("Đã gửi " + ok + " tệp, chưa gửi được chú thích."), 5000);
      return { ok, failedCount: failed.length, captionSent: false };
    }
  }
  if (failed.length) {
    if (ok === 0 && caption && S.cur === cur && !(opts && opts.skipComposerRestore) && typeof restoreComposerFromRebased === "function" && $("msg-in")) {
      restoreComposerFromRebased($("msg-in"), caption, buildMentionMeta(), []);
    }
    const errMsg = ok > 0
      ? ("Đã gửi " + ok + "/" + list.length + " tệp, còn " + failed.length + " tệp lỗi: " + lastErr)
      : (failed.length === 1 ? ("Không gửi được “" + failed[0].name + "”: " + lastErr) : ("Không gửi được " + failed.length + " tệp: " + lastErr));
    setNotice(errMsg, true);
    toast(errMsg, 6000);
    return { ok, failedCount: failed.length, captionSent };
  }
  if (ok) { setNotice(""); toast("Đã gửi " + ok + " tệp."); } else $("toast").hidden = true;
  return { ok, failedCount: 0, captionSent };
}
let recStarting = false, cancelRecFn = null;
function cancelRecord() { if (cancelRecFn) cancelRecFn(); }
async function toggleRecord() {
  const btn = $("btn-rec");
  if (S.rec) { try { S.rec.stop(); } catch (e) { cancelRecord(); } return; }
  if (recStarting) return;
  if (micInsecure()) return toast(micBlockedMsg(), 9000);
  if (!window.MediaRecorder) return toast("Trình duyệt không hỗ trợ ghi âm.", 5000);
  if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) return toast(micBlockedMsg(), 5000);
  const recCur = S.cur;
  if (!recCur) return toast("Hãy mở một cuộc trò chuyện trước.");
  recStarting = true;
  let stream = null, timer = null, bar = null, startedRec = false;
  try {
    try { stream = await navigator.mediaDevices.getUserMedia({ audio: true }); }
    catch (e) { return toast("Không mở được micro: " + ((e && e.message) || e), 5000); }
    if (!S.cur || rowKey(S.cur) !== rowKey(recCur)) {
      stream.getTracks().forEach((t) => t.stop());
      return;
    }
    const mime = ["audio/webm;codecs=opus", "audio/webm", "audio/mp4"].find((m) => MediaRecorder.isTypeSupported(m));
    const rec = new MediaRecorder(stream, mime ? { mimeType: mime } : undefined), chunks = []; let cancelled = false; const started = Date.now();
    bar = h("div", { class: "recbar" }, h("span", { class: "rdot" }), h("span", { id: "rec-t" }, "00:00"), h("span", { style: "flex:1" }), h("button", { class: "link", type: "button", style: "color:inherit", onclick: () => { cancelled = true; rec.stop(); } }, "Huỷ"));
    let capHit = false;
    timer = setInterval(() => {
      const t = $("rec-t"); if (t) t.textContent = fmtDur((Date.now() - started) / 1000);
      if (!capHit && Date.now() - started >= MAX_VOICE_REC_MS) { capHit = true; try { rec.stop(); } catch (e) { /* onstop/cancel lo dọn */ } }     // trần thời lượng: dừng + gửi, không để khối ghi phình mãi trong RAM
    }, 500);
    $("msg-in").hidden = true; $("msg-in").after(bar); btn.replaceChildren(svg("stop")); btn.setAttribute("aria-label", "Dừng và gửi");
    const cleanupUi = () => {
      if (timer) { clearInterval(timer); timer = null; }
      if (stream) stream.getTracks().forEach((t) => t.stop());
      if (bar) bar.remove();
      $("msg-in").hidden = false;
      btn.replaceChildren(svg("mic")); btn.setAttribute("aria-label", "Ghi âm tin nhắn thoại");
      if (S.rec === rec) S.rec = null;
      cancelRecFn = null;
    };
    cancelRecFn = () => { cancelled = true; try { rec.stop(); } catch (e) { cleanupUi(); } };
    rec.ondataavailable = (e) => { if (e.data && e.data.size) chunks.push(e.data); };
    rec.onerror = () => { cancelled = true; cleanupUi(); toast("Lỗi khi ghi âm.", 4000); };
    rec.onstop = async () => {
      cleanupUi();
      if (cancelled || !chunks.length || !recCur) return;
      const tt = recCur.type === "group" ? "group" : "user";
      const recMime = rec.mimeType || mime || (chunks[0] && chunks[0].type) || "audio/webm";
      const blob = new Blob(chunks, { type: recMime }), form = new FormData();
      form.append("type", tt); form.append("file", new File([blob], "voice." + (blob.type.includes("mp4") ? "mp4" : "webm"), { type: blob.type }));
      toast("Đang chuyển sang AAC và gửi…", 60000);
      let r;
      try { r = await apiForm("/api/thread/" + encodeURIComponent(recCur.id) + "/sendvoice", form, 180000); } catch (e) { r = sendNetworkError(e); }
      if (!r || r.error) { const errText = (r && r.error) || NETWORK_ERR_MSG; if (S.cur && rowKey(S.cur) === rowKey(recCur)) setNotice("Lỗi gửi tin nhắn thoại: " + errText, true); toast("Lỗi gửi tin nhắn thoại: " + errText, 5000); return; }
      $("toast").hidden = true;
      if (S.cur && rowKey(S.cur) === rowKey(recCur)) setNotice("");
      if (r.message) {
        touchConv(tt, recCur.id, r.message, { open: Boolean(S.cur && rowKey(S.cur) === rowKey(recCur)) });
        if (S.cur && rowKey(S.cur) === rowKey(recCur)) { mergeMsgs([r.message], recCur); setStickBottom(true, { force: true }); if (typeof syncMsgsIncremental === "function") syncMsgsIncremental(); else renderMsgs(); if (isActivelyViewingBottom($("msgs"))) flushPendingSeen(); }
        renderList();
      }
    };
    S.rec = rec;
    rec.start();
    startedRec = true;
  } catch (e) {
    if (!startedRec) {
      if (timer) clearInterval(timer);
      if (stream) stream.getTracks().forEach((t) => t.stop());
      if (bar) bar.remove();
      $("msg-in").hidden = false;
      btn.replaceChildren(svg("mic")); btn.setAttribute("aria-label", "Ghi âm tin nhắn thoại");
      S.rec = null; cancelRecFn = null;
      toast("Không ghi âm được: " + ((e && e.message) || e), 5000);
    }
  } finally {
    recStarting = false;
  }
}
// Bảng emoji đầy đủ (emoji.js dùng chung với Tele): tìm kiếm, nhóm, dùng gần đây; chọn nhiều emoji liên tiếp, bấm ra ngoài hoặc Esc để đóng.
function insertAtCursor(text) { insertPlainTextAtCursor($("msg-in"), text); }
function toggleEmoji() {
  const open = document.getElementById("emoji-panel"); if (open) { open.__close(); return; }
  if (!window.Emoji) return toast("Không tải được bảng emoji.", 3000);
  Emoji.open({ anchor: $("btn-emoji"), keepOpen: true, onPick: insertAtCursor });
}

// ---- nhãn dán: tìm / gợi ý (zca-js) rồi bấm để gửi vào hội thoại đang mở ----------------------------------------------
let stickerTimer = null;
function closeStickers() { $("stickers").hidden = true; }
async function loadStickers(grid, url) {
  grid.replaceChildren(h("p", { class: "snote" }, "Đang tải…"));
  let r; try { r = await api(url); } catch (e) { r = { error: String(e) }; }
  if (r.error) return grid.replaceChildren(h("p", { class: "snote" }, "Không tải được nhãn dán: " + r.error));
  const items = r.items || [];
  if (!items.length) return grid.replaceChildren(h("p", { class: "snote" }, "Không có nhãn dán nào."));
  grid.replaceChildren(...items.map((it) => {
    const spec = cacheStickerItem(it) || stickerSpecFromObj(it);
    return h("button", { type: "button", title: it.text || "Nhãn dán", "aria-label": it.text || "Nhãn dán", onclick: () => sendSticker(it) },
      createStickerVisual(spec, { picker: true, alt: it.text || "", fallbackText: it.text || "Nhãn dán" }));
  }));
}
async function sendSticker(it) {
  if (!S.cur) return toast("Hãy mở một cuộc trò chuyện trước.");
  cacheStickerItem(it);
  closeStickers();
  let r;
  try { r = await api("/api/svc/send_sticker", "POST", { thread_id: S.cur.id, type: typeParam(), sticker_id: it.id, cate_id: it.cate_id, sticker_type: it.type }); } catch (e) { r = sendNetworkError(e); }
  if (!r || r.error) { const errText = (r && r.error) || NETWORK_ERR_MSG; setNotice("Lỗi gửi nhãn dán: " + errText, true); toast("Lỗi gửi nhãn dán: " + errText, 5000); return; }
  setNotice(""); toast("Đã gửi nhãn dán");
}
function toggleStickers() {
  const box = $("stickers"); if (!box.hidden) return closeStickers();
  if (!S.cur) return toast("Hãy mở một cuộc trò chuyện trước.");
  const grid = h("div", { class: "sgrid" });
  const q = h("input", { type: "search", placeholder: "Tìm nhãn dán…", "aria-label": "Tìm nhãn dán", oninput: () => { clearTimeout(stickerTimer); const v = q.value.trim(); stickerTimer = setTimeout(() => loadStickers(grid, v ? "/api/stickers/search?q=" + encodeURIComponent(v) : "/api/stickers/recommended"), 350); } });
  box.replaceChildren(q, grid); box.hidden = false; q.focus();
  loadStickers(grid, "/api/stickers/recommended");
}

// ---- bảng thông tin bên phải ---------------------------------------------------------------------------
// Khổ rộng: bảng bên phải bật/tắt bằng S.info. Khổ điện thoại: «Thông tin» là TRANG toàn màn hình (S.infoPage) như Ralo di động, có nút quay lại.
function syncInfo() {
  const app = $("app"), phone = root.dataset.bp === "phone";
  if (!S.cur || S.tab !== "chats" || !phone) S.infoPage = false;
  const on = S.info && S.tab === "chats" && !!S.cur && root.dataset.bp !== "phone", page = !!S.infoPage;
  app.dataset.info = on ? "on" : page ? "page" : "off"; $("btn-info").setAttribute("aria-pressed", String(phone ? page : !!S.info));
  if (on || page) renderInfo();
}
function closeInfoPage() { S.infoPage = false; S.info = false; syncInfo(); }
function infoSection(title, ...body) { return h("section", { class: "isec" }, h("h4", {}, title), ...body); }
function extractSafeLinks(text) {
  const s = String(text || "");
  const out = [];
  const matches = s.match(URL_RE);
  if (!matches) return out;
  for (let raw of matches) {
    raw = raw.replace(/[.,;!?]+$/, "");
    while (raw.endsWith(")")) {
      const open = (raw.match(/\(/g) || []).length;
      const close = (raw.match(/\)/g) || []).length;
      if (close > open) raw = raw.slice(0, -1).replace(/[.,;!?]+$/, "");
      else break;
    }
    try {
      const parsed = new URL(raw);
      if (parsed.protocol !== "http:" && parsed.protocol !== "https:") continue;
      out.push({ url: raw, host: parsed.hostname.replace(/^www\./, "") });
    } catch (e) { /* bỏ URL không hợp lệ */ }
  }
  return out;
}
function collectThreadMedia(msgs) {
  const media = [], files = [], links = [], seenLinks = new Set();
  for (let i = (msgs || []).length - 1; i >= 0; i--) {
    const m = msgs[i];
    if (!m || S.deleted.has(m._id) || S.recalled.has(m._id) || m.kind === "system") continue;
    const imgUrl = safeMediaHref(photoSrc(m) || m.file_url || m.thumb_url);
    if (isImageMsg(m) && imgUrl) {
      media.push({
        kind: "photo",
        id: m._id,
        src: imgUrl,
        thumb: safeMediaHref(photoSrc(m) || m.thumb_url || m.file_url) || imgUrl,
        name: m.file_name || "Ảnh",
        msg: m,
      });
    } else if (isVideoMsg(m) && (mediaSrc(m) || m.file_url || m.thumb_url || (m.raw && m.raw.content && m.raw.content.thumb))) {
      const rawVThumb = m.thumb_url || (m.raw && m.raw.content && m.raw.content.thumb) || "";
      media.push({
        kind: "video",
        id: m._id,
        src: safeMediaHref(mediaSrc(m) || m.file_url || ""),
        thumb: safeMediaHref(rawVThumb ? ((m._id && msgHasThread(m)) ? viewUrl(m, true) : rawVThumb) : ""),
        name: m.file_name || "Video",
        msg: m,
      });
    } else if (m.kind === "file") {
      const rec = fileRecOf(m), dl = rec && rec.status === "downloaded";
      const name = (rec && rec.file_name) || m.file_name || m.text || "Tệp";
      const size = m.file_size || (rec && rec.size_bytes) || 0;
      const dot = name.lastIndexOf(".");
      const rawExt = dot > 0 && dot < name.length - 1 ? name.slice(dot + 1).replace(/[^a-zA-Z0-9]/g, "").toUpperCase() : "";
      const ext = rawExt ? rawExt.slice(0, 5) : "FILE";
      const href = safeMediaHref(dl ? downloadUrl(m) : (mediaSrc(m) || m.file_url || ""));
      files.push({ id: m._id, name, size, ext, href, download: !!dl, time: fmtDT(m._t), msg: m });
    }
    if (m.text) {
      const isText = (m.kind || "text") === "text";
      for (const lk of extractSafeLinks(m.text)) {
        if (!isText && m.file_url && lk.url === m.file_url) continue;
        if (seenLinks.has(lk.url)) continue;
        seenLinks.add(lk.url);
        links.push({ url: lk.url, host: lk.host, title: m.text || lk.url, time: fmtDT(m._t), msgId: m._id });
      }
    }
  }
  return { media, files, links };
}
function renderInfoArchive(row) {
  const arch = collectThreadMedia(S.msgs);
  const tab = ["media", "files", "links"].includes(S.infoMediaTab) ? S.infoMediaTab : "media";
  const tabs = h("div", { class: "info-mtabs", role: "tablist" },
    h("button", { class: "info-mtab" + (tab === "media" ? " on" : ""), type: "button", role: "tab", "aria-selected": String(tab === "media"), onclick: () => { S.infoMediaTab = "media"; S.infoMediaAll = false; renderInfo(); } }, "Ảnh/Video (" + arch.media.length + ")"),
    h("button", { class: "info-mtab" + (tab === "files" ? " on" : ""), type: "button", role: "tab", "aria-selected": String(tab === "files"), onclick: () => { S.infoMediaTab = "files"; S.infoMediaAll = false; renderInfo(); } }, "Tệp (" + arch.files.length + ")"),
    h("button", { class: "info-mtab" + (tab === "links" ? " on" : ""), type: "button", role: "tab", "aria-selected": String(tab === "links"), onclick: () => { S.infoMediaTab = "links"; S.infoMediaAll = false; renderInfo(); } }, "Link (" + arch.links.length + ")"));
  const jump = (id) => {
    if (S.infoPage) { S.infoPage = false; syncInfo(); }
    scrollToMessage({ global_msg_id: id });
  };
  let body = null, total = 0, defLimit = 8;
  if (tab === "media") {
    total = arch.media.length;
    defLimit = 8;
    const shown = S.infoMediaAll ? arch.media : arch.media.slice(0, defLimit);
    body = shown.length ? h("div", { class: "igrid" }, shown.map((item) => {
      if (item.kind === "photo") {
        return h("a", {
          href: item.src || item.thumb || "#",
          target: "_blank",
          rel: "noopener",
          title: item.name || "Ảnh",
          onclick: (e) => openPhotoFromClick(e, item.msg),
        }, h("img", { src: item.thumb || item.src, alt: item.name || "Ảnh", loading: "lazy" }));
      }
      return h("button", {
        class: "vid-tile",
        type: "button",
        title: item.name || "Video",
        "aria-label": "Video: " + (item.name || "Video"),
        onclick: () => {
          if (item.id && S.msgs.some((m) => m._id === item.id)) jump(item.id);
          else if (item.src) window.open(item.src, "_blank", "noopener,noreferrer");
        },
      }, item.thumb ? h("img", { src: item.thumb, alt: item.name || "Video", loading: "lazy" }) : h("span", { class: "vid-ph" }, svg("video")), h("span", { class: "vid-badge", "aria-hidden": "true" }, "▶"));
    })) : h("p", { class: "inote" }, "Chưa có ảnh/video nào được tải trong cuộc trò chuyện này.");
  } else if (tab === "files") {
    total = arch.files.length;
    defLimit = 6;
    const shown = S.infoMediaAll ? arch.files : arch.files.slice(0, defLimit);
    body = shown.length ? h("div", { class: "imembers" }, shown.map((item) => {
      const linkProps = item.href
        ? (item.download
          ? { class: "ifile-a", href: item.href, download: item.name, title: item.name }
          : { class: "ifile-a", href: item.href, target: "_blank", rel: "noopener noreferrer", title: item.name })
        : null;
      return h("div", { class: "imember ifile-row" },
        h("span", { class: "fext" }, item.ext),
        h("div", { class: "ifile-main" },
          linkProps ? h("a", linkProps, item.name) : h("span", { class: "ifile-name" }, item.name),
          h("div", { class: "inote" }, [fmtSize(item.size), item.time].filter(Boolean).join(" · "))),
        item.id ? h("button", { class: "btn sm", type: "button", title: "Đi tới tin nhắn", onclick: () => jump(item.id) }, "Xem") : null);
    })) : h("p", { class: "inote" }, "Chưa có tệp nào.");
  } else {
    total = arch.links.length;
    defLimit = 6;
    const shown = S.infoMediaAll ? arch.links : arch.links.slice(0, defLimit);
    body = shown.length ? h("div", { class: "imembers" }, shown.map((item) => h("div", { class: "imember link-row" },
      h("div", { class: "link-main" },
        h("div", { class: "ldom" }, item.host),
        h("a", { class: "link-url", href: item.url, target: "_blank", rel: "noopener noreferrer" }, item.url),
        item.time ? h("div", { class: "inote" }, item.time) : null),
      item.msgId ? h("button", { class: "btn sm", type: "button", title: "Đi tới tin nhắn", onclick: () => jump(item.msgId) }, "Xem") : null))) : h("p", { class: "inote" }, "Chưa có liên kết nào.");
  }
  const toggleBtn = total > defLimit
    ? h("button", { class: "btn sm info-more-btn", type: "button", onclick: () => { S.infoMediaAll = !S.infoMediaAll; renderInfo(); } }, S.infoMediaAll ? "Thu gọn" : "Xem tất cả (" + total + ")")
    : null;
  const moreHistBtn = S.hasMore
    ? h("button", { class: "btn sm info-more-btn", type: "button", disabled: !!S.loadingMore, onclick: () => loadMoreHistory().then(() => { if (S.cur === row) syncInfo(); }) }, S.loadingMore ? "Đang tải…" : "Tải thêm tin cũ…")
    : null;
  const foot = (toggleBtn || moreHistBtn) ? h("div", { class: "info-arch-foot" }, toggleBtn, moreHistBtn) : null;
  return h("section", { class: "isec info-arch" }, tabs, body, foot);
}
function infoSubtitle(row) {
  if (row.type === "group") return "Nhóm";
  let base = "";
  if (isCloudRow(row)) base = "Cloud của tôi";
  else if (isBotRow(row)) base = "Zalo Bot · Đã xác thực";
  else if (isOaRow(row)) base = "Official Account · Đã xác thực";
  else {
    const c = S.conv[rowKey(row)] || {};
    base = (c.stranger || row.stranger) ? "Người lạ (không có trong danh bạ)" : "Bạn bè";
  }
  return row.description ? base + " · " + row.description : base;
}
function renderInfo(argRow) {
  const row = argRow || S.cur, box = $("info"); if (!row) return; const isGroup = row.type === "group";
  if (box && box.dataset) box.dataset.infoRenderSig = threadInfoRenderSig();
  const members = memberRows(row);
  if (isGroup) queueProfiles(members);
  if (isGroup && S.infoSub === "gsettings" && S.infoSubKey === rowKey(row)) {          // trang «Cài đặt nhóm» (như Ralo di động)
    return put(box, h("div", { class: "info-h sub" }, h("button", { class: "btn sm", type: "button", onclick: () => { S.infoSub = null; syncInfo(); } }, "← Quay lại"), h("span", {}, "Cài đặt nhóm")), infoGroupSettings(row));
  }
  if (isGroup && S.infoSub === "gmembers" && S.infoSubKey === rowKey(row)) {            // trang «Quản lý thành viên»
    return put(box, h("div", { class: "info-h sub" }, h("button", { class: "btn sm", type: "button", onclick: () => { S.infoSub = "gsettings"; syncInfo(); } }, "← Quay lại"), h("span", {}, "Quản lý thành viên")), infoGroupMembers(row));
  }
  const ex = infoExtras(row);
  const special = isSpecialRow(row);
  const web = isWebSession();
  const fullSub = infoSubtitle(row);
  put(box,
    h("div", { class: "info-h" }, h("button", { class: "icon-btn back", type: "button", "aria-label": "Quay lại", onclick: closeInfoPage }, svg("back")), isGroup ? "Thông tin nhóm" : "Thông tin hội thoại"),
    h("div", { class: "info-top" }, avatar(row, "xl"), h("div", { class: "info-name" }, displayName(row)),
      h("div", { class: "info-sub" }, fullSub),
      h("div", { style: "margin-top:.5rem;display:flex;justify-content:center;align-items:center;gap:.25rem" }, h("span", { class: "mono" }, row.id), h("button", { class: "icon-btn", type: "button", "aria-label": "Sao chép threadId", title: "Sao chép threadId", onclick: () => copyText(row.id, "threadId") }, svg("copy"))),
      h("div", { class: "info-acts" },
        (web || isGroup || special) ? null : h("button", { class: "iact", type: "button", disabled: !!S.calls.active, onclick: () => startCall(false) }, h("span", { class: "c" }, svg("phone")), "Gọi thoại"),
        (web || special) ? null : h("button", { class: "iact", type: "button", disabled: !!S.calls.active, onclick: () => startCall(true) }, h("span", { class: "c" }, svg("video")), isGroup ? "Gọi video nhóm" : "Gọi video"),
        h("button", { class: "iact", type: "button", "data-svc-shortcut": "info", onclick: () => openServicesForContext(row) }, h("span", { class: "c" }, svg("grid")), "Dịch vụ khác…")), ex.top),
    isGroup ? infoSection("Thành viên (" + (row.member_count || members.length) + ")", members.length ? h("div", { class: "imembers" }, members.map((m) => h("div", { class: "imember" }, avatar(m, "sm"), h("span", {}, displayName(m, { type: "user", id: m.id }))))) : h("p", { class: "inote" }, "Chưa tải được danh sách thành viên.")) : null,
    renderInfoArchive(row),
    ex.rest);
}

// ---- quản lý nhóm / hội thoại trong bảng «Thông tin» (đối chiếu màn hình «Thông tin» và «Cài đặt nhóm» của Ralo di động, 18/11/2026) ----
// Mọi thứ đi qua /api/svc/<dịch vụ> (đã kiểm thật). Giá trị cài đặt nhóm đối chiếu nhóm «AI Camera»: signAdminMsg=1 ↔ «Làm nổi tin nhắn…» bật, joinAppr=1 ↔ «Duyệt thành viên: Đã bật», 0 ↔ «Tất cả mọi người».
const GROUP_PERM = [["blockName", "Quyền sửa thông tin nhóm"], ["lockCreatePost", "Quyền tạo ghi chú, nhắc hẹn"], ["lockCreatePoll", "Quyền tạo bình chọn"], ["setTopicOnly", "Quyền ghim tin nhắn"], ["lockSendMsg", "Quyền gửi tin nhắn"]];   // 0 = tất cả mọi người, 1 = chỉ trưởng/phó nhóm
const GROUP_SW = [["signAdminMsg", "Làm nổi tin nhắn từ trưởng và phó nhóm"], ["enableMsgHistory", "Thành viên mới xem được tin gửi gần đây"]];
const GROUP_SW_MEMBERS = [["joinAppr", "Duyệt thành viên mới"], ["addMemberOnly", "Chỉ trưởng và phó nhóm được thêm thành viên"], ["lockViewMember", "Khoá xem danh sách thành viên"]];
const MUTE_CHOICES = [["Bật thông báo", 0], ["Tắt 1 giờ", 3600], ["Tắt 4 giờ", 14400], ["Tắt cho tới khi bật lại", -1]];
const svcOn = (row, action, extra) => svcRead(action, Object.assign({ thread_id: row.id, type: row.type === "group" ? "group" : "user" }, extra || {}));
const infoOf = (d, id) => (d && (d.gridInfoMap ? d.gridInfoMap[id] : d[id])) || null;
const rolesOf = (info) => ({ owner: String((info && info.creatorId) || ""), admins: ((info && info.adminIds) || []).map(String) });
const roleText = (id, rl) => (rl && (id === rl.owner ? "Trưởng nhóm" : rl.admins.includes(id) ? "Phó nhóm" : "")) || "";
const muteEntry = (d, row) => {
  const e = (((row.type === "group" ? d && d.groupChatEntries : d && d.chatEntries) || []).find((x) => String(x.id) === row.id));
  return e && (e.duration === -1 || e.startTime + e.duration > e.currentTime) ? e : null;
};
const settled = (p) => (p.status === "fulfilled" ? p.value : null);
function resetInfoCache() { S.xi = null; S.xs = null; S.xm = null; }
// Chạy một thao tác ghi: hỏi xác nhận (nếu có), báo kết quả, xoá bộ nhớ đệm rồi vẽ lại. Trả true nếu thành công.
async function infoAct(label, fn, confirmText) {
  if (confirmText && !(await uiConfirm(confirmText))) return false;
  try { await fn(); toast(label); resetInfoCache(); syncInfo(); return true; }
  catch (e) { toast("Không làm được: " + (e && e.message || e), 6000); return false; }
}
function swRow(label, on, off, run, note) {
  const i = h("input", { type: "checkbox", role: "switch", disabled: !!off }); i.checked = !!on;
  i.addEventListener("change", async () => { if (!(await run(i.checked))) i.checked = !i.checked; });
  return h("label", { class: "irow" }, h("span", {}, label, note ? h("small", {}, note) : null), i);
}
function selRow(label, options, cur, off, run) {
  const s = h("select", { disabled: !!off, "aria-label": label }, options.map(([t, v]) => h("option", { value: String(v) }, t))); s.value = String(cur);
  s.addEventListener("change", async () => { if (!(await run(Number(s.value)))) s.value = String(cur); });
  return h("label", { class: "irow" }, h("span", {}, label), s);
}
const btnRow = (label, onclick, cls) => h("button", { class: "irow btnrow" + (cls ? " " + cls : ""), type: "button", onclick }, h("span", {}, label), svg("chev"));
function muteRow(row, d) {
  const e = muteEntry(d, row);
  return selRow("Thông báo", MUTE_CHOICES, e ? (e.duration === -1 ? -1 : e.duration) : 0, false,
    (v) => infoAct(v ? "Đã tắt thông báo" : "Đã bật thông báo", async () => {
      await svcOn(row, "set_mute", { duration: v });
      if (typeof setLocalMute === "function") setLocalMute(row, v);
    }));
}
function parseDispositionFilename(headerVal) {
  if (!headerVal) return "";
  const utf8 = /filename\*=UTF-8''([^;\s]+)/i.exec(headerVal);
  if (utf8) {
    try { return decodeURIComponent(utf8[1]).replace(/[/\\:*?"<>|]+/g, "_"); } catch (e) { /* bỏ qua tên lỗi */ }
  }
  const plainMatch = /filename="?([^";\n]+)"?/i.exec(headerVal);
  return plainMatch ? plainMatch[1].trim().replace(/[/\\:*?"<>|]+/g, "_") : "";
}
async function downloadApiBlob(url, fallbackName) {
  const r = await fetch(url);
  if (r.status === 401) {
    const data = await r.json().catch(() => ({}));
    if (data.error === "chua_dang_nhap_app") { location.href = (window.__zIng || "") + "/login"; throw new Error("chua_dang_nhap_app"); }
    throw new Error((data && data.error) || "HTTP 401");
  }
  if (r.status === 423) { showPrivacyLock(); throw new Error("privacy_locked"); }
  if (!r.ok) {
    const data = await r.json().catch(() => null);
    throw new Error((data && (data.error || data.detail || data.message)) || ("HTTP " + r.status));
  }
  const disp = r.headers && typeof r.headers.get === "function" ? r.headers.get("Content-Disposition") : "";
  const fname = parseDispositionFilename(disp) || fallbackName || "ralo-download";
  const blob = await r.blob();
  const bUrl = URL.createObjectURL(blob);
  const a = h("a", { href: bUrl, download: fname });
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => { try { URL.revokeObjectURL(bUrl); } catch (e) { /* đã thu hồi */ } }, 1500);
  return fname;
}
function buildExportUrl(row, opts) {
  if (!row || !row.id) return "";
  const o = opts || {};
  const qs = new URLSearchParams();
  const pub = publicOrigin();
  const origin = pub || (location.origin && /^https?:\/\//i.test(location.origin) ? location.origin : "");
  if (origin) qs.set("origin", origin);
  qs.set("type", row.type === "group" ? "group" : "user");
  qs.set("format", o.format || "html");
  qs.set("tz_offset_min", String(-new Date().getTimezoneOffset()));
  if (o.from) qs.set("from", String(o.from));
  if (o.to) qs.set("to", String(o.to));
  return withAcct("/api/thread/" + encodeURIComponent(String(row.id)) + "/export?" + qs.toString());
}
function openExportModal(row) {
  if (!row || !row.id) return;
  const old = $("exp-dlg");
  if (old) { if (old._close) old._close(); else old.remove(); }
  const fmtSel = h("select", { id: "exp-format", "aria-label": "Định dạng xuất" },
    h("option", { value: "html", selected: true }, "HTML (mở xem trên trình duyệt)"),
    h("option", { value: "txt" }, "Văn bản thuần (.txt)"),
    h("option", { value: "json" }, "JSON (dữ liệu đầy đủ)"));
  const fromIn = h("input", { type: "date", id: "exp-from", "aria-label": "Từ ngày" });
  const toIn = h("input", { type: "date", id: "exp-to", "aria-label": "Đến ngày" });
  const statusEl = h("p", { class: "inote", id: "exp-status", role: "status" });
  let dlg;
  const closeDlg = () => { document.removeEventListener("keydown", onKey, true); if (dlg) dlg.remove(); };
  const isAlive = () => !!(dlg && dlg.parentNode && dlg.isConnected !== false);
  const dlBtn = h("button", { type: "button", class: "btn primary", id: "exp-download", onclick: async () => {
    const format = fmtSel.value || "html";
    const from = fromIn.value || "";
    const to = toIn.value || "";
    if (from && to && from > to) {
      statusEl.textContent = "Ngày bắt đầu phải trước hoặc bằng ngày kết thúc.";
      return;
    }
    const url = buildExportUrl(row, { format, from, to });
    const safeId = String(row.id).replace(/[^A-Za-z0-9_-]/g, "_");
    const fallbackName = "ralo-" + (row.type === "group" ? "nhom" : "hoi-thoai") + "-" + safeId + "." + format;
    dlBtn.disabled = true;
    statusEl.textContent = "Đang xuất hội thoại…";
    try {
      await downloadApiBlob(url, fallbackName);
      if (!isAlive()) return;
      closeDlg();
      toast("Đã tải tệp xuất hội thoại.");
    } catch (e) {
      if (e && (e.message === "chua_dang_nhap_app" || e.message === "privacy_locked")) { closeDlg(); return; }
      if (!isAlive()) return;
      statusEl.textContent = "Không xuất được: " + ((e && e.message) || e);
    } finally {
      if (isAlive()) dlBtn.disabled = false;
    }
  } }, "Tải xuống");
  const onKey = (e) => { if (e.key === "Escape") { e.preventDefault(); if (e.stopPropagation) e.stopPropagation(); closeDlg(); } };
  dlg = h("div", { class: "fwd-dlg", id: "exp-dlg", role: "dialog", "aria-modal": "true", "aria-label": "Xuất hội thoại" },
    h("div", { class: "fwd-box" },
      h("div", { class: "fwd-t" }, "Xuất hội thoại — " + displayName(row)),
      h("div", { class: "exp-grid" },
        h("div", { class: "field" }, h("label", { for: "exp-format" }, "Định dạng"), fmtSel),
        h("div", { class: "field" }, h("label", { for: "exp-from" }, "Từ ngày (tuỳ chọn)"), fromIn),
        h("div", { class: "field" }, h("label", { for: "exp-to" }, "Đến ngày (tuỳ chọn)"), toIn)),
      statusEl,
      h("div", { class: "wp-actions" },
        h("button", { type: "button", class: "btn", onclick: closeDlg }, "Đóng"),
        dlBtn)));
  dlg._close = closeDlg;
  document.body.append(dlg);
  document.addEventListener("keydown", onKey, true);
  fmtSel.focus();
}
const exportActionBtn = (row) => h("button", { class: "iact", type: "button", id: "btn-info-export", onclick: () => openExportModal(row) }, h("span", { class: "c" }, svg("download")), "Xuất hội thoại");
// Lấy dữ liệu và dựng hai phần: «top» (nút nhanh, nằm dưới tên) và «rest» (các mục bên dưới). Phần tử được giữ nguyên giữa các lần vẽ lại để thao tác dở (đang chọn) không bị dựng lại.
function infoExtras(row) {
  const key = rowKey(row), c = S.xi;
  if (c && c.key === key && Date.now() - c.at < 60000) return c;
  const x = { key, at: Date.now(), top: h("div", { class: "info-acts" }, exportActionBtn(row)), rest: h("div", { class: "ixtra" }, h("p", { class: "inote isec" }, "Đang tải cài đặt…")) };
  S.xi = x;
  buildExtras(row, x).catch((e) => { if (S.xi === x) put(x.rest, h("p", { class: "notice bad isec" }, "Không tải được: " + (e && e.message || e))); });
  return x;
}
async function buildExtras(row, x) {
  const g = row.type === "group", special = isSpecialRow(row), cloud = isCloudRow(row), oa = isOaRow(row);
  const [gi, mu, hi, bl, lk, bd] = (await Promise.allSettled([
    g ? svcOn(row, "get_group_info") : null, svcRead("get_mute"), svcRead("get_hidden_conversations"), (g || cloud) ? null : svcRead("get_block_list"),
    g ? svcOn(row, "get_group_link") : null, g ? svcOn(row, "get_list_board") : null, loadPins(true), g ? loadGroupPins(row, true) : null])).map(settled);
  if (S.xi !== x) return;                                            // đã có bản mới (đổi cuộc trò chuyện / vừa thao tác)
  const info = g ? infoOf(gi, row.id) : null, rl = info ? rolesOf(info) : null, mine = String(S.uid || "");
  const isAdmin = !!(rl && mine && (rl.owner === mine || rl.admins.includes(mine)));
  const hidden = JSON.stringify((hi && hi.threads) || []).includes(row.id);
  const muted = muteEntry(mu, row);
  if (mu && typeof applyMuteData === "function" && typeof muteSig === "function") {
    const prevMute = muteSig();
    applyMuteData(mu);
    if (muteSig() !== prevMute) {
      if (typeof renderBadges === "function") renderBadges();
      if (S.tab === "chats" && typeof renderList === "function") renderList();
    }
  }
  const quick = [];
  if (g) {
    quick.push(h("button", { class: "iact", type: "button", onclick: () => { S.infoSub = "gsettings"; S.infoSubKey = rowKey(row); S.xs = null; syncInfo(); } }, h("span", { class: "c" }, svg("cog")), "Cài đặt nhóm"));
    const grpAvatarBtn = h("button", { class: "iact", type: "button", id: "btn-change-group-avatar" }, h("span", { class: "c" }, svg("image")), "Đổi ảnh nhóm");
    const grpAvatarInput = h("input", { type: "file", id: "grp-avatar-file", accept: "image/jpeg,image/png,image/webp", hidden: true });
    grpAvatarBtn.addEventListener("click", () => grpAvatarInput.click());
    grpAvatarInput.addEventListener("change", async () => {
      const f = grpAvatarInput.files && grpAvatarInput.files[0];
      try {
        if (!f) return;
        if (!PHOTO.test(f.type)) { toast("Chỉ hỗ trợ ảnh JPEG, PNG hoặc WebP.", 5000); return; }
        if (f.size > 10 * 1024 * 1024) { toast("Ảnh vượt quá giới hạn 10 MB.", 5000); return; }
        if (!(await uiConfirm("Đổi ảnh đại diện nhóm “" + displayName(row) + "”? Mọi thành viên trong nhóm sẽ thấy ảnh mới."))) return;
        grpAvatarBtn.disabled = true;
        let dims = null;
        try { dims = typeof imageDims === "function" ? await imageDims(f) : null; } catch (e) { dims = null; }
        const form = new FormData();
        form.append("thread_id", String(row.id));
        form.append("type", "group");
        form.append("confirm", "true");
        if (dims && dims.w > 0 && dims.h > 0) {
          form.append("width", String(dims.w));
          form.append("height", String(dims.h));
        }
        form.append("file", f, f.name);
        const r = await apiForm("/api/svc/change_group_avatar", form);
        if (r && r.error) { toast("Không đổi được ảnh nhóm: " + r.error, 6000); return; }
        toast("Đã đổi ảnh đại diện nhóm.");
        resetInfoCache();
        syncInfo();
      } catch (e) {
        toast("Không đổi được ảnh nhóm: " + ((e && e.message) || e), 6000);
      } finally {
        grpAvatarInput.value = "";
        grpAvatarBtn.disabled = false;
      }
    });
    quick.push(grpAvatarBtn, grpAvatarInput);
  }
  else if (!cloud) quick.push(h("button", { class: "iact", type: "button", onclick: () => showProfile(row, x) }, h("span", { class: "c" }, svg("user")), "Xem trang cá nhân"));
  quick.push(h("button", { class: "iact", type: "button", onclick: () => infoAct(muted ? "Đã bật thông báo" : "Đã tắt thông báo", async () => {
    const dur = muted ? 0 : -1;
    await svcOn(row, "set_mute", { duration: dur });
    if (typeof setLocalMute === "function") setLocalMute(row, dur);
  }) }, h("span", { class: "c" }, svg("bell")), muted ? "Bật thông báo" : "Tắt thông báo"));
  if (!g && !special) quick.push(h("button", { class: "iact", type: "button", onclick: () => makeGroupWith(row) }, h("span", { class: "c" }, svg("userplus")), "Tạo nhóm"));
  if (cloud || oa) quick.push(h("button", { class: "iact", type: "button", onclick: () => syncCloudHistory(row) }, h("span", { class: "c" }, svg("refresh")), cloud ? "Đồng bộ Cloud" : "Đồng bộ lịch sử"));
  quick.push(exportActionBtn(row));
  put(x.top, quick);
  const out = [];
  if (g) {
    const link = lk && lk.link ? lk : null, on = !!(link && Number(link.enabled) !== 0);
    out.push(h("div", { class: "isec" }, h("h4", {}, "Link nhóm"),
      swRow(on ? "Đang bật" : "Đang tắt", on, !isAdmin, (v) => infoAct(v ? "Đã bật link nhóm" : "Đã tắt link nhóm", () => svcOn(row, v ? "enable_group_link" : "disable_group_link")), isAdmin ? "" : "Chỉ trưởng/phó nhóm đổi được"),
      on ? h("div", { class: "imember" }, h("span", { class: "mono", style: "flex:1;min-width:0;overflow-wrap:anywhere" }, link.link), h("button", { class: "btn sm", type: "button", onclick: () => copyText(link.link, "link nhóm") }, "Sao chép")) : null));
    const boardItems = (bd && Array.isArray(bd.items)) ? bd.items : null;
    const boardRows = (boardItems || []).map((item) => {
      const topicId = boardItemTopicId(item);
      const canToggle = !!topicId && Number.isFinite(Number(item && item.boardType));
      const title = boardItemTitle(item) || "Mục bảng tin";
      const pinned = canToggle && isBoardItemPinned(item);
      return h("div", { class: "irow board-row" },
        h("span", { class: "board-item", style: "flex:1;min-width:0" }, h("span", { class: "board-kind" }, boardItemTypeLabel(item) + ": "), title),
        canToggle ? h("button", {
          class: "btn sm" + (pinned ? " warn-btn" : ""),
          type: "button",
          "aria-label": (pinned ? "Bỏ ghim " : "Ghim ") + title,
          onclick: (e) => toggleBoardPin(row, item, e && e.currentTarget ? e.currentTarget : null),
        }, pinned ? "Bỏ ghim" : "Ghim") : null);
    });
    out.push(h("div", { class: "isec" }, h("h4", {}, "Bảng tin nhóm"),
      boardItems ? (boardItems.length ? h("div", { class: "board-list" }, boardRows) : h("p", { class: "inote" }, "Chưa có ghi chú, bình chọn hay tin ghim nào.")) : h("p", { class: "inote" }, "Không đọc được bảng tin.")));
  } else if (!special) {
    const common = S.groups.filter((gr) => (gr.member_ids || []).concat((gr.members || []).map((m) => (typeof m === "object" ? m.id || m.userId : m))).map(String).includes(row.id));
    const roleBox = h("div", { class: "imembers" }, common.length ? common.map((gr) => h("div", { class: "imember" }, avatar(gr, "sm"), h("span", { style: "flex:1;min-width:0" }, displayName(gr, { type: "group", id: gr.id })))) : h("p", { class: "inote" }, "Chưa có nhóm chung nào trong danh bạ đã tải."));
    out.push(h("div", { class: "isec" }, h("h4", {}, "Nhóm chung (" + common.length + ")"), roleBox));
    Promise.allSettled(common.slice(0, 8).map((gr) => svcOn(gr, "get_group_info"))).then((rs) => {
      if (S.xi !== x) return;
      put(roleBox, common.map((gr, i) => { const inf = rs[i] && rs[i].status === "fulfilled" ? infoOf(rs[i].value, gr.id) : null, r = rolesOf(inf);
        const me = roleText(String(S.uid), r), them = roleText(row.id, r);
        return h("div", { class: "imember" }, avatar(gr, "sm"), h("span", { style: "flex:1;min-width:0" }, h("div", {}, displayName(gr, { type: "group", id: gr.id })), inf ? h("small", { class: "inote" }, [me ? "Bạn là " + me.toLowerCase() : "", them ? (isRealName(row.name, row.id) ? row.name : "Người này") + " là " + them.toLowerCase() : ""].filter(Boolean).join(" · ")) : null)); }));
    });
    const sel = h("select", { "aria-label": "Chọn nhóm để thêm" }, common.length === S.groups.length ? [h("option", { value: "" }, "Không còn nhóm nào")] : [h("option", { value: "" }, "Chọn nhóm…"), ...S.groups.filter((gr) => !common.includes(gr)).map((gr) => h("option", { value: gr.id }, displayName(gr, { type: "group", id: gr.id })))]);
    out.push(h("div", { class: "isec" }, h("h4", {}, "Thêm " + (isRealName(row.name, row.id) ? row.name : "người này") + " vào nhóm"), h("div", { class: "irow" }, sel, h("button", { class: "btn sm", type: "button", onclick: () => { const gr = S.groups.find((q) => q.id === sel.value); if (!gr) return toast("Hãy chọn một nhóm."); infoAct("Đã thêm vào nhóm " + (gr.name || ""), () => svcOn(gr, "add_user_to_group", { member_id: row.id })); } }, "Thêm"))));
  }
  const blocked = !(g || cloud) && ((bl && (bl.profiles || bl.items)) || []).some((u) => String(u.userId || u.uid || u.id) === row.id);
  let blockRow = null;
  if (!g && !cloud) {
    const blockLabel = oa ? "Chặn tài khoản này" : "Chặn người này";
    blockRow = swRow(blockLabel, blocked, false, (v) => infoAct(
      v ? "Đã chặn" : "Đã bỏ chặn",
      () => (oa ? svcRead(v ? "block_o_a" : "unblock_o_a", { oaId: row.id }) : svcRead(v ? "block_user" : "unblock_user", { user_id: row.id })),
      v ? "Chặn " + displayName(row) + "? Họ không nhắn hay gọi được cho bạn." : ""
    ));
  }
  out.push(h("div", { class: "isec" },
    btnRow("Hình nền cuộc trò chuyện", () => openWallpaperPicker("chat")),
    muteRow(row, mu),
    swRow("Ghim hội thoại", isPinnedConv(row), false, (v) => infoAct(v ? "Đã ghim hội thoại" : "Đã bỏ ghim", async () => {
      await svcOn(row, "set_pinned_conversation", { pinned: v });
      const rk = rowKey(row);
      if (cloud || row.pinned_default) {
        if (v) S.unpinnedLocal.delete(rk);
        else S.unpinnedLocal.add(rk);
      }
      await loadPins(true);
      renderList();
    })),
    swRow("Ẩn trò chuyện", hidden, false, (v) => infoAct(v ? "Đã ẩn trò chuyện" : "Đã bỏ ẩn trò chuyện", () => svcOn(row, "set_hidden_conversations", { hidden: v }))),
    blockRow,
    btnRow("Xóa trò chuyện", () => infoAct("Đã xóa trò chuyện", () => svcOn(row, "delete_chat"), "Xóa toàn bộ trò chuyện này ở phía bạn? Không hoàn tác được."), "red"),
    g ? btnRow("Rời nhóm", () => infoAct("Đã rời nhóm", () => svcOn(row, "leave_group"), "Rời nhóm “" + displayName(row) + "”?"), "red") : null));
  put(x.rest, out);
}
async function showProfile(row, x) {
  try {
    const d = await svcRead("get_user_info", { user_id: row.id }), p = ((d && d.changed_profiles) || {})[row.id] || (d && d.unchanged_profiles && d.unchanged_profiles[row.id]) || {};
    const dob = p.sdob || (p.dob ? new Date(p.dob * 1000).toLocaleDateString("vi-VN") : "");
    const kv = [["Tên hiển thị", p.displayName || p.zaloName], ["Mã Ralo", p.userId], ["Tên người dùng", p.username], ["Số điện thoại", p.phoneNumber && "+" + p.phoneNumber], ["Giới tính", p.gender === 1 ? "Nữ" : p.gender === 0 ? "Nam" : ""], ["Ngày sinh", dob], ["Giới thiệu", p.status], ["Là bạn bè", p.isFr ? "Có" : "Không"]].filter(([, v]) => v);
    const sec = h("div", { class: "isec" },
      h("h4", {}, "Trang cá nhân",
        h("div", { style: "display:flex;gap:.375rem;align-items:center" },
          h("button", { class: "btn sm", type: "button", "data-svc-shortcut": "profile", onclick: () => openServicesForContext(row) }, "Dịch vụ khác…"),
          h("button", { class: "btn sm", type: "button", onclick: () => sec.remove() }, "Đóng"))),
      h("dl", { class: "kv" }, kv.flatMap(([k, v]) => [h("dt", {}, k), h("dd", {}, String(v))])));
    if (S.xi === x) x.rest.prepend(sec);
  } catch (e) { toast("Không đọc được hồ sơ: " + (e && e.message || e), 5000); }
}
async function makeGroupWith(row) {
  const name = await uiPrompt("Tên nhóm mới (gồm bạn và " + displayName(row) + "):", ""); if (!name || !name.trim()) return;
  infoAct("Đã tạo nhóm " + name.trim(), () => svcRead("create_group", { name: name.trim(), member_ids: row.id }));
}
// Đọc thông tin nhóm một lần rồi dùng chung cho hai trang phụ (Cài đặt nhóm / Quản lý thành viên).
async function loadGroupPage(row) {
  const [gi, bk] = (await Promise.allSettled([svcOn(row, "get_group_info"), svcOn(row, "get_group_blocked_members")])).map(settled);
  const info = infoOf(gi, row.id); if (!info) throw new Error("Không đọc được thông tin nhóm.");
  const rl = rolesOf(info), me = String(S.uid || ""), owner = rl.owner === me, admin = owner || rl.admins.includes(me);
  for (const m of info.currentMems || []) { const person = personOf(m, row); if (person.name || person.avatar) { S.people.set(person.id, person); S.profileUntil.set(person.id, Date.now() + 600000); } }
  trimPeople();
  const ids = (info.memberIds || []).map(String); queueProfiles(ids.map((id) => personOf(id, row)));
  return { info, st: info.setting || {}, rl, me, owner, admin, off: !admin, ids, blocked: (bk && bk.blocked_members) || [],
    nameOf: (id) => displayName(personOf(id, row), { type: "user", id }) };
}
const cachedPage = (slot, row, build) => {
  const key = rowKey(row), c = S[slot];
  if (c && c.key === key && Date.now() - c.at < 60000) return c.el;
  const el = h("div", {}, h("p", { class: "inote isec" }, "Đang tải…")), mine = S[slot] = { key, at: Date.now(), el };
  loadGroupPage(row).then((g) => { if (S[slot] === mine) build(el, g); }).catch((e) => { if (S[slot] === mine) put(el, h("p", { class: "notice bad isec" }, "Không tải được: " + (e && e.message || e))); });
  return el;
};
// Trang «Cài đặt nhóm» (chỉ nhóm). Trưởng/phó nhóm mới đổi được; người khác chỉ xem.
function infoGroupSettings(row) {
  return cachedPage("xs", row, (el, g) => {
    const { info, st, owner, off, ids, nameOf, me } = g, setKey = (k, v) => infoAct("Đã lưu", () => svcOn(row, "update_group_settings", { [k]: v }));
    const pend = info.pendingApprove && info.pendingApprove.uids || [];
    put(el,
      off ? h("p", { class: "inote isec" }, "Bạn không phải trưởng hay phó nhóm nên chỉ xem được cài đặt.") : null,
      h("div", { class: "isec" }, h("h4", {}, "Thiết lập tin nhắn"), GROUP_SW.map(([k, t]) => swRow(t, st[k], off, (v) => setKey(k, v ? 1 : 0)))),
      h("div", { class: "isec" }, h("h4", {}, "Thành viên"),
        btnRow("Quản lý thành viên (" + ids.length + ")", () => { S.infoSub = "gmembers"; S.gmTab = "all"; S.xm = null; syncInfo(); }),
        GROUP_SW_MEMBERS.map(([k, t]) => swRow(t, st[k], off, (v) => setKey(k, v ? 1 : 0), k === "joinAppr" && pend.length ? pend.length + " người đang chờ duyệt" : "")),
        owner ? h("div", { class: "irow" }, h("select", { id: "gs-owner", "aria-label": "Chọn trưởng nhóm mới" }, [h("option", { value: "" }, "Chuyển quyền trưởng nhóm cho…"), ...ids.filter((id) => id !== me).map((id) => h("option", { value: id }, nameOf(id)))]),
          h("button", { class: "btn sm danger", type: "button", onclick: () => { const v = document.getElementById("gs-owner").value; if (!v) return toast("Hãy chọn người nhận quyền."); infoAct("Đã chuyển quyền trưởng nhóm", () => svcOn(row, "change_group_owner", { member_id: v }), "Chuyển quyền trưởng nhóm cho " + nameOf(v) + "? Bạn sẽ không còn là trưởng nhóm."); } }, "Chuyển")) : null),
      h("div", { class: "isec" }, h("h4", {}, "Quyền của thành viên"), GROUP_PERM.map(([k, t]) => selRow(t, [["Tất cả mọi người", 0], ["Chỉ trưởng và phó nhóm", 1]], Number(st[k] || 0), off, (v) => setKey(k, v)))),
      owner ? h("div", { class: "isec" }, btnRow("Giải tán nhóm", async () => { if ((await uiPrompt("Giải tán nhóm là xóa nhóm với TẤT CẢ thành viên, không hoàn tác. Gõ đúng tên nhóm để xác nhận:")) === (info.name || row.name)) infoAct("Đã giải tán nhóm", () => svcOn(row, "disperse_group")); else toast("Tên nhóm không khớp, đã hủy."); }, "red")) : null);
  });
}
// Trang «Quản lý thành viên» (như Ralo di động): ba thẻ Tất cả / Trưởng và phó nhóm / Đã chặn, duyệt thành viên, vai trò từng người, thêm/mời ra/chặn/phó nhóm.
function infoGroupMembers(row) {
  return cachedPage("xm", row, (el, g) => {
    const { info, st, rl, me, owner, admin, off, ids, blocked, nameOf } = g, pend = (info.pendingApprove && info.pendingApprove.uids) || [];
    let q = "";
    const rank = (id) => (id === rl.owner ? 0 : rl.admins.includes(id) ? 1 : id === me ? 2 : 3);
    const person = (id) => h("div", { class: "imember" }, avatar(personOf(id, row), "sm"),
      h("span", { style: "flex:1;min-width:0" }, h("div", {}, id === me ? "Bạn" : nameOf(id)), roleText(id, rl) ? h("small", { class: "inote" }, roleText(id, rl)) : null),
      (id === me || id === rl.owner || !admin) ? null : [
        owner ? h("button", { class: "btn sm", type: "button", onclick: () => infoAct(rl.admins.includes(id) ? "Đã gỡ phó nhóm" : "Đã thêm phó nhóm", () => svcOn(row, rl.admins.includes(id) ? "remove_group_deputy" : "add_group_deputy", { member_id: id })) }, rl.admins.includes(id) ? "Gỡ phó nhóm" : "Làm phó nhóm") : null,
        h("button", { class: "btn sm danger", type: "button", onclick: () => infoAct("Đã mời ra khỏi nhóm", () => svcOn(row, "remove_user_from_group", { member_id: id }), "Mời " + nameOf(id) + " ra khỏi nhóm?") }, "Mời ra"),
        h("button", { class: "btn sm danger", type: "button", onclick: () => infoAct("Đã chặn khỏi nhóm", () => svcOn(row, "add_group_blocked_member", { user_ids: id }), "Chặn " + nameOf(id) + " khỏi nhóm? Họ bị đưa ra và không vào lại được.") }, "Chặn")]);
    const body = h("div", {});
    const draw = () => {
      const tab = S.gmTab || "all", list = ids.slice().sort((a, b) => rank(a) - rank(b));
      const nearly = (id) => !q || plain(nameOf(id)).includes(plain(q));
      const friends = S.friends.filter((f) => !ids.includes(f.id) && (!q || plain(f.name).includes(plain(q))));
      const addSel = h("select", { "aria-label": "Chọn người để thêm", disabled: !!(off && st.addMemberOnly) }, [h("option", { value: "" }, friends.length ? "Chọn người để thêm…" : "Không có ai để thêm"), ...friends.map((f) => h("option", { value: f.id }, displayName(f, { type: "user", id: f.id })))]);
      put(body,
        h("div", { class: "tabs", role: "tablist" }, [["all", "Tất cả"], ["admins", "Trưởng và phó nhóm"], ["blocked", "Đã chặn (" + blocked.length + ")"]].map(([k, t]) => h("button", { class: "tab" + (tab === k ? " on" : ""), type: "button", role: "tab", "aria-selected": String(tab === k), onclick: () => { S.gmTab = k; draw(); } }, t))),
        tab === "all" ? h("div", { class: "isec" }, swRow("Duyệt thành viên", st.joinAppr, off, (v) => infoAct("Đã lưu", () => svcOn(row, "update_group_settings", { joinAppr: v ? 1 : 0 })), pend.length ? pend.length + " người đang chờ duyệt (duyệt trên điện thoại)" : (st.joinAppr ? "Đã bật" : "Đang tắt"))) : null,
        tab === "blocked" ? h("div", { class: "isec" }, h("h4", {}, "Đã chặn khỏi nhóm (" + blocked.length + ")"), blocked.length ? blocked.map((u) => h("div", { class: "imember" }, h("span", { style: "flex:1;min-width:0" }, displayName(u, { type: "user", id: String(u.id || "") })), admin ? h("button", { class: "btn sm", type: "button", onclick: () => infoAct("Đã bỏ chặn", () => svcOn(row, "remove_group_blocked_member", { user_ids: String(u.id) })) }, "Bỏ chặn") : null)) : h("p", { class: "inote" }, "Chưa chặn ai khỏi nhóm."))
        : h("div", { class: "isec" }, h("h4", {}, (tab === "admins" ? "Trưởng và phó nhóm" : "Thành viên") + " (" + (tab === "admins" ? list.filter((id) => rank(id) < 2 || rl.admins.includes(id)).length : ids.length) + ")"),
          h("input", { type: "search", placeholder: "Tìm thành viên…", "aria-label": "Tìm thành viên", oninput: (e) => { q = e.target.value; draw(); const i = body.querySelector("input[type=search]"); if (i) { i.focus(); i.setSelectionRange(q.length, q.length); } } }),
          h("div", { class: "imembers", style: "max-height:none;margin-top:.5rem" }, list.filter((id) => nearly(id) && (tab !== "admins" || id === rl.owner || rl.admins.includes(id))).map(person)),
          tab === "all" ? h("div", { class: "irow" }, addSel, h("button", { class: "btn sm", type: "button", disabled: !!(off && st.addMemberOnly), onclick: () => { if (!addSel.value) return toast("Hãy chọn một người."); infoAct("Đã thêm thành viên", () => svcOn(row, "add_user_to_group", { member_id: addSel.value })); } }, "Thêm thành viên")) : null));
      if (q) { const i = body.querySelector("input[type=search]"); if (i) i.value = q; }
    };
    if (S.xm && S.xm.key === rowKey(row)) S.xm.refresh = draw;
    draw(); put(el, body);
  });
}

// ---- cuộc gọi ------------------------------------------------------------------------------------------------
const END_REASON = { ring_timeout: "Không ai nghe máy", user_end: "Đã kết thúc", server_rejected: "Máy chủ Ralo từ chối", superseded_by_new_call: "Bị thay bằng cuộc gọi mới", peer_ended: "Bên kia đã cúp", answered: "Đã nghe máy",
  answered_elsewhere: "Đã nghe ở thiết bị khác", rejected_elsewhere: "Đã từ chối ở thiết bị khác", busy: "Đang bận",
  missed: "Cuộc gọi nhỡ", peer_declined: "Bên kia từ chối", user_rejected: "Bạn đã từ chối", busy_rejected: "Đang có cuộc khác nên đã từ chối",
  web_incoming_only: "Cuộc gọi đến — nhận trên điện thoại/Zalo PC" };
// Loại lỗi cuộc gọi đi (server ghi error_kind, xem call_errors.py); chuỗi kỹ thuật gốc nằm ở c.detail.
const endText = (d) => END_REASON[d] || d || "";
// Loại lỗi cuộc gọi đi (server ghi error_kind, xem call_errors.py); chuỗi kỹ thuật gốc nằm ở c.detail.
const ERROR_KIND = { already_answered: "Cuộc gọi đã được nghe ở nơi khác", server_rejected: "Ralo từ chối cuộc gọi", timeout: "Hết thời gian chờ Ralo", network: "Lỗi mạng tới Ralo", unknown: "Lỗi không rõ" };
const callResult = (c) => (c.error_kind ? (ERROR_KIND[c.error_kind] || "Lỗi") : endText(c.detail) || c.status);
function syncCallButtons() {
  const web = typeof isWebSession === "function" && isWebSession(), busy = !!S.calls.active, row = S.cur;
  const special = row && typeof isSpecialRow === "function" ? isSpecialRow(row) : false, isGroup = row ? row.type === "group" : false;
  for (const [btn, hideForRow, label] of [
    [$("btn-call"), isGroup || special, "Gọi thoại"],
    [$("btn-video"), special, "Gọi video"],
  ]) {
    if (!btn) continue;
    if (web) btn.hidden = true;
    else if (row) btn.hidden = hideForRow;
    btn.disabled = web || busy;
    btn.title = web ? WEB_CALL_TOOLTIP : label;
  }
}
async function loadCalls() {
  let d; try { d = await api("/api/calls"); } catch (e) { return; }
  if (d.error) return;
  const nextActive = d.active || null, nextCalls = d.calls || [];
  const nextJson = JSON.stringify({ active: nextActive, calls: nextCalls });
  const prev = S.calls.active; S.calls = { active: nextActive, calls: nextCalls };
  const inc = S.calls.active;
  if (inc && inc.direction === "in" && inc.status === "incoming" && S.ringId !== String(inc.call_id)) { S.ringId = String(inc.call_id); beep(); }
  if (prev && !S.calls.active) { const done = S.calls.calls.find((c) => String(c.call_id) === String(prev.call_id)); toast("Cuộc gọi với " + peerName(prev) + " đã kết thúc" + (done && done.detail ? ": " + endText(done.detail) : "."), 5000); }
  $("dot-calls").hidden = !S.calls.active;
  if (!prev && !S.calls.active && nextJson === S._callsJson) return;
  S._callsJson = nextJson;
  renderCallCard(); syncCallButtons();
  if (S.cur && S.info && Boolean(prev) !== Boolean(S.calls.active)) syncInfo();
  if (S.tab === "calls") { renderCallRows($("list")); renderCallsPage(); }
}
// ---- Chọn thiết bị khi GỌI ĐI từ app: «Thiết bị này» (máy đang mở WebUI) | «Nhập URL» | «Thiết bị Home Assistant» (danh mục) | «Theo automation» (không áp gì, automation lo) ----
const CALLDEV_KEY = "zalo-calldev", CALLDEV_KEY_IN = "zalo-calldev-in";       // gọi ĐI / tự bấm NGHE trên app: hai bộ lựa chọn nhớ riêng
const CALLDEV_KINDS = [["mic", "Mic gửi đi", "mic"], ["speaker", "Loa nhận tiếng", "speaker"], ["camera", "Camera gửi đi", "video"]];       // [khoá, nhãn, target gửi cho máy chủ]
const callDevSaved = (inc) => { try { const v = JSON.parse(localStorage.getItem(inc ? CALLDEV_KEY_IN : CALLDEV_KEY) || "{}"); return v && typeof v === "object" ? v : {}; } catch (e) { return {}; } };
const callDevSave = (v, inc) => { try { localStorage.setItem(inc ? CALLDEV_KEY_IN : CALLDEV_KEY, JSON.stringify(v)); } catch (e) { /* riêng tư */ } };
function callDevCleanChoice(c) {          // chỉ nhận đúng dạng {mode, value}; chế độ lạ ⇒ theo automation
  const mode = c && ["browser", "url", "ha", "auto", "off"].includes(c.mode) ? c.mode : "auto", value = typeof (c && c.value) === "string" ? c.value.trim() : "";
  if ((mode === "url" || mode === "ha") && !value) return { mode: "auto", value: "" };
  if (mode === "url" && !/^(rtsp|rtsps|http|https):\/\//i.test(value)) return { mode: "auto", value: "" };
  return { mode, value: mode === "url" || mode === "ha" ? value : "" };
}
async function loadHaDevices() { try { const r = await api("/api/settings/ha_devices"); if (r && !r.error && r.devices) S.haDev = r.devices; else S.haDev = S.haDev || { mic: [], speaker: [], camera: [] }; } catch (e) { S.haDev = S.haDev || { mic: [], speaker: [], camera: [] }; } return S.haDev; }
function macDefaultChoices(video) {
  return {
    mic: { mode: "browser", value: "" },
    speaker: { mode: "browser", value: "" },
    camera: { mode: video ? "browser" : "off", value: "" },
  };
}
function pickCallDevices(video, incoming) {          // Promise<{mic,speaker,camera,remember}|null>; null = huỷ. incoming = tự bấm NGHE trên app: người nghe quyết định, không có «Theo automation» (có «Không nối thiết bị»)
  if (isMacDesktop()) return Promise.resolve(macDefaultChoices(video));
  return new Promise((resolve) => {
    const saved = callDevSaved(incoming), cat = S.haDev || { mic: [], speaker: [], camera: [] }, rows = [], kinds = CALLDEV_KINDS.filter(([k]) => k !== "camera" || video);
    for (const [k, label] of kinds) {
      const cur = callDevCleanChoice(saved[k] || (incoming ? { mode: "browser" } : null)), list = cat[k] || [];
      const mode = h("select", { id: "cd-" + k, "aria-label": label },
        incoming ? h("option", { value: "off", selected: cur.mode === "off" }, "Không nối thiết bị") : h("option", { value: "auto", selected: cur.mode === "auto" }, "Theo automation Home Assistant"),
        h("option", { value: "browser", selected: cur.mode === "browser" }, "Thiết bị này (máy đang mở WebUI)"),
        h("option", { value: "url", selected: cur.mode === "url" }, "Nhập URL"),
        list.length ? h("option", { value: "ha", selected: cur.mode === "ha" }, "Thiết bị Home Assistant") : null);
      const url = h("input", { type: "text", id: "cd-" + k + "-url", placeholder: k === "speaker" ? "http://… (loa)" : "rtsp:// hoặc http://", spellcheck: "false", autocomplete: "off", value: cur.mode === "url" ? cur.value : "" });
      const ha = h("select", { id: "cd-" + k + "-ha", "aria-label": label + " Home Assistant" }, list.map((d) => h("option", { value: d.id, selected: cur.mode === "ha" && cur.value === d.id }, d.name || d.label || "Thiết bị")));
      const sync = () => { url.hidden = mode.value !== "url"; ha.hidden = mode.value !== "ha"; }; mode.addEventListener("change", sync); sync();
      rows.push({ k, node: h("div", { class: "field" }, h("label", { for: "cd-" + k }, label), mode, url, ha), mode, url, ha });
    }
    const remember = h("input", { type: "checkbox", id: "cd-remember", checked: !!saved.skip });
    const note = h("p", { class: "inote", role: "alert" }), done = (v) => { dlg.remove(); document.removeEventListener("keydown", onKey, true); resolve(v); };
    const onKey = (e) => { if (e.key === "Escape") { e.stopPropagation(); done(null); } };
    const go = () => {
      const out = {};
      for (const r of rows) {
        const m = r.mode.value, raw = m === "url" ? r.url.value : m === "ha" ? r.ha.value : "";
        const c = callDevCleanChoice({ mode: m, value: raw });
        if (m === "url" && c.mode !== "url") { note.textContent = "Nhập URL RTSP hoặc HTTP hợp lệ cho «" + r.k + "»."; r.url.focus(); return; }
        out[r.k] = c;
      }
      callDevSave({ ...saved, ...out, skip: remember.checked }, incoming);
      done({ ...out, remember: remember.checked });
    };
    const dlg = h("div", { class: "fwd-dlg", id: "calldev-dlg", role: "dialog", "aria-modal": "true", "aria-label": "Thiết bị cuộc gọi" },
      h("div", { class: "fwd-box calldev-box" }, h("div", { class: "fwd-t" }, incoming ? "Thiết bị để nghe cuộc gọi này" : "Thiết bị cho cuộc gọi này"),
        h("p", { class: "inote" }, incoming ? "Bạn tự nghe trên app nên bạn chọn thiết bị. Áp dụng ngay sau khi nghe máy." : "Áp dụng sau khi bên kia nghe máy. «Theo automation» = không đổi gì, automation của Home Assistant tự nối."),
        h("div", { class: "calldev-rows" }, ...rows.map((r) => r.node)),
        h("label", { class: "irow" }, h("span", {}, "Nhớ lựa chọn, lần sau gọi luôn (đổi trong cuộc gọi)"), remember), note,
        h("div", { class: "wp-actions" }, h("button", { type: "button", class: "btn", id: "cd-cancel", onclick: () => done(null) }, "Huỷ"), h("button", { type: "button", class: "btn primary", id: "cd-go", onclick: go }, incoming ? (video ? "Nghe video" : "Nghe") : (video ? "Gọi video" : "Gọi")))));
    document.body.append(dlg); document.addEventListener("keydown", onKey, true);
    const first = dlg.querySelector("select"); if (first) first.focus();
  });
}
// Sau khi bên kia nghe máy: áp lựa chọn của cuộc gọi ĐI (một lần cho mỗi cuộc). browser = bật luồng của máy này; url/ha = gửi cho máy chủ; auto = không làm gì.
async function applyCallDevices(a) {
  const p = S.pendDev; if (!p || p.done || p.peer !== String(a.thread_id)) return; p.done = true; S.pendDev = null;
  for (const [k, label, target] of CALLDEV_KINDS) {
    const c = p.choices[k]; if (!c || c.mode === "auto" || c.mode === "off") continue;
    if (k === "camera" && a.type !== "video") continue;
    if (c.mode === "browser") { if (k === "mic") startBrowserMic(); else if (k === "speaker") startListen(); else startBrowserCam(); continue; }
    const body = { call_id: a.call_id, action: "start", target, ...(c.mode === "url" ? { source: c.value } : { ha_device: c.value }) };
    try {
      const r = await api(target === "video" ? "/api/call/video" : "/api/call/media", "POST", body);
      if (r && (r.error || r.ok === false)) {
        // Thiết bị HA đã chọn không còn trong danh mục (unavailable/đã xoá): báo rõ và để automation lo, không im lặng.
        if (c.mode === "ha" && r.error === "thiet_bi_ha_khong_co_trong_danh_sach") toast("Thiết bị Home Assistant đã chọn cho «" + label + "» hiện không khả dụng — tạm theo automation.", 7000);
        else toast("Không nối được " + label + ": " + mediaErr(r.error), 6000);
      }
    }
    catch (e) { toast("Lỗi mạng khi nối " + k, 4000); }
  }
  refreshCallMedia();
}
async function startCall(video) {
  if (isWebSession()) { toast(WEB_CALL_TOOLTIP, 5000); return; }
  const row = S.cur; if (!row || isSpecialRow(row) || S.calls.active || S.dialing) return;      // S.dialing: bấm Gọi lần hai khi yêu cầu đầu chưa về → trước đây gọi chồng hai cuộc
  S.dialing = true;
  try {
    let choices = null;
    if (isMacDesktop()) {
      choices = macDefaultChoices(video);
    } else {
      const saved = callDevSaved();
      if (saved.skip) { choices = {}; for (const [k] of CALLDEV_KINDS) choices[k] = callDevCleanChoice(saved[k]); }
      else {
        await loadHaDevices();                                            // danh mục thiết bị HA LUÔN lấy mới (thiết bị đổi liên tục, có lúc unavailable); cửa sổ video mở sau cú bấm «Gọi» của hộp
        const pick = await pickCallDevices(video);                       // hộp phủ toàn màn hình; S.dialing vẫn bật nên không mở hộp thứ hai
        if (!pick) return; choices = pick;
      }
    }
    S.pendDev = { peer: String(row.id), choices, done: false };
    await startCallInner(video, row);
  } finally { S.dialing = false; }
}
async function startCallInner(video, row) {
  if (video && callWinPref()) openCallWindow();       // phải mở NGAY trong lúc bấm (trước mọi await) thì trình duyệt mới cho phép cửa sổ bật lên
  const type = row.type === "group" ? "group" : video ? "video" : "user";
  toast("Đang gọi " + displayName(row) + "…");
  // Nhóm: gọi VIDEO nhóm (typeRequest 6) và đổ chuông ĐỦ thành viên (member_ids = topMember + memberIds + currentMems; topMember chỉ là danh sách rút gọn).
  const partners = (row.member_ids && row.member_ids.length >= (row.members || []).length ? row.member_ids : row.members) || [];
  const r = await api("/api/call/request", "POST", { callee_id: row.id, type, video: row.type === "group" || video, peer_name: isRealName(row.name, row.id) ? row.name : "", partners });
  if (r.error) return toast("Không gọi được: " + callErrText(r.error), 6000);
  if (r.request_sent === false) toast("Đã gửi yêu cầu nhưng bước 2 chưa gửi được: " + (r.request_error || "không rõ"), 7000);
  await loadCalls();
}
let answering = false;
async function answerCall(a) {
  if (isWebSession()) { toast(WEB_CALL_TOOLTIP, 5000); return; }
  // Tự bấm NGHE trên app (không qua automation): người nghe quyết định thiết bị. Cuộc gọi nhóm app chỉ báo nên không hỏi.
  if (!a || answering) return;
  answering = true;
  try {
    let choices = null;
    if (a && a.type !== "group") {
      if (isMacDesktop()) {
        choices = macDefaultChoices(a.type === "video");
      } else {
        const saved = callDevSaved(true);
        await loadHaDevices();
        if (saved.skip) { choices = {}; for (const [k] of CALLDEV_KINDS) choices[k] = callDevCleanChoice(saved[k] || { mode: "browser" }); }
        else { choices = await pickCallDevices(a.type === "video", true); if (!choices) return; }
      }
    }
    if (a && a.type === "video" && callWinPref()) openCallWindow(a.account ? String(a.account) : undefined);
    if (choices) S.pendDev = { peer: String(a.thread_id), choices, done: false };
    const r = await api("/api/call/answer", "POST", { call_id: a.call_id });
    if (r.error || r.ok === false) toast("Không nghe máy được: " + callErrText(r.error || r.detail), 6000);
    await loadCalls();
  } finally { answering = false; }
}
async function rejectCall(a) {
  if (isWebSession()) { toast(WEB_CALL_TOOLTIP, 5000); return; }
  const r = await api("/api/call/reject", "POST", { call_id: a.call_id });
  if (r.error || r.ok === false) toast("Không từ chối được: " + callErrText(r.error || r.detail), 6000);
  await loadCalls();
}
// Nút bật/tắt mic, loa, camera của cuộc gọi: điều khiển THIẾT BỊ TRONG NHÀ (mic/loa R1, camera) qua /api/call/media và /api/call/video.
const FFMPEG_MISSING_MSG = "Thiếu ffmpeg — không gửi/nhận được hình";
S.cm = { id: "", mic: false, speaker: false, video: false, ffmpegMissing: false, busy: "", gain: { mic: 100, speaker: 100 }, bmic: false, bcam: false, listen: false, loaded: false, t0: 0, pollT: 0, camDiag: null, devMenu: "" };
function isVideoFfmpegMissing(a) {
  return !!(
    ((!a || !S.cm.id || S.cm.id === String(a.call_id)) && S.cm && S.cm.ffmpegMissing)
    || (a && (
      (a.media && (a.media.ffmpeg_missing || a.media.video_error === "video_ffmpeg_missing" || (a.media.video && a.media.video.error === "video_ffmpeg_missing")))
      || (a.diag && a.diag.video_ffmpeg_missing)
    ))
  );
}
// CỔNG THAO TÁC của cuộc gọi: cụm nút Mic / Loa / Camera / âm lượng CHỈ hiện khi (1) đã có trạng thái thật của cuộc này từ máy chủ và (2) máy chủ báo xong việc tự nối thiết bị
// theo quy tắc (media.settling = false). Trước đây nút hiện ngay lúc bên kia nghe máy với trạng thái «tắt» đoán mò, trong khi HA còn đang nối mic/loa/camera: bấm nhanh thì bật chồng
// lên bản tự nối → «không bật được» / luồng bật hai lần. Không thêm độ trễ cố định: chờ ĐÚNG sự kiện «xong» (đo 17/11: 0,1 s khi không có camera, ~2,1 s khi có camera). «Kết thúc» luôn hiện.
// (3) cuộc gọi đã NỐI THẬT với Ralo: đã nhận gói media đầu tiên của bên kia (rtp_rx trừ gói bị loại > 0). Không thấy trong OPS_CONNECT_FALLBACK_MS thì vẫn hiện (cuộc gọi không treo ở dòng chờ).
const OPS_CONNECT_FALLBACK_MS = 6000;
function mediaConnected(a) { const mc = a.media && a.media.counters; return !!mc && (((mc.rtp_rx || 0) - (mc.rtp_rx_dropped || 0)) > 0 || (mc.p2p_media_rx || 0) > 0); }
function opsReady(a) {
  return S.cm.id === String(a.call_id) && S.cm.loaded && !!a.media && !a.media.settling
    && (mediaConnected(a) || performance.now() - S.cm.t0 > OPS_CONNECT_FALLBACK_MS);
}
window.__opsTiming = window.__opsTiming || [];
function markOpsReady(a) {
  if (!S.cm.t0 || S.cm.logged === S.cm.id) return;
  S.cm.logged = S.cm.id; const ms = Math.round(performance.now() - S.cm.t0);
  window.__opsTiming.push({ call: S.cm.id, ready_ms: ms }); if (window.__opsTiming.length > 50) window.__opsTiming.shift();
  try { console.debug("[ops] cuộc " + S.cm.id + ": cụm nút sẵn sàng sau " + ms + " ms kể từ lúc nghe máy"); } catch (e) { /* ignore */ }
}
function applyCm(id, r) {
  const on = (x) => !!x && x.alive !== false && !x.idle;      // bộ gửi im lặng chỉ giữ luồng, không phải mic đang bật
  const normGain = (v) => v == null ? 100 : (Number.isFinite(Number(v)) ? Number(v) : 100);
  const prevId = S.cm.id;
  S.cm = Object.assign(S.cm, { id: String(id), mic: on(r.mic), speaker: on(r.speaker), video: on(r.video) });
  if (r && typeof r === "object" && ("ffmpeg_missing" in r || "video_error" in r || "video" in r)) {
    S.cm.ffmpegMissing = !!(r.ffmpeg_missing || r.video_error === "video_ffmpeg_missing" || (r.video && r.video.error === "video_ffmpeg_missing"));
  } else if (prevId && prevId !== String(id)) {
    S.cm.ffmpegMissing = false;
  }
  if (r.gain && typeof r.gain === "object") S.cm.gain = { mic: normGain(r.gain.mic), speaker: normGain(r.gain.speaker) };
  renderCallCard();
}
async function refreshCallMedia() {
  const a = S.calls.active; if (!a || S.cm.busy) return;
  try { const r = await api("/api/call/media", "POST", { call_id: a.call_id, action: "status" }); if (!r.error && r.ok !== false) applyCm(a.call_id, r); } catch (e) { /* mạng: thử lại lần sau */ }
  if (S.cm.id === String(a.call_id) && !S.cm.loaded) { S.cm.loaded = true; renderCallCard(); }       // đã hỏi xong (được hay lỗi): không treo cổng mãi vì một lần hỏi hỏng
}
// Tăng/giảm âm lượng mic hoặc loa của cuộc gọi bằng phần mềm (mỗi lần bấm ±10%, 0–300%): hoạt động cả khi loa R1 không nghe lệnh set_volume.
async function changeGain(target, step) {
  const a = S.calls.active; if (!a) return;
  try {
    const r = await api("/api/call/media", "POST", { call_id: a.call_id, action: "gain", target, step });
    if (r.error || r.ok === false) { toast("Không chỉnh được âm lượng " + (target === "mic" ? "mic" : "loa") + ": " + (r.error || "lỗi"), 4000); return; }
    S.cm.gain = Object.assign({}, S.cm.gain, r.gain || {}); renderCallCard();
  } catch (e) { toast("Lỗi mạng khi chỉnh âm lượng", 4000); }
}
// Lỗi thiếu thiết bị của cuộc gọi: nói bằng lời thường (thiết bị do quy tắc/automation chọn, không còn mặc định).
const MEDIA_ERR = { chua_co_camera: "chưa có camera — quy tắc (automation) của người này chưa chọn camera", chua_co_mic_url: "chưa có mic — quy tắc (automation) của người này chưa chọn mic", chua_co_speaker_url: "chưa có loa — quy tắc (automation) của người này chưa chọn loa", no_live_transport: "cuộc gọi chưa sẵn sàng", no_live_call: "không có cuộc gọi đang diễn ra", upgrade_video_unsupported: "Zalo không hỗ trợ chuyển cuộc gọi thoại sang video", video_ffmpeg_missing: FFMPEG_MISSING_MSG, khong_tim_thay_ffmpeg: FFMPEG_MISSING_MSG };
const mediaErr = (e) => MEDIA_ERR[e] || e || "lỗi";
// ---- mic và loa CỦA MÁY ĐANG MỞ WEBUI (điện thoại / máy tính) — khác «Mic nhà / Loa nhà» (thiết bị trong nhà do quy tắc chọn) ----
// Mic: getUserMedia → PCM16 16 kHz → POST mỗi 100 ms vào /api/call/audio/in/<call_id>. Nghe: <audio> phát luồng WAV /api/call/audio/out/<token> (token nằm ở media.audio_token).
// Trình duyệt CHỈ cho dùng mic trên HTTPS hoặc localhost: mở app bằng http://IP:8090 trên điện thoại thì bị chặn → báo rõ lý do thay vì im lặng.
let bmic = null, bmicStarting = false, bmicGen = 0, listenEl = null;
const MIC_CHUNK = 640;                       // 40 ms @16 kHz
const micInsecure = () => window.isSecureContext === false;
const micBlockedMsg = () => (micInsecure() ? "Trình duyệt chặn micro trên HTTP thường — chỉ cho phép dùng mic qua HTTPS (thanh bên Home Assistant / Ingress, reverse proxy) hoặc localhost." : "Trình duyệt không hỗ trợ dùng mic.");
function stopBrowserMic() {
  bmicGen++;
  if (bmic) { try { bmic.proc.disconnect(); bmic.src.disconnect(); } catch (e) { /* đã đóng */ } bmic.stream.getTracks().forEach((t) => t.stop()); bmic.ctx.close().catch(() => {}); bmic = null; }
  if (S.cm.bmic) { S.cm.bmic = false; renderCallCard(); }
}
async function startBrowserMic() {
  const a = S.calls.active; if (!a || bmic || bmicStarting) return;
  if (micInsecure()) return toast(micBlockedMsg(), 9000);
  if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) return toast(micBlockedMsg(), 9000);
  const id = a.call_id, gen = ++bmicGen;
  bmicStarting = true;
  let stream = null, ctx = null;
  try {
    try { stream = await getMedia("mic", { audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true } }); }
    catch (e) {
      if (e && e.name === "NotAllowedError") reportMacPermissionDenied("mic");
      return toast("Không mở được mic: " + (e && e.name === "NotAllowedError" ? "bạn chưa cho phép dùng mic cho trang này." : (e.message || e)), 7000);
    }
    const cur = S.calls.active;
    if (gen !== bmicGen || !cur || cur.call_id !== id || bmic) {
      stream.getTracks().forEach((t) => t.stop());
      return;
    }
    const Ctx = window.AudioContext || window.webkitAudioContext; ctx = new Ctx();
    if (ctx.state === "suspended") await ctx.resume().catch(() => {});
    const cur2 = S.calls.active;
    if (gen !== bmicGen || !cur2 || cur2.call_id !== id || bmic) {
      stream.getTracks().forEach((t) => t.stop());
      ctx.close().catch(() => {});
      return;
    }
    const src = ctx.createMediaStreamSource(stream), proc = ctx.createScriptProcessor(1024, 1, 1);
    const ratio = ctx.sampleRate / 16000; let pending = new Int16Array(0), micErrs = 0, micLastWarn = 0, lastErrKey = "";
    const reportMicErr = (key, msg, fatal) => {
      const now = Date.now();
      if (fatal || key !== lastErrKey || now - micLastWarn > 4000) { toast(msg, 5000); micLastWarn = now; lastErrKey = key; }
      if (fatal || micErrs >= 5) stopBrowserMic();
    };
    // Khung 40 ms (640 mẫu @16 kHz; trước 100 ms) + MỘT yêu cầu bay tại một thời điểm: khung đang gửi dở thì giữ ĐÚNG MỘT khung mới nhất (bỏ cũ hơn)
    // rồi gửi ngay khi xong — không dồn hàng đợi, không gửi song song làm đảo thứ tự ⇒ mic sang điện thoại ít trễ.
    let inflight = false, queued = null;
    const sendMicChunk = (chunk) => {
      if (inflight) { queued = chunk; return; }
      inflight = true;
      fetch(withAcct("/api/call/audio/in/" + encodeURIComponent(id)), { method: "POST", body: chunk.buffer })
        .then(async (r) => {
          if (!bmic) return;
          if (r.ok) { micErrs = 0; lastErrKey = ""; return; }
          micErrs++;
          const d = await r.json().catch(() => ({}));
          const code = d.error || ("HTTP " + r.status);
          const fatal = r.status === 401 || r.status === 404;
          reportMicErr("http:" + r.status + ":" + code, fatal ? "Mic máy này đã dừng (" + code + ")." : "Lỗi gửi tiếng mic (" + code + ")", fatal);
        })
        .catch((e) => {
          if (!bmic) return;
          micErrs++;
          reportMicErr("net", "Mất kết nối gửi tiếng mic: " + ((e && e.message) || "lỗi mạng"), false);
        })
        .finally(() => { inflight = false; const next = queued; queued = null; if (next && bmic) sendMicChunk(next); });
    };
    proc.onaudioprocess = (ev) => {
      const input = ev.inputBuffer.getChannelData(0), n = Math.floor(input.length / ratio), out = new Int16Array(n);
      for (let i = 0; i < n; i++) {            // hạ về 16 kHz bằng TRUNG BÌNH các mẫu (lọc thô), tránh méo tiếng do bỏ mẫu
        const from = Math.floor(i * ratio), to = Math.max(from + 1, Math.floor((i + 1) * ratio)); let sum = 0; for (let k = from; k < to && k < input.length; k++) sum += input[k];
        const v = Math.max(-1, Math.min(1, sum / (to - from))); out[i] = v < 0 ? v * 0x8000 : v * 0x7fff;
      }
      const merged = new Int16Array(pending.length + out.length); merged.set(pending); merged.set(out, pending.length);
      let off = 0;
      while (merged.length - off >= MIC_CHUNK) {
        const chunk = merged.slice(off, off + MIC_CHUNK); off += MIC_CHUNK;
        sendMicChunk(chunk);
      }
      pending = merged.slice(off);
    };
    src.connect(proc); proc.connect(ctx.destination);
    bmic = { stream, ctx, proc, src }; S.cm.bmic = true; renderCallCard();
  } catch (e) {      // lỗi bất ngờ giữa chừng (AudioContext/ScriptProcessor): nhả mic + AudioContext rồi báo lỗi như cũ
    if (!bmic) { try { if (stream) stream.getTracks().forEach((t) => t.stop()); } catch (e2) { /* đã dừng */ } try { if (ctx && ctx.close) { const cp = ctx.close(); if (cp && cp.catch) cp.catch(() => {}); } } catch (e2) { /* đã đóng */ } }
    throw e;
  } finally {
    bmicStarting = false;
  }
}
let listenStarting = false, listenGen = 0, listenResumeCleanup = null;
function stopListen() { listenGen++; if (listenResumeCleanup) listenResumeCleanup(); if (listenEl) { try { if (listenEl.lowLat) listenEl.stop(); else { listenEl.pause(); listenEl.removeAttribute("src"); listenEl.load(); } } catch (e) { /* đã dừng */ } listenEl = null; } if (S.cm.listen) { S.cm.listen = false; renderCallCard(); } }
function startListenWithSink(tok, sinkId) {
  if (listenEl) return;
  // Web Audio độ trễ thấp (không qua thẻ <audio> đệm 1–3 s); trình duyệt thiếu Web Audio thì quay về thẻ <audio>.
  if (window.LowLat && LowLat.supported()) {
    const ll = LowLat.output("/api/call/audio/out/" + tok, {
      sinkId,
      onError: (e) => { if (listenEl === ll) { stopListen(); toast("Không phát được tiếng: " + (e.message || e), 5000); } },
      onState: (st) => {
        if (st === "suspended" && listenEl === ll) {
          if (listenResumeCleanup) listenResumeCleanup();      // MỘT cặp listener duy nhất: «suspended» lặp lại không xếp chồng thêm
          const resumeOnce = () => {
            if (listenEl === ll && ll.resume) ll.resume();
            if (listenResumeCleanup) listenResumeCleanup();
          };
          listenResumeCleanup = () => {
            document.removeEventListener("pointerdown", resumeOnce, true);
            document.removeEventListener("keydown", resumeOnce, true);
            listenResumeCleanup = null;
          };
          document.addEventListener("pointerdown", resumeOnce, true);
          document.addEventListener("keydown", resumeOnce, true);
        }
      },
    });
    ll.lowLat = true; listenEl = ll; S.cm.listen = true; renderCallCard();
    return;
  }
  listenEl = new Audio(); listenEl.src = "/api/call/audio/out/" + tok;           // gán src (không truyền vào hàm tạo) để lớp bọc Ingress gắn tiền tố
  if (sinkId && typeof listenEl.setSinkId === "function") listenEl.setSinkId(sinkId).catch(() => {});
  listenEl.play().then(() => { S.cm.listen = true; renderCallCard(); }).catch((e) => { listenEl = null; toast("Không phát được tiếng: " + (e.message || e), 5000); });
}
function startListen() {
  const a = S.calls.active, tok = a && a.media && a.media.audio_token;
  if (!tok) return toast("Chưa có luồng tiếng (cuộc gọi chưa nối media).", 4000);
  if (listenEl || listenStarting) return;
  if (!isMacDesktop()) return startListenWithSink(tok, devId("spk"));
  const finish = (devs) => {
    const res = resolveCallDevice("spk", (devs && devs.spk) || []);
    const resolvedId = (res.device && res.device.id) || devId("spk") || "";
    startListenWithSink(tok, resolvedId);
  };
  if (S.devs) return finish(S.devs);
  const gen = ++listenGen, callId = a.call_id;
  listenStarting = true;
  return listDevices().then((devs) => {
    S.devs = devs;
    const cur = S.calls.active;
    if (gen !== listenGen || !cur || cur.call_id !== callId || listenEl) return;
    finish(devs);
  }).finally(() => { listenStarting = false; });
}
// Webcam của máy đang mở WebUI (USB/có sẵn) → cuộc gọi video: đặt camera_url="browser" cho cuộc gọi rồi đẩy từng khung JPEG (15 khung/s, 640 px) vào /api/call/video/in.
// MỘT yêu cầu bay tại một thời điểm, khung đang gửi dở thì bỏ khung mới (hình luôn mới nhất, không dồn hàng đợi).
// Chọn thiết bị của MÁY ĐANG MỞ WebUI (mic/camera/loa): nhớ riêng theo trình duyệt (chỉ deviceId, không gì nhạy cảm; try/catch vì chế độ riêng tư).
const DEV_KEY = { mic: "zalo-dev-mic", cam: "zalo-dev-cam", spk: "zalo-dev-spk" };
const DEV_LABEL_KEY = { mic: "zalo-dev-mic-label", cam: "zalo-dev-cam-label", spk: "zalo-dev-spk-label" };
const devPref = (k) => { try { return localStorage.getItem(DEV_KEY[k]) || ""; } catch (e) { return ""; } };
const devPrefLabel = (k) => { try { return localStorage.getItem(DEV_LABEL_KEY[k]) || ""; } catch (e) { return ""; } };
// «ha» = chọn «Theo automation Home Assistant»: KHÔNG phải mã thiết bị của trình duyệt ⇒ khi mở mic/camera/loa của máy thì dùng mặc định.
const devId = (k) => { const v = devPref(k); return v === "ha" ? "" : v; };
const setDevPref = (k, v, label) => {
  try {
    if (!v) { localStorage.removeItem(DEV_KEY[k]); localStorage.removeItem(DEV_LABEL_KEY[k]); }
    else {
      localStorage.setItem(DEV_KEY[k], v);
      if (typeof label === "string" && label) localStorage.setItem(DEV_LABEL_KEY[k], label);
      else localStorage.removeItem(DEV_LABEL_KEY[k]);
    }
  } catch (e) { /* riêng tư */ }
};
const DESKTOP_KIND = { mic: "mic", spk: "speaker", cam: "camera" };
const TRANSPORT_RANK = { builtin: 0, usb: 1, external: 2, bluetooth: 2, unknown: 3, "": 3, virtual: 4 };
const TRANSPORT_LABEL = { builtin: "tích hợp", usb: "USB", bluetooth: "Bluetooth", external: "ngoài", virtual: "ảo" };
async function loadDesktopDevices(force) {
  if (!isMacDesktop()) return [];
  if (force || !S.desktopDevs) {
    try {
      const r = await api("/api/desktop/devices");
      S.desktopDevs = Array.isArray(r) ? r : (r && Array.isArray(r.devices) ? r.devices : []);
    } catch (e) { S.desktopDevs = []; }
  }
  return S.desktopDevs || [];
}
const normDevLabel = (s) => String(s || "").trim().toLowerCase().replace(/^(?:default|mặc định)\s*-\s*/, "").replace(/\s*\([0-9a-f]{4}:[0-9a-f]{4}\)\s*$/, "").trim();
function matchDesktopTransport(kind, label, desktopDevs) {
  const dk = DESKTOP_KIND[kind], cands = Array.isArray(desktopDevs) ? desktopDevs.filter((d) => d && d.kind === dk) : [];
  if (!cands.length || !label) return "unknown";
  const raw = String(label || "").trim().toLowerCase();
  if (raw) {
    const exact = cands.find((d) => String(d.name || "").trim().toLowerCase() === raw);
    if (exact) return exact.transport || "unknown";
  }
  const nl = normDevLabel(label);
  if (nl) {
    const normHit = cands.find((d) => normDevLabel(d.name) === nl);
    if (normHit) return normHit.transport || "unknown";
  }
  if (nl.length >= 4) {
    let best = null, bestLen = 0;
    for (const d of cands) {
      const nd = normDevLabel(d.name);
      if (nd.length < 4) continue;
      if (nl.includes(nd) || nd.includes(nl)) {
        const len = Math.min(nl.length, nd.length);
        if (len > bestLen) { best = d; bestLen = len; }
      }
    }
    if (best) return best.transport || "unknown";
  }
  return "unknown";
}
function pickAutoDevice(list) {
  if (!list || !list.length) return null;
  let best = list[0], bestRank = TRANSPORT_RANK[best.transport || "unknown"] ?? 3;
  for (let i = 1; i < list.length; i++) {
    const r = TRANSPORT_RANK[list[i].transport || "unknown"] ?? 3;
    if (r < bestRank) { best = list[i]; bestRank = r; }
  }
  return best;
}
function resolveCallDevice(kind, list) {
  const items = Array.isArray(list) ? list : [];
  const prefId = devId(kind), prefLabel = devPrefLabel(kind);
  if (prefId) {
    const hit = items.find((d) => d.id === prefId);
    if (hit) {
      if (!prefLabel && hit.label) setDevPref(kind, hit.id, hit.label);
      return { device: hit, source: "saved" };
    }
    if (prefLabel) {
      const want = prefLabel.trim().toLowerCase();
      const byLabel = items.find((d) => String(d.label || "").trim().toLowerCase() === want);
      if (byLabel) {
        setDevPref(kind, byLabel.id, byLabel.label);
        return { device: byLabel, source: "label" };
      }
    }
    return isMacDesktop() ? { device: pickAutoDevice(items), source: "fallback_auto" } : { device: null, source: "none" };
  }
  return isMacDesktop() ? { device: pickAutoDevice(items), source: "auto" } : { device: null, source: "none" };
}
/** Ràng buộc getUserMedia theo thiết bị đã chọn; thiết bị đã rút ra (OverconstrainedError) thì gọi lại không ràng buộc để khỏi kẹt. */
async function getMedia(kind, base) {
  const key = kind === "cam" ? "video" : "audio";
  const withExact = (id) => ({ ...base, [key]: { ...(typeof base[key] === "object" ? base[key] : {}), deviceId: { exact: id } } });
  const isRecoverableDevErr = (e) => !!e && (e.name === "OverconstrainedError" || e.name === "NotFoundError" || e.name === "NotReadableError" || e.name === "AbortError");
  if (!isMacDesktop()) {
    const id = devId(kind);
    if (id) {
      try { return await navigator.mediaDevices.getUserMedia(withExact(id)); }
      catch (e) { if (!isRecoverableDevErr(e)) throw e; setDevPref(kind, ""); }
    }
  } else {
    const devs = await listDevices(), list = devs[kind] || [], res = resolveCallDevice(kind, list);
    if (res.device && res.device.id) {
      try { return await navigator.mediaDevices.getUserMedia(withExact(res.device.id)); }
      catch (e) {
        if (!isRecoverableDevErr(e)) throw e;
        setDevPref(kind, "");
        const fb = pickAutoDevice(list.filter((d) => d.id !== res.device.id));
        if (fb && fb.id) {
          try { return await navigator.mediaDevices.getUserMedia(withExact(fb.id)); }
          catch (e2) { if (!isRecoverableDevErr(e2)) throw e2; }
        }
      }
    }
  }
  try {
    return await navigator.mediaDevices.getUserMedia(base);
  } catch (e) {
    if (kind === "cam" && e && (e.name === "OverconstrainedError" || e.name === "TypeError") && (!base || base.video !== true)) {
      reportCamTrace(S.calls && S.calls.active && S.calls.active.call_id, { stage: "get_media_fallback", error_name: e.name, detail: "retry_video_true" });
      return await navigator.mediaDevices.getUserMedia({ video: true, audio: false });
    }
    throw e;
  }
}
async function listDevices(forceDesktop) {
  if (!navigator.mediaDevices || !navigator.mediaDevices.enumerateDevices) return { mic: [], cam: [], spk: [] };
  const mac = isMacDesktop();
  const [all, desktopDevs] = await Promise.all([
    navigator.mediaDevices.enumerateDevices().catch(() => []),
    mac ? loadDesktopDevices(forceDesktop) : Promise.resolve(null),
  ]);
  const pick = (k, kindKey) => all.filter((d) => d.kind === k && d.deviceId).map((d, i) => {
    const label = d.label || (k === "audioinput" ? "Mic " : k === "videoinput" ? "Camera " : "Loa ") + (i + 1);
    const item = { id: d.deviceId, label };
    if (mac) item.transport = matchDesktopTransport(kindKey, label, desktopDevs);
    return item;
  });
  return { mic: pick("audioinput", "mic"), cam: pick("videoinput", "cam"), spk: pick("audiooutput", "spk") };
}
function devOptionLabel(d) {
  if (!isMacDesktop()) return d.label;
  const tag = TRANSPORT_LABEL[d.transport];
  return tag ? d.label + " (" + tag + ")" : d.label;
}
function deviceRow(label, kind, list, onPick, withHa) {
  if (!isMacDesktop()) {
    const cur = devPref(kind), head = [h("option", { value: "" }, "Mặc định của máy")];
    if (withHa) head.push(h("option", { value: "ha", selected: cur === "ha" }, "Theo automation Home Assistant (thiết bị nhà)"));
    const sel = h("select", { "aria-label": label, id: "dev-" + kind }, head.concat(list.map((d) => h("option", { value: d.id, selected: d.id === cur }, d.label))));
    sel.addEventListener("change", () => { setDevPref(kind, sel.value); if (onPick) onPick(sel.value); });
    return h("label", { class: "dev-row" }, h("span", {}, label), sel);
  }
  const res = resolveCallDevice(kind, list);
  const selectedId = (res.source === "saved" || res.source === "label") && res.device ? res.device.id : "";
  const head = [h("option", { value: "", selected: !selectedId }, "Tự động (ưu tiên máy Mac, không có thì USB)")];
  const sel = h("select", { "aria-label": label, id: "dev-" + kind }, head.concat(list.map((d) => h("option", { value: d.id, selected: d.id === selectedId }, devOptionLabel(d)))));
  sel.value = selectedId;
  sel.addEventListener("change", () => {
    const picked = list.find((d) => d.id === sel.value);
    setDevPref(kind, sel.value, picked ? picked.label : "");
    if (onPick) onPick(sel.value);
  });
  return h("label", { class: "dev-row" }, h("span", {}, label), sel);
}
// Chọn thiết bị NGAY TRONG cuộc gọi (như Tele): mic / camera / loa của máy đang mở WebUI. Đổi khi đang dùng thì khởi động lại đúng luồng đó với thiết bị mới.
const homeOn = (key) => { const a = S.calls.active; if (a && !S.cm[key] && !S.cm.busy) toggleMedia(key); };     // bật thiết bị NHÀ tương ứng nếu chưa bật
const restartOnPick = {
  mic: (v) => { if (v === "ha") { if (bmic) stopBrowserMic(); homeOn("mic"); } else if (bmic) { stopBrowserMic(); startBrowserMic(); } },
  cam: (v) => { if (v === "ha") { if (bcam) stopBrowserCam(false); setCamDiag(null); const a = S.calls.active; if (a && a.type === "video") homeOn("video"); } else if (bcam) { stopBrowserCam(false); startBrowserCam(); } },     // cuộc THOẠI: không tự xin nâng video
  spk: (v) => { if (v === "ha") { if (listenEl) stopListen(); homeOn("speaker"); } else if (listenEl) { stopListen(); startListen(); } },
};
async function loadCallDevices() { S.devs = await listDevices(); renderCallCard(); }
function callDevices() {
  const mac = isMacDesktop();
  const incoming = !!(S.calls && S.calls.active && S.calls.active.direction === "in");       // cuộc gọi ĐẾN luôn tự động theo automation ⇒ không hiện dòng «Theo automation»
  const det = h("details", { class: "devbox", open: !!S.cm.devOpen }, h("summary", {}, mac ? "Thiết bị gọi (mic, loa, camera)" : "Thiết bị của máy này (mic, camera, loa)"));
  det.addEventListener("toggle", () => { S.cm.devOpen = det.open; if (det.open && !S.devs) loadCallDevices(); });
  if (S.cm.devOpen) {
    if (!S.devs) det.append(h("p", { class: "inote" }, "Đang đọc danh sách thiết bị…"));
    else {
      if (mac) {
        det.append(deviceRow("Mic", "mic", S.devs.mic, restartOnPick.mic, false));
        if (S.devs.spk.length) det.append(deviceRow("Loa", "spk", S.devs.spk, restartOnPick.spk, false));
        det.append(deviceRow("Camera", "cam", S.devs.cam, restartOnPick.cam, false));
      } else {
        det.append(deviceRow("Mic", "mic", S.devs.mic, restartOnPick.mic, !incoming), deviceRow("Camera", "cam", S.devs.cam, restartOnPick.cam, !incoming));
        if (S.devs.spk.length && typeof AudioContext !== "undefined" && "setSinkId" in AudioContext.prototype) det.append(deviceRow("Loa", "spk", S.devs.spk, restartOnPick.spk, !incoming));
      }
      if (![...S.devs.mic, ...S.devs.cam].some((d) => !/^(Mic|Camera) \d+$/.test(d.label))) det.append(h("p", { class: "inote" }, "Tên thiết bị chỉ hiện sau khi trình duyệt cho phép dùng mic/camera một lần."));
    }
  }
  return det;
}
const CAM_TRACE_DEDUPE_MS = 5000;
const camTraceSent = new Map();
function reportCamTrace(callId, ev) {
  const e = ev || {};
  const payload = {
    call_id: callId ? String(callId) : "",
    stage: String(e.stage || "other"),
    error_name: String(e.error_name || ""),
    detail: String(e.detail || ""),
    http_status: e.http_status || 0,
    video_w: e.video_w || 0,
    video_h: e.video_h || 0,
    ready_state: typeof e.ready_state === "number" ? e.ready_state : -1,
    frames_sent: e.frames_sent || 0,
    encode_mode: String(e.encode_mode || ""),
    secure_ctx: window.isSecureContext !== false,
    desktop: S.desktop || "",
  };
  const key = `${payload.call_id}|${payload.stage}|${payload.error_name}|${payload.http_status}|${payload.detail}`;
  const now = Date.now();
  const prev = camTraceSent.get(key);
  if (prev && now - prev < CAM_TRACE_DEDUPE_MS) return;
  if (camTraceSent.size > 64) {
    for (const [k, t] of camTraceSent) {
      if (now - t >= CAM_TRACE_DEDUPE_MS) camTraceSent.delete(k);
    }
    if (camTraceSent.size > 64) camTraceSent.clear();
  }
  camTraceSent.set(key, now);
  try { console.warn("[cam]", payload.stage, payload.error_name || "-", payload.detail || ""); } catch (err) { /* ignore */ }
  if (typeof fetch === "function") {
    Promise.resolve(fetch(withAcct("/api/call/client_trace"), { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(payload) })).catch(() => {});
  }
}
function setCamDiag(diag) {
  const next = diag || null;
  const cur = S.cm.camDiag || null;
  if (cur === next) return;
  if (cur && next && cur.stage === next.stage && cur.errorName === next.errorName && cur.text === next.text) return;
  S.cm.camDiag = next;
  renderCallCard();
}
function dataUrlToJpegBytes(dataUrl) {
  if (typeof dataUrl !== "string") return null;
  const m = /^data:image\/jpeg;base64,(.+)$/i.exec(dataUrl);
  if (!m || typeof atob !== "function") return null;
  try {
    const bin = atob(m[1]);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    if (bytes.length >= 4 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[bytes.length - 2] === 0xff && bytes[bytes.length - 1] === 0xd9) {
      return bytes;
    }
  } catch (e) { /* invalid base64 */ }
  return null;
}
async function encodeCanvasJpeg(canvas, quality) {
  let lastErrName = "", lastErrDetail = "";
  if (canvas && typeof canvas.toBlob === "function") {
    const res = await new Promise((resolve) => {
      let settled = false;
      const finish = (val) => { if (!settled) { settled = true; clearTimeout(t); resolve(val); } };
      const t = setTimeout(() => { lastErrName = "ToBlobTimeout"; lastErrDetail = "toBlob_timeout"; finish(null); }, 2000);
      try {
        canvas.toBlob((blob) => {
          if (blob && (blob.size === undefined || blob.size >= 4) && (!blob.type || /jpeg|jpg/i.test(blob.type))) {
            finish(blob);
          } else {
            if (!lastErrName) {
              lastErrName = blob ? "InvalidBlob" : "NullBlob";
              lastErrDetail = blob ? `type=${blob.type || ""};size=${blob.size}` : "toBlob_null";
            }
            finish(null);
          }
        }, "image/jpeg", quality);
      } catch (e) {
        lastErrName = (e && e.name) || "ToBlobError";
        lastErrDetail = (e && e.message) || String(e || "toBlob_throw");
        finish(null);
      }
    });
    if (res) return { body: res, mode: "toBlob", errorName: "", errorDetail: "" };
  }
  if (canvas && typeof canvas.toDataURL === "function") {
    try {
      const url = canvas.toDataURL("image/jpeg", quality);
      const bytes = dataUrlToJpegBytes(url);
      if (bytes) {
        const body = typeof Blob === "function" ? new Blob([bytes], { type: "image/jpeg" }) : bytes;
        return { body, mode: "dataurl", errorName: "", errorDetail: "" };
      }
      lastErrName = lastErrName || "InvalidDataUrl";
      lastErrDetail = lastErrDetail || (typeof url === "string" ? url.slice(0, 32) : "dataurl_non_string");
    } catch (e) {
      lastErrName = (e && e.name) || "ToDataURLError";
      lastErrDetail = (e && e.message) || String(e || "toDataURL_throw");
    }
  }
  return { body: null, mode: "none", errorName: lastErrName || "CanvasEncodeError", errorDetail: lastErrDetail || "jpeg_encode_failed" };
}
function attachCamVideo(video) {
  if (!video) return;
  video.muted = true;
  video.autoplay = true;
  video.playsInline = true;
  if (typeof video.setAttribute === "function") {
    video.setAttribute("muted", "");
    video.setAttribute("autoplay", "");
    video.setAttribute("playsinline", "");
  }
  if (video.style) {
    Object.assign(video.style, { position: "fixed", left: "-9999px", top: "-9999px", width: "2px", height: "2px", opacity: "0.01", pointerEvents: "none" });
  }
  if (document.body && typeof document.body.appendChild === "function") document.body.appendChild(video);
}
function detachCamVideo(video) {
  if (!video) return;
  video.srcObject = null;
  if (typeof video.remove === "function") video.remove();
  else if (video.parentNode && typeof video.parentNode.removeChild === "function") video.parentNode.removeChild(video);
}
let bcam = null, bcamStarting = false, bcamGen = 0;
function stopBrowserCam(notifyServer) {
  bcamGen++;
  const hadBcam = !!bcam;
  if (bcam) {
    if (typeof bcam.cleanup === "function") bcam.cleanup();
    if (bcam.abortCtrl && typeof bcam.abortCtrl.abort === "function") bcam.abortCtrl.abort();
    clearInterval(bcam.timer);
    bcam.stream.getTracks().forEach((t) => t.stop());
    detachCamVideo(bcam.video);
    const id = bcam.id; bcam = null;
    if (notifyServer) api("/api/call/video", "POST", { call_id: id, action: "stop", target: "video" }).catch(() => {});
  }
  if (hadBcam) syncSelfVideo();
  if (S.cm.bcam) { S.cm.bcam = false; renderCallCard(); }
}
const CAM_ERR_MSG = {
  NotAllowedError: "bạn chưa cho phép dùng camera cho trang này (macOS: Cài đặt hệ thống → Quyền riêng tư → Camera).",
  NotFoundError: "không tìm thấy camera nào trên máy.",
  NotReadableError: "camera đang bận hoặc bị ứng dụng khác chiếm.",
  OverconstrainedError: "thông số camera không hỗ trợ.",
};
const CAM_RECOVERABLE_DIAGS = new Set(["video_play_err", "video_no_frame", "post_err", "canvas_encode_err"]);
async function startBrowserCam() {
  const a = S.calls.active; if (!a || bcam || bcamStarting || S.cm.busy) return;
  if (micInsecure()) {
    setCamDiag({ stage: "get_media_err", errorName: "InsecureContext", text: "Camera [InsecureContext]: trình duyệt chặn camera vì không phải HTTPS/localhost." });
    reportCamTrace(a.call_id, { stage: "get_media_err", error_name: "InsecureContext" });
    return toast(micBlockedMsg().replace("micro", "camera").replace("mic ", "camera "), 9000);
  }
  if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) {
    setCamDiag({ stage: "get_media_err", errorName: "UnsupportedMediaDevices", text: "Camera [UnsupportedMediaDevices]: trình duyệt không hỗ trợ mediaDevices.getUserMedia." });
    reportCamTrace(a.call_id, { stage: "get_media_err", error_name: "UnsupportedMediaDevices" });
    return toast("Trình duyệt này không cho dùng camera.", 7000);
  }
  const id = a.call_id, upgrade = a.type !== "video", gen = ++bcamGen;
  bcamStarting = true;
  setCamDiag(null);
  let stream = null;
  try {
    try { stream = await getMedia("cam", { video: { width: { ideal: 640 }, height: { ideal: 480 }, frameRate: { ideal: 15 } }, audio: false }); }
    catch (e) {
      const curErr = S.calls.active;
      if (gen !== bcamGen || !curErr || curErr.call_id !== id) return;
      const errName = (e && e.name) || "Error";
      const reason = CAM_ERR_MSG[errName] || (e && e.message ? e.message : String(e));
      setCamDiag({ stage: "get_media_err", errorName: errName, text: "Camera [" + errName + "]: " + reason });
      reportCamTrace(id, { stage: "get_media_err", error_name: errName, detail: errName });
      if (errName === "NotAllowedError") reportMacPermissionDenied("cam");
      return toast("Không mở được camera [" + errName + "]: " + reason, 8000);
    }
    const cur = S.calls.active;
    if (gen !== bcamGen || !cur || cur.call_id !== id || bcam || S.cm.busy) {
      stream.getTracks().forEach((t) => t.stop());
      return;
    }
    S.cm.busy = "video"; renderCallCard();
    let r;
    try {
      r = await api(upgrade ? "/api/call/upgrade_video" : "/api/call/video", "POST", upgrade ? { call_id: id, camera_url: "browser" } : { call_id: id, action: "start", target: "video", camera_url: "browser" });
    } catch (e) {
      stream.getTracks().forEach((t) => t.stop());
      const curNet = S.calls.active;
      if (gen !== bcamGen || !curNet || curNet.call_id !== id) return;
      const msg = (e && e.message) || String(e || "lỗi kết nối máy chủ");
      setCamDiag({ stage: "server_start_err", errorName: "ServerError", text: "Camera [ServerError]: " + msg });
      reportCamTrace(id, { stage: "server_start_err", error_name: "ServerError", detail: (e && e.name) || "network" });
      toast("Không bật được camera máy này: " + msg, 6000);
      return;
    } finally {
      S.cm.busy = ""; renderCallCard();
    }
    const cur2 = S.calls.active;
    if (gen !== bcamGen || !cur2 || cur2.call_id !== id || bcam) {
      stream.getTracks().forEach((t) => t.stop());
      return;
    }
    if (!r || r.error || r.ok === false) {
      stream.getTracks().forEach((t) => t.stop());
      const srvDetail = r ? mediaErr(r.error) : "lỗi kết nối máy chủ";
      setCamDiag({ stage: "server_start_err", errorName: "ServerError", text: "Camera [ServerError]: " + srvDetail });
      reportCamTrace(id, { stage: "server_start_err", error_name: "ServerError", detail: String((r && r.error) || "network") });
      return toast("Không bật được camera máy này: " + srvDetail, 6000);
    }
    const video = document.createElement("video");
    attachCamVideo(video);
    video.srcObject = stream;
    let playResumeCleanup = null;
    try {
      await video.play();
    } catch (playErr) {
      const curPlay = S.calls.active;
      if (gen !== bcamGen || !curPlay || curPlay.call_id !== id || bcam) {
        detachCamVideo(video);
        stream.getTracks().forEach((t) => t.stop());
        return;
      }
      const pName = (playErr && playErr.name) || "PlayError";
      setCamDiag({ stage: "video_play_err", errorName: pName, text: "Camera [" + pName + "]: trình duyệt tạm chặn phát luồng video — chạm vào cửa sổ để bật lại." });
      reportCamTrace(id, { stage: "video_play_err", error_name: pName });
      if (typeof document.addEventListener === "function") {
        const resumePlay = () => {
          if (playResumeCleanup) { playResumeCleanup(); playResumeCleanup = null; }
          Promise.resolve(video.play()).catch(() => {});
        };
        document.addEventListener("pointerdown", resumePlay, true);
        document.addEventListener("keydown", resumePlay, true);
        playResumeCleanup = () => {
          document.removeEventListener("pointerdown", resumePlay, true);
          document.removeEventListener("keydown", resumePlay, true);
        };
      }
    }
    const cur3 = S.calls.active;
    if (gen !== bcamGen || !cur3 || cur3.call_id !== id || bcam) {
      if (playResumeCleanup) playResumeCleanup();
      detachCamVideo(video);
      stream.getTracks().forEach((t) => t.stop());
      return;
    }
    const vTrack = typeof stream.getVideoTracks === "function" ? stream.getVideoTracks()[0] : null;
    let trackCleanup = null;
    if (vTrack && typeof vTrack.addEventListener === "function") {
      const onEnded = () => {
        if (!bcam || gen !== bcamGen) return;
        setCamDiag({ stage: "track_ended", errorName: "TrackEnded", text: "Camera [TrackEnded]: luồng camera đã bị ngắt." });
        reportCamTrace(id, { stage: "track_ended", error_name: "TrackEnded" });
        toast("Camera máy này đã ngừng hoạt động.", 5000);
        stopBrowserCam(true);
      };
      const onMute = () => {
        if (!bcam || gen !== bcamGen) return;
        setCamDiag({ stage: "track_muted", errorName: "TrackMuted", text: "Camera [TrackMuted]: hệ thống đang tạm ngắt hình camera." });
        reportCamTrace(id, { stage: "track_muted", error_name: "TrackMuted" });
      };
      const onUnmute = () => {
        if (!bcam || gen !== bcamGen) return;
        if (S.cm.camDiag && S.cm.camDiag.stage === "track_muted") setCamDiag(null);
        reportCamTrace(id, { stage: "track_unmuted" });
      };
      vTrack.addEventListener("ended", onEnded);
      vTrack.addEventListener("mute", onMute);
      vTrack.addEventListener("unmute", onUnmute);
      trackCleanup = () => {
        if (typeof vTrack.removeEventListener === "function") {
          vTrack.removeEventListener("ended", onEnded);
          vTrack.removeEventListener("mute", onMute);
          vTrack.removeEventListener("unmute", onUnmute);
        }
      };
    }
    const cleanup = () => {
      if (playResumeCleanup) { playResumeCleanup(); playResumeCleanup = null; }
      if (trackCleanup) { trackCleanup(); trackCleanup = null; }
    };
    const canvas = document.createElement("canvas"), W = 640;
    const ctx = typeof canvas.getContext === "function" ? canvas.getContext("2d") : null;
    let busy = false, errs = 0, framesSent = 0, noFrameWarned = false, fbLogged = false;
    const startedAt = Date.now(), NO_FRAME_WARN_MS = 4000;
    if (!ctx) {
      setCamDiag({ stage: "canvas_encode_err", errorName: "Canvas2DUnsupported", text: "Camera [Canvas2DUnsupported]: trình duyệt không hỗ trợ canvas 2D." });
      reportCamTrace(id, { stage: "canvas_encode_err", error_name: "Canvas2DUnsupported" });
      cleanup();
      detachCamVideo(video);
      stream.getTracks().forEach((t) => t.stop());
      toast("Trình duyệt không hỗ trợ dựng hình canvas 2D.", 6000);
      return;
    }
    const tick = () => {
      if (busy || !bcam || gen !== bcamGen) return;
      if (!video.videoWidth || !video.videoHeight || (typeof video.readyState === "number" && video.readyState < 2)) {
        if (!noFrameWarned && framesSent === 0 && Date.now() - startedAt >= NO_FRAME_WARN_MS) {
          noFrameWarned = true;
          setCamDiag({ stage: "video_no_frame", errorName: "NoVideoFrame", text: "Camera [NoVideoFrame]: chưa nhận được khung hình từ camera." });
          reportCamTrace(id, { stage: "video_no_frame", error_name: "NoVideoFrame", video_w: video.videoWidth || 0, video_h: video.videoHeight || 0, ready_state: typeof video.readyState === "number" ? video.readyState : -1 });
        }
        return;
      }
      const tw = W, th = Math.max(2, Math.round(W * video.videoHeight / video.videoWidth));
      if (canvas.width !== tw) canvas.width = tw;
      if (canvas.height !== th) canvas.height = th;
      try {
        ctx.drawImage(video, 0, 0, canvas.width, canvas.height);
      } catch (drawErr) {
        errs++;
        const dName = (drawErr && drawErr.name) || "DrawImageError";
        setCamDiag({ stage: "canvas_encode_err", errorName: dName, text: "Camera [" + dName + "]: không đọc được khung hình từ camera." });
        reportCamTrace(id, { stage: "canvas_encode_err", error_name: dName, detail: dName, video_w: video.videoWidth || 0, video_h: video.videoHeight || 0, ready_state: typeof video.readyState === "number" ? video.readyState : -1 });
        if (errs >= 10) { toast("Camera máy này gặp lỗi đọc khung hình [" + dName + "].", 6000); stopBrowserCam(false); }
        return;
      }
      busy = true;
      let ac = null, reqT = 0;
      Promise.resolve()
        .then(() => encodeCanvasJpeg(canvas, 0.6))
        .then(async (enc) => {
          if (!bcam || gen !== bcamGen) return;
          if (!enc || !enc.body) {
            errs++;
            const encName = (enc && enc.errorName) || "CanvasEncodeError";
            setCamDiag({ stage: "canvas_encode_err", errorName: encName, text: "Camera [" + encName + "]: không mã hóa được khung hình JPEG." });
            reportCamTrace(id, { stage: "canvas_encode_err", error_name: encName, detail: (enc && enc.errorDetail) || "", video_w: video.videoWidth, video_h: video.videoHeight, ready_state: typeof video.readyState === "number" ? video.readyState : -1 });
            if (errs >= 10) { toast("Camera máy này không mã hóa được khung hình [" + encName + "].", 6000); stopBrowserCam(false); }
            return;
          }
          if (enc.mode === "dataurl" && !fbLogged) {
            fbLogged = true;
            reportCamTrace(id, { stage: "canvas_fallback_dataurl", encode_mode: "dataurl", video_w: video.videoWidth, video_h: video.videoHeight });
          }
          ac = typeof AbortController === "function" ? new AbortController() : null;
          reqT = ac ? setTimeout(() => ac.abort(), 5000) : 0;
          if (bcam) bcam.abortCtrl = ac;
          const resp = await fetch(withAcct("/api/call/video/in/" + encodeURIComponent(id)), { method: "POST", headers: { "Content-Type": "image/jpeg" }, body: enc.body, ...(ac ? { signal: ac.signal } : {}) });
          if (!bcam || gen !== bcamGen) return;
          if (resp.ok) {
            errs = 0;
            framesSent++;
            if (S.cm.camDiag && CAM_RECOVERABLE_DIAGS.has(S.cm.camDiag.stage)) setCamDiag(null);
            if (framesSent === 1) {
              reportCamTrace(id, { stage: "first_frame_ok", video_w: video.videoWidth, video_h: video.videoHeight, ready_state: typeof video.readyState === "number" ? video.readyState : -1, frames_sent: 1, encode_mode: enc.mode });
            }
            return;
          }
          let srvErr = "";
          try { if (typeof resp.json === "function") { const j = await resp.json(); if (j && j.error) srvErr = String(j.error); } } catch (e) {}
          errs++;
          setCamDiag({ stage: "post_err", errorName: "Http" + resp.status, text: "Camera [HTTP " + resp.status + "]: " + (srvErr ? mediaErr(srvErr) : "không gửi được khung hình") });
          reportCamTrace(id, { stage: "post_err", error_name: "Http" + resp.status, detail: srvErr, http_status: resp.status, frames_sent: framesSent });
          if (resp.status === 401 || resp.status === 404 || errs >= 10) {
            toast("Camera máy này đã dừng (HTTP " + resp.status + ").", 5000);
            stopBrowserCam(false);
          }
        })
        .catch((fetchErr) => {
          if (!bcam || gen !== bcamGen) return;
          errs++;
          const fName = (fetchErr && fetchErr.name) || "NetworkError";
          setCamDiag({ stage: "post_err", errorName: fName, text: "Camera [" + fName + "]: mất kết nối gửi khung hình." });
          reportCamTrace(id, { stage: "post_err", error_name: fName, frames_sent: framesSent });
          if (errs >= 10) { toast("Mất kết nối gửi hình camera.", 5000); stopBrowserCam(false); }
        })
        .finally(() => {
          clearTimeout(reqT);
          if (bcam && bcam.abortCtrl === ac) bcam.abortCtrl = null;
          busy = false;
        });
    };
    bcam = { id, stream, video, timer: setInterval(tick, 1000 / 15), abortCtrl: null, cleanup };
    S.cm.bcam = true; syncSelfVideo(); renderCallCard();
  } finally {
    bcamStarting = false;
  }
}
const toggleBrowserCam = () => {
  if (bcam) { stopBrowserCam(true); setCamDiag(null); }
  else startBrowserCam();
};
const toggleBrowserMic = () => (bmic ? stopBrowserMic() : startBrowserMic());
const toggleListen = () => (listenEl ? stopListen() : startListen());
async function toggleMedia(target) {
  const a = S.calls.active; if (!a || S.cm.busy) return;
  const turnOn = !S.cm[target === "video" ? "video" : target];
  // Cuộc gọi THOẠI mà bật camera = xin chuyển sang VIDEO (12056 tới điện thoại), không chỉ phát hình vào cuộc gọi thoại.
  const upgrade = target === "video" && turnOn && a.type !== "video";
  if (upgrade) {
    if (a.type === "group") return;
    return requestVideoUpgrade();
  }
  S.cm.busy = target; renderCallCard();
  try {
    const r = await api(target === "video" ? "/api/call/video" : "/api/call/media", "POST", { call_id: a.call_id, action: turnOn ? "start" : "stop", target });
    if (r.error || r.ok === false) toast((turnOn ? "Không bật được " : "Không tắt được ") + ({ mic: "mic", speaker: "loa", video: "camera" })[target] + ": " + mediaErr(r.error), 6000);
    S.cm.busy = ""; applyCm(a.call_id, r.error ? {} : r);
    if (r.error || r.ok === false) refreshCallMedia();
  } catch (e) { S.cm.busy = ""; toast("Lỗi mạng khi điều khiển cuộc gọi", 4000); renderCallCard(); }
}
let vupAutoRejKey = "";
let vupCdEl = null;
function toVideoUpgradeSec(t) {
  const n = Number(t);
  return Number.isFinite(n) && n > 0 ? (n > 1e12 ? n / 1000 : n) : 0;
}
function resetVideoUpgradeState(nextId) {
  S.vup = { id: nextId ? String(nextId) : "", data: null, busy: false, notedKey: "" };
  vupAutoRejKey = "";
  vupCdEl = null;
}
function getVideoUpgradeState(a) {
  if (!a) return null;
  const cid = String(a.call_id || "");
  const diagVu = a.diag && a.diag.video_upgrade && typeof a.diag.video_upgrade === "object" ? a.diag.video_upgrade : null;
  const localVu = (S.vup && S.vup.id === cid && S.vup.data && typeof S.vup.data === "object") ? S.vup.data : null;
  if (diagVu && localVu) {
    const diagReq = toVideoUpgradeSec(diagVu.requested_at || diagVu.at);
    const localReq = toVideoUpgradeSec(localVu.requested_at || localVu.at);
    if (localVu.optimistic) {
      if (diagVu.status === "pending" || diagReq >= (localVu.created_at || 0)) return diagVu;
      return localVu;
    }
    if (diagReq > localReq) return diagVu;
    if (localReq > diagReq) return localVu;
    if (diagVu.status === "pending" && localVu.status && localVu.status !== "pending") return localVu;
    if (localVu.status === "pending" && diagVu.status && diagVu.status !== "pending") return diagVu;
    return Object.assign({}, localVu, diagVu);
  }
  return diagVu || localVu || null;
}
function maybeNotifyVideoUpgrade(a, vu) {
  if (!a || !vu || vu.direction !== "out") return;
  if (vu.status !== "rejected" && vu.status !== "timeout" && vu.status !== "accepted") return;
  const cid = String(a.call_id || "");
  if (S.vup.id !== cid) S.vup = { id: cid, data: S.vup.id === cid ? S.vup.data : null, busy: false, notedKey: "" };
  const key = cid + "|" + String(vu.requested_at || vu.at || "") + "|" + vu.status;
  if (S.vup.notedKey === key) return;
  S.vup.notedKey = key;
  if (vu.status === "rejected") toast("Bên kia đã từ chối bật video", 5000);
  else if (vu.status === "timeout") toast("Bên kia không phản hồi yêu cầu bật video", 5000);
  else if (vu.status === "accepted") toast("Đã chuyển sang cuộc gọi video", 4000);
}
function applyVideoUpgradeEvent(kind, d) {
  if (!d || typeof d !== "object") return false;
  const active = S.calls && S.calls.active;
  const cid = String(d.call_id || (active && active.call_id) || "");
  if (!cid) return false;
  if (active && String(active.call_id) !== cid) return false;
  const prev = (S.vup && S.vup.id === cid && S.vup.data) ? S.vup.data : null;
  const notedKey = (S.vup && S.vup.id === cid) ? S.vup.notedKey : "";
  const nowSec = Date.now() / 1000;
  const evKind = kind || d.type || "";
  if (evKind === "video_upgrade_request") {
    const timeoutS = Number(d.timeout_s) || 30;
    const reqRaw = toVideoUpgradeSec(d.requested_at || d.at);
    const exp = toVideoUpgradeSec(d.expires_at) || (reqRaw ? reqRaw + timeoutS : nowSec + timeoutS);
    const reqAt = reqRaw || (exp - timeoutS);
    S.vup = {
      id: cid,
      data: {
        direction: d.direction || "in",
        status: "pending",
        requested_at: reqAt,
        expires_at: exp,
        timeout_s: timeoutS,
        reason: d.reason || "",
        peer: d.peer || "",
      },
      busy: false,
      notedKey,
    };
    vupAutoRejKey = "";
    if (active) {
      if (!active.diag || typeof active.diag !== "object") active.diag = {};
      active.diag.video_upgrade = S.vup.data;
      renderCallCard();
    }
    return true;
  }
  if (evKind === "video_upgrade_response") {
    const status = String(d.status || "");
    const dir = d.direction || (prev && prev.direction) || "out";
    const reqAt = toVideoUpgradeSec(d.requested_at || d.at) || toVideoUpgradeSec(prev && (prev.requested_at || prev.at)) || 0;
    const timeoutS = Number(d.timeout_s || (prev && prev.timeout_s)) || 30;
    const exp = toVideoUpgradeSec(d.expires_at) || toVideoUpgradeSec(prev && prev.expires_at) || (reqAt ? reqAt + timeoutS : 0);
    S.vup = {
      id: cid,
      data: {
        direction: dir,
        status,
        requested_at: reqAt,
        expires_at: exp,
        reason: d.reason || "",
        peer: d.peer || "",
      },
      busy: false,
      notedKey,
    };
    if (active) {
      if (status === "accepted") active.type = "video";
      if (!active.diag || typeof active.diag !== "object") active.diag = {};
      active.diag.video_upgrade = S.vup.data;
      maybeNotifyVideoUpgrade(active, S.vup.data);
      renderCallCard();
    }
    return true;
  }
  return false;
}
async function requestVideoUpgrade() {
  const a = S.calls && S.calls.active;
  if (!a || S.vup.busy || a.type === "video" || a.type === "group") return;
  const curVu = getVideoUpgradeState(a);
  if (curVu && curVu.status === "pending") return;
  if (isWebSession()) { toast(WEB_CALL_TOOLTIP, 5000); return; }
  const cid = String(a.call_id);
  S.vup.busy = true;
  renderCallCard();
  try {
    const r = await api("/api/call/upgrade_video", "POST", { call_id: a.call_id, action: "request" });
    if (r && (r.error || r.ok === false)) {
      toast("Không xin chuyển sang video được: " + mediaErr(r.error || r.detail), 6000);
    } else if (S.calls && S.calls.active && String(S.calls.active.call_id) === cid) {
      const nowSec = Date.now() / 1000;
      const serverVu = (r && r.video_upgrade) || (r && r.diag && r.diag.video_upgrade) || null;
      const vu = serverVu || { direction: "out", status: "pending", requested_at: nowSec, at: nowSec, expires_at: nowSec + (Number(r && r.timeout_s) || 30), created_at: nowSec, optimistic: true };
      S.vup = { id: cid, data: vu, busy: false, notedKey: S.vup.id === cid ? S.vup.notedKey : "" };
      if (serverVu) {
        if (!S.calls.active.diag || typeof S.calls.active.diag !== "object") S.calls.active.diag = {};
        S.calls.active.diag.video_upgrade = serverVu;
      }
      await loadCalls();
    }
  } catch (e) {
    toast("Lỗi mạng khi điều khiển cuộc gọi", 4000);
  } finally {
    if (!S.calls || !S.calls.active || String(S.calls.active.call_id) === cid || S.vup.id === cid) S.vup.busy = false;
    renderCallCard();
  }
}
async function respondVideoUpgrade(accept) {
  const a = S.calls && S.calls.active;
  if (!a || S.vup.busy) return;
  const cid = String(a.call_id);
  const curVu = getVideoUpgradeState(a);
  const reqAt = curVu ? (curVu.requested_at || curVu.at || 0) : 0;
  const prevDir = (curVu && curVu.direction) || "in";
  S.vup.busy = true;
  renderCallCard();
  try {
    const action = accept ? "accept" : "reject";
    const r = await api("/api/call/upgrade_video", "POST", { call_id: a.call_id, action });
    if (r && (r.error || r.ok === false)) {
      toast((accept ? "Không đồng ý bật video được: " : "Không từ chối bật video được: ") + mediaErr(r.error || r.detail), 6000);
    } else if (S.calls && S.calls.active && String(S.calls.active.call_id) === cid) {
      const nextVu = { direction: prevDir, status: accept ? "accepted" : "rejected", requested_at: reqAt };
      S.vup = { id: cid, data: nextVu, busy: false, notedKey: S.vup.id === cid ? S.vup.notedKey : "" };
      if (accept) S.calls.active.type = "video";
      if (!S.calls.active.diag || typeof S.calls.active.diag !== "object") S.calls.active.diag = {};
      S.calls.active.diag.video_upgrade = nextVu;
      await loadCalls();
    }
  } catch (e) {
    toast("Lỗi mạng khi điều khiển cuộc gọi", 4000);
  } finally {
    if (!S.calls || !S.calls.active || String(S.calls.active.call_id) === cid || S.vup.id === cid) S.vup.busy = false;
    renderCallCard();
  }
}
function renderVideoUpgradeBox(a) {
  vupCdEl = null;
  if (!a) return null;
  const vu = getVideoUpgradeState(a);
  if (!vu) return null;
  maybeNotifyVideoUpgrade(a, vu);
  if (vu.status !== "pending" || a.type === "video") return null;
  const reqAt = toVideoUpgradeSec(vu.requested_at || vu.at);
  const exp = toVideoUpgradeSec(vu.expires_at) || (reqAt ? reqAt + (Number(vu.timeout_s) || 30) : 0);
  const rem = exp ? Math.max(0, Math.ceil(exp - Date.now() / 1000)) : 30;
  const cd = h("span", { class: "vup-cd" }, " (" + rem + "s)");
  vupCdEl = cd;
  if (vu.direction === "in") {
    return h("div", { class: "vup-box", "data-vup": "incoming", role: "alertdialog", "aria-label": "Yêu cầu bật video" },
      h("div", { class: "vup-msg" },
        h("span", { class: "vup-txt" }, peerName(a) + " muốn bật video"),
        cd),
      h("div", { class: "vup-acts" },
        h("button", { type: "button", class: "vup-ok", "data-vup-act": "accept", disabled: !!S.vup.busy, onclick: () => respondVideoUpgrade(true) }, "Đồng ý"),
        h("button", { type: "button", class: "vup-no", "data-vup-act": "reject", disabled: !!S.vup.busy, onclick: () => respondVideoUpgrade(false) }, "Từ chối")));
  }
  if (vu.direction === "out") {
    return h("div", { class: "vup-box vup-wait", "data-vup": "outgoing", role: "status" },
      h("span", { class: "vup-txt" }, "Đang chờ bên kia đồng ý bật video…"),
      cd);
  }
  return null;
}
function tickVideoUpgrade() {
  const a = S.calls && S.calls.active;
  if (!a) return;
  const vu = getVideoUpgradeState(a);
  if (!vu || vu.status !== "pending" || a.type === "video") return;
  const reqAt = toVideoUpgradeSec(vu.requested_at || vu.at);
  const exp = toVideoUpgradeSec(vu.expires_at) || (reqAt ? reqAt + (Number(vu.timeout_s) || 30) : 0);
  if (!exp) return;
  const rem = Math.max(0, Math.ceil(exp - Date.now() / 1000));
  const cd = vupCdEl || ($("callcard") && $("callcard").querySelector ? $("callcard").querySelector(".vup-cd") : null);
  if (cd) cd.textContent = " (" + rem + "s)";
  if (rem <= 0 && vu.direction === "in") {
    const autoKey = String(a.call_id) + "|" + String(vu.requested_at || vu.at || exp || "");
    if (vupAutoRejKey !== autoKey && !S.vup.busy) {
      vupAutoRejKey = autoKey;
      respondVideoUpgrade(false);
    }
  }
}
// Hình điện thoại gửi sang: <img> MJPEG (/api/call/video/view). Giữ MỘT nút ảnh suốt cuộc gọi (thẻ vẽ lại mỗi vài giây — tạo ảnh mới sẽ nối lại luồng liên tục).
S.vv = null;
const VV_CORNERS = ["tl", "tr", "bl", "br"];
const VV_DRAG_THRESHOLD = 6;
function setCssVar(el, name, val) {
  if (!el || !el.style) return;
  if (typeof el.style.setProperty === "function") el.style.setProperty(name, val);
  else el.style[name] = val;
}
function getFullscreenEl() {
  return document.fullscreenElement || document.webkitFullscreenElement || null;
}
function isVideoFullscreen(vv) {
  const fsEl = getFullscreenEl();
  return !!(vv && fsEl && (fsEl === vv.el || ($("vidwin") && fsEl === $("vidwin"))));
}
function hasLiveVideoStream(stream) {
  if (!stream) return false;
  if (typeof stream.getVideoTracks === "function") {
    const tracks = stream.getVideoTracks();
    if (Array.isArray(tracks) && tracks.length > 0) {
      return tracks.some((t) => !t || (t.readyState !== "ended" && !t.stopped));
    }
  }
  return true;
}
function syncSelfVideo(vv = S.vv) {
  if (!vv || !vv.selfBox) return;
  const stream = bcam && bcam.stream && hasLiveVideoStream(bcam.stream) ? bcam.stream : null;
  if (stream) {
    if (!vv.selfVid) {
      const sv = document.createElement("video");
      sv.className = "vv-self-vid";
      sv.muted = true;
      sv.autoplay = true;
      sv.playsInline = true;
      if (typeof sv.setAttribute === "function") {
        sv.setAttribute("muted", "");
        sv.setAttribute("autoplay", "");
        sv.setAttribute("playsinline", "");
        sv.setAttribute("aria-label", "Camera của bạn");
      }
      if (vv.selfOff && vv.selfOff.parentNode === vv.selfBox) vv.selfBox.insertBefore(sv, vv.selfOff);
      else vv.selfBox.appendChild(sv);
      vv.selfVid = sv;
    }
    if (vv.selfVid.srcObject !== stream) {
      vv.selfVid.srcObject = stream;
      if (typeof vv.selfVid.play === "function") {
        try { Promise.resolve(vv.selfVid.play()).catch(() => {}); } catch (e) { /* ignore */ }
      }
    }
    vv.selfBox.classList.remove("cam-off");
    vv.selfBox.classList.add("cam-on");
    if (vv.selfBox.dataset) vv.selfBox.dataset.cam = "on";
    if (vv.selfOff) vv.selfOff.hidden = true;
  } else {
    if (vv.selfVid && vv.selfVid.srcObject !== null) vv.selfVid.srcObject = null;
    vv.selfBox.classList.add("cam-off");
    vv.selfBox.classList.remove("cam-on");
    if (vv.selfBox.dataset) vv.selfBox.dataset.cam = "off";
    if (vv.selfOff) {
      vv.selfOff.hidden = false;
      const meRow = { id: S.uid || (S.me && S.me.id) || "me", name: (S.me && S.me.name) || "Bạn", avatar: (S.me && S.me.avatar) || "" };
      const sig = avatarSig(meRow, "sm");
      if (vv.selfAvSig !== sig) {
        const nextAv = avatar(meRow, "sm");
        if (vv.selfAv && vv.selfAv.parentNode === vv.selfOff) replaceDomNode(vv.selfOff, vv.selfAv, nextAv);
        else if (vv.selfOffLbl && vv.selfOffLbl.parentNode === vv.selfOff) vv.selfOff.insertBefore(nextAv, vv.selfOffLbl);
        else if (vv.selfOff.prepend) vv.selfOff.prepend(nextAv);
        else vv.selfOff.appendChild(nextAv);
        vv.selfAv = nextAv;
        vv.selfAvSig = sig;
      }
    }
  }
}
function setPipCorner(vv, corner) {
  if (!vv || !VV_CORNERS.includes(corner)) return;
  vv.corner = corner;
  if (vv.el && vv.el.dataset) vv.el.dataset.corner = corner;
  if (vv.selfBox && vv.selfBox.dataset) vv.selfBox.dataset.corner = corner;
}
function setPipNodeState(node, active, activeLabel, inactiveLabel) {
  if (!node) return;
  if (active) {
    if (typeof node.setAttribute === "function") {
      node.setAttribute("role", "button");
      node.setAttribute("tabindex", "0");
      node.setAttribute("aria-label", activeLabel);
    }
    node.title = "Bấm để đổi chỗ · Kéo để chuyển góc";
  } else {
    if (typeof node.removeAttribute === "function") {
      node.removeAttribute("role");
      node.removeAttribute("tabindex");
      if (!inactiveLabel) node.removeAttribute("aria-label");
    }
    if (inactiveLabel && typeof node.setAttribute === "function") node.setAttribute("aria-label", inactiveLabel);
    node.title = "";
  }
}
function setVideoSwap(vv, swapped) {
  if (!vv || !vv.el) return;
  vv.swapped = !!swapped;
  vv.el.classList.toggle("swapped", vv.swapped);
  if (vv.el.dataset) vv.el.dataset.swap = vv.swapped ? "1" : "0";
  setPipNodeState(vv.selfBox, !vv.swapped, "Camera của bạn — bấm để đổi chỗ, kéo để chuyển góc", "Camera của bạn");
  for (const node of [vv.img, vv.wait]) {
    setPipNodeState(node, vv.swapped, "Hình bên kia — bấm để đổi chỗ, kéo để chuyển góc", "");
  }
}
function syncZoomBtn(btn, pressed, label, iconName) {
  if (!btn) return;
  if (typeof btn.setAttribute === "function") {
    btn.setAttribute("aria-pressed", pressed ? "true" : "false");
    btn.setAttribute("aria-label", label);
  }
  btn.title = label;
  if (iconName) btn.replaceChildren(svg(iconName));
}
function syncVideoZoomUi(vv) {
  if (!vv || !vv.el) return;
  const fs = isVideoFullscreen(vv);
  const expanded = fs || !!vv.expanded;
  const compact = !expanded && !!vv.compact;
  let zoom = "normal";
  if (fs) zoom = "fullscreen";
  else if (expanded) zoom = "expanded";
  else if (compact) zoom = "compact";
  vv.zoom = zoom;
  vv.el.classList.toggle("vv-expanded", expanded && !fs);
  vv.el.classList.toggle("vv-fullscreen", fs);
  vv.el.classList.toggle("vv-compact", compact);
  if (vv.el.dataset) vv.el.dataset.zoom = vv.zoom;
  const win = $("vidwin");
  if (win && (!win.firstChild || win.firstChild === vv.el)) {
    win.classList.toggle("vv-expanded", expanded && !fs);
    win.classList.toggle("vv-fullscreen", fs);
    win.classList.toggle("vv-compact", compact);
    if (win.dataset) win.dataset.zoom = vv.zoom;
  }
  const isFill = vv.el.classList.contains("fill");
  syncZoomBtn(vv.btnFit, isFill, isFill ? "Vừa khung" : "Phủ đầy khung");
  let shrinkLabel = "Thu nhỏ khung hình";
  if (expanded) shrinkLabel = "Thu về cửa sổ";
  else if (compact) shrinkLabel = "Phóng lại cỡ vừa";
  syncZoomBtn(vv.btnShrink, compact, shrinkLabel, compact ? "restore" : "minimize");
  syncZoomBtn(vv.btnFs, expanded, expanded ? "Thoát phóng to (Esc)" : "Phóng to toàn màn hình", expanded ? "compress" : "expand");
}
function enterVideoFullscreen(vv) {
  if (!vv || !vv.el) return;
  vv.compact = false;
  const req = vv.el.requestFullscreen || vv.el.webkitRequestFullscreen;
  const fsAllowed = typeof req === "function" && document.fullscreenEnabled !== false && document.webkitFullscreenEnabled !== false;
  if (fsAllowed) {
    try {
      const result = req.call(vv.el);
      if (result && typeof result.then === "function") {
        result.then(
          () => { if (S.vv === vv) { vv.expanded = false; syncVideoZoomUi(vv); } },
          () => { if (S.vv === vv) { vv.expanded = true; syncVideoZoomUi(vv); } }
        );
      }
    } catch (e) {
      vv.expanded = true;
    }
    syncVideoZoomUi(vv);
  } else {
    vv.expanded = true;
    syncVideoZoomUi(vv);
  }
}
function exitVideoZoom(vv) {
  if (!vv) return false;
  let changed = false;
  if (isVideoFullscreen(vv)) {
    const ex = document.exitFullscreen || document.webkitExitFullscreen;
    if (typeof ex === "function") {
      try {
        const r = ex.call(document);
        if (r && typeof r.catch === "function") r.catch(() => {});
      } catch (e) { /* ignore */ }
    }
    changed = true;
  }
  if (vv.expanded) { vv.expanded = false; changed = true; }
  syncVideoZoomUi(vv);
  return changed;
}
function toggleVideoFullscreen(vv) {
  if (!vv) return;
  if (isVideoFullscreen(vv) || vv.expanded) exitVideoZoom(vv);
  else enterVideoFullscreen(vv);
}
function shrinkVideoView(vv) {
  if (!vv) return;
  if (isVideoFullscreen(vv) || vv.expanded) exitVideoZoom(vv);
  else { vv.compact = !vv.compact; syncVideoZoomUi(vv); }
}
function cleanupVideoView(vv) {
  if (!vv) return;
  clearTimeout(vv.timer);
  clearInterval(vv.fitTimer);
  if (vv.probeTimer) { clearInterval(vv.probeTimer); vv.probeTimer = null; }
  if (typeof vv._dragCleanup === "function") { vv._dragCleanup(); vv._dragCleanup = null; }
  if (typeof vv._fsCleanup === "function") { vv._fsCleanup(); vv._fsCleanup = null; }
  if (vv.selfVid) vv.selfVid.srcObject = null;
  if (vv.img) {
    if (typeof vv.img.removeEventListener === "function") {
      if (vv._onLoad) vv.img.removeEventListener("load", vv._onLoad);
      if (vv._onError) vv.img.removeEventListener("error", vv._onError);
    }
    vv.img.src = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==";
    if (typeof vv.img.removeAttribute === "function") vv.img.removeAttribute("src");
    else vv.img.src = "";
  }
  if (isVideoFullscreen(vv)) {
    const ex = document.exitFullscreen || document.webkitExitFullscreen;
    if (typeof ex === "function") {
      try {
        const r = ex.call(document);
        if (r && typeof r.catch === "function") r.catch(() => {});
      } catch (e) { /* ignore */ }
    }
  }
  const win = $("vidwin");
  if (win) {
    win.classList.remove("vv-expanded", "vv-fullscreen", "vv-compact");
    if (win.dataset) delete win.dataset.zoom;
  }
}
function bindPipInteraction(vv, targetEl, isActivePip) {
  if (!targetEl) return;
  targetEl.addEventListener("pointerdown", (e) => {
    if (!isActivePip()) return;
    if (e.button !== undefined && e.button !== 0) return;
    if (typeof e.stopPropagation === "function") e.stopPropagation();
    vv._suppressClick = false;
    if (typeof vv._dragCleanup === "function") { vv._dragCleanup(); vv._dragCleanup = null; }
    const startX = Number(e.clientX || 0), startY = Number(e.clientY || 0);
    let lastX = startX, lastY = startY, moved = false;
    const boxRect = typeof vv.el.getBoundingClientRect === "function" ? vv.el.getBoundingClientRect() : null;
    const pipRect = typeof targetEl.getBoundingClientRect === "function" ? targetEl.getBoundingClientRect() : null;
    const onMove = (ev) => {
      const x = Number(ev.clientX || 0), y = Number(ev.clientY || 0);
      lastX = x; lastY = y;
      let dx = x - startX, dy = y - startY;
      if (!moved && Math.hypot(dx, dy) < VV_DRAG_THRESHOLD) return;
      moved = true;
      vv.el.classList.add("vv-dragging");
      if (boxRect && pipRect && boxRect.width > 0 && boxRect.height > 0 && pipRect.width > 0 && pipRect.height > 0) {
        dx = Math.max(boxRect.left - pipRect.left, Math.min(boxRect.right - pipRect.right, dx));
        dy = Math.max(boxRect.top - pipRect.top, Math.min(boxRect.bottom - pipRect.bottom, dy));
      }
      setCssVar(vv.el, "--pip-dx", Math.round(dx) + "px");
      setCssVar(vv.el, "--pip-dy", Math.round(dy) + "px");
    };
    const finishDrag = (ev) => {
      if (typeof vv._dragCleanup === "function") vv._dragCleanup();
      vv.el.classList.remove("vv-dragging");
      setCssVar(vv.el, "--pip-dx", "0px");
      setCssVar(vv.el, "--pip-dy", "0px");
      if (moved) {
        const endX = ev && typeof ev.clientX === "number" ? ev.clientX : lastX;
        const endY = ev && typeof ev.clientY === "number" ? ev.clientY : lastY;
        const dx = endX - startX, dy = endY - startY;
        const bRect = (typeof vv.el.getBoundingClientRect === "function" ? vv.el.getBoundingClientRect() : null) || boxRect;
        const pRect = (typeof targetEl.getBoundingClientRect === "function" ? targetEl.getBoundingClientRect() : null) || pipRect;
        if (bRect && bRect.width > 0 && bRect.height > 0) {
          let cx, cy;
          if (pRect && pRect.width > 0 && pRect.height > 0) {
            cx = (pRect.left + dx + pRect.width / 2) - bRect.left;
            cy = (pRect.top + dy + pRect.height / 2) - bRect.top;
          } else {
            cx = endX - bRect.left;
            cy = endY - bRect.top;
          }
          const corner = (cy < bRect.height / 2 ? "t" : "b") + (cx < bRect.width / 2 ? "l" : "r");
          setPipCorner(vv, corner);
        }
        vv._suppressClick = true;
        setTimeout(() => { vv._suppressClick = false; }, 0);
      }
    };
    const cleanup = () => {
      if (typeof document.removeEventListener === "function") {
        document.removeEventListener("pointermove", onMove, true);
        document.removeEventListener("pointerup", finishDrag, true);
        document.removeEventListener("pointercancel", finishDrag, true);
      }
      if (vv._dragCleanup === cleanup) vv._dragCleanup = null;
    };
    vv._dragCleanup = cleanup;
    if (typeof document.addEventListener === "function") {
      document.addEventListener("pointermove", onMove, true);
      document.addEventListener("pointerup", finishDrag, true);
      document.addEventListener("pointercancel", finishDrag, true);
    }
  });
  targetEl.addEventListener("click", (e) => {
    if (!isActivePip()) return;
    if (typeof e.stopPropagation === "function") e.stopPropagation();
    if (vv._suppressClick) { vv._suppressClick = false; return; }
    setVideoSwap(vv, !vv.swapped);
  });
  targetEl.addEventListener("keydown", (e) => {
    if (!isActivePip()) return;
    if (e.key === "Enter" || e.key === " ") {
      if (typeof e.preventDefault === "function") e.preventDefault();
      if (typeof e.stopPropagation === "function") e.stopPropagation();
      setVideoSwap(vv, !vv.swapped);
    }
  });
}
// Hai đường lấy hình: luồng liên tục (MJPEG, trễ thấp) và, nếu luồng không lên sau 6 giây hoặc lỗi 2 lần (proxy/tunnel gom bộ đệm), từng ảnh mới nhất
// (/api/call/video/snapshot, hỏi ~4 lần/giây, chạy qua mọi proxy).
function videoView(a, mc) {
  if (!(a.type === "video" || (mc && mc.video_rx > 0) || (a.media && a.media.peer_video && a.media.peer_video.on))) { cleanupVideoView(S.vv); S.vv = null; return null; }
  if (!S.vv || S.vv.id !== String(a.call_id)) {
    if (S.vv) cleanupVideoView(S.vv);
    const id = encodeURIComponent(a.call_id);
    const streamUrl = () => withAcct("/api/call/video/view?call_id=" + id + "&t=" + Date.now());
    const snapUrl = () => withAcct("/api/call/video/snapshot?call_id=" + id + "&t=" + Date.now());
    const wait = h("div", { class: "vv-wait" }, "Đang chờ hình từ điện thoại…");
    const el = h("img", { class: "vview", alt: "Hình từ điện thoại" });
    const selfOffLbl = h("span", { class: "vv-self-off-lbl" }, "Camera tắt");
    const selfOff = h("div", { class: "vv-self-off" }, selfOffLbl);
    const selfTag = h("span", { class: "vv-self-tag" }, "Bạn");
    const selfBox = h("div", { class: "vv-self cam-off" }, selfOff, selfTag);
    const btnFit = h("button", { type: "button", class: "vv-btn vv-fit", "data-action": "fit", "aria-pressed": "false", title: "Phủ đầy khung", "aria-label": "Phủ đầy khung" }, svg("fit"));
    const btnShrink = h("button", { type: "button", class: "vv-btn vv-shrink", "data-action": "shrink", "aria-pressed": "false", title: "Thu nhỏ khung hình", "aria-label": "Thu nhỏ khung hình" }, svg("minimize"));
    const btnFs = h("button", { type: "button", class: "vv-btn vv-fs", "data-action": "fullscreen", "aria-pressed": "false", title: "Phóng to toàn màn hình", "aria-label": "Phóng to toàn màn hình" }, svg("expand"));
    const ctrls = h("div", { class: "vv-ctrls", role: "toolbar", "aria-label": "Điều khiển khung hình video" }, btnFit, btnShrink, btnFs);
    const box = h("div", { class: "vvbox" }, el, wait, selfBox, ctrls);
    const initPeerOn = (a.media && a.media.peer_video && typeof a.media.peer_video.on === "boolean") ? a.media.peer_video.on : null;
    const vv = { id: String(a.call_id), el: box, img: el, wait, selfBox, selfOff, selfOffLbl, selfAv: null, selfAvSig: "", selfVid: null, btnFit, btnShrink, btnFs, mode: "stream", errors: 0, timer: null, probeTimer: null, peerVideoOn: initPeerOn, ratio: 0, swapped: false, corner: "br", compact: false, expanded: false, zoom: "normal", _suppressClick: false, _dragCleanup: null, _fsCleanup: null, _onLoad: null, _onError: null };
    const current = () => S.vv === vv;
    const resetImgSrc = () => {
      el.src = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==";
      if (typeof el.removeAttribute === "function") el.removeAttribute("src");
      else el.src = "";
    };
    const stopProbe = () => {
      if (vv.probeTimer) { clearInterval(vv.probeTimer); vv.probeTimer = null; }
    };
    const markReady = () => {
      if (!current() || vv.peerVideoOn === false) return;
      clearTimeout(vv.timer);
      stopProbe();
      box.classList.add("on");
      fit();
    };
    const startProbe = () => {
      stopProbe();
      vv.probeTimer = setInterval(() => {
        if (!current() || vv.mode !== "stream" || vv.peerVideoOn === false) return stopProbe();
        if (el.naturalWidth > 0 && el.naturalHeight > 0) markReady();
      }, 250);
    };
    // Khung theo ĐÚNG chiều của hình: điện thoại quay dọc (khung đứng), máy tính nằm ngang. Hình dọc: khung đứng cao tối đa --vcap (70% màn hình; điện thoại 40%), căn giữa; hình ngang: rộng hết thẻ.
    // Kiểm lại mỗi giây vì luồng liên tục không báo khi người kia xoay điện thoại.
    const fit = () => {
      const w = el.naturalWidth, h = el.naturalHeight;
      if (!w || !h || !current()) return;
      if (vv.mode === "stream" && vv.peerVideoOn !== false && !box.classList.contains("on")) markReady();
      const r = Math.max(0.5, Math.min(2, w / h));
      if (Math.abs(vv.ratio - r) < 0.01) return;
      vv.ratio = r; box.dataset.ratio = r.toFixed(4);
      box.style.aspectRatio = r.toFixed(4);
      box.style.width = r >= 1 ? "100%" : "min(100%, calc(var(--vcap, 70vh) * " + r.toFixed(4) + "))";
      box.style.marginInline = "auto";
    };
    vv.fit = fit; vv.fitTimer = setInterval(() => { if (!current()) return clearInterval(vv.fitTimer); fit(); }, 1000);
    box.title = "Bấm để chuyển giữa «vừa khung» và «phủ đầy khung»";
    ctrls.addEventListener("click", (e) => { if (typeof e.stopPropagation === "function") e.stopPropagation(); });
    btnFit.addEventListener("click", (e) => { if (typeof e.stopPropagation === "function") e.stopPropagation(); box.classList.toggle("fill"); syncVideoZoomUi(vv); });
    btnShrink.addEventListener("click", (e) => { if (typeof e.stopPropagation === "function") e.stopPropagation(); shrinkVideoView(vv); });
    btnFs.addEventListener("click", (e) => { if (typeof e.stopPropagation === "function") e.stopPropagation(); toggleVideoFullscreen(vv); });
    box.addEventListener("click", () => { if (root.dataset.bp === "phone") toggleCallUi(); else { box.classList.toggle("fill"); syncVideoZoomUi(vv); } });
    box.addEventListener("dblclick", () => { if (root.dataset.bp === "phone") { box.classList.toggle("fill"); syncVideoZoomUi(vv); } });      // điện thoại: chạm đúp = vừa khung / phủ đầy
    bindPipInteraction(vv, selfBox, () => !vv.swapped);
    bindPipInteraction(vv, el, () => vv.swapped);
    bindPipInteraction(vv, wait, () => vv.swapped);
    const onFsChange = () => { if (current()) syncVideoZoomUi(vv); };
    if (typeof document.addEventListener === "function") {
      document.addEventListener("fullscreenchange", onFsChange);
      document.addEventListener("webkitfullscreenchange", onFsChange);
    }
    vv._fsCleanup = () => {
      if (typeof document.removeEventListener === "function") {
        document.removeEventListener("fullscreenchange", onFsChange);
        document.removeEventListener("webkitfullscreenchange", onFsChange);
      }
    };
    const snapLoop = () => {
      if (!current() || vv.mode !== "snap" || vv.peerVideoOn === false) return;
      const img = new Image();
      img.onload = () => { if (!current() || vv.peerVideoOn === false) return; el.src = img.src; box.classList.add("on"); fit(); vv.timer = setTimeout(snapLoop, 250); };
      img.onerror = () => { if (!current() || vv.peerVideoOn === false) return; vv.timer = setTimeout(snapLoop, 700); };      // 204 = chưa có ảnh: thử lại
      img.src = snapUrl();
    };
    vv.fallback = () => { if (vv.mode === "snap" || !current()) return; vv.mode = "snap"; clearTimeout(vv.timer); stopProbe(); box.dataset.mode = "snap"; resetImgSrc(); if (vv.peerVideoOn !== false) snapLoop(); };
    const startStreamAttempt = () => {
      if (!current() || vv.mode !== "stream" || vv.peerVideoOn === false) return;
      if (typeof el.setAttribute === "function") el.setAttribute("src", streamUrl());
      else el.src = streamUrl();
      startProbe();
      clearTimeout(vv.timer);
      vv.timer = setTimeout(() => { if (current() && vv.peerVideoOn !== false && !box.classList.contains("on")) vv.fallback(); }, 6000);      // luồng không ra hình sau 6 giây
    };
    vv._onLoad = () => { if (!current()) return; if (vv.mode === "stream") markReady(); else fit(); };
    vv._onError = () => {
      if (!current() || vv.mode !== "stream" || vv.peerVideoOn === false) return;
      stopProbe();
      clearTimeout(vv.timer);
      box.classList.remove("on"); vv.errors++;
      if (vv.errors >= 2) return vv.fallback();
      vv.timer = setTimeout(() => {
        if (!current() || vv.mode !== "stream" || vv.peerVideoOn === false) return;
        startStreamAttempt();
      }, 3000);      // chưa có hình (409) / ffmpeg đang dậy: thử lại một lần
    };
    el.addEventListener("load", vv._onLoad);
    el.addEventListener("error", vv._onError);
    vv.setPeerVideo = (on) => {
      if (!current() || typeof on !== "boolean" || on === vv.peerVideoOn) return;
      const prev = vv.peerVideoOn;
      vv.peerVideoOn = on;
      if (on === false) {
        clearTimeout(vv.timer); vv.timer = null;
        stopProbe();
        box.classList.remove("on");
        resetImgSrc();
      } else if (prev === false && on === true) {
        vv.errors = 0;
        clearTimeout(vv.timer); vv.timer = null;
        if (vv.mode === "snap") snapLoop();
        else startStreamAttempt();
      }
    };
    setPipCorner(vv, "br");
    setVideoSwap(vv, false);
    syncSelfVideo(vv);
    syncVideoZoomUi(vv);
    S.vv = vv;
    if (vv.peerVideoOn !== false) startStreamAttempt();
  } else {
    if (a.media && a.media.peer_video && typeof a.media.peer_video.on === "boolean" && typeof S.vv.setPeerVideo === "function") {
      S.vv.setPeerVideo(a.media.peer_video.on);
    }
    syncSelfVideo(S.vv);
    syncVideoZoomUi(S.vv);
  }
  const ffmpegMissing = isVideoFfmpegMissing(a);
  if (S.vv.wait) {
    S.vv.wait.textContent = ffmpegMissing ? FFMPEG_MISSING_MSG : "Đang chờ hình từ điện thoại…";
    if (S.vv.wait.classList) S.vv.wait.classList.toggle("warn", ffmpegMissing);
  }
  return S.vv.el;
}
function supportsSpeakerSinkSelect() {
  if (typeof window !== "undefined" && window.LowLat && typeof LowLat.supported === "function" && LowLat.supported()) {
    return (typeof AudioContext === "function" && AudioContext.prototype && "setSinkId" in AudioContext.prototype)
      || (typeof webkitAudioContext === "function" && webkitAudioContext.prototype && "setSinkId" in webkitAudioContext.prototype);
  }
  return (typeof HTMLMediaElement === "function" && HTMLMediaElement.prototype && "setSinkId" in HTMLMediaElement.prototype)
    || (typeof Audio === "function" && Audio.prototype && "setSinkId" in Audio.prototype);
}
function setCallGain(target, level) {
  const clamped = Math.max(0, Math.min(300, Math.round(Number(level) || 0)));
  const cur = (S.cm.gain && S.cm.gain[target]) ?? 100;
  if (clamped === cur) return;
  return changeGain(target, clamped - cur);
}
function selectMacCallDevice(kind, deviceId, label) {
  if (!["mic", "cam", "spk"].includes(kind)) return;
  const list = (S.devs && S.devs[kind]) || [];
  const id = deviceId || "";
  const item = id ? list.find((d) => d.id === id) : null;
  const resolvedLabel = item ? item.label : (label || "");
  setDevPref(kind, id, resolvedLabel);
  if (restartOnPick[kind]) restartOnPick[kind](id);
  renderCallCard();
  syncMacVideoControlState();
}
function toggleMacSpeaker() {
  const vol = (S.cm.gain && typeof S.cm.gain.speaker === "number") ? S.cm.gain.speaker : 100;
  if (!S.cm.listen) {
    toggleListen();
    if (vol <= 0) setCallGain("speaker", 100);
  } else if (vol <= 0) {
    setCallGain("speaker", 100);
  } else {
    toggleListen();
  }
}
let macDevsLoading = false;
let macVolDebounceT = 0;
function ensureMacDevsLoaded() {
  if (S.devs || macDevsLoading) return;
  macDevsLoading = true;
  listDevices().then((d) => {
    S.devs = d;
    renderCallCard();
    syncMacVideoControlState();
  }).catch(() => {
    if (!S.devs) S.devs = { mic: [], cam: [], spk: [] };
  }).finally(() => { macDevsLoading = false; });
}
function macCallDevMenu(kind) {
  if (S.cm.devMenu !== kind) return null;
  if (!S.devs) {
    ensureMacDevsLoaded();
    return h("div", { class: "zcall-menu", role: "menu" }, h("div", { class: "zcall-menu-note" }, "Đang tải danh sách…"));
  }
  const list = S.devs[kind] || [];
  const res = resolveCallDevice(kind, list);
  const selectedId = (res.source === "saved" || res.source === "label") && res.device ? res.device.id : "";
  const makeItem = (id, label, text) => {
    const active = id === selectedId;
    return h("button", {
      type: "button",
      role: "menuitemradio",
      class: "zcall-menu-item" + (active ? " active" : ""),
      "aria-checked": active ? "true" : "false",
      onclick: (e) => {
        if (e && typeof e.stopPropagation === "function") e.stopPropagation();
        S.cm.devMenu = "";
        selectMacCallDevice(kind, id, label);
      },
    }, (active ? "✓ " : "") + text);
  };
  const items = [makeItem("", "", "Tự động (ưu tiên máy Mac, không có thì USB)")];
  for (const d of list) items.push(makeItem(d.id, d.label, devOptionLabel(d)));
  return h("div", { class: "zcall-menu", role: "menu" }, items);
}
function macCallControlBar(a) {
  const isVideo = !!(a && isVideoCallActive(a));
  const vu = a ? getVideoUpgradeState(a) : null;
  const vupPending = !!(vu && vu.status === "pending");
  const vol = (S.cm.gain && typeof S.cm.gain.speaker === "number") ? S.cm.gain.speaker : 100;
  const micOn = !!S.cm.bmic, camOn = !!S.cm.bcam, spkOn = !!(S.cm.listen && vol > 0);
  const canSpkPick = supportsSpeakerSinkSelect();
  const fsActive = !!(S.vv && (isVideoFullscreen(S.vv) || S.vv.expanded));
  const pickCaret = (kind, title) => h("button", {
    type: "button",
    class: "zcall-caret" + (S.cm.devMenu === kind ? " open" : ""),
    "data-pick": kind,
    "aria-expanded": S.cm.devMenu === kind ? "true" : "false",
    "aria-haspopup": "menu",
    title,
    "aria-label": title,
    onclick: (e) => {
      if (e && typeof e.stopPropagation === "function") e.stopPropagation();
      S.cm.devMenu = S.cm.devMenu === kind ? "" : kind;
      if (S.cm.devMenu && !S.devs) ensureMacDevsLoaded();
      renderCallCard();
    },
  }, svg("chev_down"));
  const volInput = h("input", {
    type: "range",
    class: "zcall-vol",
    min: "0",
    max: "300",
    step: "10",
    value: String(vol),
    title: "Âm lượng loa: " + vol + "%",
    "aria-label": "Âm lượng loa",
    oninput: (e) => {
      const raw = e && e.target ? e.target.value : vol;
      const clamped = Math.max(0, Math.min(300, Math.round(Number(raw) || 0)));
      if (e && e.target) e.target.title = "Âm lượng loa: " + clamped + "%";
      clearTimeout(macVolDebounceT);
      macVolDebounceT = setTimeout(() => { setCallGain("speaker", raw); }, 120);
    },
    onchange: (e) => {
      clearTimeout(macVolDebounceT);
      const raw = e && e.target ? e.target.value : vol;
      setCallGain("speaker", raw);
    },
  });
  volInput.value = String(vol);
  return h("div", {
    class: "zcall-bar zcall-card-bar",
    role: "toolbar",
    "aria-label": "Điều khiển cuộc gọi",
    "data-mode": isVideo ? "video" : "voice",
  },
    h("div", { class: "zcall-grp", "data-kind": "mic" },
      h("button", {
        type: "button",
        class: "zcall-btn " + (micOn ? "on" : "off"),
        "data-ctrl": "mic",
        "data-state": micOn ? "on" : "off",
        "aria-pressed": micOn ? "true" : "false",
        title: micOn ? "Tắt micro" : "Bật micro",
        "aria-label": micOn ? "Tắt micro" : "Bật micro",
        onclick: toggleBrowserMic,
      }, svg(micOn ? "mic" : "mic_off"), h("span", { class: "sr-only" }, micOn ? "Mic máy này bật" : "Mic máy này tắt")),
      pickCaret("mic", "Chọn micro"),
      macCallDevMenu("mic")),
    isVideo ? h("div", { class: "zcall-grp", "data-kind": "cam" },
      h("button", {
        type: "button",
        class: "zcall-btn " + (camOn ? "on" : "off"),
        "data-ctrl": "cam",
        "data-state": camOn ? "on" : "off",
        "aria-pressed": camOn ? "true" : "false",
        disabled: !!S.cm.busy,
        title: camOn ? "Tắt camera" : "Bật camera",
        "aria-label": camOn ? "Tắt camera" : "Bật camera",
        onclick: toggleBrowserCam,
      }, svg(camOn ? "cam" : "cam_off"), h("span", { class: "sr-only" }, camOn ? "Camera máy này bật" : "Camera máy này tắt")),
      pickCaret("cam", "Chọn camera"),
      macCallDevMenu("cam")) : null,
    h("div", { class: "zcall-grp zcall-spk", "data-kind": "spk" },
      h("button", {
        type: "button",
        class: "zcall-btn " + (spkOn ? "on" : "off"),
        "data-ctrl": "spk",
        "data-state": spkOn ? "on" : "off",
        "aria-pressed": spkOn ? "true" : "false",
        title: spkOn ? "Tắt loa" : "Bật loa",
        "aria-label": spkOn ? "Tắt loa" : "Bật loa",
        onclick: toggleMacSpeaker,
      }, svg(spkOn ? "speaker" : "speaker_off"), h("span", { class: "sr-only" }, spkOn ? "Nghe trên máy này bật" : "Nghe trên máy này tắt")),
      volInput,
      canSpkPick ? pickCaret("spk", "Chọn loa") : null,
      canSpkPick ? macCallDevMenu("spk") : null),
    isVideo ? h("button", {
      type: "button",
      class: "zcall-btn",
      "data-ctrl": "swap",
      title: "Đổi chỗ hình",
      "aria-label": "Đổi chỗ hình",
      onclick: () => {
        if (S.vv) setVideoSwap(S.vv, !S.vv.swapped);
        else if (macVideoWinOpen()) postMacIpc({ type: "video_window_action", action: "swap" });
      },
    }, svg("swap")) : null,
    isVideo ? h("button", {
      type: "button",
      class: "zcall-btn",
      "data-ctrl": "fs",
      title: fsActive ? "Thu nhỏ toàn màn hình" : "Toàn màn hình",
      "aria-label": fsActive ? "Thu nhỏ toàn màn hình" : "Toàn màn hình",
      onclick: () => {
        if (S.vv) toggleVideoFullscreen(S.vv);
        else if (macVideoWinOpen()) postMacIpc({ type: "video_window_action", action: "fullscreen" });
      },
    }, svg(fsActive ? "compress" : "expand")) : null,
    (!isVideo && a && a.type !== "group") ? h("button", {
      type: "button",
      class: "zcall-btn" + (vupPending ? " on" : ""),
      "data-ctrl": "upgrade_video",
      "data-vup-act": "request",
      disabled: !!(S.vup.busy || vupPending),
      title: "Chuyển sang video",
      "aria-label": "Chuyển sang video",
      onclick: requestVideoUpgrade,
    }, svg("cam"), h("span", { class: "sr-only" }, "Chuyển sang video")) : null,
    h("button", {
      type: "button",
      class: "zcall-btn zcall-hang end",
      "data-ctrl": "hang",
      title: "Kết thúc cuộc gọi",
      "aria-label": "Kết thúc cuộc gọi",
      onclick: endCall,
    }, svg("hang")));
}
function mediaToggles() {
  const insecure = micInsecure(), mac = isMacDesktop();
  const warn = insecure ? h("div", { class: "mic-warn warn", role: "note" }, micBlockedMsg()) : null;
  const camWarn = S.cm.camDiag && S.cm.camDiag.text ? h("div", { class: "cam-diag warn", role: "alert" }, S.cm.camDiag.text) : null;
  if (mac) {
    return h("div", { class: "mt mac-call-mt" }, macCallControlBar(S.calls && S.calls.active), warn, camWarn);
  }
  const own = [
    ["bmic", "mic", "Mic máy này", toggleBrowserMic, insecure ? micBlockedMsg() : "Nói vào mic của máy đang mở WebUI (điện thoại/máy tính) sang bên kia"],
    ["bcam", "cam", "Camera máy này", toggleBrowserCam, insecure ? micBlockedMsg() : "Gửi hình webcam của máy đang mở WebUI (USB hoặc có sẵn) sang bên kia"],
    ["listen", "speaker", "Nghe trên máy này", toggleListen, "Nghe tiếng bên kia ngay trên máy đang mở WebUI"]
  ].map(([key, icon, label, fn, tip]) =>
    h("button", { class: "tg" + (S.cm[key] ? " on" : ""), type: "button", "aria-pressed": S.cm[key] ? "true" : "false", title: tip, onclick: fn }, svg(icon), h("span", {}, label + (S.cm[key] ? " bật" : " tắt"))));
  const row = h("div", { class: "tgs" }, [["mic", "mic", "Mic nhà"], ["speaker", "speaker", "Loa nhà"], ["video", "cam", "Camera nhà"]].map(([key, icon, label]) =>
    h("button", { class: "tg" + (S.cm[key] ? " on" : ""), type: "button", "aria-pressed": S.cm[key] ? "true" : "false", disabled: !!S.cm.busy,
      title: label + " trong nhà (R1/camera): " + (S.cm[key] ? "đang bật, bấm để tắt" : "đang tắt, bấm để bật"), onclick: () => toggleMedia(key) },
      svg(icon), h("span", {}, label + (S.cm[key] ? " bật" : " tắt")))));
  const gains = [["mic", "Mic"], ["speaker", "Loa"]].map(([key, label]) => {
    const g = (S.cm.gain && S.cm.gain[key]) ?? 100;
    return h("div", { class: "gn" + (g === 0 ? " mute" : "") },
      h("button", { type: "button", "aria-label": "Giảm âm lượng " + label.toLowerCase(), disabled: g <= 0, onclick: () => changeGain(key, -10) }, "−"),
      h("span", { class: "gv", title: "Âm lượng " + label.toLowerCase() + " (100% = giữ nguyên)" }, label + " " + g + "%"),
      h("button", { type: "button", "aria-label": "Tăng âm lượng " + label.toLowerCase(), disabled: g >= 300, onclick: () => changeGain(key, 10) }, "+"));
  });
  const a = S.calls && S.calls.active;
  const vu = a ? getVideoUpgradeState(a) : null;
  const vupPending = !!(vu && vu.status === "pending");
  const upgradeBtn = (a && a.type !== "video" && a.type !== "group")
    ? h("button", {
        class: "tg vup-btn",
        type: "button",
        "data-vup-act": "request",
        disabled: !!(S.vup.busy || vupPending),
        title: "Xin bên kia chuyển cuộc gọi thoại sang video",
        onclick: requestVideoUpgrade,
      }, svg("cam"), h("span", {}, "Chuyển sang video"))
    : null;
  return h("div", { class: "mt" }, h("div", { class: "tgs own" }, own), warn, camWarn, row, upgradeBtn, h("div", { class: "gns" }, gains), callDevices());
}
setInterval(noOverlap(() => { const a = S.calls.active; if (a && (a.status === "answered" || a.answered_at)) return refreshCallMedia(); }), 3000);
async function endCall() { if (isWebSession()) { toast(WEB_CALL_TOOLTIP, 5000); return; } const a = S.calls.active; if (!a) return; const r = await api("/api/call/end", "POST", { call_id: a.call_id }); if (r.error) toast("Lỗi kết thúc cuộc gọi: " + callErrText(r.error), 5000); await loadCalls(); }
// Cửa sổ cuộc gọi TÁCH RỜI (/call): một cửa sổ trình duyệt riêng, kéo đổi cỡ được; video và nút trong đó tự xếp lại theo cỡ cửa sổ (call.css).
// Cuộc gọi VIDEO tự mở cửa sổ này khi bấm Gọi video / Nghe (trình duyệt chỉ cho mở cửa sổ ngay trong lúc bấm); «Đưa về đây» tắt thói quen đó.
const CALLWIN_CMD_KEY = "zalo-callwin-cmd";
const CALLWIN_CLOSED_KEY = "zalo-callwin-closed";
const CALLWIN_BC_NAME = "ralo-callwin";
let callWinCmdSeq = 0;
let callWinBc = null;
let callWinBcBound = false;
S.callWin = null;
S.callWinAcct = "";
S._callCardSig = "";
function callWinOrigin() {
  return typeof location !== "undefined" && location && typeof location.origin === "string" && location.origin && location.origin !== "null"
    ? location.origin
    : "";
}
function currentCallWinAcct(account) {
  if (typeof account === "string" && account.trim()) return account.trim();
  if (S.calls && S.calls.active && typeof S.calls.active.account === "string" && S.calls.active.account.trim()) {
    return S.calls.active.account.trim();
  }
  return S.uid ? String(S.uid) : "";
}
const callWinOpen = () => {
  try { return !!(S.callWin && !S.callWin.closed); } catch (e) { return false; }
};
function syncCallWinClosed(closedAcct) {
  if (!S.callWin) return false;
  let closed = false;
  try { closed = !!S.callWin.closed; } catch (e) { closed = true; }
  if (!closed && closedAcct !== undefined) {
    const target = String(closedAcct || "");
    if (!target || !S.callWinAcct || target === S.callWinAcct) closed = true;
  }
  if (!closed) return false;
  S.callWin = null;
  S.callWinAcct = "";
  S._callCardSig = "";
  if (S.calls && S.calls.active) renderCallCard();
  return true;
}
function getCallWinBc() {
  if (!callWinBc && typeof BroadcastChannel === "function") {
    try { callWinBc = new BroadcastChannel(CALLWIN_BC_NAME); } catch (e) { callWinBc = null; }
  }
  if (callWinBc && !callWinBcBound && typeof callWinBc.addEventListener === "function") {
    callWinBcBound = true;
    callWinBc.addEventListener("message", (e) => {
      if (e && e.data && e.data.type === "ralo_callwin_closed") {
        syncCallWinClosed(e.data.account ? String(e.data.account) : "");
      }
    });
  }
  return callWinBc;
}
function signalCallWinClose(win, acct, callId) {
  const payload = { cmd: "close", type: "ralo_callwin_close", account: acct || "", call_id: callId || "", ts: Date.now(), nonce: ++callWinCmdSeq };
  if (win && typeof win.postMessage === "function") {
    const origins = [];
    const o1 = callWinOrigin();
    const o2 = publicOrigin();
    if (o1) origins.push(o1);
    if (o2 && origins.indexOf(o2) === -1) origins.push(o2);
    for (let i = 0; i < origins.length; i++) {
      try { win.postMessage(payload, origins[i]); } catch (e) { /* ignore */ }
    }
  }
  try { localStorage.setItem(CALLWIN_CMD_KEY, JSON.stringify(payload)); } catch (e) { /* riêng tư */ }
  try { const bc = getCallWinBc(); if (bc) bc.postMessage(payload); } catch (e) { /* ignore */ }
}
if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
  window.addEventListener("focus", () => { syncCallWinClosed(); });
  window.addEventListener("storage", (e) => {
    if (!e || e.key !== CALLWIN_CLOSED_KEY || !e.newValue) return;
    try {
      const d = JSON.parse(e.newValue);
      syncCallWinClosed(d && d.account ? String(d.account) : "");
    } catch (err) { /* ignore */ }
  });
  window.addEventListener("message", (e) => {
    if (!e || !e.data || typeof e.data !== "object") return;
    const origin = callWinOrigin();
    const pub = publicOrigin();
    if ((origin || pub) && e.origin && e.origin !== origin && e.origin !== pub) return;
    if (e.data.type === "ralo_callwin_closed") {
      syncCallWinClosed(e.data.account ? String(e.data.account) : "");
    }
  });
}
if (typeof document !== "undefined" && typeof document.addEventListener === "function") {
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) syncCallWinClosed();
  });
}
getCallWinBc();
function callWinPref() { if (isMacDesktop() || root.dataset.bp === "phone") return false; try { return localStorage.getItem("zalo-callwin") !== "0"; } catch (e) { return true; } }
function setCallWinPref(on) { try { localStorage.setItem("zalo-callwin", on ? "1" : "0"); } catch (e) { /* riêng tư */ } }
function buildCallWindowUrl(account) {
  const acct = currentCallWinAcct(account);
  const ing = (typeof window !== "undefined" && window.__zIng) ? String(window.__zIng) : "";
  const pub = (!ing && !isMacDesktop()) ? publicOrigin() : "";
  const base = pub ? (pub + "/call") : (ing + "/call");
  return acct ? (base + "?account=" + encodeURIComponent(acct)) : base;
}
function openCallWindow(account) {
  const acct = currentCallWinAcct(account);
  if (callWinOpen() && S.callWinAcct === acct) { try { S.callWin.focus(); } catch (e) { /* ignore */ } return S.callWin; }
  let win = null;
  const url = buildCallWindowUrl(acct);
  const winName = acct ? ("zalo-call-" + acct.replace(/[^A-Za-z0-9_-]/g, "_")) : "zalo-call";
  try { win = window.open(url, winName, "popup=yes,width=960,height=600,resizable=yes"); } catch (e) { win = null; }
  if (!win) { toast("Trình duyệt đã chặn cửa sổ bật lên — hãy cho phép cửa sổ bật lên cho trang này rồi bấm «Tách cửa sổ».", 7000); return null; }
  S.callWin = win; S.callWinAcct = acct; setCallWinPref(true); S._callCardSig = ""; renderCallCard();
  return win;
}
function closeCallWindow(ev) {
  if (ev && typeof ev.stopPropagation === "function") ev.stopPropagation();
  setCallWinPref(false);
  const win = S.callWin;
  const acct = S.callWinAcct || currentCallWinAcct();
  const cid = S.calls && S.calls.active ? String(S.calls.active.call_id || "") : "";
  S.callWin = null;
  S.callWinAcct = "";
  signalCallWinClose(win, acct, cid);
  try { if (win && !win.closed && typeof win.close === "function") win.close(); } catch (e) { /* ignore */ }
  S._callCardSig = "";
  renderCallCard();
}
function macVideoWinSupported() {
  return isMacDesktop() && typeof window !== "undefined" && typeof window.ipc === "object" && window.ipc !== null && typeof window.ipc.postMessage === "function";
}
function macVideoWinOpen() {
  return macVideoWinSupported() && S.macVideoWin.open && !!S.macVideoWin.callId;
}
function postMacIpc(payload) {
  try {
    if (typeof window !== "undefined" && typeof window.ipc === "object" && window.ipc !== null && typeof window.ipc.postMessage === "function") {
      window.ipc.postMessage(JSON.stringify(payload));
      return true;
    }
  } catch (e) { /* ignore */ }
  return false;
}
// P3-2: báo cho phía native khi quyền camera/mic bị từ chối ở tầng WKWebView
// (người dùng bấm Không cho phép ở hộp thoại native) — native chỉ ghi log,
// không tự cấp lại quyền.
function reportMacPermissionDenied(kind) {
  if (kind !== "cam" && kind !== "mic") return;
  if (isMacDesktop()) postMacIpc({ type: "mac_permission_denied", kind });
}
function isVideoCallActive(a, mc) {
  const counters = mc || (a && a.media && a.media.counters);
  return !!a && (a.type === "video" || !!(counters && counters.video_rx > 0) || !!(a.media && a.media.peer_video && a.media.peer_video.on));
}
function syncMacVideoWindow(a, answered, mc) {
  if (!a || !answered || !isVideoCallActive(a, mc)) {
    if (S.macVideoWin.open) {
      S.macVideoWin.open = false;
      S.macVideoWin.callId = "";
      S.macVideoWin.title = "";
      postMacIpc({ type: "close_video_window" });
    }
    S.macVideoWin.ready = false;
    S.macVideoWin.lastStateSig = "";
    if (!a) S.macVideoWin.dockedCallId = "";
    return;
  }
  if (!macVideoWinSupported()) return;
  const cid = String(a.call_id);
  if (S.macVideoWin.dockedCallId === cid) return;
  const title = peerName(a);
  if (!S.macVideoWin.open || S.macVideoWin.callId !== cid) {
    if (postMacIpc({ type: "open_video_window", call_id: cid, title, account: S.uid ? String(S.uid) : "" })) {
      S.macVideoWin = { open: true, callId: cid, title, dockedCallId: "", ready: false, lastStateSig: "" };
    }
  } else if (S.macVideoWin.title !== title) {
    S.macVideoWin.title = title;
    postMacIpc({ type: "update_video_window", call_id: cid, title });
  }
}
function openMacVideoWindow() {
  const a = S.calls && S.calls.active;
  if (!a || !macVideoWinSupported()) return;
  const answered = a.status === "answered" || !!a.answered_at;
  const mc = a.media && a.media.counters;
  if (!answered || !isVideoCallActive(a, mc)) return;
  S.macVideoWin.dockedCallId = "";
  if (S.macVideoWin.open && S.macVideoWin.callId === String(a.call_id)) focusMacVideoWindow();
  else syncMacVideoWindow(a, answered, mc);
  renderCallCard();
}
function focusMacVideoWindow() {
  if (macVideoWinOpen()) postMacIpc({ type: "focus_video_window" });
}
function dockMacVideoWindow() {
  const a = S.calls && S.calls.active;
  if (a) S.macVideoWin.dockedCallId = String(a.call_id);
  S.macVideoWin.open = false;
  S.macVideoWin.callId = "";
  S.macVideoWin.title = "";
  S.macVideoWin.ready = false;
  S.macVideoWin.lastStateSig = "";
  postMacIpc({ type: "close_video_window" });
  renderCallCard();
}
function buildMacVideoControlState() {
  const devs = S.devs || { mic: [], cam: [], spk: [] };
  const selId = (k) => {
    const res = resolveCallDevice(k, devs[k] || []);
    return (res.source === "saved" || res.source === "label") && res.device ? res.device.id : "";
  };
  return {
    mic: !!S.cm.bmic,
    cam: !!S.cm.bcam,
    speaker: !!S.cm.listen,
    volume: (S.cm.gain && typeof S.cm.gain.speaker === "number") ? S.cm.gain.speaker : 100,
    busy: String(S.cm.busy || ""),
    can_select_speaker: supportsSpeakerSinkSelect(),
    selected: { mic: selId("mic"), cam: selId("cam"), spk: selId("spk") },
    devices: {
      mic: (devs.mic || []).map((d) => ({ id: d.id, label: d.label, transport: d.transport || "" })),
      cam: (devs.cam || []).map((d) => ({ id: d.id, label: d.label, transport: d.transport || "" })),
      spk: (devs.spk || []).map((d) => ({ id: d.id, label: d.label, transport: d.transport || "" })),
    },
  };
}
function syncMacVideoControlState(force) {
  if (!macVideoWinOpen() || !S.macVideoWin.ready) return;
  const state = buildMacVideoControlState();
  const sig = JSON.stringify(state);
  if (!force && S.macVideoWin.lastStateSig === sig) return;
  S.macVideoWin.lastStateSig = sig;
  postMacIpc({ type: "sync_video_state", state });
}
function handleMacVideoControl(cmd) {
  if (!cmd || typeof cmd !== "object") return;
  S.macVideoWin.ready = true;
  switch (cmd.action) {
    case "toggle_mic": toggleBrowserMic(); break;
    case "toggle_cam": toggleBrowserCam(); break;
    case "toggle_speaker": toggleMacSpeaker(); break;
    case "set_volume": setCallGain("speaker", cmd.level); break;
    case "select_device": selectMacCallDevice(cmd.kind, cmd.device_id, cmd.label); break;
    case "hangup": endCall(); break;
    case "request_state":
      syncMacVideoControlState(true);
      if (!S.devs) listDevices().then((d) => { S.devs = d; renderCallCard(); syncMacVideoControlState(true); }).catch(() => {});
      break;
    case "refresh_devices":
      listDevices(true).then((d) => { S.devs = d; renderCallCard(); syncMacVideoControlState(true); }).catch(() => {});
      break;
  }
}
if (typeof window !== "undefined") {
  window.__raloMacVideoWindowClosed = (reason) => {
    const a = S.calls && S.calls.active;
    if (a && (reason === "user" || reason === "dock" || !reason)) S.macVideoWin.dockedCallId = String(a.call_id);
    S.macVideoWin.open = false;
    S.macVideoWin.callId = "";
    S.macVideoWin.title = "";
    S.macVideoWin.ready = false;
    S.macVideoWin.lastStateSig = "";
    if (a) renderCallCard();
  };
  window.__raloMacVideoControl = handleMacVideoControl;
  // P3-4: menu bar Find (Cmd+F) gọi từ Rust qua evaluate_script.
  window.__raloMacOpenChatSearch = openChatSearch;
}
// Cửa sổ riêng của hình đối tác (#vidwin): giữ NGUYÊN phần tử khung giữa các lần vẽ lại thẻ để luồng hình không bị khởi động lại.
function showVideoWin(box) {
  const win = $("vidwin");
  if (!box) {
    win.hidden = true;
    win.classList.remove("vv-expanded", "vv-fullscreen", "vv-compact");
    if (win.dataset) delete win.dataset.zoom;
    if (win.firstChild) win.replaceChildren();
    return;
  }
  win.hidden = false;
  if (win.firstChild !== box) put(win, box);
  if (S.vv && S.vv.el === box) syncVideoZoomUi(S.vv);
}
// Điện thoại + cuộc gọi VIDEO: mặc định ẨN mọi thao tác để nhường chỗ cho hình; chạm vào hình thì hiện, tự ẩn sau 5 giây không chạm (chạm nút cũng gia hạn).
let ccHideT = 0;
function setCallUi(on) {
  const card = $("callcard"); clearTimeout(ccHideT);
  card.dataset.ui = on ? "1" : "0";
  if (on) ccHideT = setTimeout(() => setCallUi(false), 5000);
}
function toggleCallUi() { setCallUi($("callcard").dataset.ui !== "1"); }
$("callcard").addEventListener("click", () => { if ($("callcard").dataset.ui === "1") setCallUi(true); });
function callCardRenderSig(a, row, opts) {
  if (!a) return "";
  if (a.direction === "in" && a.status === "incoming" && !a.answered_at) {
    return JSON.stringify([
      "in",
      String(a.call_id),
      a.type,
      peerName(a),
      avatarSig(row),
      !!(S.groupSeen && S.groupSeen[String(a.call_id)]),
      typeof isWebSession === "function" ? !!isWebSession() : false,
      !!(a.diag && a.diag.web_only),
      a.answer_wait > 0 ? 1 : 0,
    ]);
  }
  const o = opts || {};
  const answered = !!o.answered;
  const ringing = !!o.ringing;
  const ready = !!o.ready;
  const vu = o.vu || getVideoUpgradeState(a);
  const vuSig = vu ? [vu.direction, vu.status, vu.requested_at || vu.at || "", vu.expires_at || "", S.vup && S.vup.busy ? 1 : 0] : null;
  const base = [
    "act",
    String(a.call_id),
    a.type,
    a.direction,
    answered ? 1 : 0,
    ringing ? 1 : 0,
    peerName(a),
    avatarSig(row),
    isMacDesktop() ? 1 : 0,
    o.winOpen ? 1 : 0,
    o.macVwinSup ? 1 : 0,
    o.macVwinOpen ? 1 : 0,
    isVideoFfmpegMissing(a) ? 1 : 0,
    o.noMedia ? 1 : 0,
    a.request_sent === false ? 1 : 0,
    vuSig,
    ready ? 1 : 0,
    o.macBarReady ? 1 : 0,
  ];
  if (ready) {
    base.push(
      micInsecure() ? 1 : 0,
      S.cm.camDiag ? S.cm.camDiag.text : "",
      !!S.cm.mic,
      !!S.cm.speaker,
      !!S.cm.video,
      !!S.cm.bmic,
      !!S.cm.bcam,
      !!S.cm.listen,
      String(S.cm.busy || ""),
      !!S.cm.devOpen,
      String(S.cm.devMenu || ""),
      (S.cm.gain && S.cm.gain.mic) ?? 100,
      (S.cm.gain && S.cm.gain.speaker) ?? 100,
      !!(S.vv && (isVideoFullscreen(S.vv) || S.vv.expanded)),
      supportsSpeakerSinkSelect() ? 1 : 0
    );
    if (S.cm.devOpen || S.cm.devMenu) {
      base.push(
        S.devs ? ["mic", "cam", "spk"].map((k) => (S.devs[k] || []).map((d) => d.id + ":" + d.label).join(",")).join("|") : "loading",
        [devPref("mic"), devPref("cam"), devPref("spk")].join(",")
      );
    }
  }
  return JSON.stringify(base);
}
function renderCallCard() {
  const card = $("callcard"), a = S.calls.active;
  if (!a) { S._callCardSig = ""; if (S.callWin && !callWinOpen()) { S.callWin = null; S.callWinAcct = ""; } resetVideoUpgradeState(""); clearTimeout(macVolDebounceT); macVolDebounceT = 0; S.cm.devMenu = ""; S.cm.ffmpegMissing = false; card.classList.remove("mac-callcard"); syncMacVideoWindow(null, false, null); cleanupVideoView(S.vv); S.vv = null; card.hidden = true; card.replaceChildren(); showVideoWin(null); delete card.dataset.state; delete card.dataset.video; delete card.dataset.ui; clearTimeout(ccHideT); S.cm.camDiag = null; stopBrowserMic(); stopBrowserCam(false); stopListen(); return; }
  if (S.vup.id && S.vup.id !== String(a.call_id)) resetVideoUpgradeState(a.call_id);
  const row = rowOf(a.type === "group" ? "group" : "user", a.thread_id) || { id: String(a.thread_id), name: peerName(a), type: a.type === "group" ? "group" : "user" };
  const cardEmpty = !card.children || card.children.length === 0;
  if (a.direction === "in" && a.status === "incoming" && !a.answered_at) {       // cuộc gọi ĐẾN, chưa ai nghe: popup hai nút như Ralo PC
    S.cm.devMenu = ""; card.classList.remove("mac-callcard");
    syncMacVideoWindow(null, false, null);
    card.hidden = false; card._since = a.started_at; showVideoWin(null); card.dataset.state = "incoming"; card.dataset.video = "0";
    if (a.type === "group") {                // cuộc gọi NHÓM đến: app chỉ BÁO (chưa nghe được); nút «Đã biết» chỉ ẩn thẻ ở trình duyệt này, không gửi gì cho Ralo
      if ((S.groupSeen || (S.groupSeen = {}))[String(a.call_id)]) { S._callCardSig = ""; card.hidden = true; card.replaceChildren(); delete card.dataset.state; return; }
      const sig = callCardRenderSig(a, row, {});
      if (cardEmpty || sig !== S._callCardSig) {
        put(card, h("div", { class: "top" }, avatar(row), h("div", { style: "flex:1;min-width:0" }, h("div", { class: "nm" }, peerName(a)), h("div", { class: "call-meta" }, h("div", { class: "st" }, "Cuộc gọi NHÓM đến — app chưa nghe được, hãy nghe trên điện thoại"), h("div", { class: "tm", id: "call-t" }, fmtDur(Date.now() / 1000 - a.started_at))))),
          h("div", { class: "acts" }, h("button", { class: "end", type: "button", onclick: () => { S.groupSeen[String(a.call_id)] = true; renderCallCard(); } }, svg("hang"), "Đã biết")));
        S._callCardSig = sig;
      } else {
        const tEl = $("call-t"); if (tEl) tEl.textContent = fmtDur(Date.now() / 1000 - a.started_at);
      }
      return;
    }
    if ((typeof isWebSession === "function" && isWebSession()) || (a.diag && a.diag.web_only)) {
      if ((S.groupSeen || (S.groupSeen = {}))[String(a.call_id)]) { S._callCardSig = ""; card.hidden = true; card.replaceChildren(); delete card.dataset.state; return; }
      const sig = callCardRenderSig(a, row, {});
      if (cardEmpty || sig !== S._callCardSig) {
        put(card, h("div", { class: "top" }, avatar(row), h("div", { style: "flex:1;min-width:0" }, h("div", { class: "nm" }, peerName(a)), h("div", { class: "call-meta" }, h("div", { class: "st" }, "Cuộc gọi đến — nhận trên điện thoại/Zalo PC"), h("div", { class: "tm", id: "call-t" }, fmtDur(Date.now() / 1000 - a.started_at))))),
          h("div", { class: "acts" }, h("button", { class: "end", type: "button", onclick: () => { S.groupSeen[String(a.call_id)] = true; renderCallCard(); } }, svg("hang"), "Đã biết")));
        S._callCardSig = sig;
      } else {
        const tEl = $("call-t"); if (tEl) tEl.textContent = fmtDur(Date.now() / 1000 - a.started_at);
      }
      return;
    }
    const sig = callCardRenderSig(a, row, {});
    if (cardEmpty || sig !== S._callCardSig) {
      put(card, h("div", { class: "top" }, avatar(row), h("div", { style: "flex:1;min-width:0" }, h("div", { class: "nm" }, peerName(a)), h("div", { class: "call-meta" }, h("div", { class: "st" }, a.type === "video" ? "Cuộc gọi video đến…" : "Cuộc gọi đến…"), h("div", { class: "tm", id: "call-t" }, fmtDur(Date.now() / 1000 - a.started_at))))),
        h("div", { class: "acts" }, h("button", { class: "end", type: "button", onclick: () => rejectCall(a) }, svg("hang"), "Từ chối"), h("button", { class: "ok", type: "button", disabled: a.answer_wait > 0, title: a.answer_wait > 0 ? "Đang nối relay, chờ một chút rồi nghe" : "", onclick: () => answerCall(a) }, svg("phone"), a.answer_wait > 0 ? "Đang nối relay…" : "Nghe")));
      S._callCardSig = sig;
    } else {
      const tEl = $("call-t"); if (tEl) tEl.textContent = fmtDur(Date.now() / 1000 - a.started_at);
    }
    if (a.answer_wait > 0) setTimeout(() => { if (typeof loadCalls === "function") loadCalls(); }, Math.max(300, Math.min(1500, a.answer_wait * 1000 + 100)));          // nút Nghe chỉ bật khi đã đổ chuông đủ lâu (server: answer_wait)
    return;
  }
  const answered = a.status === "answered" || !!a.answered_at, ringing = !answered && a.request_sent === true;
  // Cảnh báo CHỈ khi đã nối >8 giây mà chưa thấy gói tiếng/hình nào chạy (số đếm thật của cuộc gọi) — không dựa vào cờ «engine» của cuộc gọi đi
    // (ảnh 12/11: cuộc gọi đến chạy bình thường vẫn bị báo sai ngay giây đầu).
    const since = (answered && a.answered_at) || a.started_at, mc = a.media && a.media.counters, flowing = !!(mc && (mc.rtp_tx > 0 || mc.rtp_rx > 0));
    const noMedia = answered && Date.now() / 1000 - since > 8 && !flowing;
  syncMacVideoWindow(a, answered, mc);
  const winOpen = callWinOpen();
  const macVwinSup = macVideoWinSupported() && isVideoCallActive(a, mc);
  const macVwinOpen = macVideoWinOpen();
  const detached = winOpen || macVwinOpen;
  const ready = answered && opsReady(a);
  const macBarReady = isMacDesktop() && ready;
  if (!macBarReady) S.cm.devMenu = "";
  card.classList.toggle("mac-callcard", macBarReady);
  card.hidden = false; card.dataset.state = answered ? "live" : "ring";
  const vu = answered ? getVideoUpgradeState(a) : null;
  const sig = callCardRenderSig(a, row, { answered, ringing, winOpen, macVwinSup, macVwinOpen, noMedia, vu, ready, macBarReady });
  if (cardEmpty || sig !== S._callCardSig) {
    put(card,
      h("div", { class: "top" }, avatar(row), h("div", { style: "flex:1;min-width:0" }, h("div", { class: "nm" }, (a.type === "video" ? "Video · " : "") + peerName(a)), h("div", { class: "call-meta" }, h("div", { class: "st" }, answered ? "Đang trong cuộc gọi" : ringing ? "Đang đổ chuông…" : "Đang kết nối…"), h("div", { class: "tm", id: "call-t" }, fmtDur(Date.now() / 1000 - since))))),
      answered && !isMacDesktop() ? h("div", { class: "popout-row" }, winOpen
        ? [h("span", { class: "popout-note" }, "Đang mở ở cửa sổ riêng"), h("button", { class: "link", type: "button", "data-call-act": "dock", onclick: closeCallWindow }, "Đưa về đây")]
        : h("button", { class: "link", type: "button", "data-call-act": "popout", title: "Mở cuộc gọi ở một cửa sổ riêng, kéo to nhỏ tùy ý", onclick: openCallWindow }, svg("popout"), " Tách cửa sổ")) : null,
      answered && macVwinSup ? h("div", { class: "popout-row mac-vwin-bar" }, macVwinOpen
        ? [h("span", { class: "popout-note" }, "Video đang ở cửa sổ riêng"), h("button", { class: "link", type: "button", onclick: focusMacVideoWindow }, "Hiện cửa sổ"), h("button", { class: "link", type: "button", onclick: dockMacVideoWindow }, "Thu về đây")]
        : h("button", { class: "link", type: "button", onclick: openMacVideoWindow }, svg("popout"), " Mở cửa sổ video")) : null,
      answered && isVideoFfmpegMissing(a) ? h("div", { class: "warn", role: "alert" }, FFMPEG_MISSING_MSG) : null,
      answered && noMedia ? h("div", { class: "warn" }, "Đã nối hơn 8 giây nhưng chưa thấy gói tiếng/hình nào chạy qua; bên kia có thể báo “kết nối không ổn định”.") : null,
      a.request_sent === false ? h("div", { class: "warn" }, "Bước 2 chưa gửi được, bên kia có thể chưa đổ chuông.") : null,
      answered ? renderVideoUpgradeBox(a) : null,
      answered ? (ready ? mediaToggles() : h("div", { class: "ops-wait", role: "status" }, "Đang nối với Ralo, mic, loa, camera…")) : null,
      macBarReady ? null : h("div", { class: "acts" }, h("button", { class: "end", type: "button", onclick: endCall }, svg("hang"), "Kết thúc")));
    S._callCardSig = sig;
  } else {
    const tEl = $("call-t"); if (tEl) tEl.textContent = fmtDur(Date.now() / 1000 - since);
  }
  if (ready) { markOpsReady(a); applyCallDevices(a); }
  else if (answered && !S.cm.pollT) S.cm.pollT = setTimeout(() => { S.cm.pollT = 0; loadCalls(); }, 400);     // chưa sẵn sàng: hỏi lại sát (0,4 s) thay vì chờ nhịp 3–5 giây
  if (detached && S.vv) { cleanupVideoView(S.vv); S.vv = null; }
  const vvEl = answered && !detached ? videoView(a, mc) : null;
  if (vvEl && card.dataset.video !== "1") setCallUi(false);                   // vừa có hình: bắt đầu ở trạng thái ẩn thao tác
  card.dataset.video = vvEl ? "1" : "0";                                      // điện thoại: có hình thì hình phủ cả màn hình, thẻ chỉ còn lớp nút phía trên
  showVideoWin(vvEl);        // khung hình đối tác là CỬA SỔ RIÊNG; đã tách ra cửa sổ trình duyệt thì không vẽ thêm ở đây (tránh hai luồng)
  if (answered && S.cm.id !== String(a.call_id)) { clearTimeout(macVolDebounceT); macVolDebounceT = 0; S.cm.id = String(a.call_id); S.cm.mic = S.cm.speaker = S.cm.video = false; S.cm.ffmpegMissing = false; S.cm.loaded = false; S.cm.t0 = performance.now(); S.cm.camDiag = null; S._callCardSig = ""; stopBrowserMic(); stopBrowserCam(false); stopListen(); refreshCallMedia(); }
  card._since = since;
  syncMacVideoControlState();
}
const INCOMING_CALL_TIMEOUT_S = 60;
let staleCallCheckAt = 0;
function checkIncomingCallStale(nowSec) {
  const a = S.calls && S.calls.active;
  if (!a || a.direction !== "in" || a.status !== "incoming" || a.answered_at) return false;
  const now = typeof nowSec === "number" ? nowSec : Date.now() / 1000;
  const started = Number(a.started_at || 0);
  if (!started || now - started < INCOMING_CALL_TIMEOUT_S) return false;
  S.calls.active = null;
  renderCallCard();
  if (typeof syncCallButtons === "function") syncCallButtons();
  if ($("dot-calls")) $("dot-calls").hidden = true;
  if (now - staleCallCheckAt >= 5 && typeof loadCalls === "function") {
    staleCallCheckAt = now;
    loadCalls();
  }
  return true;
}
setInterval(() => { checkIncomingCallStale(Date.now() / 1000); tickVideoUpgrade(); const c = $("callcard"), t = $("call-t"); if (t && c._since) t.textContent = fmtDur(Date.now() / 1000 - c._since); }, 1000);
function callPill(c) {
  if (c.status === "answered" || c.answered_at) return h("span", { class: "pill ok" }, "Đã nghe máy");
  if (c.status === "error" || c.detail === "server_rejected") return h("span", { class: "pill bad", title: String(c.detail || "") }, c.error_kind ? (ERROR_KIND[c.error_kind] || "Lỗi") : "Lỗi");
  if (c.detail === "web_incoming_only") return h("span", { class: "pill warn" }, "Nhận trên ĐT/PC");
  if (c.detail === "missed") return h("span", { class: "pill warn" }, "Cuộc gọi nhỡ");
  if (c.detail === "ring_timeout") return h("span", { class: "pill warn" }, "Không nghe máy");
  if (c.status === "sent") return h("span", { class: "pill" }, "Đang gọi");
  return h("span", { class: "pill" }, endText(c.detail) || "Đã kết thúc");
}
function callList() {
  let list = S.calls.calls.filter((c) => !S.q || plain(peerName(c)).includes(plain(S.q)) || String(c.thread_id).includes(S.q));
  if (S.filter.calls === "missed") list = list.filter((c) => !(c.status === "answered" || c.answered_at));
  return list;
}
function renderCallRows(ul) {
  ul.replaceChildren(); const list = callList();
  if (!list.length) ul.append(h("li", { class: "list-note" }, "Chưa có cuộc gọi nào."));
  for (const c of list) {
    const row = rowOf(c.type === "group" ? "group" : "user", c.thread_id) || { id: String(c.thread_id), name: peerName(c), type: c.type === "group" ? "group" : "user" };
    ul.append(h("li", {}, h("button", { class: "row", type: "button", onclick: () => openThread(row) }, avatar(row), h("div", { class: "row-main" },
      h("div", { class: "row-top" }, h("span", { class: "row-name" }, peerName(c)), h("span", { class: "row-time" }, fmtRel(c.started_at))),
      h("div", { class: "row-sub" }, (c.type === "video" ? "Video · " : c.type === "group" ? "Nhóm · " : "Thoại · ") + callResult(c))))));
  }
}
function renderCallsPage() {
  const box = $("calls-page"); box.replaceChildren(); const list = callList();
  $("calls-sub").textContent = S.calls.active ? "Đang có cuộc gọi" : list.length + " cuộc gần đây";
  const web = typeof isWebSession === "function" && isWebSession();
  box.append(h("div", { class: "card wide" }, h("h3", {}, "Lịch sử cuộc gọi"),
    web ? h("p", { class: "inote", style: "margin:.25rem 0 .5rem" }, "Gọi điện cần đăng nhập kiểu PC — phiên Web chỉ ghi nhận cuộc gọi đến để bạn nhận trên điện thoại hoặc Zalo PC.") : null,
    !list.length ? h("p", { style: "color:var(--muted);margin:0" }, "Chưa có cuộc gọi nào. Mở một cuộc trò chuyện và bấm biểu tượng điện thoại hoặc video.") :
      h("div", {}, list.map((c) => h("div", { style: "display:flex;gap:.625rem;align-items:center;padding:.5rem 0;border-top:1px solid var(--line)" },
        h("div", { style: "flex:1;min-width:0" }, h("div", { style: "font-weight:500" }, peerName(c)), h("div", { style: "color:var(--muted);font-size:.78rem" }, (c.type === "video" ? "Video" : c.type === "group" ? "Nhóm" : "Thoại") + " · " + fmtDT(c.started_at) + (c.ended_at ? " · " + fmtDur(c.ended_at - c.started_at) : ""))), callPill(c))))));
}

// ---- danh bạ --------------------------------------------------------------------------------------------------
const CMENU = [["friends", "Danh sách bạn bè", "user"], ["groups", "Danh sách nhóm và cộng đồng", "users"], ["invites", "Lời mời kết bạn", "userplus"], ["ginvites", "Lời mời vào nhóm và cộng đồng", "users"]];
function renderContactMenu(ul) {
  for (const [id, label, icon] of CMENU) ul.append(h("li", { class: "cmenu" }, h("button", { class: "row", type: "button", "aria-current": S.cmenu === id ? "true" : null, onclick: () => { S.cmenu = id; renderContactMenu(ul.replaceChildren() || ul); renderContactsPage(); $("app").dataset.pane = "main"; } }, svg(icon), label)));
  $("list-foot").replaceChildren(h("span", {}, S.friends.length + " bạn · " + S.groups.length + " nhóm"));
}
function contactMenu(anchor, r) {
  const special = isSpecialRow(r);
  const web = isWebSession();
  popup(anchor, [
    { label: "Nhắn tin", icon: "chat", run: () => openThread(r) },
    (special || web) ? null : { label: "Gọi thoại", icon: "phone", run: () => { openThread(r); setTimeout(() => startCall(false), 50); } },
    (!special && !web && r.type === "user") ? { label: "Gọi video", icon: "video", run: () => { openThread(r); setTimeout(() => startCall(true), 50); } } : null,
    { label: "Sao chép threadId", icon: "copy", run: () => copyText(r.id, "threadId") },
    { label: "Dịch vụ khác…", icon: "grid", run: () => openServicesForContext(r) },
  ].filter(Boolean));
}
// ---- Tra cứu bạn bè theo số điện thoại (RALO-TRIEN-KHAI-1-12) -----------------------------------------------
// GET /api/friend/profile/get (cmd 11420) qua /api/svc/get_user_by_phone. Máy chủ trả 429
// tim_kiem_sdt_bi_gioi_han khi Zalo báo lỗi giới hạn 312/313; expireTs trong thân lỗi chưa kiểm
// được hình dạng thật nên máy chủ hẹn lại 60 giây theo quy ước RateLimited(60) ở contacts.rs.
function httpUrl(u) {
  const s = String(u || "").trim();
  return /^https?:\/\//i.test(s) ? s : "";
}
function formatPhoneDisplay(phone) {
  const raw = String(phone || "").trim();
  if (!raw) return "";
  const cleaned = raw.replace(/[\s.\-()]/g, "");
  let rest = "";
  if (/^\+84/.test(cleaned)) rest = cleaned.slice(3).replace(/\D/g, "");
  else if (/^84\d{9,}$/.test(cleaned)) rest = cleaned.slice(2).replace(/\D/g, "");
  else if (/^0\d{8,}$/.test(cleaned)) rest = cleaned.slice(1).replace(/\D/g, "");
  else if (/^\d{9}$/.test(cleaned)) rest = cleaned;
  else return raw;
  if (rest.startsWith("0") && rest.length >= 10) rest = rest.slice(1);
  if (/^\d{9}$/.test(rest)) return "+84 " + rest.slice(0, 3) + " " + rest.slice(3, 6) + " " + rest.slice(6, 9);
  return "+84 " + rest.replace(/(\d{3})(?=\d)/g, "$1 ").trim();
}
function isBizProfile(data) {
  if (!data || typeof data !== "object") return false;
  const ent = data.isEnterpriseAccount !== undefined ? data.isEnterpriseAccount : data.is_enterprise_account;
  if (ent === true || ent === 1 || ent === "1" || String(ent).toLowerCase() === "true") return true;
  const pkg = data.bizInfo || (data.bizPkg !== undefined ? data.bizPkg : data.biz_pkg);
  if (!pkg) return false;
  if (typeof pkg === "object" && !Array.isArray(pkg)) {
    // PC cần đồng thời gói đang có hiệu lực và nhãn của gói.
    return Number(pkg.pkgId || pkg.pkg_id || pkg.id || 0) > 0 && !!pkg.label;
  }
  return false;
}
function phoneLookupProfile(data) {
  if (!data || typeof data !== "object" || Array.isArray(data)) return null;
  const pick = (keys) => { for (const k of keys) { const v = data[k]; if (typeof v === "string" && v.trim() !== "") return v.trim(); if (typeof v === "number") return String(v); } return ""; };
  const uid = pick(["userId", "uid", "user_id", "id"]);
  const name = pick(["displayName", "display_name", "zaloName", "zalo_name", "dName", "username", "name"]);
  const avatar = pick(["avatar", "avatarUrl", "avatar_url", "bgavatar"]);
  const cover = pick(["cover", "coverUrl", "cover_url", "bgCover", "bg_cover"]);
  const biz = isBizProfile(data);
  if (!uid && !name) return null;
  const out = { uid, name, avatar };
  if (cover) out.cover = cover;
  if (biz) out.isBusiness = true;
  return out;
}
async function lookupPhoneByNumber(phone) {
  const raw = String(phone || "").trim().replace(/[\s.\-()]/g, "");
  if (!raw) return { ok: false, error: "thieu_so_dien_thoai" };
  const r = await api("/api/svc/get_user_by_phone", "POST", { phone: raw });
  if (!r || r.error) return { ok: false, error: (r && r.error) || "loi_khong_xac_dinh", retryAfter: (r && r.retry_after_seconds) || 0 };
  const data = r.data !== undefined ? r.data : r;
  let profile = phoneLookupProfile(data);
  // Tra số có thể thiếu bizPkg: lấy hồ sơ chuẩn rồi chi tiết get-bizacc (cmd 12074).
  // Lỗi nguồn phụ không làm mất kết quả tra số.
  if (profile && profile.uid) {
    try {
      const info = await api("/api/svc/get_user_info", "POST", { user_id: profile.uid });
      const body = info && !info.error && (info.data || info);
      const full = body && ((body.changed_profiles && body.changed_profiles[profile.uid]) || (body.unchanged_profiles && body.unchanged_profiles[profile.uid]));
      if (full) profile = phoneLookupProfile({ ...data, ...full }) || profile;
      const account = await api("/api/svc/get_biz_account", "POST", { friendId: profile.uid });
      const bizInfo = account && !account.error && (account.data || account);
      if (bizInfo && typeof bizInfo === "object") {
        if (isBizProfile({ bizInfo })) profile.isBusiness = true;
        const cate = bizInfo.biz && bizInfo.biz.cate;
        if (profile.isBusiness && cate) {
          // Gateway chỉ trả {id, vi} từ features.ba_config.extra.cate_shop lúc đăng nhập.
          const status = await api("/api/status");
          const categories = status && !status.error && status.business_categories;
          const category = Array.isArray(categories) && categories.find(c => c && String(c.id) === String(cate));
          if (category && typeof category.vi === "string" && category.vi.trim() && !/^STR_/.test(category.vi.trim())) profile.businessCategory = category.vi.trim();
        }
      }
    } catch (_) { /* Nguồn bổ sung có thể không khả dụng cho phiên Web. */ }
  }
  return { ok: true, profile, raw: data };
}
let phoneLookupResultEl = null;
function phoneLookupUserRow(p, friend) {
  if (friend) return friend;
  const conv = p && p.uid ? S.conv["user|" + p.uid] : null;
  if (conv) {
    const row = convRow(conv);
    if (!isRealName(row.name, p.uid) && p.name) row.name = p.name;
    if (!row.avatar && httpUrl(p.avatar)) row.avatar = httpUrl(p.avatar);
    return row;
  }
  return {
    id: (p && p.uid) || "",
    type: "user",
    name: (p && p.name) || "",
    avatar: httpUrl(p && p.avatar),
    stranger: true,
  };
}
async function phoneLookupSendFriendRequest(p, fallbackResult) {
  if (!p || !p.uid) { toast("Thiếu UID để gửi lời mời kết bạn.", 4000); return; }
  const st = S.phoneLookup;
  if (st.reqBusy || st.reqSent) return;
  const who = p.name ? (p.name + " (" + p.uid + ")") : p.uid;
  if (!(await uiConfirm("Gửi lời mời kết bạn tới " + who + "?"))) return;
  st.reqBusy = true;
  renderPhoneLookupResult(phoneLookupResultEl || fallbackResult);
  try {
    const d = await api("/api/svc/send_friend_request", "POST", { user_id: p.uid });
    if (d && !d.error) {
      st.reqSent = true;
      toast("Đã gửi lời mời kết bạn tới " + (p.name || "Người dùng Zalo") + ".");
    } else {
      toast("Không gửi được lời mời kết bạn: " + ((d && (d.detail || d.error)) || "lỗi không xác định"), 4500);
    }
  } catch (e) {
    toast("Không gửi được lời mời kết bạn: " + ((e && e.message) || e), 4500);
  } finally {
    st.reqBusy = false;
    renderPhoneLookupResult(phoneLookupResultEl || fallbackResult);
  }
}
function phoneLookupAddBtn(p, st, result, cls) {
  let label = "Kết bạn";
  if (st.reqSent) label = "Đã gửi lời mời";
  else if (st.reqBusy) label = "Đang gửi…";
  return h("button", {
    class: cls,
    type: "button",
    disabled: st.reqBusy || st.reqSent || !p.uid,
    onclick: (e) => { e.stopPropagation(); phoneLookupSendFriendRequest(p, result); },
  }, label);
}
function renderPhoneLookupResult(result) {
  if (!result) return;
  const st = S.phoneLookup;
  if (st.loading) {
    put(result, h("p", { style: "color:var(--muted);margin:0" }, "Đang tra cứu…"));
    return;
  }
  if (st.error === "tim_kiem_sdt_bi_gioi_han") {
    const retry = st.retryAfter ? " Thử lại sau khoảng " + Math.ceil(st.retryAfter / 60) + " phút." : " Thử lại sau ít phút.";
    const offBtn = h("button", { class: "btn sm", type: "button", onclick: async () => {
      if (!(await uiConfirm("Tắt thông báo nhắc giới hạn tìm kiếm số điện thoại? Chỉ tắt thông báo nhắc, giới hạn của Zalo vẫn còn."))) return;
      const d = await api("/api/svc/disable_limit_search_phone_reminder", "POST", { confirm: true });
      toast(d && d.error ? "Không tắt được nhắc giới hạn: " + d.error : "Đã tắt thông báo nhắc giới hạn tìm kiếm.");
    } }, "Tắt nhắc giới hạn tìm kiếm");
    put(result, h("p", { class: "notice bad", style: "margin:0 0 .5rem" }, "Đã vượt giới hạn tra cứu theo số điện thoại (Zalo giới hạn 312/313)." + retry + " Chỉ tắt được thông báo nhắc, không tắt được giới hạn."), offBtn);
    return;
  }
  if (st.error) {
    put(result, h("p", { class: "notice bad", style: "margin:0" }, st.error));
    return;
  }
  if (st.notFound) {
    put(result, h("p", { style: "color:var(--muted);margin:0" }, "Không tìm thấy tài khoản nào cho số này."));
    return;
  }
  if (!st.profile) {
    result.replaceChildren();
    return;
  }
  const p = st.profile;
  const friend = p.uid ? S.friends.find((f) => String(f.id) === p.uid) : null;
  const fmtPhone = formatPhoneDisplay(st.resultPhone);
  const avSrc = httpUrl(p.avatar);
  const covSrc = httpUrl(p.cover);
  const avUser = { id: p.uid, name: p.name || "Người dùng Zalo", avatar: avSrc, type: "user" };
  const rowActionBtn = friend
    ? h("button", { class: "btn sm primary", type: "button", onclick: (e) => { e.stopPropagation(); openThread(friend); } }, "Nhắn tin")
    : phoneLookupAddBtn(p, st, result, "btn sm primary");
  const toggleProfile = () => {
    S.phoneLookup.expanded = !S.phoneLookup.expanded;
    renderPhoneLookupResult(phoneLookupResultEl || result);
  };
  const row = h("div", { class: "crow phone-lookup-row" },
    avatar(avUser),
    h("div", { class: "cname", role: "button", tabindex: "0", "aria-expanded": st.expanded ? "true" : "false", onclick: toggleProfile, onkeydown: (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); toggleProfile(); } } },
      h("div", { class: "phone-lookup-name" }, p.name || "Người dùng Zalo", p.isBusiness ? h("span", { class: "phone-biz-badge" }, "Business" + (p.businessCategory ? " · " + p.businessCategory : "")) : null),
      fmtPhone ? h("div", { class: "cmeta phone-lookup-sub" }, fmtPhone) : (p.uid ? h("div", { class: "cmeta mono" }, p.uid) : null)),
    rowActionBtn);
  const profileCard = st.expanded ? h("div", { class: "phone-profile-card", id: "phone-lookup-profile" },
    h("div", { class: "phone-profile-cover" },
      covSrc ? h("img", { class: "phone-profile-cover-img", src: covSrc, alt: "" }) : null),
    h("div", { class: "phone-profile-body" },
      h("div", { class: "phone-profile-av" }, avatar(avUser, "xl")),
      h("div", { class: "phone-profile-name-row" },
        h("div", { class: "phone-profile-name" }, p.name || "Người dùng Zalo"),
        p.isBusiness ? h("span", { class: "phone-biz-badge" }, "Business" + (p.businessCategory ? " · " + p.businessCategory : "")) : null),
      fmtPhone ? h("div", { class: "phone-profile-meta" }, fmtPhone) : null,
      h("div", { class: "phone-profile-actions" },
        h("button", { class: "btn sm primary", type: "button", disabled: !p.uid && !friend, onclick: () => openThread(phoneLookupUserRow(p, friend)) }, "Nhắn tin"),
        !friend ? phoneLookupAddBtn(p, st, result, "btn sm") : null))) : null;
  const foot = h("div", { class: "phone-lookup-foot" },
    p.uid ? h("span", { class: "mono phone-lookup-uid" }, p.uid) : null,
    p.uid ? h("button", { class: "btn sm", type: "button", onclick: () => copyText(p.uid, "UID") }, "Sao chép UID") : null,
    h("button", { class: "btn sm", type: "button", onclick: () => { S.phoneLookup.showRaw = !S.phoneLookup.showRaw; renderPhoneLookupResult(phoneLookupResultEl || result); } }, st.showRaw ? "Ẩn dữ liệu gốc" : "Xem dữ liệu gốc"));
  const pre = h("pre", { class: "out", hidden: !st.showRaw }, JSON.stringify(st.raw, null, 2));
  put(result, row, profileCard, foot, pre);
}
function renderPhoneLookupCard() {
  const st = S.phoneLookup;
  const result = h("div", { id: "phone-lookup-result", style: "margin-top:.5rem" });
  phoneLookupResultEl = result;
  const input = h("input", {
    id: "phone-lookup-input",
    type: "tel",
    value: st.phone || "",
    placeholder: "Số điện thoại, ví dụ 09xx xxx xxx",
    "aria-label": "Số điện thoại cần tra cứu",
    autocomplete: "off",
    oninput: (e) => {
      S.phoneLookup.phone = e.target.value;
      if (!String(S.phoneLookup.phone || "").trim()) {
        const seq = (S.phoneLookup.seq || 0) + 1;
        S.phoneLookup = Object.assign(emptyPhoneLookup(), { seq });
        renderPhoneLookupResult(phoneLookupResultEl || result);
      }
    },
    onkeydown: (e) => { if (e.key === "Enter") go(); },
  });
  input.value = st.phone || "";
  const go = async () => {
    const phone = String(input.value || "").trim();
    const seq = (S.phoneLookup.seq || 0) + 1;
    if (!phone) {
      S.phoneLookup = Object.assign(emptyPhoneLookup(), { seq, error: "Nhập số điện thoại cần tra cứu." });
      renderPhoneLookupResult(phoneLookupResultEl || result);
      return;
    }
    S.phoneLookup = Object.assign(emptyPhoneLookup(), { phone, loading: true, seq });
    renderPhoneLookupResult(phoneLookupResultEl || result);
    let r;
    try { r = await lookupPhoneByNumber(phone); }
    catch (e) {
      if (S.phoneLookup.seq !== seq) return;
      S.phoneLookup = Object.assign(emptyPhoneLookup(), { phone: S.phoneLookup.phone, seq, error: "Không tra cứu được: " + ((e && e.message) || e) });
      renderPhoneLookupResult(phoneLookupResultEl || result);
      return;
    }
    if (S.phoneLookup.seq !== seq) return;
    if (!r.ok && r.error === "tim_kiem_sdt_bi_gioi_han") {
      S.phoneLookup = Object.assign(emptyPhoneLookup(), { phone: S.phoneLookup.phone, seq, error: "tim_kiem_sdt_bi_gioi_han", retryAfter: r.retryAfter || 0 });
      renderPhoneLookupResult(phoneLookupResultEl || result);
      return;
    }
    if (!r.ok) {
      S.phoneLookup = Object.assign(emptyPhoneLookup(), { phone: S.phoneLookup.phone, seq, error: "Không tra cứu được: " + r.error });
      renderPhoneLookupResult(phoneLookupResultEl || result);
      return;
    }
    if (!r.profile) {
      S.phoneLookup = Object.assign(emptyPhoneLookup(), { phone: S.phoneLookup.phone, seq, notFound: true });
      renderPhoneLookupResult(phoneLookupResultEl || result);
      return;
    }
    S.phoneLookup = Object.assign(emptyPhoneLookup(), { phone: S.phoneLookup.phone, resultPhone: phone, seq, profile: r.profile, raw: r.raw });
    renderPhoneLookupResult(phoneLookupResultEl || result);
  };
  renderPhoneLookupResult(result);
  return h("div", { class: "card wide", id: "phone-lookup-card" },
    h("h3", {}, "Tra cứu theo số điện thoại"),
    h("p", { style: "color:var(--muted);margin:0 0 .5rem;font-size:.85rem" }, "Tra cứu tài khoản Zalo theo số điện thoại chính xác. Không tìm mờ theo tên (Zalo PC/web không có endpoint đó)."),
    h("div", { class: "cbar" }, h("div", { class: "search" }, svg("search"), input), h("button", { class: "btn primary", type: "button", onclick: go }, "Tra cứu")),
    result);
}
async function renderContactsPage() {
  const box = $("contacts-page");
  const prevSearch = box.querySelector('input[type="search"]');
  const hadFocus = !!(prevSearch && prevSearch.tagName === "INPUT" && document.activeElement === prevSearch);
  const selStart = hadFocus && typeof prevSearch.selectionStart === "number" ? prevSearch.selectionStart : null;
  const selEnd = hadFocus && typeof prevSearch.selectionEnd === "number" ? prevSearch.selectionEnd : null;
  const prevPhone = box.querySelector ? box.querySelector("#phone-lookup-input") : null;
  const hadPhoneFocus = !!(prevPhone && prevPhone.tagName === "INPUT" && prevPhone.type === "tel" && document.activeElement === prevPhone);
  const phoneSelStart = hadPhoneFocus && typeof prevPhone.selectionStart === "number" ? prevPhone.selectionStart : null;
  const phoneSelEnd = hadPhoneFocus && typeof prevPhone.selectionEnd === "number" ? prevPhone.selectionEnd : null;
  box.replaceChildren();
  const title = CMENU.find((m) => m[0] === S.cmenu)[1]; $("contacts-title").textContent = title;
  if (S.cmenu === "invites") {
    box.append(h("div", { class: "card wide" }, h("h3", {}, "Lời mời kết bạn đã gửi"), h("p", { id: "inv-body", style: "color:var(--muted);margin:0" }, "Đang tải…")));
    const d = await api("/api/svc/get_sent_friend_requests", "POST", {}); const body = $("inv-body"); if (!body) return;
    const list = Array.isArray(d.data) ? d.data : d.data && Array.isArray(d.data.requests) ? d.data.requests : null;
    if (d.error) body.textContent = "Không tải được: " + d.error;
    else if (list && list.length) body.replaceChildren(...list.map((x) => h("div", { class: "crow" }, h("span", { class: "cname", style: "cursor:default" }, displayName(x, { type: "user", id: String(x.userId || x.uid || "") })))));
    else body.textContent = "Không có lời mời nào đang chờ.";
    return;
  }
  if (S.cmenu === "ginvites") return void renderP2Invites(box);
  let rows = S.cmenu === "groups" ? S.groups : S.friends;
  const q = plain(S.q);
  rows = rows.filter((r) => matchesQuery(r, q));
  const cmpName = (a, b) => (a.name || "").localeCompare(b.name || "", "vi") * (S.csort === "za" ? -1 : 1);
  const specialRows = S.cmenu === "friends" ? rows.filter((r) => isSpecialRow(r) || isVerifiedRow(r)) : [];
  const regularRows = S.cmenu === "friends" ? rows.filter((r) => !(isSpecialRow(r) || isVerifiedRow(r))) : [...rows];
  specialRows.sort((a, b) => (isCloudRow(b) - isCloudRow(a)) || cmpName(a, b));
  regularRows.sort(cmpName);
  box.append(h("p", { style: "font-weight:600;margin:0 0 .625rem" }, (S.cmenu === "groups" ? "Nhóm" : "Bạn bè") + " (" + rows.length + ")"));
  const local = h("input", { type: "search", placeholder: S.cmenu === "groups" ? "Tìm nhóm" : "Tìm bạn", "aria-label": "Tìm trong danh bạ", value: S.q, oninput: (e) => { S.q = e.target.value; $("q").value = S.q; renderContactsPage(); } });
  box.append(h("div", { class: "cbar" }, h("div", { class: "search" }, svg("search"), local), h("select", { "aria-label": "Sắp xếp", onchange: (e) => { S.csort = e.target.value; renderContactsPage(); } }, h("option", { value: "az", selected: S.csort === "az" }, "Tên (A-Z)"), h("option", { value: "za", selected: S.csort === "za" }, "Tên (Z-A)"))));
  if (hadFocus) {
    local.focus();
    if (typeof local.setSelectionRange === "function" && selStart !== null) {
      try { local.setSelectionRange(selStart, selEnd ?? selStart); } catch (e) {}
    }
  }
  if (S.cmenu === "friends") {
    const lookupCard = renderPhoneLookupCard();
    box.append(lookupCard);
    if (hadPhoneFocus) {
      const newPhone = lookupCard.querySelector ? lookupCard.querySelector("#phone-lookup-input") : null;
      if (newPhone && newPhone.tagName === "INPUT") {
        newPhone.focus();
        if (typeof newPhone.setSelectionRange === "function" && phoneSelStart !== null) {
          try { newPhone.setSelectionRange(phoneSelStart, phoneSelEnd ?? phoneSelStart); } catch (e) {}
        }
      }
    }
  }
  if (!rows.length) return void box.append(h("p", { style: "color:var(--muted)" }, S.contactsErr || "Không có kết quả."));
  const card = h("div", { class: "card wide" });
  const appendContactRow = (r) => {
    const more = h("button", { class: "icon-btn", type: "button", "data-pop": "1", "aria-label": "Tuỳ chọn", onclick: () => contactMenu(more, r) }, svg("more"));
    const kindNote = (isSpecialRow(r) || isVerifiedRow(r)) ? (r.description || specialKindLabel(r)) : "";
    card.append(h("div", { class: "crow" }, avatar(r), h("div", { class: "cname", role: "button", tabindex: "0", onclick: () => openThread(r), onkeydown: (e) => { if (e.key === "Enter") openThread(r); } }, displayName(r), kindNote ? h("div", { class: "cmeta" }, kindNote) : null, h("div", { class: "mono", style: "color:var(--muted);font-weight:400" }, r.id)), more));
  };
  if (specialRows.length) {
    card.append(h("div", { class: "letter" }, "Đã xác thực"));
    for (const r of specialRows) appendContactRow(r);
  }
  let letter = "";
  for (const r of regularRows) {
    const L = (plain(r.name)[0] || "#").toUpperCase(); const key = /[A-Z]/.test(L) ? L : "#";
    if (key !== letter) { letter = key; card.append(h("div", { class: "letter" }, key)); }
    appendContactRow(r);
  }
  box.append(card);
}

// ---- Màn hình P2 (RALO-TRIEN-KHAI-1-5: P2-1/2/3/5/6) -----------------------------------------
// API các mục này phần lớn còn "chua_kiem_chung" nên hình dạng dữ liệu trả về chưa chắc chắn:
// trích danh sách và hiển thị phòng thủ (nhận nhiều hình dạng), không đoán mò trường bắt buộc.
// GHI chỉ trên nhóm/tài khoản thử; mọi thao tác GHI đều hỏi uiConfirm trước (theo phiếu).
function p2ListItems(d) {
  if (Array.isArray(d)) return d;
  if (!d || typeof d !== "object") return [];
  const data = d.data !== undefined ? d.data : d;
  if (Array.isArray(data)) return data;
  if (data && typeof data === "object") {
    for (const k of ["items", "list", "invites", "requests", "members", "labels", "topics", "todos", "polls", "catalogs", "autoReplies", "auto_replies", "products", "boards", "conversations"]) {
      if (Array.isArray(data[k])) return data[k];
    }
  }
  return [];
}
function p2ItemId(x) {
  if (!x || typeof x !== "object") return "";
  return String(x.id || x.uid || x.userId || x.groupId || x.grid || x.poll_id || x.todoId || x.catalogId || x.labelId || x.threadId || "");
}
function p2ItemName(x) {
  if (!x || typeof x !== "object") return "";
  return String(x.name || x.title || x.question || x.text || x.content || x.catalogName || x.groupName || x.zaloName || x.displayName || p2ItemId(x) || "(không tên)");
}
function p2ItemTime(x) {
  if (!x || typeof x !== "object") return "";
  const t = x.createdAt || x.createTime || x.time || x.timestamp || x.last_ts || x.expired_time || 0;
  if (!t) return "";
  const sec = Number(t) > 1e12 ? Math.floor(Number(t) / 1000) : Number(t);
  return fmtDT(sec);
}
// Hiển thị các trường vô hướng của một mục (dùng cho chi tiết khi hình dạng API chưa rõ).
function p2Kv(obj) {
  if (!obj || typeof obj !== "object") return h("p", { style: "color:var(--muted);margin:0" }, "Không có chi tiết.");
  const rows = [];
  for (const [k, v] of Object.entries(obj)) {
    if (v == null) continue;
    if (typeof v === "object") {
      if (Array.isArray(v)) rows.push([k, v.length + " mục"]);
      continue;
    }
    rows.push([k, String(v)]);
  }
  if (!rows.length) return h("p", { style: "color:var(--muted);margin:0" }, "Không có chi tiết.");
  return h("dl", { class: "kv" }, rows.flatMap(([k, v]) => [h("dt", {}, k), h("dd", { class: "mono" }, v)]));
}
const p2HexToInt = (hex) => { const m = /^#?([0-9a-f]{6})$/i.exec(String(hex || "").trim()); return m ? parseInt(m[1], 16) : 0; };
const p2IntToHex = (n) => {
  const num = Number(n);
  if (!Number.isFinite(num)) return "#000000";
  return "#" + ((Math.trunc(num) >>> 0) & 0xffffff).toString(16).padStart(6, "0");
};
// "HH:MM" -> ms epoch của hôm nay (giả định cho startTime/endTime của trả lời tự động; chưa kiểm chứng).
const p2TimeInputToMs = (v) => {
  const m = /^(\d{1,2}):(\d{2})/.exec(String(v || "").trim());
  if (!m) return 0;
  const d = new Date(); d.setHours(Number(m[1]), Number(m[2]), 0, 0);
  return d.getTime();
};
const p2MsToTimeInput = (ms) => {
  const n = Number(ms || 0);
  if (!n) return "";
  if (n < 86400000) { // ms kể từ nửa đêm (dạng startTime/endTime có thể gặp)
    return String(Math.floor(n / 3600000)).padStart(2, "0") + ":" + String(Math.floor(n / 60000) % 60).padStart(2, "0");
  }
  const d = new Date(n > 1e12 ? n : n * 1000);
  return String(d.getHours()).padStart(2, "0") + ":" + String(d.getMinutes()).padStart(2, "0");
};
function p2GroupSelect(currentId, onchange) {
  const sel = h("select", { "aria-label": "Chọn nhóm", onchange: (e) => onchange(e.target.value) },
    h("option", { value: "" }, S.groups.length ? "— Chọn nhóm —" : "— Chưa tải được danh sách nhóm —"),
    ...S.groups.map((g) => h("option", { value: String(g.id), selected: String(g.id) === String(currentId || "") }, displayName(g, { type: "group", id: String(g.id) }) + " (" + g.id + ")")));
  sel.value = String(currentId || "");
  return sel;
}
function p2BackBtn() {
  return h("button", { class: "btn sm", type: "button", onclick: () => { S.p2Screen = null; renderServices(); } }, "← Quay lại Dịch vụ");
}

// P2-1: hộp thư lời mời vào nhóm — CHỈ XEM trong lần đầu, không nhận/từ chối.
async function renderP2Invites(box) {
  const card = h("div", { class: "card wide" }, h("h3", {}, "Lời mời vào nhóm và cộng đồng"),
    h("p", { style: "color:var(--muted);margin:0 0 .75rem" }, "Chỉ xem trong lần đầu — màn hình này chưa có nút nhận/từ chối lời mời."),
    h("div", { id: "p2-invites" }, h("p", { style: "color:var(--muted);margin:0" }, "Đang tải…")));
  box.replaceChildren(card);
  const slot = card.querySelector("#p2-invites");
  let d;
  try { d = await svcRead("get_group_invite_box_list", {}); }
  catch (e) { slot.replaceChildren(h("p", { class: "notice bad" }, "Không tải được: " + (e.message || e))); return; }
  const list = p2ListItems(d);
  if (!list.length) { slot.replaceChildren(h("p", { style: "color:var(--muted);margin:0" }, "Không có lời mời nào đang chờ.")); return; }
  const detail = h("div", { id: "p2-invite-detail" });
  slot.replaceChildren(
    h("p", { style: "margin:0 0 .5rem" }, list.length + " lời mời đang chờ"),
    ...list.map((it) => {
      const gid = p2ItemId(it);
      const inviter = it.inviterName || it.inviter || it.fromName || it.senderName || "";
      return h("div", { class: "crow", style: "cursor:pointer", role: "button", tabindex: "0",
        onclick: async () => { await p2ShowInviteDetail(detail, it, gid); },
        onkeydown: (e) => { if (e.key === "Enter") p2ShowInviteDetail(detail, it, gid); } },
        h("div", { class: "cname" }, p2ItemName(it),
          inviter ? h("div", { class: "cmeta" }, "Người mời: " + inviter) : null,
          h("div", { class: "mono", style: "color:var(--muted);font-weight:400" }, gid)),
        h("div", { class: "cmeta" }, p2ItemTime(it)));
    }),
    detail);
}
async function p2ShowInviteDetail(detail, it, gid) {
  detail.replaceChildren(h("p", { style: "color:var(--muted);margin:.75rem 0 0" }, "Đang tải chi tiết…"));
  let info = null, err = "";
  try { info = await svcRead("get_group_invite_box_info", { groupId: gid }); }
  catch (e) { err = e.message || String(e); }
  const data = info && (info.data !== undefined ? info.data : info);
  const obj = (data && typeof data === "object" && !Array.isArray(data)) ? data : it;
  detail.replaceChildren(h("div", { class: "card", style: "margin-top:.75rem" },
    h("h3", {}, "Chi tiết lời mời"),
    err ? h("p", { class: "notice bad" }, "Không tải được chi tiết (" + err + ") — hiện dữ liệu trong danh sách.") : null,
    p2Kv(obj)));
}

// P2-2: duyệt yêu cầu xin vào nhóm — GHI chỉ trên nhóm thử, xác nhận rõ từng UID.
async function renderP2Pending(box) {
  const gid = S.p2Group || "";
  const card = h("div", { class: "card wide" }, h("h3", {}, "Duyệt yêu cầu xin vào nhóm"),
    h("p", { style: "color:var(--muted);margin:0 0 .75rem" }, "Chỉ duyệt/từ chối trên nhóm thử. Mỗi yêu cầu hiện rõ UID để xác nhận trước khi bấm."),
    h("div", { class: "cbar" }, h("div", { class: "search" }, p2GroupSelect(gid, (v) => { S.p2Group = v; renderP2Pending(box); }))),
    h("div", { id: "p2-pending" }, h("p", { style: "color:var(--muted);margin:0" }, gid ? "Đang tải…" : "Chọn một nhóm để xem yêu cầu đang chờ.")));
  box.replaceChildren(card);
  if (!gid) return;
  const slot = card.querySelector("#p2-pending");
  let d;
  try { d = await svcRead("get_pending_group_members", { groupId: gid }); }
  catch (e) { slot.replaceChildren(h("p", { class: "notice bad" }, "Không tải được: " + (e.message || e))); return; }
  const list = p2ListItems(d);
  if (!list.length) { slot.replaceChildren(h("p", { style: "color:var(--muted);margin:0" }, "Không có yêu cầu nào đang chờ.")); return; }
  slot.replaceChildren(h("p", { style: "margin:0 0 .5rem" }, list.length + " yêu cầu đang chờ"),
    ...list.map((it) => {
      const uid = p2ItemId(it);
      const status = h("span", { class: "cmeta" }, "");
      const row = h("div", { class: "crow" }, avatar({ type: "user", id: uid, name: p2ItemName(it) }),
        h("div", { class: "cname" }, p2ItemName(it),
          h("div", { class: "mono", style: "color:var(--muted);font-weight:400" }, "UID: " + (uid || "(không rõ)")),
          h("div", { class: "cmeta" }, p2ItemTime(it))),
        h("button", { class: "btn sm primary", type: "button", onclick: async () => { await p2ReviewPending(gid, it, true, status, row); } }, "Duyệt"),
        h("button", { class: "btn sm", type: "button", onclick: async () => { await p2ReviewPending(gid, it, false, status, row); } }, "Từ chối"),
        status);
      return row;
    }));
}
async function p2ReviewPending(gid, it, approve, statusEl, row) {
  const uid = p2ItemId(it);
  const who = p2ItemName(it) + (uid ? " (UID " + uid + ")" : "");
  if (!(await uiConfirm((approve ? "Duyệt " : "Từ chối ") + who + " vào nhóm " + gid + "? Chỉ làm trên nhóm thử."))) return;
  statusEl.textContent = "Đang gửi…";
  try {
    const r = await api("/api/svc/review_pending_member_request", "POST", { groupId: gid, payload: { members: [it], isApprove: approve }, confirm: true });
    if (r && r.error) { statusEl.textContent = "Lỗi: " + r.error; return; }
    statusEl.textContent = approve ? "Đã duyệt" : "Đã từ chối";
    for (const b of row.querySelectorAll("button")) b.disabled = true;
  } catch (e) { statusEl.textContent = "Lỗi: " + (e.message || e); }
}

// P2-3: quản lý nhãn + bộ lọc nhãn.
async function renderP2Labels(box) {
  const card = h("div", { class: "card wide" }, h("h3", {}, "Quản lý nhãn"),
    h("p", { style: "color:var(--muted);margin:0 0 .75rem" }, "Tạo / đổi tên / xóa nhãn, gắn hoặc gỡ hội thoại khỏi nhãn, và lọc hội thoại theo nhãn."),
    h("div", { id: "p2-labels" }, h("p", { style: "color:var(--muted);margin:0" }, "Đang tải…")));
  box.replaceChildren(card);
  await p2ReloadLabels(card.querySelector("#p2-labels"));
}
async function p2ReloadLabels(slot) {
  if (!slot) return;
  slot.replaceChildren(h("p", { style: "color:var(--muted);margin:0" }, "Đang tải…"));
  let d;
  try { d = await svcRead("get_labels", {}); }
  catch (e) { slot.replaceChildren(h("p", { class: "notice bad" }, "Không tải được nhãn: " + (e.message || e))); return; }
  const list = p2ListItems(d);
  const nameIn = h("input", { type: "text", placeholder: "Tên nhãn mới", "aria-label": "Tên nhãn mới", autocomplete: "off" });
  const colorIn = h("input", { type: "color", value: "#3b82f6", "aria-label": "Màu nhãn" });
  const emojiIn = h("input", { type: "text", placeholder: "Emoji (không bắt buộc)", "aria-label": "Emoji", autocomplete: "off", style: "width:9rem" });
  const msg = h("p", { class: "inote", style: "margin:.5rem 0 0" }, "");
  const createBtn = h("button", { class: "btn sm primary", type: "button", onclick: async () => {
    const text = nameIn.value.trim();
    if (!text) { msg.textContent = "Nhập tên nhãn trước."; return; }
    createBtn.disabled = true; msg.textContent = "Đang tạo…";
    try {
      const r = await api("/api/svc/add_conversation_label", "POST", { text, color: p2HexToInt(colorIn.value), emoji: emojiIn.value.trim() || undefined, conversations: [] });
      if (r && r.error) { msg.textContent = "Lỗi: " + r.error; createBtn.disabled = false; return; }
      msg.textContent = "Đã tạo nhãn \"" + text + "\".";
      await p2ReloadLabels(slot);
    } catch (e) { msg.textContent = "Lỗi: " + (e.message || e); createBtn.disabled = false; }
  } }, "Tạo nhãn");
  const form = h("div", { class: "cbar", style: "margin-bottom:.75rem" }, nameIn, colorIn, emojiIn, createBtn);
  const filterSel = h("select", { "aria-label": "Lọc hội thoại theo nhãn", onchange: (e) => { p2ShowLabelFilter(slot, list, e.target.value); } },
    h("option", { value: "" }, "— Lọc hội thoại theo nhãn —"),
    ...list.map((l) => h("option", { value: String(l.id ?? l.labelId ?? "") }, p2ItemName(l))));
  const filterSlot = h("div", { id: "p2-label-filter" });
  const rows = list.length ? list.map((l, idx) => p2LabelRow(l, idx, slot)) : [h("p", { style: "color:var(--muted);margin:0" }, "Chưa có nhãn nào.")];
  slot.replaceChildren(
    h("p", { style: "margin:0 0 .5rem" }, list.length + " nhãn"),
    form, msg, filterSel, filterSlot,
    ...rows);
}
function p2LabelRow(l, idx, slot) {
  const id = Number(l.id ?? l.labelId ?? NaN);
  const color = Number(l.color ?? 0);
  const offset = Number(l.offset ?? idx);
  const nameIn = h("input", { type: "text", value: p2ItemName(l), "aria-label": "Tên nhãn", autocomplete: "off" });
  const colorIn = h("input", { type: "color", value: p2IntToHex(color), "aria-label": "Màu nhãn" });
  const status = h("span", { class: "cmeta" }, "");
  const convIn = h("input", { type: "text", placeholder: "threadId hội thoại", "aria-label": "threadId hội thoại", autocomplete: "off" });
  const row = h("div", { class: "crow" },
    h("span", { class: "vbadge", style: "background:" + p2IntToHex(color) + ";width:.9rem;height:.9rem;border-radius:50%;display:inline-block", title: "Màu nhãn" }),
    h("div", { class: "cname" }, nameIn,
      h("div", { class: "cmeta" }, "ID: " + (Number.isFinite(id) ? id : "(không rõ)") + (Array.isArray(l.conversations) ? " · " + l.conversations.length + " hội thoại" : ""))),
    colorIn,
    h("button", { class: "btn sm", type: "button", onclick: async () => {
      if (!Number.isFinite(id)) { status.textContent = "Không rõ ID nhãn."; return; }
      status.textContent = "Đang lưu…";
      try {
        const r = await api("/api/svc/update_conversation_label_item", "POST", { id, text: nameIn.value.trim(), color: p2HexToInt(colorIn.value), offset });
        if (r && r.error) { status.textContent = "Lỗi: " + r.error; return; }
        status.textContent = "Đã lưu.";
      } catch (e) { status.textContent = "Lỗi: " + (e.message || e); }
    } }, "Lưu tên/màu"),
    h("button", { class: "btn sm", type: "button", onclick: async () => {
      if (!Number.isFinite(id)) { status.textContent = "Không rõ ID nhãn."; return; }
      if (!(await uiConfirm("Xóa nhãn \"" + p2ItemName(l) + "\"?"))) return;
      status.textContent = "Đang xóa…";
      try {
        const r = await api("/api/svc/delete_conversation_label", "POST", { labelIds: [id], confirm: true });
        if (r && r.error) { status.textContent = "Lỗi: " + r.error; return; }
        await p2ReloadLabels(slot);
      } catch (e) { status.textContent = "Lỗi: " + (e.message || e); }
    } }, "Xóa"),
    status);
  const attach = h("div", { class: "cbar", style: "margin:.25rem 0 .75rem 2rem" }, convIn,
    h("button", { class: "btn sm", type: "button", onclick: async () => { await p2LabelAttach(l, id, offset, convIn.value.trim(), true, status); } }, "Gắn hội thoại"),
    h("button", { class: "btn sm", type: "button", onclick: async () => { await p2LabelAttach(l, id, offset, convIn.value.trim(), false, status); } }, "Gỡ hội thoại"));
  return h("div", {}, row, attach);
}
async function p2LabelAttach(l, id, offset, tid, attach, statusEl) {
  if (!Number.isFinite(id)) { statusEl.textContent = "Không rõ ID nhãn."; return; }
  if (!tid) { statusEl.textContent = "Nhập threadId hội thoại trước."; return; }
  statusEl.textContent = attach ? "Đang gắn…" : "Đang gỡ…";
  try {
    const body = { id, text: p2ItemName(l), color: Number(l.color || 0), offset };
    if (attach) body.add = [tid]; else body.remove = [tid];
    const r = await api("/api/svc/update_conversation_label_item", "POST", body);
    if (r && r.error) { statusEl.textContent = "Lỗi: " + r.error; return; }
    statusEl.textContent = attach ? "Đã gắn." : "Đã gỡ.";
  } catch (e) { statusEl.textContent = "Lỗi: " + (e.message || e); }
}
function p2ShowLabelFilter(slot, list, labelId) {
  const box = slot.querySelector("#p2-label-filter");
  if (!box) return;
  if (!labelId) { box.replaceChildren(); return; }
  const l = list.find((x) => String(x.id ?? x.labelId ?? "") === String(labelId));
  if (!l) { box.replaceChildren(h("p", { class: "notice bad" }, "Không tìm thấy nhãn.")); return; }
  const convs = Array.isArray(l.conversations) ? l.conversations : (Array.isArray(l.convIds) ? l.convIds : (Array.isArray(l.threads) ? l.threads : null));
  box.replaceChildren(h("div", { class: "card", style: "margin-top:.5rem" }, h("h3", {}, "Hội thoại gắn nhãn \"" + p2ItemName(l) + "\""),
    convs === null ? h("p", { style: "color:var(--muted);margin:0" }, "API nhãn không trả danh sách hội thoại gắn nhãn — dùng ô \"Gắn hội thoại\" ở từng nhãn để quản lý.") :
    !convs.length ? h("p", { style: "color:var(--muted);margin:0" }, "Chưa có hội thoại nào gắn nhãn này.") :
    h("ul", { class: "plain" }, convs.map((c) => h("li", {}, typeof c === "object" ? (p2ItemName(c) + " · " + p2ItemId(c)) : String(c))))));
}

// P2-5: trả lời tự động + catalog/sản phẩm Business/OA.
async function renderP2AutoReply(box) {
  const card = h("div", { class: "card wide" }, h("h3", {}, "Trả lời tự động"),
    h("p", { style: "color:var(--muted);margin:0 0 .75rem" }, "Kịch bản trả lời tự động theo khung giờ cho tài khoản Business/OA."),
    h("div", { id: "p2-autoreply" }, h("p", { style: "color:var(--muted);margin:0" }, "Đang tải…")));
  box.replaceChildren(card);
  await p2ReloadAutoReply(card.querySelector("#p2-autoreply"));
}
async function p2ReloadAutoReply(slot) {
  if (!slot) return;
  slot.replaceChildren(h("p", { style: "color:var(--muted);margin:0" }, "Đang tải…"));
  let d;
  try { d = await svcRead("get_auto_reply_list", {}); }
  catch (e) { slot.replaceChildren(h("p", { class: "notice bad" }, "Không tải được: " + (e.message || e))); return; }
  const list = p2ListItems(d);
  const contentIn = h("textarea", { placeholder: "Nội dung trả lời tự động", "aria-label": "Nội dung trả lời tự động", rows: "2", style: "width:100%" });
  const enableIn = h("input", { type: "checkbox", checked: true, "aria-label": "Bật kịch bản" });
  const startIn = h("input", { type: "time", value: "08:00", "aria-label": "Giờ bắt đầu" });
  const endIn = h("input", { type: "time", value: "17:00", "aria-label": "Giờ kết thúc" });
  const scopeIn = h("input", { type: "text", placeholder: "Phạm vi (scope)", "aria-label": "Phạm vi", autocomplete: "off" });
  const uidsIn = h("input", { type: "text", placeholder: "UID áp dụng (cách nhau bằng dấu phẩy, không bắt buộc)", "aria-label": "UID áp dụng", autocomplete: "off" });
  const msg = h("p", { class: "inote", style: "margin:.5rem 0 0" }, "");
  const createBtn = h("button", { class: "btn sm primary", type: "button", onclick: async () => {
    const content = contentIn.value.trim();
    if (!content) { msg.textContent = "Nhập nội dung trả lời trước."; return; }
    if (!scopeIn.value.trim()) { msg.textContent = "Nhập phạm vi (scope) trước."; return; }
    createBtn.disabled = true; msg.textContent = "Đang tạo…";
    try {
      const body = { content, isEnable: !!enableIn.checked, startTime: p2TimeInputToMs(startIn.value), endTime: p2TimeInputToMs(endIn.value), scope: scopeIn.value.trim() };
      const uids = uidsIn.value.split(",").map((s) => s.trim()).filter(Boolean);
      if (uids.length) body.uids = uids;
      const r = await api("/api/svc/create_auto_reply", "POST", body);
      if (r && r.error) { msg.textContent = "Lỗi: " + r.error; createBtn.disabled = false; return; }
      msg.textContent = "Đã tạo kịch bản.";
      await p2ReloadAutoReply(slot);
    } catch (e) { msg.textContent = "Lỗi: " + (e.message || e); createBtn.disabled = false; }
  } }, "Tạo kịch bản");
  const form = h("div", { class: "card", style: "margin-bottom:.75rem" }, h("h3", {}, "Kịch bản mới"),
    h("div", { class: "field" }, h("label", {}, "Nội dung"), contentIn),
    h("div", { class: "cbar" },
      h("label", {}, enableIn, " Bật"),
      h("label", {}, "Bắt đầu ", startIn),
      h("label", {}, "Kết thúc ", endIn)),
    h("div", { class: "cbar" }, scopeIn, uidsIn),
    createBtn, msg);
  const rows = list.length ? list.map((it) => p2AutoReplyRow(it, slot)) : [h("p", { style: "color:var(--muted);margin:0" }, "Chưa có kịch bản nào.")];
  slot.replaceChildren(h("p", { style: "margin:0 0 .5rem" }, list.length + " kịch bản"), form, ...rows);
}
function p2AutoReplyUids(it) {
  const u = it && it.uids;
  if (Array.isArray(u)) return u.map((x) => String(x).trim()).filter(Boolean);
  if (typeof u === "string") return u.split(",").map((s) => s.trim()).filter(Boolean);
  return [];
}
function p2AutoReplyToggleParams(it) {
  const id = Number(it && it.id != null ? it.id : NaN);
  const uids = p2AutoReplyUids(it);
  const params = {
    cliLang: (it && typeof it.cliLang === "string" && it.cliLang.trim()) ? it.cliLang.trim() : "vi",
    id,
    enable: !(it && (it.isEnable ?? it.enable ?? false)),
    content: String((it && it.content) || ""),
    startTime: Number((it && it.startTime) || 0),
    endTime: Number((it && it.endTime) || 0),
    scope: (it && it.scope) || "",
  };
  if (it && it.recurrence != null && it.recurrence !== "") {
    params.recurrence = Array.isArray(it.recurrence) ? it.recurrence.slice() : it.recurrence;
  }
  if (uids.length) params.uids = uids;
  return params;
}
function p2AutoReplyRow(it, slot) {
  const id = Number(it.id ?? NaN);
  const status = h("span", { class: "cmeta" }, "");
  const enableBtn = h("button", { class: "btn sm", type: "button", onclick: async () => {
    if (!Number.isFinite(id)) { status.textContent = "Không rõ ID kịch bản."; return; }
    status.textContent = "Đang lưu…";
    try {
      // update_auto_reply là zca mode raw (svc_catalog.json): server chỉ nhận params
      // là body gốc gửi thẳng lên Zalo, nên gửi đủ body theo mapping catalog — gồm
      // enable (không phải isEnable), recurrence hiện có (nếu có), và uids hiện tại.
      // Bỏ uids khi bật/tắt sẽ khiến endpoint thay toàn bộ cấu hình và xóa phạm vi
      // người nhận của kịch bản giới hạn UID (REVIEW FAIL #3).
      const params = p2AutoReplyToggleParams(it);
      const r = await api("/api/svc/update_auto_reply", "POST", { params });
      if (r && r.error) { status.textContent = "Lỗi: " + r.error; return; }
      await p2ReloadAutoReply(slot);
    } catch (e) { status.textContent = "Lỗi: " + (e.message || e); }
  } }, (it.isEnable ?? it.enable) ? "Tắt" : "Bật");
  const delBtn = h("button", { class: "btn sm", type: "button", onclick: async () => {
    if (!Number.isFinite(id)) { status.textContent = "Không rõ ID kịch bản."; return; }
    if (!(await uiConfirm("Xóa kịch bản trả lời tự động này?"))) return;
    status.textContent = "Đang xóa…";
    try {
      const r = await api("/api/svc/delete_auto_reply", "POST", { id, confirm: true });
      if (r && r.error) { status.textContent = "Lỗi: " + r.error; return; }
      await p2ReloadAutoReply(slot);
    } catch (e) { status.textContent = "Lỗi: " + (e.message || e); }
  } }, "Xóa");
  return h("div", { class: "crow" },
    h("div", { class: "cname" }, String(it.content || "(không có nội dung)"),
      h("div", { class: "cmeta" }, [(it.isEnable ?? it.enable) ? "Đang bật" : "Đang tắt", p2MsToTimeInput(it.startTime) && ("Khung giờ: " + p2MsToTimeInput(it.startTime) + "–" + p2MsToTimeInput(it.endTime)), it.scope ? ("Phạm vi: " + it.scope) : ""].filter(Boolean).join(" · "))),
    enableBtn, delBtn, status);
}
async function renderP2Catalog(box) {
  const card = h("div", { class: "card wide" }, h("h3", {}, "Danh mục sản phẩm (Catalog)"),
    h("p", { style: "color:var(--muted);margin:0 0 .75rem" }, "Danh mục sản phẩm cho tài khoản Business/OA — xem sản phẩm trong từng danh mục."),
    h("div", { id: "p2-catalog" }, h("p", { style: "color:var(--muted);margin:0" }, "Đang tải…")));
  box.replaceChildren(card);
  await p2ReloadCatalog(card.querySelector("#p2-catalog"));
}
async function p2ReloadCatalog(slot) {
  if (!slot) return;
  slot.replaceChildren(h("p", { style: "color:var(--muted);margin:0" }, "Đang tải…"));
  let d;
  try { d = await svcRead("get_catalog_list", {}); }
  catch (e) { slot.replaceChildren(h("p", { class: "notice bad" }, "Không tải được: " + (e.message || e))); return; }
  const list = p2ListItems(d);
  const nameIn = h("input", { type: "text", placeholder: "Tên danh mục mới", "aria-label": "Tên danh mục mới", autocomplete: "off" });
  const msg = h("p", { class: "inote", style: "margin:.5rem 0 0" }, "");
  const createBtn = h("button", { class: "btn sm primary", type: "button", onclick: async () => {
    const catalogName = nameIn.value.trim();
    if (!catalogName) { msg.textContent = "Nhập tên danh mục trước."; return; }
    createBtn.disabled = true; msg.textContent = "Đang tạo…";
    try {
      const r = await api("/api/svc/create_catalog", "POST", { catalogName });
      if (r && r.error) { msg.textContent = "Lỗi: " + r.error; createBtn.disabled = false; return; }
      msg.textContent = "Đã tạo danh mục \"" + catalogName + "\".";
      await p2ReloadCatalog(slot);
    } catch (e) { msg.textContent = "Lỗi: " + (e.message || e); createBtn.disabled = false; }
  } }, "Tạo danh mục");
  const rows = list.length ? list.map((c) => p2CatalogRow(c, slot)) : [h("p", { style: "color:var(--muted);margin:0" }, "Chưa có danh mục nào.")];
  slot.replaceChildren(h("p", { style: "margin:0 0 .5rem" }, list.length + " danh mục"),
    h("div", { class: "cbar", style: "margin-bottom:.75rem" }, nameIn, createBtn), msg, ...rows);
}
function p2CatalogRow(c, slot) {
  const cid = p2ItemId(c);
  const nameIn = h("input", { type: "text", value: p2ItemName(c), "aria-label": "Tên danh mục", autocomplete: "off" });
  const status = h("span", { class: "cmeta" }, "");
  const prodSlot = h("div", {});
  const row = h("div", { class: "crow" },
    h("div", { class: "cname" }, nameIn,
      h("div", { class: "mono", style: "color:var(--muted);font-weight:400" }, "ID: " + (cid || "(không rõ)"))),
    h("button", { class: "btn sm", type: "button", onclick: async () => {
      status.textContent = "Đang tải sản phẩm…";
      try {
        const d = await svcRead("get_product_catalog_list", { catalogId: cid, limit: 100 });
        const prods = p2ListItems(d);
        prodSlot.replaceChildren(prods.length ?
          h("ul", { class: "plain" }, prods.map((p) => h("li", {}, p2ItemName(p) + (p.price !== undefined ? " · " + p.price : "") + (p.description ? " — " + p.description : "")))) :
          h("p", { style: "color:var(--muted);margin:0" }, "Danh mục này chưa có sản phẩm."));
        status.textContent = "";
      } catch (e) { status.textContent = "Lỗi: " + (e.message || e); }
    } }, "Xem sản phẩm"),
    h("button", { class: "btn sm", type: "button", onclick: async () => {
      const catalogName = nameIn.value.trim();
      if (!catalogName) { status.textContent = "Nhập tên danh mục trước."; return; }
      status.textContent = "Đang lưu…";
      try {
        const r = await api("/api/svc/update_catalog", "POST", { catalogId: cid, catalogName });
        if (r && r.error) { status.textContent = "Lỗi: " + r.error; return; }
        status.textContent = "Đã lưu.";
      } catch (e) { status.textContent = "Lỗi: " + (e.message || e); }
    } }, "Đổi tên"),
    h("button", { class: "btn sm", type: "button", onclick: async () => {
      if (!(await uiConfirm("Xóa danh mục \"" + p2ItemName(c) + "\"?"))) return;
      status.textContent = "Đang xóa…";
      try {
        const r = await api("/api/svc/delete_catalog", "POST", { catalogId: cid, confirm: true });
        if (r && r.error) { status.textContent = "Lỗi: " + r.error; return; }
        await p2ReloadCatalog(slot);
      } catch (e) { status.textContent = "Lỗi: " + (e.message || e); }
    } }, "Xóa"),
    status);
  return h("div", {}, row, prodSlot);
}

// P2-6: poll / nhắc hẹn / todo — trường mảng/JSON là ô nhập riêng, không còn ô chữ JSON chung.
async function renderP2Board(box) {
  const gid = S.p2Group || "";
  const card = h("div", { class: "card wide" }, h("h3", {}, "Poll / Nhắc hẹn / Todo"),
    h("p", { style: "color:var(--muted);margin:0 0 .75rem" }, "Bình chọn và bảng tin của nhóm thử + công việc To-Do cá nhân. Tạo/vote/đóng poll và Ding/xóa việc chỉ trên nhóm thử."),
    h("div", { class: "cbar" }, h("div", { class: "search" }, p2GroupSelect(gid, (v) => { S.p2Group = v; renderP2Board(box); }))),
    h("div", { id: "p2-board" }, h("p", { style: "color:var(--muted);margin:0" }, gid ? "Đang tải…" : "Chọn một nhóm để xem bảng tin và tạo bình chọn.")),
    h("div", { id: "p2-todo" }, h("p", { style: "color:var(--muted);margin:0" }, "Đang tải To-Do…")));
  box.replaceChildren(card);
  if (gid) await p2LoadBoard(card.querySelector("#p2-board"), gid);
  else card.querySelector("#p2-board").replaceChildren(h("p", { style: "color:var(--muted);margin:0" }, "Chọn một nhóm để xem bảng tin và tạo bình chọn."));
  await p2LoadTodo(card.querySelector("#p2-todo"));
}
async function p2LoadBoard(slot, gid) {
  if (!slot) return;
  let d;
  try { d = await svcRead("get_list_board", { thread_id: gid, type: "group" }); }
  catch (e) { slot.replaceChildren(h("p", { class: "notice bad" }, "Không tải được bảng tin: " + (e.message || e))); return; }
  const topics = p2ListItems(d);
  const qIn = h("input", { type: "text", placeholder: "Câu hỏi bình chọn", "aria-label": "Câu hỏi bình chọn", autocomplete: "off", style: "width:100%" });
  const optBox = h("div", { id: "p2-poll-opts" });
  const addOpt = () => optBox.append(h("input", { type: "text", class: "p2-poll-opt", placeholder: "Lựa chọn", "aria-label": "Lựa chọn", autocomplete: "off", style: "width:100%;margin-top:.25rem" }));
  addOpt(); addOpt();
  const multiIn = h("input", { type: "checkbox", "aria-label": "Cho chọn nhiều" });
  const anonIn = h("input", { type: "checkbox", "aria-label": "Bình chọn ẩn danh" });
  const addNewIn = h("input", { type: "checkbox", checked: true, "aria-label": "Cho thêm lựa chọn mới" });
  const expIn = h("input", { type: "datetime-local", "aria-label": "Hạn chót (để trống = không hết hạn)" });
  const msg = h("p", { class: "inote", style: "margin:.5rem 0 0" }, "");
  const createBtn = h("button", { class: "btn sm primary", type: "button", onclick: async () => {
    const question = qIn.value.trim();
    const options = [...optBox.querySelectorAll("input")].map((i) => i.value.trim()).filter(Boolean);
    if (!question) { msg.textContent = "Nhập câu hỏi trước."; return; }
    if (options.length < 2) { msg.textContent = "Cần ít nhất 2 lựa chọn."; return; }
    createBtn.disabled = true; msg.textContent = "Đang tạo…";
    try {
      const expired = expIn.value ? new Date(expIn.value).getTime() : 0;
      const r = await api("/api/svc/create_poll", "POST", { thread_id: gid, type: "group", question, options: options.join(","), allow_multi_choices: !!multiIn.checked, allow_add_new_option: !!addNewIn.checked, is_anonymous: !!anonIn.checked, hide_vote_preview: false, expired_time: expired });
      if (r && r.error) { msg.textContent = "Lỗi: " + r.error; createBtn.disabled = false; return; }
      msg.textContent = "Đã tạo bình chọn.";
      await p2LoadBoard(slot, gid);
    } catch (e) { msg.textContent = "Lỗi: " + (e.message || e); createBtn.disabled = false; }
  } }, "Tạo bình chọn");
  const form = h("div", { class: "card", style: "margin-bottom:.75rem" }, h("h3", {}, "Tạo bình chọn mới"),
    h("div", { class: "field" }, h("label", {}, "Câu hỏi"), qIn),
    h("div", { class: "field" }, h("label", {}, "Các lựa chọn (mỗi lựa chọn một ô — tránh dùng dấu phẩy trong lựa chọn)"), optBox,
      h("button", { class: "btn sm", type: "button", style: "margin-top:.25rem", onclick: addOpt }, "＋ Thêm lựa chọn")),
    h("div", { class: "cbar" }, h("label", {}, multiIn, " Cho chọn nhiều"), h("label", {}, anonIn, " Ẩn danh"), h("label", {}, addNewIn, " Cho thêm lựa chọn mới")),
    h("div", { class: "field" }, h("label", {}, "Hạn chót (để trống = không hết hạn)"), expIn),
    createBtn, msg);
  const rows = topics.length ? topics.map((t) => {
    try { return p2BoardTopicRow(t, gid); }
    catch (e) { return h("p", { class: "notice bad" }, "Không hiển thị được một mục trên bảng tin: " + (e.message || e)); }
  }) : [h("p", { style: "color:var(--muted);margin:0" }, "Bảng tin nhóm chưa có mục nào.")];
  slot.replaceChildren(h("p", { style: "margin:0 0 .5rem" }, topics.length + " mục trên bảng tin"), form, ...rows);
}
function p2BoardTopicRow(t, gid) {
  const norm = normalizeBoardItem(t);
  const pollId = norm.pollId;
  const title = norm.title || p2ItemName(t) || "(không tên)";
  const timeStr = p2ItemTime(norm.data) || p2ItemTime(t);
  const status = h("span", { class: "cmeta" }, "");
  const row = h("div", { class: "crow" },
    h("div", { class: "cname" }, title,
      h("div", { class: "cmeta" }, [(norm.boardType !== null ? "Loại: " + norm.boardType : ""), timeStr].filter(Boolean).join(" · "))),
    pollId ? h("button", { class: "btn sm", type: "button", onclick: async () => {
      if (!(await uiConfirm("Đóng bình chọn \"" + title + "\"?"))) return;
      status.textContent = "Đang đóng…";
      try {
        const r = await api("/api/svc/lock_poll", "POST", { poll_id: String(pollId) });
        if (r && r.error) { status.textContent = "Lỗi: " + r.error; return; }
        status.textContent = "Đã đóng.";
      } catch (e) { status.textContent = "Lỗi: " + (e.message || e); }
    } }, "Đóng bình chọn") : null,
    status);
  if (pollId && norm.hasOptions) {
    const card = h("div", { class: "poll-card" });
    drawPollCard(card, gid, norm.poll);
    return h("div", {}, row, card);
  }
  if (pollId) {
    const card = h("div", { class: "poll-card" });
    renderPollCard(card, gid, pollId);
    return h("div", {}, row, card);
  }
  return row;
}
async function p2LoadTodo(slot) {
  if (!slot) return;
  let d;
  try { d = await svcRead("get_todo_list", {}); }
  catch (e) { slot.replaceChildren(h("p", { class: "notice bad" }, "Không tải được To-Do: " + (e.message || e))); return; }
  const list = p2ListItems(d);
  const titleIn = h("input", { type: "text", placeholder: "Tiêu đề công việc", "aria-label": "Tiêu đề công việc", autocomplete: "off", style: "width:100%" });
  const contentIn = h("textarea", { placeholder: "Nội dung", "aria-label": "Nội dung công việc", rows: "2", style: "width:100%" });
  const dueIn = h("input", { type: "datetime-local", "aria-label": "Hạn hoàn thành" });
  const assignBox = h("div", { id: "p2-todo-assignees" });
  const addAssign = () => assignBox.append(h("input", { type: "text", class: "p2-todo-uid", placeholder: "UID người được giao", "aria-label": "UID người được giao", autocomplete: "off", style: "width:100%;margin-top:.25rem" }));
  addAssign();
  const msg = h("p", { class: "inote", style: "margin:.5rem 0 0" }, "");
  const createBtn = h("button", { class: "btn sm primary", type: "button", onclick: async () => {
    const title = titleIn.value.trim();
    if (!title) { msg.textContent = "Nhập tiêu đề công việc trước."; return; }
    createBtn.disabled = true; msg.textContent = "Đang tạo…";
    try {
      const assignees = [...assignBox.querySelectorAll("input")].map((i) => i.value.trim()).filter(Boolean);
      const body = { title, content: contentIn.value.trim() };
      if (dueIn.value) body.dueDate = new Date(dueIn.value).getTime();
      if (assignees.length) body.assignees = assignees;
      const r = await api("/api/svc/create_todo", "POST", body);
      if (r && r.error) { msg.textContent = "Lỗi: " + r.error; createBtn.disabled = false; return; }
      msg.textContent = "Đã tạo công việc.";
      await p2LoadTodo(slot);
    } catch (e) { msg.textContent = "Lỗi: " + (e.message || e); createBtn.disabled = false; }
  } }, "Tạo công việc");
  const form = h("div", { class: "card", style: "margin:.75rem 0" }, h("h3", {}, "Công việc To-Do mới"),
    h("div", { class: "field" }, h("label", {}, "Tiêu đề"), titleIn),
    h("div", { class: "field" }, h("label", {}, "Nội dung"), contentIn),
    h("div", { class: "field" }, h("label", {}, "Hạn hoàn thành"), dueIn),
    h("div", { class: "field" }, h("label", {}, "Người được giao (mỗi UID một ô)"), assignBox,
      h("button", { class: "btn sm", type: "button", style: "margin-top:.25rem", onclick: addAssign }, "＋ Thêm người được giao")),
    createBtn, msg);
  const rows = list.length ? list.map((t) => p2TodoRow(t, slot)) : [h("p", { style: "color:var(--muted);margin:0" }, "Chưa có công việc nào.")];
  slot.replaceChildren(h("h3", { style: "margin-top:.75rem" }, "To-Do cá nhân"), h("p", { style: "margin:0 0 .5rem" }, list.length + " công việc"), form, ...rows);
}
function p2TodoRow(t, slot) {
  const tid = p2ItemId(t);
  const status = h("span", { class: "cmeta" }, "");
  const due = t.dueDate ? fmtDT(Math.floor(Number(t.dueDate) / 1000)) : "";
  const row = h("div", { class: "crow" },
    h("div", { class: "cname" }, p2ItemName(t),
      h("div", { class: "cmeta" }, [t.content || "", due ? ("Hạn: " + due) : "", (t.status !== undefined ? "Trạng thái: " + t.status : "")].filter(Boolean).join(" · "))),
    h("button", { class: "btn sm", type: "button", onclick: async () => {
      status.textContent = "Đang Ding…";
      try {
        const r = await api("/api/svc/ding_todo", "POST", { taskIds: [tid] });
        if (r && r.error) { status.textContent = "Lỗi: " + r.error; return; }
        status.textContent = "Đã Ding.";
      } catch (e) { status.textContent = "Lỗi: " + (e.message || e); }
    } }, "Ding"),
    h("button", { class: "btn sm", type: "button", onclick: async () => {
      status.textContent = "Đang ACK…";
      try {
        const r = await api("/api/svc/ack_ding_todo", "POST", { taskIds: [tid] });
        if (r && r.error) { status.textContent = "Lỗi: " + r.error; return; }
        status.textContent = "Đã ACK.";
      } catch (e) { status.textContent = "Lỗi: " + (e.message || e); }
    } }, "ACK"),
    h("button", { class: "btn sm", type: "button", onclick: async () => {
      if (!(await uiConfirm("Xóa công việc \"" + p2ItemName(t) + "\"?"))) return;
      status.textContent = "Đang xóa…";
      try {
        const r = await api("/api/svc/delete_todo", "POST", { todoId: tid, confirm: true });
        if (r && r.error) { status.textContent = "Lỗi: " + r.error; return; }
        await p2LoadTodo(slot);
      } catch (e) { status.textContent = "Lỗi: " + (e.message || e); }
    } }, "Xóa"),
    status);
  return row;
}
const P2_SCREENS = [
  { id: "pending", label: "Duyệt vào nhóm", desc: "Yêu cầu xin vào nhóm đang chờ — duyệt/từ chối có trạng thái." },
  { id: "labels", label: "Quản lý nhãn", desc: "Tạo / đổi tên / xóa nhãn, gắn hội thoại, lọc theo nhãn." },
  { id: "autoreply", label: "Trả lời tự động", desc: "Kịch bản trả lời tự động theo khung giờ (Business/OA)." },
  { id: "catalog", label: "Danh mục sản phẩm", desc: "Catalog và sản phẩm Business/OA." },
  { id: "board", label: "Poll / Nhắc hẹn / Todo", desc: "Bình chọn, bảng tin nhóm và công việc To-Do." },
];
async function renderP2Screen(key, box) {
  if (key === "pending") return renderP2Pending(box);
  if (key === "labels") return renderP2Labels(box);
  if (key === "autoreply") return renderP2AutoReply(box);
  if (key === "catalog") return renderP2Catalog(box);
  if (key === "board") return renderP2Board(box);
  return renderP2Pending(box);
}
function p2Hub() {
  return h("div", { class: "card wide", style: "margin-bottom:.75rem" }, h("h3", {}, "Màn hình P2 — lời mời, duyệt nhóm, nhãn, trả lời tự động, poll/todo"),
    h("p", { style: "color:var(--muted);margin:0 0 .75rem" }, "Màn hình riêng thay cho form dịch vụ chung. Màn hình lời mời vào nhóm nằm ở tab Danh bạ → Lời mời vào nhóm và cộng đồng."),
    ...P2_SCREENS.map((s) => h("div", { class: "crow" },
      h("div", { class: "cname" }, s.label, h("div", { class: "cmeta" }, s.desc)),
      h("button", { class: "btn sm primary", type: "button", onclick: () => { S.p2Screen = s.id; renderServices(); } }, "Mở"))));
}

// ---- thay đổi hồ sơ (hồ sơ bạn bè & kho ảnh đại diện) ---------------------------------------------------------------
function feedImgUrl(raw) {
  const s = String(raw || "").trim();
  if (!s) return "";
  if (s.startsWith("/api/feed/image?")) return withAcct(s);
  if (/^https?:\/\//i.test(s)) return withAcct("/api/feed/image?url=" + encodeURIComponent(s));
  return "";
}
function feedAvatar(author) {
  const a = author || {};
  const uid = String(a.uid || a.id || "");
  const name = String(a.display_name || a.name || "");
  const el = h("span", { class: "av sm", style: "--h:" + hue(uid) });
  const fb = () => { el.textContent = initials(name, uid); };
  const url = feedImgUrl(a.avatar_url || a.avatar || "");
  if (url) {
    const img = h("img", { src: url, alt: "", loading: "lazy", referrerpolicy: "no-referrer" });
    img.addEventListener("error", () => { img.remove(); fb(); });
    el.append(img);
  } else {
    fb();
  }
  return el;
}
async function loadFeed(force) {
  const reqUid = S.uid;
  S.feedLoading = true;
  S.feedErr = "";
  renderFeed();
  let d;
  try {
    d = await api("/api/feed" + (force ? "?force=1" : ""));
  } catch (e) {
    if (S.uid !== reqUid) return;
    S.feedLoading = false;
    S.feedErr = "Không tải được thay đổi hồ sơ: " + ((e && e.message) || "lỗi mạng");
    renderFeed();
    return;
  }
  if (S.uid !== reqUid) return;
  S.feedLoading = false;
  if (!d || d.error) {
    S.feedErr = (d && d.error) ? String(d.error) : "Không tải được thay đổi hồ sơ";
  } else {
    S.feed = d;
    S.feedErr = "";
  }
  renderFeed();
}
async function toggleFeedBlock(uid) {
  const id = String(uid || "").trim();
  if (!id || id === String(S.uid || "")) return;
  const nextBlock = !S.feedBlocked.has(id);
  let r;
  try {
    r = await api("/api/svc/block_view_feed", "POST", { user_id: id, is_block_feed: nextBlock });
  } catch (e) {
    toast("Không cập nhật được quyền xem nhật ký: " + ((e && e.message) || "lỗi mạng"), 4000);
    return;
  }
  if (!r || r.error) {
    toast("Không cập nhật được: " + ((r && r.error) || "lỗi không rõ"), 4000);
    return;
  }
  if (nextBlock) S.feedBlocked.add(id);
  else S.feedBlocked.delete(id);
  toast(nextBlock ? "Đã ẩn nhật ký của tôi với người này." : "Đã cho xem lại nhật ký của tôi.");
  renderFeed();
}
function renderFeed() {
  const box = $("feed-page");
  if (!box) return;
  if (!S.feed && !S.feedLoading && !S.feedErr) {
    loadFeed(false);
    return;
  }
  const sub = $("feed-sub");
  const feed = S.feed || {};
  const items = Array.isArray(feed.items) ? feed.items : [];
  const myAvatars = Array.isArray(feed.my_avatars) ? feed.my_avatars : [];
  if (sub) {
    if (S.feedLoading && !S.feed) sub.textContent = "Đang tải…";
    else if (S.feedErr && !S.feed) sub.textContent = "Không tải được";
    else sub.textContent = items.length + " cập nhật · " + myAvatars.length + " ảnh đại diện" + (feed.cached ? " · đệm" : "");
  }

  const wrap = h("div", { class: "feed-wrap" });
  const note = feed.note || "Thay đổi hồ sơ hiển thị cập nhật hồ sơ bạn bè (ảnh bìa, trạng thái, ảnh đại diện) và kho ảnh đại diện của bạn.";
  wrap.append(h("div", { class: "feed-note" }, String(note)));

  const filters = [
    ["all", "Tất cả"],
    ["friends", "Hoạt động bạn bè"],
    ["my_album", "Kho ảnh của tôi"],
  ];
  wrap.append(h("div", { class: "feed-toolbar" },
    h("div", { class: "chips", role: "group", "aria-label": "Lọc thay đổi hồ sơ" },
      filters.map(([id, label]) => h("button", {
        class: "chip",
        type: "button",
        "data-feed-filter": id,
        "aria-pressed": String(S.feedFilter === id),
        onclick: () => { S.feedFilter = id; renderFeed(); },
      }, label))),
    h("button", {
      class: "btn sm",
      type: "button",
      id: "btn-feed-toolbar-refresh",
      disabled: S.feedLoading,
      onclick: () => loadFeed(true),
    }, S.feedLoading ? "Đang tải…" : "Làm mới")));

  if (S.feedLoading && !S.feed) {
    wrap.append(h("div", { class: "card wide" }, h("p", { class: "inote" }, "Đang tải thay đổi hồ sơ…")));
    box.replaceChildren(wrap);
    return;
  }
  if (S.feedErr) {
    wrap.append(h("div", { class: "card wide" },
      h("p", { class: "notice bad", style: "margin:0" }, S.feedErr),
      !S.feed ? h("button", { class: "btn sm", type: "button", style: "margin-top:.5rem", onclick: () => loadFeed(true) }, "Thử lại") : null));
    if (!S.feed) {
      box.replaceChildren(wrap);
      return;
    }
  }

  const albumUrls = myAvatars
    .map((av) => (typeof av === "string" ? av : av && (av.url || av.avatar_url || av.thumb_url || av.src || av.photo)))
    .map(feedImgUrl)
    .filter(Boolean);
  if (S.feedFilter === "my_album" || (S.feedFilter === "all" && albumUrls.length)) {
    wrap.append(h("div", { class: "card wide" },
      h("h3", {}, "Kho ảnh đại diện của tôi (" + albumUrls.length + ")"),
      albumUrls.length
        ? h("div", { class: "feed-album-grid" }, albumUrls.map((u, idx) => h("img", {
            class: "feed-album-thumb",
            src: u,
            alt: "Ảnh đại diện " + (idx + 1),
            loading: "lazy",
            referrerpolicy: "no-referrer",
          })))
        : h("p", { class: "inote" }, "Chưa có ảnh đại diện nào trong kho.")));
  }

  const shown = items.filter((item) => {
    const author = (item && item.author) || {};
    const uid = String(author.uid || (item && (item.uid || item.user_id)) || "");
    const isSelf = Boolean((item && item.is_self) || (uid && S.uid && uid === String(S.uid)));
    if (S.feedFilter === "friends") return !isSelf;
    if (S.feedFilter === "my_album") return isSelf;
    return true;
  });

  if (!shown.length && S.feedFilter !== "my_album") {
    wrap.append(h("div", { class: "card wide" }, h("p", { class: "inote" }, "Chưa có cập nhật nào.")));
  }

  for (const item of shown) {
    const author = (item && item.author) || {};
    const uid = String(author.uid || (item && (item.uid || item.user_id)) || "");
    const isSelf = Boolean((item && item.is_self) || (uid && S.uid && uid === String(S.uid)));
    const authorName = String(author.display_name || author.name || (item && (item.display_name || item.name)) || (isSelf ? (S.me && S.me.name) || "Tôi" : displayName({ id: uid }, { type: "user", id: uid })));
    const avInfo = { uid, display_name: authorName, avatar_url: author.avatar_url || author.avatar || (item && (item.avatar_url || item.avatar)) || "" };
    const rawTs = item && (item.timestamp_ms || item.ts || item.time || item.updated_at || item.created_at);
    const tsSec = rawTs ? (Number(rawTs) > 1e12 ? Number(rawTs) / 1000 : Number(rawTs)) : 0;
    const baseTimeLabel = (item && item.date_str) || (tsSec ? fmtDT(tsSec) : "");
    const kind = item && item.kind;
    let timeLabel = (item && item.time_label) || baseTimeLabel;
    if (!(item && item.time_label) && (kind === "profile_activity" || kind === "my_album") && baseTimeLabel) {
      if (item && item.time_source === "observed") timeLabel = "Quan sát lúc: " + baseTimeLabel;
      else if (item && item.time_source === "account_last_action") timeLabel = "Hoạt động tài khoản gần nhất: " + baseTimeLabel;
    }
    const badge = (item && (item.status_badge || item.badge || item.kind_label)) || (kind === "cover" ? "Đổi ảnh bìa" : kind === "avatar" ? "Đổi ảnh đại diện" : kind === "status" ? "Trạng thái" : kind === "profile" ? "Hồ sơ" : "");
    const contentText = String((item && (item.text || item.content || item.status || item.caption)) || "");

    const rawMedia = [
      ...(Array.isArray(item && item.media_list) ? item.media_list : []),
      ...(Array.isArray(item && item.media) ? item.media : []),
      ...(Array.isArray(item && item.images) ? item.images : []),
      ...(Array.isArray(item && item.photos) ? item.photos : []),
      ...(item && item.cover_url ? [item.cover_url] : []),
      ...(item && item.image_url ? [item.image_url] : []),
      ...(item && item.photo_url ? [item.photo_url] : []),
    ];
    const mediaSeen = new Set();
    const mediaUrls = [];
    for (const m of rawMedia) {
      const raw = typeof m === "string" ? m : m && (m.url || m.thumbnail || m.src || m.thumb_url || m.image_url);
      const u = feedImgUrl(raw);
      if (u && !mediaSeen.has(u)) {
        mediaSeen.add(u);
        mediaUrls.push(u);
      }
    }

    const canAct = !isSelf && uid && uid !== String(S.uid || "");
    const blocked = canAct && S.feedBlocked.has(uid);
    const rowObj = canAct ? (rowOf("user", uid) || { id: uid, name: authorName, avatar: feedImgUrl(avInfo.avatar_url), type: "user" }) : null;

    wrap.append(h("article", { class: "feed-card", "data-uid": uid || null },
      h("div", { class: "feed-card-head" },
        feedAvatar(avInfo),
        h("div", { class: "feed-author" },
          h("div", { class: "feed-author-name" }, authorName),
          timeLabel ? h("div", { class: "feed-author-time" }, String(timeLabel)) : null),
        badge ? h("span", { class: "feed-badge" }, String(badge)) : null),
      contentText ? h("div", { class: "feed-content" }, contentText) : null,
      mediaUrls.length
        ? h("div", { class: "feed-media-grid" + (mediaUrls.length === 1 ? " single" : "") },
            mediaUrls.map((u) => h("img", { class: "feed-media-img", src: u, alt: "", loading: "lazy", referrerpolicy: "no-referrer" })))
        : null,
      canAct
        ? h("div", { class: "feed-actions" },
            h("button", { class: "btn sm", type: "button", onclick: () => openThread(rowObj) }, "Nhắn tin"),
            h("button", {
              class: "btn sm" + (blocked ? " primary" : ""),
              type: "button",
              "aria-pressed": String(blocked),
              onclick: () => toggleFeedBlock(uid),
            }, blocked ? "Cho xem lại nhật ký của tôi" : "Ẩn nhật ký của tôi với người này"))
        : null));
  }

  box.replaceChildren(wrap);
}
// ---- theo dõi người lạ ---------------------------------------------------------------------------------------------
async function renderWatch() {
  const box = $("watch-page");
  const list = strangerList().sort((a, b) => (b.last_ts || 0) - (a.last_ts || 0));
  $("watch-sub").textContent = list.length + " người lạ đã nhắn" + (S.contactsMeta ? "" : " · đang tải danh bạ");
  const watchSig = (S.contactsMeta ? "1" : "0") + "|" + (S.watchOpen || "") + "|" + ((S.watchOpen && S.watchMsgs[S.watchOpen] || []).length) + "|" + list.map((c) => [c.thread_id, convName(c), c.last_text || "", c.last_ts || 0, c.unread || 0, c.incoming_count || 0].join(":")).join(";");
  if (box.dataset && box.dataset.watchSig === watchSig && box.children && box.children.length) return;
  if (box.dataset) box.dataset.watchSig = watchSig;
  box.replaceChildren();
  box.append(h("div", { class: "card wide" }, h("h3", {}, "Người lạ nhắn tin vào"),
    h("p", { style: "color:var(--muted);margin:0 0 .75rem;font-size:.85rem" }, "Người không có trong danh bạ nhắn cho tài khoản này sẽ hiện ở đây ngay khi tin tới, kèm tên hiển thị và threadId (dùng được cho dịch vụ, webhook, trợ lý AI). Bấm một dòng để xem các tin gần nhất."),
    !list.length ? h("p", { style: "margin:0" }, "Chưa có người lạ nào nhắn.") :
      h("table", { class: "tbl" }, h("thead", {}, h("tr", {}, ...["Tên", "threadId", "Tin gần nhất", "Số tin", ""].map((t) => h("th", {}, t)))),
        h("tbody", {}, ...list.flatMap((c) => {
          const open = S.watchOpen === c.thread_id, row = convRow(c);
          const tr = h("tr", { class: open ? "sel" : "", style: "cursor:pointer", onclick: async () => { S.watchOpen = open ? null : c.thread_id; if (S.watchOpen && !S.watchMsgs[c.thread_id]) { const d = await api("/api/thread/" + c.thread_id + "/history?type=user&count=10"); if (d && !d.error) { S.watchMsgs[c.thread_id] = (d.messages || []).slice(-CAP_WATCH_MSGS); const wk = Object.keys(S.watchMsgs); while (wk.length > CAP_WATCH_THREADS) { const old = wk.shift(); if (old !== S.watchOpen) delete S.watchMsgs[old]; } } } renderWatch(); } },
            h("td", {}, h("div", { style: "display:flex;gap:.625rem;align-items:center" }, avatar(row, "sm"), h("div", {}, h("div", { style: "font-weight:500" }, convName(c)), h("div", { style: "color:var(--muted);font-size:.75rem" }, "Từ " + fmtDT(c.first_ts))))),
            h("td", { class: "nw", "data-l": "threadId" }, h("span", { class: "mono" }, c.thread_id), " ", h("button", { class: "icon-btn", type: "button", "aria-label": "Sao chép threadId", onclick: (e) => { e.stopPropagation(); copyText(c.thread_id, "threadId"); } }, svg("copy"))),
            h("td", { "data-l": "Tin gần nhất" }, h("div", { class: "cell-ell", style: "max-width:22rem;overflow:hidden;text-overflow:ellipsis;white-space:nowrap" }, c.last_text || ""), h("div", { style: "color:var(--muted);font-size:.75rem" }, fmtRel(c.last_ts))),
            h("td", { "data-l": "Số tin" }, c.unread > 0 ? h("span", { class: "badge" }, c.unread) : String(c.incoming_count || 0)),
            h("td", {}, h("button", { class: "btn sm", type: "button", onclick: (e) => { e.stopPropagation(); openThread(row); } }, "Mở chat")));
          const out = [tr];
          if (open) out.push(h("tr", {}, h("td", { colspan: "5" }, h("div", { class: "watch-msgs" }, (S.watchMsgs[c.thread_id] || []).slice(-10).map((m) => h("div", { class: "wm" }, h("span", { class: "wt" }, fmtTime(m.time)), h("span", {}, (m.sender_id === c.thread_id ? "" : "Bạn: ") + (m.text || m.file_name || "[" + (m.kind || "tệp") + "]")))), h("div", {}, h("button", { class: "btn sm", type: "button", onclick: () => copyText(JSON.stringify({ thread_id: c.thread_id, name: convName(c), last: c.last_text }), "JSON") }, "Sao chép JSON"))))));
          return out;
        })))));
}

// ---- trung tâm thông báo ---------------------------------------------------------------------------------------------
const NOTIF_FILTERS = [
  ["all", "Tất cả"],
  ["unread", "Chưa đọc"],
  ["mention", "Nhắc đến"],
  ["missed_call", "Cuộc gọi nhỡ"],
  ["friend_request", "Lời mời kết bạn"],
  ["sync_error", "Lỗi đồng bộ"],
];
function notifKindMeta(kind) {
  if (kind === "mention") return { icon: "chat", label: "Nhắc đến" };
  if (kind === "missed_call") return { icon: "phone", label: "Cuộc gọi nhỡ" };
  if (kind === "friend_request") return { icon: "userplus", label: "Lời mời kết bạn" };
  if (kind === "sync_error") return { icon: "flag", label: "Lỗi đồng bộ" };
  return { icon: "bell", label: "Thông báo" };
}
function notifCountsOf(notif) {
  const items = Array.isArray(notif && notif.items) ? notif.items : [];
  const c = (notif && notif.counts && typeof notif.counts === "object") ? notif.counts : null;
  const unread = (notif && typeof notif.unread === "number") ? notif.unread : items.filter((x) => x && x.unread).length;
  const byKind = (k) => (c && typeof c[k] === "number") ? c[k] : items.filter((x) => x && x.kind === k).length;
  return {
    all: (c && typeof c.all === "number") ? c.all : items.length,
    unread: (c && typeof c.unread === "number") ? c.unread : unread,
    mention: byKind("mention"),
    missed_call: byKind("missed_call"),
    friend_request: byKind("friend_request"),
    sync_error: byKind("sync_error"),
  };
}
function syncNotifBadge() {
  const dot = $("dot-notifications");
  if (!dot) return;
  const unread = Number((S.notif && S.notif.unread) || 0);
  dot.hidden = unread <= 0;
  dot.textContent = unread > 99 ? "99+" : (unread > 0 ? String(unread) : "");
}
let notifLoadSeq = 0;
async function loadNotifications(silent) {
  const reqUid = S.uid;
  const seq = ++notifLoadSeq;
  if (!S.notif) S.notif = { items: [], counts: null, unread: 0, filter: "all", loading: false, loaded: false, err: "" };
  if (!silent) {
    S.notif.loading = true;
    S.notif.err = "";
    if (S.tab === "notifications") renderNotifications();
  }
  let d;
  try {
    d = await api("/api/notifications?limit=100");
  } catch (e) {
    if (seq !== notifLoadSeq || S.uid !== reqUid) return null;
    S.notif.loading = false;
    if (!silent) S.notif.err = "Không tải được thông báo: " + ((e && e.message) || "lỗi mạng");
    if (S.tab === "notifications") renderNotifications();
    return null;
  }
  if (seq !== notifLoadSeq || S.uid !== reqUid) return null;
  S.notif.loading = false;
  if (!d || d.error) {
    if (!silent) S.notif.err = (d && d.error) ? String(d.error) : "Không tải được thông báo";
  } else {
    const items = Array.isArray(d.items) ? d.items : [];
    const unread = typeof d.unread === "number" ? Math.max(0, d.unread) : items.filter((x) => x && x.unread).length;
    S.notif.items = items;
    S.notif.counts = d.counts && typeof d.counts === "object" ? d.counts : null;
    S.notif.unread = unread;
    S.notif.loaded = true;
    S.notif.err = "";
  }
  syncNotifBadge();
  if (S.tab === "notifications") renderNotifications();
  return d;
}
async function markNotificationRead(idOrAll, kind) {
  const reqUid = S.uid;
  const isAll = idOrAll === true || idOrAll === "all";
  const body = isAll
    ? Object.assign({ all: true }, kind && kind !== "all" && kind !== "unread" ? { kind } : null)
    : { id: idOrAll };
  let r;
  try {
    r = await api("/api/notifications/read", "POST", body);
  } catch (e) {
    if (S.uid !== reqUid) return false;
    toast("Không cập nhật được thông báo: " + ((e && e.message) || "lỗi mạng"), 4000);
    return false;
  }
  if (S.uid !== reqUid) return false;
  if (!r || r.error) {
    toast("Không cập nhật được: " + ((r && r.error) || "lỗi không rõ"), 4000);
    return false;
  }
  if (S.notif && Array.isArray(S.notif.items)) {
    let flipped = 0;
    for (const it of S.notif.items) {
      if (!it) continue;
      if (isAll) {
        if (!kind || kind === "all" || kind === "unread" || it.kind === kind) {
          if (it.unread) flipped++;
          it.unread = false;
        }
      } else if (it.id === idOrAll) {
        if (it.unread) flipped++;
        it.unread = false;
      }
    }
    const localUnread = S.notif.items.filter((x) => x && x.unread).length;
    const prevUnread = typeof S.notif.unread === "number" ? S.notif.unread : localUnread;
    S.notif.unread = typeof r.unread === "number"
      ? Math.max(0, r.unread)
      : (isAll && (!kind || kind === "all" || kind === "unread") ? 0 : Math.max(localUnread, prevUnread - flipped));
    if (r.counts && typeof r.counts === "object") {
      S.notif.counts = r.counts;
    } else if (S.notif.counts && typeof S.notif.counts === "object") {
      S.notif.counts = Object.assign({}, S.notif.counts, { unread: S.notif.unread });
    }
    syncNotifBadge();
    if (S.tab === "notifications") renderNotifications();
  }
  await loadNotifications(true);
  return true;
}
function openNotificationTarget(item) {
  if (!item) return;
  if (item.unread && item.id != null) markNotificationRead(item.id).catch(() => {});
  if (item.thread_type && item.thread_id) {
    const tt = item.thread_type === "group" ? "group" : "user";
    const tid = String(item.thread_id);
    if (S.tab !== "chats") setTab("chats");
    const row = rowOf(tt, tid)
      || (S.conv[tt + "|" + tid] ? convRow(S.conv[tt + "|" + tid]) : null)
      || { type: tt, id: tid, name: item.title || "" };
    openThread(row);
    return;
  }
  if (item.kind === "sync_error") {
    openSettings("diag");
  }
}
function renderNotifications() {
  const box = $("notif-page");
  if (!box) return;
  if (!S.notif) S.notif = { items: [], counts: null, unread: 0, filter: "all", loading: false, loaded: false, err: "" };
  if (!S.notif.loaded && !S.notif.loading && !S.notif.err) {
    loadNotifications(false);
    return;
  }
  const counts = notifCountsOf(S.notif);
  const sub = $("notif-sub");
  if (sub) {
    if (S.notif.loading && !S.notif.loaded) sub.textContent = "Đang tải…";
    else if (S.notif.err && !S.notif.loaded) sub.textContent = "Không tải được";
    else sub.textContent = counts.unread > 0 ? (counts.unread + " chưa đọc · " + counts.all + " thông báo") : (counts.all + " thông báo");
  }
  const filter = S.notif.filter || "all";
  const allItems = Array.isArray(S.notif.items) ? S.notif.items : [];
  const filtered = allItems.filter((it) => {
    if (!it) return false;
    if (filter === "all") return true;
    if (filter === "unread") return !!it.unread;
    return it.kind === filter;
  });
  const headBar = h("div", { class: "notif-head-bar" },
    h("div", { class: "chips", role: "group", "aria-label": "Lọc thông báo" },
      NOTIF_FILTERS.map(([id, label]) => {
        const cnt = Number(counts[id] || 0);
        return h("button", {
          class: "chip",
          type: "button",
          "data-notif-filter": id,
          "aria-pressed": String(filter === id),
          onclick: () => { S.notif.filter = id; renderNotifications(); },
        }, label + (cnt > 0 ? " (" + cnt + ")" : ""));
      })),
    h("button", {
      class: "btn sm",
      type: "button",
      id: "btn-notif-read-all",
      disabled: counts.unread <= 0,
      onclick: () => markNotificationRead(true, filter),
    }, "Đánh dấu tất cả đã xem"));

  const kids = [headBar];
  if (S.notif.loading && !S.notif.loaded) {
    kids.push(h("div", { class: "card wide" }, h("p", { class: "inote" }, "Đang tải thông báo…")));
    put(box, kids);
    return;
  }
  if (S.notif.err) {
    kids.push(h("div", { class: "card wide" },
      h("p", { class: "notice bad", style: "margin:0" }, S.notif.err),
      h("button", { class: "btn sm", type: "button", style: "margin-top:.5rem", onclick: () => loadNotifications(false) }, "Thử lại")));
  }
  if (!filtered.length) {
    kids.push(h("div", { class: "card wide" }, h("p", { class: "inote" },
      filter === "unread" ? "Không có thông báo chưa đọc." : "Chưa có thông báo nào.")));
    put(box, kids);
    return;
  }
  const now = new Date();
  const todayKey = now.getFullYear() + "-" + now.getMonth() + "-" + now.getDate();
  const todayItems = [], earlierItems = [];
  for (const it of filtered) {
    const rawTs = Number(it.ts || 0);
    const tsSec = rawTs > 1e12 ? Math.floor(rawTs / 1000) : rawTs;
    const d = tsSec > 0 ? new Date(tsSec * 1000) : null;
    const k = d ? (d.getFullYear() + "-" + d.getMonth() + "-" + d.getDate()) : "";
    if (k === todayKey) todayItems.push({ it, tsSec });
    else earlierItems.push({ it, tsSec });
  }
  const renderCard = ({ it, tsSec }) => {
    const meta = notifKindMeta(it.kind);
    return h("div", {
      class: "notif-card" + (it.unread ? " unread" : ""),
      role: "button",
      tabindex: "0",
      onclick: () => openNotificationTarget(it),
      onkeydown: (e) => {
        if (e.target && e.target.closest && e.target.closest("button,a,input,select,textarea")) return;
        if (e.key === "Enter" || e.key === " ") { e.preventDefault(); openNotificationTarget(it); }
      },
    },
      h("span", { class: "notif-ico" }, svg(meta.icon)),
      h("div", { class: "notif-main" },
        h("div", { class: "notif-title" }, it.title || meta.label),
        it.body ? h("div", { class: "notif-body" }, String(it.body)) : null,
        h("div", { class: "notif-meta" },
          h("span", { class: "pill" + (it.unread ? " wip" : "") }, meta.label),
          tsSec > 0 ? h("span", {}, fmtDT(tsSec)) : null)),
      it.unread ? h("div", { class: "notif-acts" },
        h("button", {
          class: "btn sm",
          type: "button",
          onclick: (e) => { e.stopPropagation(); markNotificationRead(it.id); },
        }, "Đã xem")) : null);
  };
  if (todayItems.length) {
    kids.push(h("section", { class: "notif-group" },
      h("h3", { class: "notif-group-title" }, "Hôm nay"),
      todayItems.map(renderCard)));
  }
  if (earlierItems.length) {
    kids.push(h("section", { class: "notif-group" },
      h("h3", { class: "notif-group-title" }, "Trước đó"),
      earlierItems.map(renderCard)));
  }
  put(box, kids);
}

// ---- Cloud của tôi (chỉ đọc) --------------------------------------------------------------------------------------------------
// Tab Cloud chỉ HIỂN THỊ dung lượng + cấu hình qua backend Ralo (POST /api/svc/<action>).
// Không gọi viewer key/khóa giải mã, không gọi upload URL, di trú, reset queue, không gọi thẳng route PC cũ.
const CLOUD_SVC = ["get_usage_my_cloud", "get_cloud_info", "get_cloud_settings"];
const CLOUD_MEDIA_SVC = ["get_conversation_media", "get_cloud_download_urls", "verify_cloud_media"];
const CLOUD_SENSITIVE_KEY = /(viewer[_-]?key|enk|decrypt|password|passwd|token|secret|private[_-]?key|access[_-]?key)/i;
function cloudFmtBytes(n) {
  n = Number(n);
  if (!Number.isFinite(n) || n < 0) return "";
  if (n < 1024) return n + " B";
  if (n < 1048576) return (n / 1024).toFixed(1) + " KB";
  if (n < 1073741824) return (n / 1048576).toFixed(1) + " MB";
  if (n < 1099511627776) return (n / 1073741824).toFixed(1) + " GB";
  return (n / 1099511627776).toFixed(1) + " TB";
}
function cloudUsageNumbers(d) {
  // Dạng trả về của Zalo không có đặc tả trong kho: nhận diện cặp số đã dùng/tổng ở cấp ngoài hoặc lồng một cấp trong "data".
  const cands = [];
  if (d && typeof d === "object") {
    cands.push(d);
    if (d.data && typeof d.data === "object") cands.push(d.data);
  }
  const keys = [["used", "total"], ["usedBytes", "totalBytes"], ["used_size", "total_size"], ["usedStorage", "totalStorage"]];
  for (const o of cands) {
    for (const [uk, tk] of keys) {
      const u = Number(o[uk]), t = Number(o[tk]);
      if (Number.isFinite(u) && Number.isFinite(t) && u >= 0 && t > 0) return { used: u, total: t };
    }
  }
  return null;
}
function cloudSafeEntries(obj, depth) {
  // Trả danh sách [khóa, giá trị hiển thị] đã bỏ mọi khóa nhạy cảm (khóa phiên/khóa giải mã/token/...) ở mọi cấp.
  // Chỉ hiển thị scalar; object lồng tối đa 1 cấp, sâu hơn hiện "…" để không rò dữ liệu lạ.
  if (!obj || typeof obj !== "object" || Array.isArray(obj)) return [];
  const out = [];
  for (const [k, v] of Object.entries(obj)) {
    if (CLOUD_SENSITIVE_KEY.test(k)) continue;
    if (v == null) out.push([k, "—"]);
    else if (typeof v === "object") {
      if ((depth || 0) >= 1) out.push([k, "…"]);
      else for (const [sk, sv] of cloudSafeEntries(v, (depth || 0) + 1)) out.push([k + "." + sk, sv]);
    } else out.push([k, String(v)]);
  }
  return out;
}
const cloudUnwrap = (d) => (d && d.data && typeof d.data === "object" ? d.data : d);
function cloudMediaList(d) {
  // Trích mảng mục media từ nhiều dạng trả về của Zalo (data.items / items / data.list / data là mảng).
  if (!d || typeof d !== "object") return [];
  const cands = [d.items, d.data && d.data.items, d.data && d.data.list, d.data && d.data.media, d.data, d];
  for (const c of cands) if (Array.isArray(c)) return c;
  return [];
}
function cloudParseNoiseIds(v) {
  // Nhận CSV "n1, n2" hoặc JSON array '["n1","n2"]' → mảng noiseId đã cắt khoảng trắng, bỏ mục rỗng.
  const s = String(v == null ? "" : v).trim();
  if (!s) return [];
  if (s.startsWith("[")) {
    try {
      const parsed = JSON.parse(s);
      if (Array.isArray(parsed)) return parsed.map((x) => String(x)).map((x) => x.trim()).filter(Boolean);
      if (typeof parsed === "string" && parsed.trim()) return [parsed.trim()];
    } catch (e) { /* không phải JSON hợp lệ: xử lý như CSV bên dưới */ }
  }
  return s.split(",").map((x) => x.trim()).filter(Boolean);
}
function cloudMediaUrls(d) {
  // Trích danh sách {noiseId, url} từ data.urls / urls / data là mảng (chuỗi hoặc object).
  if (!d || typeof d !== "object") return [];
  const cands = [d.data && d.data.urls, d.urls, d.data, d];
  let arr = null;
  for (const c of cands) if (Array.isArray(c)) { arr = c; break; }
  if (!arr) return [];
  const out = [];
  for (const it of arr) {
    if (typeof it === "string") { if (it.trim()) out.push({ noiseId: "", url: it.trim() }); }
    else if (it && typeof it === "object") {
      const url = String(it.url || it.link || "").trim();
      if (url) out.push({ noiseId: String(it.noiseId || it.noise_id || it.id || ""), url });
    }
  }
  return out;
}
const cloudMediaType = (it) => String((it && (it.media_type || it.type || it.mediaType)) || "khác");
function cloudMediaName(it) {
  if (!it || typeof it !== "object") return "";
  return String(it.fileName || it.file_name || it.name || it.title || it.noiseId || it.noise_id || it.id || "");
}
async function renderCloudMediaSearch() {
  // Duyệt kho media: chỉ gọi get_conversation_media (ZCA GET /api/mediastore/list qua POST /api/svc).
  const box = $("cloud-media-result");
  if (!box) return;
  const threadId = ($("cloud-media-thread") && $("cloud-media-thread").value || "").trim();
  const groupId = ($("cloud-media-group") && $("cloud-media-group").value || "").trim();
  const mediaType = ($("cloud-media-type") && $("cloud-media-type").value || "").trim();
  const limitRaw = ($("cloud-media-limit") && $("cloud-media-limit").value || "").trim();
  const limit = Number.parseInt(limitRaw, 10);
  const body = {};
  if (threadId) body.threadId = threadId;
  if (groupId) body.groupId = groupId;
  if (mediaType) body.mediaType = mediaType;
  body.limit = Number.isFinite(limit) && limit > 0 ? limit : 20;
  box.replaceChildren(h("p", { class: "inote" }, "Đang tải…"));
  try {
    const d = await svcRead("get_conversation_media", body);
    const items = cloudMediaList(d);
    const hasMore = !!(d && d.hasMore);
    const counts = {};
    for (const it of items) { const t = cloudMediaType(it); counts[t] = (counts[t] || 0) + 1; }
    const summary = Object.entries(counts).map(([t, n]) => t + ": " + n).join(" · ");
    const rows = items.map((it) => {
      const name = cloudMediaName(it) || "(không tên)";
      const size = Number(it.size);
      const sizeTxt = Number.isFinite(size) && size >= 0 ? cloudFmtBytes(size) : "";
      const url = String(it.url || it.link || "").trim();
      const line = name + " · " + cloudMediaType(it) + (sizeTxt ? " · " + sizeTxt : "");
      return h("li", {}, url ? h("a", { href: safeUrl(url) || undefined, target: "_blank", rel: "noopener" }, line) : line);
    });
    box.replaceChildren(
      h("p", { class: "inote" }, items.length + " mục" + (hasMore ? " (còn nữa, chỉ hiện trang đầu)" : "") + (summary ? " · " + summary : "")),
      items.length ? h("ul", { class: "plain" }, ...rows) : h("p", { class: "inote" }, "Không có mục nào."),
    );
  } catch (e) {
    box.replaceChildren(h("p", { class: "notice bad" }, "Không đọc được: " + (e && e.message || e)));
  }
}
async function renderCloudDownloads() {
  // Lấy link tải hàng loạt: chỉ gọi get_cloud_download_urls (GET /cloudmedia/downloadurls/pc/v1 theo P1-11).
  const box = $("cloud-dl-result");
  if (!box) return;
  const ids = cloudParseNoiseIds($("cloud-media-noise") && $("cloud-media-noise").value || "");
  if (!ids.length) {
    box.replaceChildren(h("p", { class: "notice bad" }, "Nhập ít nhất một noiseId."));
    return;
  }
  box.replaceChildren(h("p", { class: "inote" }, "Đang tải…"));
  try {
    const d = await svcRead("get_cloud_download_urls", { listNoiseIds: ids });
    const urls = cloudMediaUrls(d);
    box.replaceChildren(
      h("p", { class: "inote" }, urls.length + " link"),
      urls.length ? h("ul", { class: "plain" }, ...urls.map((u) => h("li", {}, h("a", { href: safeUrl(u.url) || undefined, target: "_blank", rel: "noopener" }, u.noiseId ? u.noiseId + ": " + u.url : u.url)))) : h("p", { class: "inote" }, "Không có link nào."),
    );
  } catch (e) {
    box.replaceChildren(h("p", { class: "notice bad" }, "Không đọc được: " + (e && e.message || e)));
  }
}
async function renderCloudVerify() {
  // Kiểm tra media: chỉ gọi verify_cloud_media (GET /cloudmedia/queue/pc/verify theo P1-11).
  const box = $("cloud-verify-result");
  if (!box) return;
  const raw = ($("cloud-media-options") && $("cloud-media-options").value || "").trim();
  let options = {};
  if (raw) {
    try { options = JSON.parse(raw); } catch (e) {
      box.replaceChildren(h("p", { class: "notice bad" }, "options phải là JSON hợp lệ."));
      return;
    }
    if (!options || typeof options !== "object" || Array.isArray(options)) {
      box.replaceChildren(h("p", { class: "notice bad" }, "options phải là JSON object."));
      return;
    }
  }
  box.replaceChildren(h("p", { class: "inote" }, "Đang kiểm tra…"));
  try {
    const d = await svcRead("verify_cloud_media", { options });
    const items = cloudMediaList(d);
    const rows = items.map((it) => {
      const id = String(it.noiseId || it.noise_id || it.id || "");
      const st = String(it.status || it.state || "");
      return h("li", {}, (id ? id + " · " : "") + (st || "(không rõ trạng thái)"));
    });
    box.replaceChildren(
      h("p", { class: "inote" }, items.length + " mục"),
      items.length ? h("ul", { class: "plain" }, ...rows) : h("p", { class: "inote" }, "Không có mục nào."),
    );
  } catch (e) {
    box.replaceChildren(h("p", { class: "notice bad" }, "Không đọc được: " + (e && e.message || e)));
  }
}
function cloudMediaCard() {
  // Thẻ "Kho media Cloud" (P2-4b): 3 form chỉ đọc — duyệt kho media, lấy link tải, kiểm tra media.
  // Chỉ hiển thị tên/loại/dung lượng/trạng thái đã lọc; không bao giờ hiển thị viewer key hay khóa giải mã.
  return h("div", { class: "card wide" }, h("h3", {}, "Kho media Cloud"),
    h("p", { class: "inote" }, "Duyệt / lấy link tải / kiểm tra media trong kho Cloud. Chỉ đọc — không hiển thị khóa giải mã, không chạm upload/di trú/reset queue."),
    h("h4", { style: "margin:.75rem 0 .25rem" }, "Duyệt kho media"),
    h("div", {},
      h("input", { id: "cloud-media-thread", type: "text", placeholder: "Mã hội thoại (threadId)", "aria-label": "Mã hội thoại", style: "width:100%;margin:.25rem 0" }),
      h("input", { id: "cloud-media-group", type: "text", placeholder: "Mã nhóm (groupId, nếu có)", "aria-label": "Mã nhóm", style: "width:100%;margin:.25rem 0" })),
    h("div", {},
      h("select", { id: "cloud-media-type", "aria-label": "Loại media", style: "margin:.25rem .5rem .25rem 0" },
        h("option", { value: "media" }, "Ảnh/Video (media)"),
        h("option", { value: "file" }, "File"),
        h("option", { value: "link" }, "Link")),
      h("input", { id: "cloud-media-limit", type: "number", min: "1", value: "20", "aria-label": "Số mục tối đa", style: "width:5rem" })),
    h("div", { style: "margin:.5rem 0" }, h("button", { class: "btn sm", type: "button", onclick: () => renderCloudMediaSearch() }, "Tìm media")),
    h("div", { id: "cloud-media-result" }),
    h("h4", { style: "margin:.75rem 0 .25rem" }, "Lấy link tải hàng loạt"),
    h("div", {},
      h("input", { id: "cloud-media-noise", type: "text", placeholder: "Danh sách noiseId, cách nhau bằng dấu phẩy", "aria-label": "Danh sách noiseId", style: "width:100%;margin:.25rem 0" })),
    h("div", { style: "margin:.5rem 0" }, h("button", { class: "btn sm", type: "button", onclick: () => renderCloudDownloads() }, "Lấy link tải")),
    h("div", { id: "cloud-dl-result" }),
    h("h4", { style: "margin:.75rem 0 .25rem" }, "Kiểm tra media"),
    h("div", {},
      h("input", { id: "cloud-media-options", type: "text", placeholder: 'Tuỳ chọn JSON (vd: {"lastNoiseId":"n0","loadType":1})', "aria-label": "Tuỳ chọn kiểm tra (JSON)", style: "width:100%;margin:.25rem 0" })),
    h("div", { style: "margin:.5rem 0" }, h("button", { class: "btn sm", type: "button", onclick: () => renderCloudVerify() }, "Kiểm tra media")),
    h("div", { id: "cloud-verify-result" }),
  );
}
async function renderCloud() {
  const box = $("cloud-page");
  if (!box) return;
  $("cloud-sub").textContent = "Đang tải…";
  box.replaceChildren(
    h("div", { class: "card wide" }, h("h3", {}, "Dung lượng Cloud của tôi"), h("p", { class: "inote" }, "Đang tải…")),
    h("div", { class: "card wide" }, h("h3", {}, "Thông tin gói Cloud"), h("p", { class: "inote" }, "Đang tải…")),
    h("div", { class: "card wide" }, h("h3", {}, "Cấu hình Cloud"), h("p", { class: "inote" }, "Đang tải…")),
  );
  const [usage, info, settings] = await Promise.allSettled(CLOUD_SVC.map((a) => svcRead(a)));
  const kvTable = (entries) => entries.length
    ? h("table", { class: "tbl" }, h("tbody", {}, ...entries.map(([k, v]) => h("tr", {}, h("td", { class: "nw" }, k), h("td", {}, v)))))
    : h("p", { class: "inote" }, "Không có dữ liệu.");
  const sec = (title, res, bodyFn) => {
    if (res.status === "rejected") {
      const e = res.reason;
      return h("div", { class: "card wide" }, h("h3", {}, title),
        h("p", { class: "notice bad" }, "Không đọc được: " + (e && e.message || e)));
    }
    return h("div", { class: "card wide" }, h("h3", {}, title), ...bodyFn(res.value));
  };
  const usageBody = (d) => {
    const nums = cloudUsageNumbers(d);
    const out = [];
    if (nums) {
      const pct = Math.round((nums.used / nums.total) * 100);
      out.push(h("p", { style: "margin:0 0 .5rem" }, "Đã dùng " + cloudFmtBytes(nums.used) + " / " + cloudFmtBytes(nums.total) + " (" + pct + "%)"));
      out.push(h("div", { class: "cloud-bar", style: "height:.5rem;border-radius:.25rem;background:#e2e8f0;overflow:hidden" },
        h("div", { class: "cloud-fill", style: "height:100%;width:" + pct + "%;background:#2563eb" })));
    }
    out.push(kvTable(cloudSafeEntries(cloudUnwrap(d))));
    return out;
  };
  box.replaceChildren(
    sec("Dung lượng Cloud của tôi", usage, usageBody),
    sec("Thông tin gói Cloud", info, (d) => [kvTable(cloudSafeEntries(cloudUnwrap(d)))]),
    sec("Cấu hình Cloud", settings, (d) => [kvTable(cloudSafeEntries(cloudUnwrap(d)))]),
    cloudMediaCard(),
    h("div", { style: "margin-top:.75rem" }, h("button", { class: "btn sm", type: "button", onclick: () => renderCloud() }, "Tải lại")),
  );
  const ok = [usage, info, settings].filter((r) => r.status === "fulfilled").length;
  $("cloud-sub").textContent = ok + "/3 mục đã tải" + (ok < 3 ? " · có mục lỗi, xem chi tiết bên dưới" : "");
}

// ---- Dịch vụ Ralo -----------------------------------------------------------------------------------------------------------
const SVC_PURPOSE_GROUPS = [
  { id: "tin_nhan", label: "Tin nhắn" },
  { id: "nhom", label: "Nhóm" },
  { id: "ban_be", label: "Bạn bè & danh bạ" },
  { id: "ho_so", label: "Hồ sơ & tài khoản" },
  { id: "cuoc_goi", label: "Cuộc gọi" },
  { id: "cloud", label: "Cloud của tôi" },
  { id: "sticker", label: "Sticker & biểu cảm" },
  { id: "doanh_nghiep", label: "Doanh nghiệp & ngân hàng" },
  { id: "dong_bo", label: "Đồng bộ & sao lưu" },
  { id: "bao_mat", label: "Bảo mật & quyền riêng tư" },
  { id: "khac", label: "Khác" },
];
const SVC_GROUP_MAP = {
  tin_nhan: "tin_nhan",
  chat: "tin_nhan",
  hoi_thoai: "tin_nhan",
  nhan: "tin_nhan",
  nhac: "tin_nhan",
  nhom: "nhom",
  group: "nhom",
  board: "nhom",
  friend: "ban_be",
  ho_so: "ban_be",
  profile: "ho_so",
  call: "cuoc_goi",
  zcloud: "cloud",
  media: "cloud",
  sticker: "sticker",
  business: "doanh_nghiep",
  sync: "dong_bo",
  auth: "bao_mat",
  khac: "khac",
};
function svcPurposeGroup(s) {
  return SVC_GROUP_MAP[(s && s.group) || "khac"] || "khac";
}
function updateServiceCountLabels(total, allTotal) {
  const railBtn = document.querySelector('.rail-btn[data-tab="services"]');
  if (railBtn) {
    railBtn.setAttribute("aria-label", "Dịch vụ (" + total + ")");
    railBtn.setAttribute("title", (allTotal && allTotal > total) ? (total + " / " + allTotal + " dịch vụ") : (total + " dịch vụ"));
  }
  const titleEl = $("svc-title") || document.querySelector("#pane-services .head-name");
  if (titleEl) {
    titleEl.textContent = (allTotal && allTotal > total)
      ? ("Dịch vụ Ralo (" + total + "/" + allTotal + ")")
      : ("Dịch vụ Ralo (" + total + ")");
  }
}
function svcVerifyInfo(s, kcMap, kcMetaMap) {
  const key = (s && (s.action || s.addon)) || "";
  const raw = kcMap && key ? kcMap[key] : null;
  const st = typeof raw === "string" ? raw : (raw && typeof raw === "object" && typeof raw.status === "string" ? raw.status : "");
  const meta = (kcMetaMap && key && kcMetaMap[key] && typeof kcMetaMap[key] === "object")
    ? kcMetaMap[key]
    : (raw && typeof raw === "object" ? raw : null);
  const effective = (!st && s && s.status === "manual") ? "manual" : st;
  if (effective === "da_kiem_chung" || effective === "verified") {
    return { key: "da_kiem_chung", label: "đã kiểm chứng", cls: "ok", rank: 0, hiddenByDefault: false, dimmed: false, runnable: true, reason: "", meta };
  }
  if (effective === "noi_san") {
    return { key: "noi_san", label: "nối sẵn", cls: "warn", rank: 1, hiddenByDefault: false, dimmed: false, runnable: true, reason: "", meta };
  }
  if (effective === "moi_lam") {
    return { key: "moi_lam", label: "mới làm", cls: "warn", rank: 1, hiddenByDefault: false, dimmed: false, runnable: true, reason: "", meta };
  }
  if (effective === "manual") {
    return { key: "manual", label: "đang làm", cls: "wip", rank: 2, hiddenByDefault: false, dimmed: false, runnable: false, reason: (meta && meta.ly_do) || (s && s.reason) || "Đang được triển khai", meta };
  }
  if (effective === "co_tac_dung_chua_kiem") {
    return { key: "co_tac_dung_chua_kiem", label: "có tác dụng – chưa kiểm", cls: "warn", rank: 3, hiddenByDefault: false, dimmed: false, runnable: true, reason: "", meta };
  }
  if (effective === "zalo_404_bo") {
    return { key: "zalo_404_bo", label: "không dùng được (404)", cls: "bad", rank: 5, hiddenByDefault: true, dimmed: true, runnable: false, reason: (meta && meta.ly_do) || "Zalo trả HTTP 404 — API không còn tồn tại", meta };
  }
  if (effective && effective.startsWith("loi_")) {
    const code = effective.slice(4);
    return { key: effective, label: "lỗi (" + code + ")", cls: "bad", rank: 4, hiddenByDefault: false, dimmed: true, runnable: true, reason: (meta && meta.ly_do) || ("Lỗi kiểm thử: mã " + code), meta };
  }
  return { key: "chua_kiem_chung", label: "chưa kiểm", cls: "warn", rank: 1, hiddenByDefault: false, dimmed: false, runnable: true, reason: "", meta };
}
const SVC_READONLY_PREFIXES = ["get_", "fetch_", "list_", "find_", "search_", "check_", "parse_", "query_", "analyse_", "decrypt_"];
const SVC_READONLY_EXACT = new Set(["convert_o_a_ids", "encrypt_gids", "last_online", "preload_conversations", "verify_friend", "verify_todo"]);
function svcHasSideEffect(s) {
  if (!s) return false;
  if (s.danger || (s._kc && s._kc.key === "co_tac_dung_chua_kiem")) return true;
  const action = String(s.action || s.addon || "");
  if (!action || action === "parse_link") return true;
  if (SVC_READONLY_EXACT.has(action) || SVC_READONLY_PREFIXES.some((p) => action.startsWith(p))) return false;
  return true;
}
const isChatSvcAvailable = (s) => !!(s && s._kc && s._kc.key !== "zalo_404_bo" && s._kc.key !== "manual");
const SVC_KNOWN_DEAD_404 = new Set([
  "get_a_i_sticker_list", "get_close_friends", "get_friend_onlines",
  "get_friends_active_p_c_web", "get_personal_media", "get_personal_media_preview",
]);
const SVC_THREAD_TYPE_NUM_ACTIONS = new Set([
  "translate_message", "translate_message_auto", "translate_message_suggest",
  "update_translate_setting", "send_bank_card", "set_pinned_conversations",
]);
const SVC_SECURITY_BLOCKED = new Set(["get_cookie", "export_session", "get_context"]);
const SVC_IMAGE_UPLOAD_ACTIONS = new Set(["change_account_avatar", "change_group_avatar", "upload_product_photo"]);
let _catalogPending = null;
let _chatSvcReq = 0;
let _composerSvcReq = 0;
let _svcRenderReq = 0;

function ensureCatalog() {
  if (S.catalog) return Promise.resolve(S.catalog);
  if (_catalogPending) return _catalogPending;
  const promise = (async () => {
    try {
      const d = await api("/api/svc/catalog");
      if (d.error) return { error: d.error };
      const kcMap = (d.counts && d.counts.kiem_chung && typeof d.counts.kiem_chung === "object") ? d.counts.kiem_chung : {};
      const kcMetaMap = (d.counts && d.counts.kiem_chung_meta && typeof d.counts.kiem_chung_meta === "object") ? d.counts.kiem_chung_meta : {};
      const seen = new Set();
      const keyOf = (s) => (s.addon_no != null ? s.addon_no : "x:" + (s.action || s.addon));
      const items = (d.services || []).filter((s) => {
        const k = keyOf(s);
        if (seen.has(k)) return false;
        seen.add(k);
        s._key = k;
        return true;
      }).sort((a, b) => (a.addon_no == null ? 1e6 : a.addon_no) - (b.addon_no == null ? 1e6 : b.addon_no));
      const snake = (n) => n.replace(/[A-Z]/g, (c, k) => (k ? "_" : "") + c.toLowerCase());
      const have = new Set();
      for (const x of items) { have.add(x.addon); if (x.action) have.add(x.action); }
      const ZG = { auth: "Xác thực & phiên", chat: "Tin nhắn & hội thoại", group: "Nhóm & cộng đồng", friend: "Bạn bè & danh bạ", profile: "Hồ sơ cá nhân", sync: "Đồng bộ", zcloud: "Đám mây", call: "Cuộc gọi", media: "Kho lưu trữ & giọng nói", sticker: "Nhãn dán", board: "Bảng tin & bình chọn", business: "Business & OA" };
      const zitems = (((d.zca || {}).apis) || []).filter((a) => !a.covered_by && !have.has(snake(a.name))).map((a) => {
        const fields = (a.args || []).map((f) => ({ key: f.name, label: (f.description || f.name) + " (" + f.type + ")", required: !!f.required }));
        if (a.mode === "raw") fields.push({ key: "params", label: "Tham số JSON (params)", required: true });
        return { addon: snake(a.name), action: snake(a.name), addon_no: "zca:" + a.name, _key: "zca:" + a.name, group: "zca_" + a.domain, label: a.name, desc: a.summary, status: a.mode === "manual" ? "manual" : "supported", reason: a.reason, fields, thread: "none", danger: !!a.danger, zca: true };
      });
      const zgroups = Object.keys(ZG).filter((k) => zitems.some((x) => x.group === "zca_" + k)).map((k) => ({ id: "zca_" + k, label: "zca · " + ZG[k] }));
      const allItems = items.concat(zitems);
      const byAction = new Map();
      for (const s of allItems) {
        s._kc = svcVerifyInfo(s, kcMap, kcMetaMap);
        s._pg = svcPurposeGroup(s);
        if (s.action) byAction.set(s.action, s);
        if (s.addon && !byAction.has(s.addon)) byAction.set(s.addon, s);
      }
      S.catalog = { groups: (d.groups || []).concat(zgroups), kc: kcMap, kcMeta: kcMetaMap, items: allItems, byAction };
      return S.catalog;
    } finally {
      if (_catalogPending === promise) _catalogPending = null;
    }
  })();
  _catalogPending = promise;
  return promise;
}

// B8: hop tinh trang dich vu / chan doan da che (GET /api/svc/status).
// Chi hien so dem, trang thai va nhan tai khoan; khong uid/so dien thoai.
let _svcStatusPending = null;
function ensureSvcStatus(force) {
  if (S.svcStatus && !force) return Promise.resolve(S.svcStatus);
  if (_svcStatusPending && !force) return _svcStatusPending;
  const promise = (async () => {
    try {
      const d = await api("/api/svc/status");
      if (d.error) return { error: d.error };
      S.svcStatus = d;
      return d;
    } catch (e) {
      return { error: String(e) };
    } finally {
      if (_svcStatusPending === promise) _svcStatusPending = null;
    }
  })();
  _svcStatusPending = promise;
  return promise;
}

function svcStatusBox(st) {
  if (!st) return h("section", { class: "svc-status", "aria-label": "Tình trạng dịch vụ" },
    h("p", { style: "color:var(--muted)" }, "Đang tải tình trạng dịch vụ…"));
  if (st.error) return h("section", { class: "svc-status", "aria-label": "Tình trạng dịch vụ" },
    h("p", { class: "notice bad" }, "Không tải được tình trạng dịch vụ: " + st.error));
  const hd = st.handler || {};
  const hh = hd.handler || {};
  const kc = st.kiem_chung || {};
  const order = ["wire", "zca", "native", "multistep", "legacy", "upload", "manual", "chua_trien_khai"];
  const handlerLine = "Handler: " + order.map((k) => k + " " + (hh[k] || 0)).join(" · ") + " (tổng " + (hd.total || 0) + ")";
  const kcLine = "Kiểm chứng: đã kiểm " + (kc.da_kiem_chung || 0) + " · nối sẵn " + (kc.noi_san || 0)
    + " · mới làm " + (kc.moi_lam || 0) + " · chưa kiểm " + (kc.chua_kiem_chung || 0)
    + " · có tác dụng – chưa kiểm " + (kc.co_tac_dung_chua_kiem || 0) + " · đang làm " + (kc.manual || 0)
    + " · không dùng được " + (kc.zalo_404_bo || 0) + " · lỗi " + (kc.loi || 0);
  const unv = Array.isArray(st.chua_kiem_chung) ? st.chua_kiem_chung : [];
  const accts = Array.isArray(st.tai_khoan) ? st.tai_khoan : [];
  const acctRows = accts.map((a) => h("div", { class: "svc-status-acct" },
    h("strong", {}, a.nhan || "Tài khoản"),
    a.mac_dinh ? h("span", { class: "pill" }, "mặc định") : null,
    h("span", {}, (a.da_dang_nhap ? "đã đăng nhập" : "chưa đăng nhập") + (a.may_chu ? " · " + a.may_chu : "")),
    h("span", {}, "đồng bộ: " + (a.dong_bo || "chưa biết") + (a.co_loi_dong_bo ? " · có lỗi" : ""))
  ));
  const exportTrace = async () => {
    try {
      const r = await api("/api/svc/status/trace");
      if (r && r.error) return toast("Không xuất được trace: " + r.error, 5000);
      const text = r.text || "";
      const url = URL.createObjectURL(new Blob([text], { type: "text/plain;charset=utf-8" }));
      const a = h("a", { href: url, download: "ralo-tinh-trang-dich-vu.txt" });
      document.body.append(a); a.click(); a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 10000);
      toast("Đã tải trace tình trạng dịch vụ");
    } catch (e) { toast("Không xuất được trace: " + e); }
  };
  return h("section", { class: "svc-status", "aria-label": "Tình trạng dịch vụ" },
    h("div", { class: "svc-status-head" },
      h("h2", {}, "Tình trạng dịch vụ"),
      h("div", { class: "svc-status-actions" },
        h("button", { class: "btn sm", type: "button", onclick: async () => { await ensureSvcStatus(true); renderServices(); } }, "Làm mới"),
        h("button", { class: "btn sm", type: "button", onclick: exportTrace }, "Xuất trace"))),
    h("p", { class: "svc-status-line" }, handlerLine),
    h("p", { class: "svc-status-line" }, kcLine),
    h("p", { class: "svc-status-line" }, "Trả unverified (zca hoặc multistep): " + (hd.unverified_count || 0) + " dịch vụ"),
    acctRows.length ? h("div", { class: "svc-status-accts" }, ...acctRows) : null,
    unv.length ? h("details", { class: "svc-status-unv" },
      h("summary", {}, "Danh sách chưa kiểm chứng (" + unv.length + ")"),
      h("ul", { class: "svc-status-unv-list" }, ...unv.map((a) => h("li", { class: "mono" }, a)))) : null,
    h("p", { class: "svc-status-note" }, "Trace xuất ra đã che uid, số điện thoại, cookie, khóa và nội dung riêng tư — chỉ có số đếm và trạng thái, dùng để báo lỗi.")
  );
}

function svcDisplayTitle(s) {
  const raw = (s && s.label && s.label !== s.addon) ? String(s.label) : String((s && s.addon) || "");
  return raw.replace(/\s*\((?:command|cmd)\s+[^)]+\)/gi, "").trim() || raw;
}
function svcOneLineDesc(s, kc) {
  const parts = [s.addon];
  if (s.desc && String(s.desc).trim()) parts.push(String(s.desc).trim());
  if (s.danger) parts.push("không hoàn tác");
  if (kc && kc.meta && kc.meta.ngay) parts.push("kiểm " + kc.meta.ngay);
  if (kc && kc.reason) parts.push(kc.reason);
  return parts.join(" · ");
}

const SVC_FIELD_VI = {
  thread_id: "ID hội thoại / nhóm",
  threadId: "ID hội thoại",
  group_id: "ID nhóm",
  groupId: "ID nhóm",
  grid: "ID nhóm",
  grId: "ID nhóm",
  user_id: "ID người dùng (UID)",
  userId: "ID người dùng (UID)",
  friend_id: "ID bạn bè (UID)",
  friendId: "ID bạn bè (UID)",
  fid: "ID bạn bè (UID)",
  fids: "Danh sách UID bạn bè",
  friendIds: "Danh sách UID bạn bè",
  uids: "Danh sách UID",
  member_id: "ID thành viên",
  memberId: "ID thành viên",
  profileId: "ID hồ sơ (UID)",
  conversationId: "ID hội thoại",
  msg_id: "ID tin nhắn (msgId)",
  msgId: "ID tin nhắn (msgId)",
  globalMsgId: "ID tin nhắn (globalMsgId)",
  cli_msg_id: "ID tin máy khách (cliMsgId)",
  cliMsgId: "ID tin máy khách",
  owner_id: "ID người gửi",
  phone: "Số điện thoại",
  phoneNumbers: "Danh sách số điện thoại",
  username: "Tên người dùng",
  alias: "Biệt danh mới",
  name: "Tên",
  title: "Tiêu đề",
  content: "Nội dung",
  text: "Nội dung văn bản",
  message: "Nội dung tin nhắn",
  question: "Câu hỏi bình chọn",
  options: "Các lựa chọn (cách nhau dấu phẩy hoặc JSON)",
  poll_id: "ID bình chọn",
  pollId: "ID bình chọn",
  option_ids: "ID lựa chọn",
  remind_time: "Thời gian nhắc (epoch ms)",
  duration: "Thời lượng tắt thông báo (giây, -1 = vô hạn)",
  ttl: "Thời gian tự xóa (ms, 0 = tắt)",
  pinned: "Ghim (true/false)",
  hidden: "Ẩn (true/false)",
  link: "Đường dẫn (URL)",
  keyword: "Từ khóa tìm kiếm",
  srcLang: "Ngôn ngữ nguồn (vd: en, vi)",
  desLang: "Ngôn ngữ đích (vd: vi, en)",
  params: "Tham số JSON (params)",
  file: "Tệp ảnh tải lên",
  photoId: "ID ảnh đại diện",
  pin: "Mã PIN (4 chữ số)",
  url: "Đường dẫn (URL http/https)",
  uid: "UID tài khoản",
  groupName: "Tên nhóm",
  field_name: "Tên trường multipart",
  width: "Chiều rộng ảnh (px)",
  height: "Chiều cao ảnh (px)",
  topic_id: "ID chủ đề / ghi chú",
  topicId: "ID chủ đề / tin ghim",
  only_me: "Chỉ xóa phía tôi (true/false)",
  icon: "Biểu tượng cảm xúc",
  type: "Loại hội thoại (user/group hoặc 0/1)",
  count: "Số lượng",
  page: "Trang",
  limit: "Giới hạn",
  offset: "Vị trí bắt đầu",
  status: "Trạng thái",
  dueDate: "Hạn hoàn thành (epoch ms)",
  is_block_feed: "Chặn xem nhật ký (true/false)",
  pin_act: "Ghim lên đầu (1/0)",
};
function svcFieldLabel(f) {
  const key = (f && f.key) || "";
  const raw = String((f && f.label) || "").trim();
  if (raw && !/^[A-Za-z0-9_]+\s*(\([^)]+\))?$/.test(raw)) return raw;
  return SVC_FIELD_VI[key] || raw || key;
}
function svcIsGroupFieldKey(key) {
  return key === "groupId" || key === "group_id" || key === "grid" || key === "grId";
}
function svcIsUserFieldKey(key) {
  return key === "user_id" || key === "userId" || key === "friend_id" || key === "friendId" || key === "fid" || key === "profileId" || key === "member_id" || key === "memberId" || key === "friendIds" || key === "fids" || key === "uids";
}
function svcFieldAutoValue(f, ctx, msg, action) {
  const key = (f && f.key) || "";
  const raw = msg ? msgRaw(msg) : {};
  const cid = ctx && ctx.id ? String(ctx.id) : "";
  const ctype = ctx && ctx.type === "group" ? "group" : "user";
  if (key === "thread_id" || key === "threadId" || key === "conversationId") return cid;
  if (svcIsGroupFieldKey(key)) return ctype === "group" ? cid : "";
  if (key === "type") {
    if (!cid || !SVC_THREAD_TYPE_NUM_ACTIONS.has(action)) return "";
    return ctype === "group" ? "1" : "0";
  }
  if (svcIsUserFieldKey(key)) {
    if (cid && ctype !== "group") return cid;
    if (key === "profileId" || key === "user_id" || key === "userId") return S.uid ? String(S.uid) : "";
    return "";
  }
  if (key === "msg_id" || key === "msgId" || key === "globalMsgId") return raw.msgId ? String(raw.msgId) : (msg && msg._id ? String(msg._id) : "");
  if (key === "cli_msg_id" || key === "cliMsgId" || key === "qmsg_cli_id") return raw.cliMsgId ? String(raw.cliMsgId) : "";
  if (key === "owner_id" || key === "qmsg_owner") return raw.uidFrom ? String(raw.uidFrom) : (msg && msg.sender_id ? String(msg.sender_id) : "");
  if ((key === "text" || key === "qmsg") && msg && msg.text && action === "translate_message") return String(msg.text);
  if (key === "srcLang" && action === "translate_message") return "en";
  if (key === "desLang" && action === "translate_message") return "vi";
  if (key === "params" && cid) {
    if (action === "get_group_members_info") return JSON.stringify({ friend_pversion_map: [S.uid ? String(S.uid) : cid] });
    if (action === "analyse_group") return JSON.stringify({ grid: cid });
    if (action === "get_extra_group_info") return JSON.stringify({ grids: [cid] });
    if (action === "get_related_friend_group") return JSON.stringify({ friend_ids: [cid] });
  }
  return "";
}
function svcFieldPlumbingHiddenInCompact(key, autoVal, ctx, action) {
  if (!autoVal) return false;
  if (key === "thread_id" || key === "threadId" || key === "conversationId" || key === "reqId") return true;
  if (key === "type" && SVC_THREAD_TYPE_NUM_ACTIONS.has(action)) return true;
  if (svcIsGroupFieldKey(key) && ctx && ctx.type === "group") return true;
  if ((key === "user_id" || key === "userId" || key === "friend_id" || key === "friendId" || key === "fid" || key === "profileId") && ctx && ctx.type !== "group") return true;
  if (key === "msg_id" || key === "msgId" || key === "globalMsgId" || key === "cli_msg_id" || key === "cliMsgId" || key === "owner_id") return true;
  return false;
}
function svcConfirmMessage(s, ctx) {
  const action = s && s.action;
  const ctxName = ctx && (ctx.name || (ctx.id ? displayName(ctx) : ""));
  if (action === "change_account_avatar") return "Thay đổi ảnh đại diện tài khoản Ralo của bạn? Mọi người sẽ thấy ảnh mới.";
  if (action === "change_group_avatar") return "Đổi ảnh đại diện nhóm" + (ctxName ? " “" + ctxName + "”" : "") + "? Mọi thành viên trong nhóm sẽ thấy ảnh mới.";
  if (action === "delete_avatar") return "Xóa vĩnh viễn ảnh đại diện đã chọn khỏi kho ảnh của bạn? Không hoàn tác được.";
  if (action === "reuse_avatar") return "Đặt lại ảnh đại diện tài khoản bằng ảnh cũ đã chọn?";
  if (action === "update_hidden_convers_pin") return "Đặt hoặc thay đổi mã PIN bảo vệ hội thoại ẩn? Bạn sẽ cần mã PIN mới để mở các hội thoại đã ẩn.";
  if (action === "reset_hidden_convers_pin") return "Gỡ mã PIN bảo vệ hội thoại ẩn? Lớp khóa bảo vệ nội dung hội thoại ẩn sẽ bị xóa.";
  if (action === "register_trial_biz_account") return "Đăng ký dùng thử gói Zalo Business V2 cho tài khoản? Thao tác này thay đổi trạng thái gói dịch vụ của tài khoản.";
  if (action === "push_profile_verification_message") return "Gửi yêu cầu tin nhắn xác minh danh tính/hồ sơ thương mại (eKYC) từ Official Account tới tài khoản?";
  const title = svcDisplayTitle(s);
  const target = ctx && ctx.id ? (" trên " + (ctx.type === "group" ? "nhóm " : "") + (ctx.name || displayName(ctx))) : "";
  if (s.danger) return "Thao tác “" + title + "”" + target + " có tác dụng thay đổi dữ liệu và không hoàn tác được. Tiếp tục?";
  return "Thực hiện “" + title + "”" + target + "? Thao tác này sẽ gửi yêu cầu có tác dụng lên Zalo.";
}

const SVC_RESULT_LABELS = {
  displayName: "Tên hiển thị",
  zaloName: "Tên Zalo",
  userId: "ID người dùng",
  uid: "UID",
  phoneNumber: "Số điện thoại",
  username: "Tên người dùng",
  status: "Giới thiệu / Trạng thái",
  name: "Tên",
  grid: "ID nhóm",
  creatorId: "Trưởng nhóm",
  totalMember: "Tổng thành viên",
  link: "Liên kết",
  enabled: "Đang bật",
  ok: "Thành công",
  version: "Phiên bản",
  currentTime: "Thời gian máy chủ",
};
function formatSvcScalar(v) {
  if (v === null || v === undefined) return "—";
  if (typeof v === "boolean") return v ? "Có" : "Không";
  if (typeof v === "string" || typeof v === "number") return String(v);
  if (Array.isArray(v)) return v.length + " mục";
  if (typeof v === "object") return Object.keys(v).length + " trường";
  return String(v);
}
function renderSvcResult(resp) {
  const box = h("div", { class: "svc-res" });
  if (resp && resp.error) {
    box.append(h("p", { class: "notice bad", style: "margin:0" }, "Lỗi: " + resp.error));
    return box;
  }
  const data = resp && resp.data !== undefined ? resp.data : resp;
  const rawText = JSON.stringify(data === undefined ? null : data, null, 2);
  if (data === null || data === undefined || typeof data !== "object") {
    box.append(h("dl", { class: "svc-kv" }, h("dt", {}, "Kết quả"), h("dd", {}, formatSvcScalar(data))));
  } else if (Array.isArray(data)) {
    box.append(h("div", { style: "font-weight:500;font-size:.8125rem;margin-bottom:.375rem" }, "Danh sách (" + data.length + " mục)"));
    if (data.length) {
      box.append(h("ul", { class: "svc-res-list" }, data.slice(0, 15).map((item) => {
        if (item && typeof item === "object") {
          const summary = item.displayName || item.zaloName || item.name || item.title || item.question || item.id || item.userId || JSON.stringify(item);
          return h("li", {}, String(summary));
        }
        return h("li", {}, String(item));
      })));
    }
  } else {
    const entries = Object.entries(data);
    if (!entries.length) {
      box.append(h("p", { style: "margin:0;color:var(--muted);font-size:.8125rem" }, "Đã thực hiện thành công (không có dữ liệu trả về)."));
    } else {
      const dl = h("dl", { class: "svc-kv" });
      for (const [k, v] of entries.slice(0, 14)) {
        dl.append(h("dt", {}, SVC_RESULT_LABELS[k] || k), h("dd", {}, formatSvcScalar(v)));
      }
      box.append(dl);
    }
  }
  const pre = h("pre", { class: "out", hidden: true }, rawText);
  const rawBtn = h("button", {
    class: "svc-res-raw-btn",
    type: "button",
    onclick: () => {
      pre.hidden = !pre.hidden;
      rawBtn.textContent = pre.hidden ? "Xem dữ liệu gốc" : "Ẩn dữ liệu gốc";
    },
  }, "Xem dữ liệu gốc");
  box.append(rawBtn, pre);
  return box;
}

function openServicesForContext(row) {
  if (!row) return setTab("services");
  const type = row.type === "group" ? "group" : "user";
  S.svcContext = { type, id: String(row.id), name: displayName(row) };
  S.svcGroup = type === "group" ? "nhom" : "ban_be";
  S.svcQ = "";
  S.svcOpen = null;
  S.svcCollapsed[S.svcGroup] = false;
  setTab("services");
}

async function renderServices() {
  const box = $("svc-page");
  const reqId = ++_svcRenderReq;
  if (S.p2Screen) {
    box.replaceChildren(p2BackBtn(), h("div", { id: "p2-screen" }, h("p", { style: "color:var(--muted)" }, "Đang tải…")));
    await renderP2Screen(S.p2Screen, box.querySelector("#p2-screen"));
    return;
  }
  if (!S.catalog) box.replaceChildren(h("p", { style: "color:var(--muted)" }, "Đang tải danh mục…"));
  const cat = await ensureCatalog();
  if (reqId !== _svcRenderReq) return;
  const st = await ensureSvcStatus();
  if (reqId !== _svcRenderReq) return;
  if (cat.error) return box.replaceChildren(h("p", { class: "notice bad" }, "Lỗi: " + cat.error));
  const items = cat.items;
  if (cat.kc) for (const s of items) { s._kc = svcVerifyInfo(s, cat.kc, cat.kcMeta); s._pg = svcPurposeGroup(s); }

  let nDa = 0, nNoiSan = 0, nMoiLam = 0, nChua = 0, nMan = 0, nSide = 0, n404 = 0, nLoi = 0;
  for (const s of items) {
    const k = s._kc.key;
    if (k === "da_kiem_chung") nDa++;
    else if (k === "noi_san") nNoiSan++;
    else if (k === "moi_lam") nMoiLam++;
    else if (k === "manual") nMan++;
    else if (k === "co_tac_dung_chua_kiem") nSide++;
    else if (k === "zalo_404_bo") n404++;
    else if (k.startsWith("loi_")) nLoi++;
    else nChua++;
  }
  const activeTotal = items.length - n404;
  updateServiceCountLabels(S.svcShowDead ? items.length : activeTotal, items.length);

  const ctx = S.svcContext;
  const q = plain(S.svcQ);
  const groupLabels = new Map(SVC_PURPOSE_GROUPS.map((g) => [g.id, g.label]));

  const visiblePool = items.filter((s) => {
    if (!S.svcShowDead && s._kc.hiddenByDefault) return false;
    if (!S.svcAdvanced && (s._pg === "doanh_nghiep" || svcHasSideEffect(s))) return false;
    if (ctx) {
      if (ctx.type === "group" && s.thread === "user") return false;
      if (ctx.type === "user" && s.thread === "group") return false;
    }
    if (q) {
      const pgLbl = groupLabels.get(s._pg) || "";
      const hit = plain(s.addon).includes(q) || plain(s.action).includes(q) || plain(s.label).includes(q) || plain(s.desc).includes(q) || plain(pgLbl).includes(q);
      if (!hit) return false;
    }
    return true;
  });

  const activeGroupSet = new Set(visiblePool.map((s) => s._pg));
  if (S.svcGroup !== "all" && !activeGroupSet.has(S.svcGroup)) S.svcGroup = "all";
  const shown = visiblePool.filter((s) => S.svcGroup === "all" || s._pg === S.svcGroup);
  const subParts = [
    (S.svcShowDead ? items.length : activeTotal) + " dịch vụ",
    nDa + " đã kiểm chứng",
  ];
  if (nNoiSan) subParts.push(nNoiSan + " nối sẵn");
  if (nMoiLam) subParts.push(nMoiLam + " mới làm");
  subParts.push(
    nChua + " chưa kiểm",
    nMan + " đang làm",
    nSide + " có tác dụng – chưa kiểm",
  );
  if (nLoi) subParts.push(nLoi + " lỗi");
  if (!S.svcShowDead && n404) subParts.push("ẩn " + n404 + " không dùng được");
  const nAdvancedHidden = items.filter((s) => (S.svcShowDead || !s._kc.hiddenByDefault) && (s._pg === "doanh_nghiep" || svcHasSideEffect(s))).length;
  if (!S.svcAdvanced && nAdvancedHidden) subParts.push("ẩn " + nAdvancedHidden + " nâng cao");
  if (ctx) subParts.push("lọc: " + ctx.name);
  else if (S.cur) subParts.push("đang chọn: " + displayName(S.cur));
  $("svc-sub").textContent = subParts.join(" · ");

  const activeSearch = document.activeElement && document.activeElement.dataset && document.activeElement.dataset.svcq ? document.activeElement : null;
  const selStart = activeSearch && typeof activeSearch.selectionStart === "number" ? activeSearch.selectionStart : null;
  const selEnd = activeSearch && typeof activeSearch.selectionEnd === "number" ? activeSearch.selectionEnd : null;
  const chips = [{ id: "all", label: "Tất cả (" + visiblePool.length + ")" }].concat(
    SVC_PURPOSE_GROUPS.filter((g) => activeGroupSet.has(g.id)).map((g) => ({ id: g.id, label: g.label }))
  );

  const grouped = new Map();
  for (const g of SVC_PURPOSE_GROUPS) grouped.set(g.id, []);
  for (const s of shown) {
    const arr = grouped.get(s._pg) || grouped.get("khac");
    arr.push(s);
  }

  const groupNodes = [];
  for (const g of SVC_PURPOSE_GROUPS) {
    const arr = grouped.get(g.id) || [];
    if (!arr.length) continue;
    arr.sort((a, b) => (a._kc.rank - b._kc.rank) || svcDisplayTitle(a).localeCompare(svcDisplayTitle(b), "vi"));
    const gVerified = arr.filter((s) => s._kc.key === "da_kiem_chung").length;
    const collapsed = !!S.svcCollapsed[g.id] && !q;
    const bodyEl = h("div", { class: "svc-grp-body", hidden: collapsed }, ...arr.map(svcItem));
    const headBtn = h("button", {
      class: "svc-grp-head",
      type: "button",
      "aria-expanded": String(!collapsed),
      onclick: () => { S.svcCollapsed[g.id] = !S.svcCollapsed[g.id]; renderServices(); },
    },
      h("span", { class: "svc-grp-title" }, g.label),
      h("span", { class: "pill svc-grp-cnt" }, gVerified + " / " + arr.length + " đã kiểm chứng"),
      h("span", { class: "svc-grp-chev", "aria-hidden": "true" }, collapsed ? "▸" : "▾")
    );
    groupNodes.push(h("section", { class: "svc-grp" + (collapsed ? " collapsed" : ""), "data-svc-group": g.id }, headBtn, bodyEl));
  }

  const deadToggle = h("input", {
    type: "checkbox",
    id: "svc-show-dead",
    checked: !!S.svcShowDead,
    onchange: (e) => { S.svcShowDead = !!e.target.checked; renderServices(); },
  });
  deadToggle.checked = !!S.svcShowDead;

  const advToggle = h("input", {
    type: "checkbox",
    id: "svc-advanced",
    checked: !!S.svcAdvanced,
    onchange: (e) => { S.svcAdvanced = !!e.target.checked; renderServices(); },
  });
  advToggle.checked = !!S.svcAdvanced;

  const ctxBanner = ctx ? h("div", { class: "svc-ctx-banner" },
    h("span", {}, "Đang lọc cho " + (ctx.type === "group" ? "nhóm" : "người dùng") + ": ", h("strong", {}, ctx.name), " (", h("span", { class: "mono" }, ctx.id), ")"),
    h("button", { class: "btn sm", type: "button", onclick: () => { S.svcContext = null; S.svcGroup = "all"; renderServices(); } }, "Xem tất cả")
  ) : null;
  box.replaceChildren(
    ctxBanner,
    p2Hub(),
    svcStatusBox(st),
    h("div", { class: "svc-toolbar" },
      h("div", { class: "search", style: "flex:1;min-width:14rem" }, svg("search"), h("input", { type: "search", "data-svcq": "1", placeholder: "Tìm theo tên tiếng Việt hoặc khóa…", value: S.svcQ, "aria-label": "Tìm dịch vụ", oninput: (e) => { S.svcQ = e.target.value; renderServices(); } })),
      h("label", { class: "svc-switch", for: "svc-show-dead" }, deadToggle, h("span", {}, "Hiện cả dịch vụ chưa dùng được" + (n404 ? " (" + n404 + ")" : ""))),
      h("label", { class: "svc-switch", for: "svc-advanced" }, advToggle, h("span", {}, "Nâng cao" + (!S.svcAdvanced && nAdvancedHidden ? " (" + nAdvancedHidden + " ẩn)" : "")))
    ),
    h("div", { class: "chips", style: "margin-bottom:.75rem;max-width:48.75rem" }, chips.map((g) => h("button", { class: "chip", type: "button", "aria-pressed": String(S.svcGroup === g.id), onclick: () => { S.svcGroup = g.id; renderServices(); } }, g.label))),
    ...(groupNodes.length ? groupNodes : [h("p", { style: "color:var(--muted)" }, "Không có dịch vụ phù hợp.")])
  );
  if (activeSearch) {
    const i = box.querySelector("[data-svcq]");
    if (i) {
      i.focus();
      const pos = selStart !== null ? selStart : i.value.length;
      if (typeof i.setSelectionRange === "function") i.setSelectionRange(pos, selEnd !== null ? selEnd : pos);
    }
  }
}
const STATUS_HINT = { chat: "Dùng ngay trong khung chat (nhắn tin, đính kèm, ghi âm).", view: "Xem ở tab Danh bạ.", zalobot: "Chỉ có ở máy chủ zalobot (webhook, proxy, đa tài khoản): xem mục Cài đặt, hoặc tích hợp Home Assistant mô phỏng." };
function svcItem(s) {
  const open = S.svcOpen === s._key;
  const kc = s._kc || svcVerifyInfo(s, {});
  const pill = h("span", { class: "pill" + (kc.cls ? " " + kc.cls : ""), "data-kc": kc.key }, kc.label);
  const el = h("div", { class: "svc" + (kc.dimmed ? " svc-dim" : ""), "data-svc-action": s.action || s.addon },
    h("button", { type: "button", "aria-expanded": String(open), onclick: () => { S.svcOpen = open ? null : s._key; renderServices(); } },
      h("span", { class: "svc-name" }, svcDisplayTitle(s), h("div", { class: "svc-sub svc-desc" }, svcOneLineDesc(s, kc))),
      pill));
  if (open) el.append(svcBody(s));
  return el;
}
function svcBody(s, opts) {
  const body = h("div", { class: "svc-body" });
  const kc = s._kc || svcVerifyInfo(s, {});
  if (kc.key === "zalo_404_bo") {
    body.append(h("p", { class: "svc-reason" }, kc.reason || "API không còn tồn tại (Zalo 404)."));
    return body;
  }
  if (kc.key === "manual") {
    if (SVC_SECURITY_BLOCKED.has(s.action)) {
      body.append(h("p", { class: "notice bad", style: "margin:.5rem 0 0" }, "Bị khóa để bảo mật — " + (s.reason || "Không xuất cookie/khóa phiên qua gateway để tránh lộ phiên.")));
      return body;
    }
    body.append(h("p", { style: "color:var(--muted);margin:.5rem 0 0" }, "Đang làm — " + (STATUS_HINT[s.status] || kc.reason || s.reason || "Đang được triển khai.")));
    return body;
  }
  const compact = !!(opts && opts.compact);
  const idPrefix = (opts && opts.idPrefix) || (compact ? "csvc-" : "svc-");
  const ctx = (opts && opts.ctx) || S.svcContext || S.cur || null;
  const msg = (opts && opts.msg) || null;
  const need = s.thread && s.thread !== "none";
  if (need || (ctx && ctx.id)) {
    body.append(h("p", { class: "notice", style: "margin:.5rem 0" },
      ctx ? ("Áp dụng cho: " + (ctx.name || displayName(ctx)) + (ctx.type === "group" ? " (nhóm)" : "")) : "Cần chọn hội thoại: mở một cuộc trò chuyện trước rồi quay lại đây."));
  }
  if (kc.key.startsWith("loi_")) {
    body.append(h("p", { class: "svc-reason" }, kc.reason || ("Lỗi kiểm thử: " + kc.label)));
  }
  const isImageUpload = SVC_IMAGE_UPLOAD_ACTIONS.has(s.action);
  const inputs = {};
  const hiddenValues = {};
  for (const f of s.fields || []) {
    const autoVal = svcFieldAutoValue(f, ctx, msg, s.action);
    if (compact && svcFieldPlumbingHiddenInCompact(f.key, autoVal, ctx, s.action)) {
      hiddenValues[f.key] = autoVal;
      continue;
    }
    const isFile = f.key === "file";
    const isSecret = !isFile && (f.key === "pin" || !!f.secret);
    const inputProps = {
      type: isFile ? "file" : (isSecret ? "password" : "text"),
      id: idPrefix + s.action + "-" + f.key,
      autocomplete: isSecret ? "new-password" : "off",
      accept: (isFile && isImageUpload) ? "image/jpeg,image/png,image/webp" : null,
      placeholder: autoVal ? ("Mặc định: " + autoVal) : "",
    };
    if (f.key === "pin") {
      inputProps.inputmode = "numeric";
      inputProps.maxlength = "4";
    }
    const input = h("input", inputProps);
    if (!isFile && autoVal) input.value = autoVal;
    inputs[f.key] = input;
    const hints = [];
    if (!isFile) {
      if (S.uid && (svcIsUserFieldKey(f.key) || f.key === "thread_id" || f.key === "threadId")) {
        hints.push(h("button", { class: "svc-hint-chip", type: "button", onclick: () => { input.value = String(S.uid); } }, "UID của mình"));
      }
      if (ctx && ctx.id && (svcIsGroupFieldKey(f.key) || svcIsUserFieldKey(f.key) || f.key === "thread_id" || f.key === "threadId" || f.key === "conversationId")) {
        hints.push(h("button", { class: "svc-hint-chip", type: "button", onclick: () => { input.value = String(ctx.id); } }, ctx.type === "group" ? "Nhóm đang mở" : "Người đang xem"));
      }
    }
    const fieldLabel = (isFile && !isImageUpload && svcFieldLabel(f) === SVC_FIELD_VI.file) ? "Tệp tải lên" : svcFieldLabel(f);
    body.append(h("div", { class: "field", style: "margin-top:.5rem" },
      h("label", { for: input.id }, fieldLabel + (f.required ? " *" : "")),
      isSecret ? secretInput(input) : input,
      hints.length ? h("div", { class: "svc-hints" }, ...hints) : null));
  }
  const resSlot = h("div", { hidden: true });
  const sideEffect = svcHasSideEffect(s);
  const btn = h("button", {
    class: "btn " + (sideEffect ? "warn-btn" : "primary"),
    type: "button",
    style: "margin-top:.5rem",
    onclick: async () => {
      if (need && !ctx) return toast("Hãy mở một cuộc trò chuyện trước.");
      const fileEl = inputs.file && inputs.file.type === "file" ? inputs.file : null;
      if (fileEl && !fileEl.files.length) return toast(isImageUpload ? "Hãy chọn tệp ảnh trước." : "Hãy chọn tệp cần tải lên trước.");
      if (sideEffect && !(await uiConfirm(svcConfirmMessage(s, ctx)))) return;
      const payload = need ? { thread_id: String(ctx.id), type: ctx.type === "group" ? "group" : "user" } : {};
      if (s.danger) payload.confirm = true;
      for (const [k, v] of Object.entries(hiddenValues)) {
        if (v !== "") payload[k] = v;
      }
      for (const [k, el] of Object.entries(inputs)) {
        if (el.type !== "file" && el.value.trim() !== "") payload[k] = el.value.trim();
      }
      btn.disabled = true;
      try {
        let r;
        if (fileEl) {
          const form = new FormData();
          for (const [k, v] of Object.entries(payload)) form.append(k, String(v));
          form.append("file", fileEl.files[0], fileEl.files[0].name);
          r = await apiForm("/api/svc/" + s.action, form);
        } else {
          r = await api("/api/svc/" + s.action, "POST", payload);
        }
        resSlot.hidden = false;
        resSlot.replaceChildren(renderSvcResult(r));
      } catch (e) {
        resSlot.hidden = false;
        resSlot.replaceChildren(renderSvcResult({ error: (e && e.message) || String(e) }));
      } finally {
        for (const el of Object.values(inputs)) {
          if (el && (el.dataset.secret === "true" || el.type === "password" || el.type === "file")) el.value = "";
        }
        btn.disabled = false;
      }
    },
  }, sideEffect ? "Chạy (có tác dụng)" : "Chạy");
  body.append(btn, resSlot);
  return body;
}

// ---- Dịch vụ ngay trong khung chat (ưu tiên ngữ cảnh hội thoại & từng tin nhắn) ----
const CHAT_GROUP_ACTIONS = [
  "get_group_info", "get_group_members_info", "get_group_link", "enable_group_link", "disable_group_link",
  "create_poll", "get_poll_detail", "vote_poll", "lock_poll", "create_note_group", "edit_note_group",
  "get_list_board", "get_list_pin_topics", "create_reminder", "get_list_reminder", "change_group_name",
  "add_user_to_group", "remove_user_from_group", "get_pending_group_members", "get_group_blocked_members",
  "send_bank_card", "update_auto_delete_chat", "set_mute", "set_pinned_conversation",
];
const CHAT_USER_ACTIONS = [
  "get_user_info", "last_online", "get_mini_profile", "get_full_avatar", "get_q_r", "get_list_bank_account",
  "send_bank_card", "change_friend_alias", "remove_friend_alias", "block_user", "unblock_user", "block_view_feed",
  "get_friend_board_list", "get_related_friend_group", "get_biz_account", "create_reminder", "get_list_reminder",
  "fetch_important", "update_auto_delete_chat", "set_mute", "set_pinned_conversation",
];
const CHAT_MSG_ACTIONS = [
  "translate_message", "pin_board_topic", "pin_friend_message", "quote_message", "forward_message",
  "add_reaction", "undo_message", "delete_message", "mark_seen", "parse_link",
];
const CHAT_SLASH_SERVICES = [
  { keyword: "thenganhang", action: "send_bank_card", label: "Gửi thẻ ngân hàng", thread: "both" },
  { keyword: "danhthiep", action: "get_q_r", label: "Danh thiếp / Mã QR", thread: "both" },
  { keyword: "binhchon", action: "create_poll", label: "Tạo bình chọn", thread: "group" },
  { keyword: "nhachen", action: "create_reminder", label: "Tạo nhắc hẹn", thread: "both" },
  { keyword: "ghichu", action: "create_note_group", label: "Tạo ghi chú nhóm", thread: "group" },
  { keyword: "viec", action: "create_todo", label: "Tạo việc cần làm", thread: "both" },
];
function matchedSlashServices(rawQuery) {
  if (!S.cur) return [];
  const q = plain((rawQuery || "").replace(/^\/+/, "").trim());
  const isGroup = S.cur.type === "group";
  return CHAT_SLASH_SERVICES.filter((item) => {
    if (item.thread === "group" && !isGroup) return false;
    if (item.thread === "user" && isGroup) return false;
    if (SVC_KNOWN_DEAD_404.has(item.action)) return false;
    const catSvc = S.catalog && S.catalog.byAction && S.catalog.byAction.get(item.action);
    if (catSvc && !isChatSvcAvailable(catSvc)) return false;
    return !q || plain(item.keyword).includes(q) || plain(item.label).includes(q) || plain(item.action).includes(q);
  });
}
function findCloudRow() {
  const f = S.friends.find((r) => isCloudRow(r));
  if (f) return { thread_id: String(f.id), thread_type: "user", name: displayName(f), is_cloud: true };
  const c = Object.values(S.conv).find((x) => isCloudRow(x));
  if (c) return { thread_id: String(c.thread_id), thread_type: c.thread_type || "user", name: convName(c), is_cloud: true };
  if (S.send2meId) return { thread_id: String(S.send2meId), thread_type: "user", name: "Cloud của tôi", is_cloud: true };
  return null;
}
async function saveMsgToCloud(m) {
  const cloud = findCloudRow();
  if (!cloud) return toast("Chưa tìm thấy hội thoại Cloud của tôi.");
  if (!(await uiConfirm("Lưu tin nhắn này vào Cloud của tôi?"))) return;
  await doForward([m], cloud, { remove() {} });
}
function chatSvcItemsFor(mode, cur, msg) {
  if (!S.catalog || !S.catalog.byAction) return [];
  const isGroup = !!(cur && cur.type === "group");
  const keys = mode === "message"
    ? CHAT_MSG_ACTIONS.filter((a) => (a !== "pin_board_topic" || isGroup) && (a !== "pin_friend_message" || !isGroup))
    : (isGroup ? CHAT_GROUP_ACTIONS : CHAT_USER_ACTIONS);
  const seen = new Set();
  const out = [];
  for (const k of keys) {
    if (seen.has(k)) continue;
    seen.add(k);
    const s = S.catalog.byAction.get(k);
    if (s && isChatSvcAvailable(s)) out.push(s);
  }
  return out;
}
function closeChatSvcPanel() {
  _chatSvcReq++;
  S.chatSvcOpen = false;
  S.chatSvcAction = null;
  S.chatSvcMsg = null;
  const el = $("chat-svc-panel");
  if (el) el.hidden = true;
}
async function openChatSvcPanel(opts) {
  if (!S.cur) return toast("Hãy mở một cuộc trò chuyện trước.");
  const reqId = ++_chatSvcReq;
  const targetCur = S.cur;
  S.chatSvcOpen = true;
  S.chatSvcMode = (opts && opts.mode) || (opts && opts.msg ? "message" : "thread");
  S.chatSvcAction = (opts && opts.action) || null;
  S.chatSvcMsg = (opts && opts.msg) || null;
  if (!opts || opts.q === undefined) S.chatSvcQ = "";
  const cat = await ensureCatalog();
  if (reqId !== _chatSvcReq || !S.chatSvcOpen || S.cur !== targetCur) {
    if (reqId === _chatSvcReq && S.cur !== targetCur) closeChatSvcPanel();
    return;
  }
  if (cat.error) {
    closeChatSvcPanel();
    return toast("Không tải được danh mục dịch vụ: " + cat.error);
  }
  renderChatSvcPanel();
}
function toggleChatSvcPanel() {
  if (S.chatSvcOpen) closeChatSvcPanel();
  else openChatSvcPanel({ mode: "thread" });
}
function renderChatSvcPanel() {
  let panel = $("chat-svc-panel");
  if (!panel) {
    panel = h("div", { id: "chat-svc-panel", class: "chat-svc-panel", role: "dialog", "aria-label": "Dịch vụ cho hội thoại này", hidden: true });
    const host = $("pane-chat") || document.body;
    host.append(panel);
  }
  if (!S.chatSvcOpen || !S.cur) { panel.hidden = true; return; }
  const isMsg = S.chatSvcMode === "message" && S.chatSvcMsg;
  const items = chatSvcItemsFor(S.chatSvcMode, S.cur, S.chatSvcMsg);
  const selected = S.chatSvcAction ? items.find((x) => x.action === S.chatSvcAction) : null;
  const titleText = selected
    ? svcDisplayTitle(selected)
    : (isMsg ? "Dịch vụ cho tin nhắn" : (S.cur.type === "group" ? "Dịch vụ nhóm · " + displayName(S.cur) : "Dịch vụ người dùng · " + displayName(S.cur)));

  const head = h("div", { class: "chat-svc-head" },
    selected ? h("button", { class: "btn sm", type: "button", onclick: () => { S.chatSvcAction = null; renderChatSvcPanel(); } }, "←") : null,
    h("div", { class: "chat-svc-title" }, titleText),
    h("button", { class: "icon-btn", type: "button", "aria-label": "Đóng", onclick: closeChatSvcPanel }, svg("x"))
  );

  const ae = document.activeElement;
  const keepSearch = !!(ae && ae.classList && ae.classList.contains("chat-svc-search") && panel.contains(ae));
  const selStart = keepSearch && typeof ae.selectionStart === "number" ? ae.selectionStart : null;
  const selEnd = keepSearch && typeof ae.selectionEnd === "number" ? ae.selectionEnd : null;

  let middle;
  let searchIn = null;
  if (selected) {
    middle = h("div", { class: "chat-svc-form" }, svcBody(selected, { compact: true, idPrefix: "cpanel-", ctx: S.cur, msg: S.chatSvcMsg }));
  } else {
    const q = plain(S.chatSvcQ);
    const filtered = items.filter((s) => !q || plain(s.label).includes(q) || plain(s.addon).includes(q));
    searchIn = h("input", {
      type: "search",
      class: "chat-svc-search",
      placeholder: "Tìm nhanh dịch vụ…",
      value: S.chatSvcQ,
      "aria-label": "Tìm dịch vụ trong hội thoại",
      oninput: (e) => { S.chatSvcQ = e.target.value; renderChatSvcPanel(); },
    });
    const listEl = h("div", { class: "chat-svc-list" },
      ...(filtered.length ? filtered.map((s) => h("button", {
        type: "button",
        class: "chat-svc-row",
        "data-chat-svc": s.action,
        onclick: () => { S.chatSvcAction = s.action; renderChatSvcPanel(); },
      },
        h("span", { style: "flex:1;min-width:0" },
          h("div", { style: "font-weight:500" }, svcDisplayTitle(s)),
          h("div", { class: "svc-sub" }, s.addon)),
        h("span", { class: "pill" + (s._kc.cls ? " " + s._kc.cls : ""), "data-kc": s._kc.key }, s._kc.label)
      )) : [h("p", { style: "color:var(--muted);margin:.5rem" }, "Không có dịch vụ phù hợp.")])
    );
    middle = h("div", { style: "display:flex;flex-direction:column;min-height:0;flex:1" }, searchIn, listEl);
  }

  const foot = h("div", { class: "chat-svc-foot" },
    h("span", { style: "font-size:.75rem;color:var(--muted)" }, items.length + " dịch vụ khả dụng"),
    h("button", { class: "link", type: "button", onclick: () => { const cur = S.cur; closeChatSvcPanel(); openServicesForContext(cur); } }, "Dịch vụ khác…")
  );
  panel.replaceChildren(head, middle, foot);
  panel.hidden = false;
  if (keepSearch && searchIn) {
    searchIn.focus();
    const pos = selStart !== null ? selStart : searchIn.value.length;
    if (typeof searchIn.setSelectionRange === "function") searchIn.setSelectionRange(pos, selEnd !== null ? selEnd : pos);
  }
}
function closeComposerSvcForm() {
  _composerSvcReq++;
  S.composerSvcAction = null;
  const el = $("composer-svc-form");
  if (el) { el.hidden = true; el.replaceChildren(); }
}
async function openComposerSvcForm(action) {
  if (!S.cur) return toast("Hãy mở một cuộc trò chuyện trước.");
  const reqId = ++_composerSvcReq;
  const targetCur = S.cur;
  S.composerSvcAction = action;
  const cat = await ensureCatalog();
  if (reqId !== _composerSvcReq || S.composerSvcAction !== action || !S.cur || S.cur !== targetCur) {
    if (reqId === _composerSvcReq && S.cur !== targetCur) closeComposerSvcForm();
    return;
  }
  if (cat.error) {
    closeComposerSvcForm();
    return toast("Không tải được dịch vụ: " + cat.error);
  }
  const s = cat.byAction && cat.byAction.get(action);
  if (!s || !isChatSvcAvailable(s)) {
    closeComposerSvcForm();
    return toast("Dịch vụ này hiện không khả dụng trong khung chat.");
  }
  let box = $("composer-svc-form");
  if (!box) {
    box = h("div", { id: "composer-svc-form", class: "composer-svc-form", hidden: true });
    const comp = $("composer");
    if (comp) comp.insertBefore(box, comp.firstChild);
    else document.body.append(box);
  }
  box.replaceChildren(
    h("div", { style: "display:flex;align-items:center;justify-content:space-between;gap:.5rem;margin-bottom:.375rem" },
      h("strong", {}, svcDisplayTitle(s)),
      h("button", { class: "icon-btn", type: "button", "aria-label": "Đóng", onclick: closeComposerSvcForm }, svg("x"))
    ),
    svcBody(s, { compact: true, idPrefix: "ccomp-", ctx: S.cur })
  );
  box.hidden = false;
}

// ---- cài đặt: mỗi mục một trang riêng (bấm mục nào chỉ hiện mục đó) ------------------------------------------------------------
const section = (id, title, ...kids) => h("div", { class: "card", id }, h("h3", {}, title), ...kids);
// Cài đặt kiểu Ralo PC: menu bên trái chia nhóm, bấm mục nào hiện ĐÚNG trang mục đó. Điện thoại: «Cài đặt» là danh sách mục, bấm vào mở trang, nút quay lại về danh sách.
const SET_GROUPS = [
  ["Tài khoản và bảo mật", [["accounts", "Tài khoản Ralo (nhiều tài khoản)", "user"], ["account", "Tài khoản", "user"], ["security", "Bảo mật", "cog"], ["privacy", "Quyền riêng tư", "eye"]]],
  ["Liên hệ", [["contacts", "Chặn, biệt danh, gợi ý", "user"]]],
  ["Tin nhắn", [["history", "Đồng bộ tin nhắn", "refresh"], ["data", "Dữ liệu và tự xóa", "db"]]],
  ["Cuộc gọi", [["calls", "Cuộc gọi và thiết bị", "phone"]]],
  ["Giao diện", [["ui", "Giao diện", "grid"], ["shortcuts", "Phím tắt", "keyboard"]]],
  ["Kết nối", [["ai", "AI & API Keys", "sparkles"], ["webhook", "Webhook", "share"], ["proxy", "Proxy", "globe"]]],
  ["Hỗ trợ", [["diag", "Chẩn đoán", "help"]]]];
const SET_SECS = SET_GROUPS.flatMap(([, items]) => items.map(([id, label]) => [id, label]));
const setGroupItemLabel = (id, label) => (isMacDesktop() && id === "calls" ? "Thiết bị gọi" : label);
function openSettings(sec) { S.setSec = sec || S.setSec || "account"; S.setOpen = !!sec; setTab("settings"); }      // có chỉ định mục = mở thẳng trang mục đó; không = (điện thoại) hiện danh sách mục
const PW_ERRORS = { sai_mat_khau_cu: "Mật khẩu hiện tại không đúng.", mat_khau_qua_ngan: "Mật khẩu mới phải từ 8 ký tự.", mat_khau_qua_dai: "Mật khẩu mới quá dài (tối đa 256 ký tự).", mat_khau_trung: "Mật khẩu mới phải khác mật khẩu cũ.", managed_by_env: "Mật khẩu đang đặt bằng biến môi trường ZALO_PC_APP_PASSWORD_HASH của container: đổi ở cấu hình container, không đổi được ở đây.", qua_nhieu_lan_sai: "Sai quá nhiều lần, thử lại sau 15 phút." };
const pillOf = (t, c) => h("span", { class: "pill " + (c || "") }, t);
const runPill = (v) => {
  if (v === "running") return pillOf("đang chạy", "ok");
  if (v === "kicked_out") return pillOf("bị đá khỏi phiên", "bad");
  if (v === "auth_failed") return pillOf("hết hạn / từ chối", "bad");
  if (v === "backoff" || v === "refresh_failed") return pillOf("đang nối lại", "warn");
  if (v === "no_endpoints") return pillOf("chưa có kênh", "warn");
  if (v === "stopped" || v === "logged_out") return pillOf("đã dừng", "warn");
  return pillOf(v || "?", "warn");
};
const wsPill = (ws) => {
  if (!ws || !ws.state || ws.state === "off") return pillOf("tắt", "warn");
  if (ws.kicked) return pillOf("bị đá (3003)", "bad");
  if (ws.active || ws.state === "connected") return pillOf("đang nối", "ok");
  if (ws.state === "backoff") return pillOf("đang nối lại", "warn");
  if (ws.state === "standdown") return pillOf("nhường kết nối khác", "warn");
  if (ws.state === "disabled") return pillOf("đã tắt", "bad");
  return pillOf(ws.state, "warn");
};
function sessionEndText(st) {
  if (!st) return "";
  const end = st.health && st.health.last_session_end;
  const detail = end && end.detail;
  const ws = st.ws || {};
  if (detail === "remote_revoked" || st.sync === "kicked_out" || st.ctrl === "kicked_out" || ws.kicked) {
    return "Phiên Ralo đã bị đá hoặc đăng nhập ở nơi khác (remote_revoked). App đã dừng tự nối lại để tránh đá nhau — hãy kiểm tra rồi quét lại mã QR thủ công.";
  }
  if (detail === "session_rejected" || st.sync === "auth_failed" || st.ctrl === "auth_failed") {
    return "Phiên Ralo đã hết hạn hoặc bị Ralo từ chối (session_rejected). App đã dừng tự nối lại — hãy quét lại mã QR.";
  }
  if (detail === "local_logout") return "Bạn đã đăng xuất phiên Ralo trước đó.";
  return "";
}
async function renderSettings(focusId) {
  const box = $("set-page"), phone = root.dataset.bp === "phone";
  if (focusId && String(focusId).startsWith("set-")) { S.setSec = String(focusId).slice(4); S.setOpen = true; }
  if (!SET_SECS.some(([id]) => id === S.setSec)) S.setSec = "account";
  const sec = S.setSec, open = !phone || !!S.setOpen;          // điện thoại: mở trang thì ẩn danh sách, chưa mở thì chỉ có danh sách
  const item = ([id, label, icon]) => h("button", { class: "setitem", type: "button", "data-sec": id, "aria-current": !phone && sec === id ? "page" : null,
    onclick: () => { S.setSec = id; S.setOpen = true; renderSettings(); } }, svg(icon), h("span", {}, setGroupItemLabel(id, label)), svg("chev"));
  const menu = h("nav", { class: "setmenu", "aria-label": "Mục cài đặt" },
    // Điện thoại: #me-btn bị ẩn (thanh tab dưới không đủ chỗ) ⇒ dòng đầu danh sách Cài đặt mở CÙNG menu ảnh đại diện (avatarMenu).
    phone ? h("div", { class: "setgrp" }, h("button", { class: "setitem set-me", id: "set-me", type: "button", "aria-haspopup": "menu", "data-pop": "1", onclick: (e) => avatarMenu(e.currentTarget) }, avatar(S.me), h("span", {}, (S.me && S.me.name || "Tôi") + " · Tài khoản đang dùng"), svg("chev"))) : null,
    SET_GROUPS.map(([title, items]) => h("div", { class: "setgrp" }, h("div", { class: "setgrp-t" }, title), items.map(item))),
    h("div", { class: "setgrp" }, h("div", { class: "setgrp-t" }, "Tiện ích"),
      h("button", { class: "setitem", type: "button", onclick: () => setTab("services") }, svg("grid"), h("span", {}, "Dịch vụ"), svg("chev")),
      h("button", { class: "setitem", type: "button", onclick: () => setTab("cloud") }, svg("cloud_folder"), h("span", {}, "Cloud của tôi"), svg("chev"))),
    h("div", { class: "setgrp" }, h("div", { class: "setgrp-t" }, "Khác"),
      h("button", { class: "setitem", type: "button", onclick: () => toast("Hiện chỉ có Tiếng Việt.") }, svg("globe"), h("span", {}, "Ngôn ngữ: Tiếng Việt"), svg("chev")),
      h("button", { class: "setitem", type: "button", onclick: () => window.open("https://github.com/TriTue2011/Raling/issues", "_blank", "noopener") }, svg("help"), h("span", {}, "Hỗ trợ"), svg("chev"))));
  const bodyBox = h("div", { class: "setbody" });
  const wrap = h("div", { class: "setwrap", "data-open": open ? "1" : "0" }, menu, bodyBox);
  box.replaceChildren(wrap);
  const label = setGroupItemLabel(sec, (SET_SECS.find(([id]) => id === sec) || [])[1] || "Cài đặt");
  document.querySelector("#pane-settings .head-name").textContent = phone && open ? label : "Cài đặt";
  if (!open) return;                                         // điện thoại, chưa chọn mục: chỉ danh sách
  const build = { accounts: setAccounts, account: setAccount, contacts: setContacts, privacy: setPrivacy, history: setHistory, data: setData, calls: setCalls, ui: setUi, shortcuts: setShortcuts, ai: setAi, webhook: setWebhook, proxy: setProxy, security: setSecurity, diag: setDiag }[sec];
  let body; try { body = await build(); } catch (e) { body = h("p", { class: "notice bad" }, "Không tải được mục này: " + (e && e.message || e)); }
  if (box.firstChild === wrap && S.setSec === sec) bodyBox.append(body);        // người dùng đã bấm mục khác trong lúc chờ thì bỏ kết quả cũ
}
// Liên hệ (CHỈ ĐỌC): hồ sơ của mình, danh sách chặn, biệt danh, gợi ý kết bạn — các dịch vụ get_my_profile / get_block_list / get_alias_list / get_friend_recommends (đo thật 18/11/2026).
const nameOfUser = (u) => (u && (u.displayName || u.zaloName || u.name || u.username)) || "";
// Hội thoại ghim: máy chủ Ralo giữ danh sách «u<id>» / «g<id>» (cùng nhiều thiết bị). Ghim lên đầu danh sách, có biểu tượng.
S.pins = new Set();
const pinKeys = (d) => new Set(((Array.isArray(d) ? d : d && d.conversations) || []).map(String).filter((x) => /^[ug]\d/.test(x)).map((x) => (x[0] === "g" ? "group|" : "user|") + x.slice(1)));
let pinsAt = 0;
async function loadPins(force) { if (!force && Date.now() - pinsAt < 30000) return S.pins; pinsAt = Date.now(); try { S.pins = pinKeys(await svcRead("get_pin_conversations")); } catch (e) { /* chưa đăng nhập / máy chủ cũ: không ghim */ } return S.pins; }
let mutesAt = 0;
let mutesInflight = null;
function muteKeyOf(typeOrRow, id) {
  if (typeOrRow && typeof typeOrRow === "object") {
    const tt = rowTypeOf(typeOrRow) === "group" ? "group" : "user";
    const tid = rowIdOf(typeOrRow);
    return tid ? (tt + "|" + tid) : "";
  }
  const tid = String(id || "");
  if (!tid) return "";
  return (typeOrRow === "group" ? "group" : "user") + "|" + tid;
}
function muteExpiryMs(e, fetchedAtMs) {
  if (!e || typeof e !== "object") return 0;
  const dur = Number(e.duration);
  if (dur === -1) return Infinity;
  if (!Number.isFinite(dur) || dur <= 0) return 0;
  const nowMs = Number.isFinite(fetchedAtMs) ? fetchedAtMs : Date.now();
  const durMs = dur >= 1e7 ? dur : dur * 1000;
  const hasSt = e.startTime !== undefined && e.startTime !== null && e.startTime !== "" && Number.isFinite(Number(e.startTime)) && Number(e.startTime) > 0;
  const hasCt = e.currentTime !== undefined && e.currentTime !== null && e.currentTime !== "" && Number.isFinite(Number(e.currentTime)) && Number(e.currentTime) > 0;
  const st = hasSt ? Number(e.startTime) : 0;
  const ct = hasCt ? Number(e.currentTime) : 0;
  if (hasSt && hasCt) {
    const stMs = st > 1e12 ? st : st * 1000;
    const ctMs = ct > 1e12 ? ct : ct * 1000;
    const remMs = stMs + durMs - ctMs;
    return remMs > 0 ? nowMs + remMs : 0;
  }
  if (hasSt) {
    const stMs = st > 1e12 ? st : st * 1000;
    return stMs + durMs;
  }
  return nowMs + durMs;
}
function muteSig(nowMs) {
  const t = Number.isFinite(nowMs) ? nowMs : Date.now();
  const keys = [];
  for (const [k, untilMs] of (S.mutes instanceof Map ? S.mutes.entries() : [])) {
    if (untilMs === Infinity || untilMs > t) keys.push(k + "=" + (untilMs === Infinity ? "inf" : Math.floor(untilMs / 1000)));
  }
  keys.sort();
  return keys.join(",");
}
function applyMuteData(d, fetchedAtMs) {
  const nowMs = Number.isFinite(fetchedAtMs) ? fetchedAtMs : Date.now();
  const next = new Map();
  if (d && typeof d === "object") {
    for (const [tt, list] of [["user", d.chatEntries], ["group", d.groupChatEntries]]) {
      for (const e of Array.isArray(list) ? list : []) {
        if (!e || e.id === undefined || e.id === null) continue;
        const untilMs = muteExpiryMs(e, nowMs);
        if (untilMs === Infinity || untilMs > nowMs) next.set(tt + "|" + String(e.id), untilMs);
      }
    }
  }
  S.mutes = next;
  mutesAt = nowMs;
  return S.mutes;
}
function isConvMuted(typeOrRow, idOrNow, maybeNow) {
  const isObj = typeOrRow && typeof typeOrRow === "object";
  const rawNow = isObj ? idOrNow : maybeNow;
  const nowMs = Number.isFinite(rawNow) ? rawNow : Date.now();
  const key = muteKeyOf(typeOrRow, isObj ? undefined : idOrNow);
  if (!key || !(S.mutes instanceof Map)) return false;
  const untilMs = S.mutes.get(key);
  if (untilMs === undefined) return false;
  if (untilMs === Infinity || untilMs > nowMs) return true;
  S.mutes.delete(key);
  return false;
}
function setLocalMute(typeOrRow, idOrDur, durOrNow, maybeNow) {
  const isObj = typeOrRow && typeof typeOrRow === "object";
  const key = muteKeyOf(typeOrRow, isObj ? undefined : idOrDur);
  const dur = Number(isObj ? idOrDur : durOrNow);
  const nowMs = Number(isObj ? durOrNow : maybeNow);
  const t = Number.isFinite(nowMs) ? nowMs : Date.now();
  if (!key) return S.mutes;
  if (!(S.mutes instanceof Map)) S.mutes = new Map();
  if (dur === -1) S.mutes.set(key, Infinity);
  else if (Number.isFinite(dur) && dur > 0) S.mutes.set(key, t + (dur >= 1e7 ? dur : dur * 1000));
  else S.mutes.delete(key);
  if (typeof renderBadges === "function") renderBadges();
  if (S.tab === "chats" && typeof renderList === "function") renderList();
  return S.mutes;
}
async function loadMutes(force) {
  if (!force && mutesInflight) return mutesInflight;
  const nowMs = Date.now();
  if (!force && mutesAt > 0 && nowMs - mutesAt < 30000) return S.mutes;
  const uid = S.uid;
  const p = (async () => {
    try {
      const prevSig = muteSig();
      const d = await svcRead("get_mute");
      if (S.uid === uid && d && typeof d === "object") {
        applyMuteData(d, Date.now());
        if (muteSig() !== prevSig) {
          if (typeof renderBadges === "function") renderBadges();
          if (S.tab === "chats" && typeof renderList === "function") renderList();
        }
      }
    } catch (e) { /* chưa đăng nhập / lỗi mạng: giữ bản đang có, không khóa TTL */ }
    finally {
      if (mutesInflight === p) mutesInflight = null;
    }
    return S.mutes;
  })();
  mutesInflight = p;
  return p;
}
function isMentionOfMe(msg, type) {
  if (!msg || typeof msg !== "object") return false;
  const tt = type !== undefined ? type : (msg._tt || msg.thread_type);
  if (tt && tt !== "group") return false;
  const myUid = String(S.uid || (S.me && S.me.id) || "");
  if (!myUid) return false;
  const raw = msg.raw && typeof msg.raw === "object" ? msg.raw : null;
  let list = null;
  if (Array.isArray(msg.mentions) && msg.mentions.length > 0) list = msg.mentions;
  else if (raw && Array.isArray(raw.mentions) && raw.mentions.length > 0) list = raw.mentions;
  else if (raw && typeof raw.mentionInfo === "string" && raw.mentionInfo.trim()) {
    try {
      const parsed = JSON.parse(raw.mentionInfo);
      if (Array.isArray(parsed)) list = parsed;
    } catch (e) { list = null; }
  }
  if (!Array.isArray(list) || !list.length) return false;
  return list.some((m) => m && String(m.uid ?? m.userId ?? m.id ?? "") === myUid);
}
async function svcRead(action, body) {
  const r = await api("/api/svc/" + action, "POST", body || {});
  if (r.error) throw new Error(r.error + (r.detail ? ": " + r.detail : ""));
  return r.data === undefined ? r : r.data;
}
const countNote = (n, more) => h("p", { class: "inote" }, n ? n + " mục" + (more ? " (còn nữa, chỉ hiện trang đầu)" : "") : "Không có mục nào.");
async function setContacts() {
  const out = h("div", {});
  const part = async (id, title, fn) => {
    const box = section(id, title, h("p", { class: "inote" }, "Đang tải…")); out.append(box);
    try { box.replaceChildren(h("h3", {}, title), ...(await fn())); } catch (e) { box.replaceChildren(h("h3", {}, title), h("p", { class: "notice bad" }, "Không đọc được: " + (e && e.message || e))); }
  };
  await Promise.all([
    part("set-myprofile", "Hồ sơ của mình", async () => {
      const d = await svcRead("get_my_profile"), pr = (d && d.profile) || d || {};
      return [h("dl", { class: "kv" }, h("dt", {}, "Tên hiển thị"), h("dd", {}, nameOfUser(pr) || "—"), h("dt", {}, "Mã Ralo"), h("dd", { class: "mono" }, String(pr.userId || "—")),
        h("dt", {}, "Tên người dùng"), h("dd", {}, pr.username || "—")), profileForm(pr)];
    }),
    part("set-blocked", "Người đã chặn", async () => {
      const d = await svcRead("get_block_list"), list = (d && (d.profiles || d.items)) || [];
      return [countNote(list.length, d && d.hasMore), h("ul", { class: "plain" }, list.map((u) => h("li", {}, (nameOfUser(u) || "(không tên)") + " · " + (u.userId || u.uid || ""))))];
    }),
    part("set-alias", "Biệt danh đã đặt", async () => {
      const d = await svcRead("get_alias_list"), list = (d && d.items) || [];
      return [countNote(list.length, d && d.hasMore), h("ul", { class: "plain" }, list.map((a) => { const row = rowOf("user", a.userId); return h("li", {}, (a.alias || "") + (row && row.name && row.name !== a.alias ? " (" + row.name + ")" : "") + " · " + a.userId); }))];
    }),
    part("set-recommend", "Gợi ý kết bạn", async () => {
      const d = await svcRead("get_friend_recommends"), list = (d && d.recommItems) || [];
      return [countNote(list.length), h("ul", { class: "plain" }, list.slice(0, 30).map((it) => { const u = (it && it.dataInfo) || {}; return h("li", {}, (nameOfUser(u) || "(không tên)") + (u.userId ? " · " + u.userId : "")); }))];
    })]);
  return out;
}
// Sửa hồ sơ: chỉ gửi những ô người dùng THỰC SỰ điền (ô trống = giữ nguyên); dịch vụ update_profile {name, dob yyyy-mm-dd, gender 0=Nam 1=Nữ}.
function profileBody(name, dob, gender) {
  const body = {}; name = (name || "").trim();
  if (name) body.name = name;
  if (dob) body.dob = dob;
  if (gender === "0" || gender === "1") body.gender = Number(gender);
  return body;
}
function profileForm(pr) {
  const name = h("input", { type: "text", id: "pf-name", placeholder: nameOfUser(pr) || "Tên hiển thị", maxlength: "60" }),
    dob = h("input", { type: "date", id: "pf-dob" }),
    gender = h("select", { id: "pf-gender" }, h("option", { value: "" }, "Giữ nguyên"), h("option", { value: "0" }, "Nam"), h("option", { value: "1" }, "Nữ")),
    note = h("p", { class: "inote", role: "status" });
  const save = h("button", { class: "btn primary", type: "button", onclick: async () => {
    const body = profileBody(name.value, dob.value, gender.value);
    if (!Object.keys(body).length) { note.textContent = "Chưa nhập gì để thay đổi."; return; }
    if (!(await uiConfirm("Cập nhật hồ sơ Ralo của bạn? Người khác sẽ thấy thay đổi này."))) return;
    save.disabled = true;
    try { await svcRead("update_profile", body); toast("Đã cập nhật hồ sơ"); save.disabled = false; renderSettings("set-myprofile"); }
    catch (e) { note.textContent = "Không cập nhật được: " + (e && e.message || e); save.disabled = false; }
  } }, "Lưu hồ sơ");
  return h("div", { style: "margin-top:.75rem" },
    h("div", { class: "field" }, h("label", { for: "pf-name" }, "Đổi tên hiển thị"), name),
    h("div", { class: "field" }, h("label", { for: "pf-dob" }, "Ngày sinh"), dob),
    h("div", { class: "field" }, h("label", { for: "pf-gender" }, "Giới tính"), gender),
    h("p", { class: "inote" }, "Chỉ các ô bạn điền mới được gửi lên Ralo; ô trống giữ nguyên."), save, note);
}
// ---- Nhiều tài khoản Ralo: danh sách, đặt tài khoản đang dùng, đổi tên gọi, đăng xuất từng tài khoản, THÊM tài khoản bằng QR -------------------------------------
// «Đang dùng» = tài khoản mặc định của app (áp cho MỌI trình duyệt dùng app này). Home Assistant chọn tài khoản riêng theo từng mục cấu hình nên không bị ảnh hưởng.
const accName = (a) => (a && (a.label || a.display_name || a.phonenum || a.uid)) || "";
function accountSubtitle(a) {
  if (!a) return "";
  const parts = [];
  const name = accName(a);
  if (a.display_name && a.display_name !== name) parts.push(a.display_name);
  if (a.phonenum && a.phonenum !== name && a.phonenum !== a.display_name) parts.push(a.phonenum);
  if (!a.login) parts.push("chưa đăng nhập");
  return parts.join(" · ");
}
function currentAccountLabel() {
  const list = Array.isArray(S.accounts) ? S.accounts : [];
  const uid = String(S.uid || "");
  const a = uid ? list.find((x) => x && String(x.uid) === uid) : null;
  if (a) {
    const lbl = accName(a);
    if (lbl) return lbl;
  }
  if (S.me && S.me.name && S.me.name !== "Tôi") return S.me.name;
  return "";
}
function syncAccountBadge() {
  const meBtn = $("me-btn");
  if (!meBtn) return;
  const uid = String(S.uid || "");
  const total = (Array.isArray(S.accounts) ? S.accounts : []).reduce((sum, a) => {
    if (!a || String(a.uid || "") === uid) return sum;
    const n = Number(a.unread || 0);
    return sum + (n > 0 ? n : 0);
  }, 0);
  let dot = $("dot-accounts");
  if (total > 0) {
    const txt = total > 99 ? "99+" : String(total);
    if (!dot) {
      dot = h("span", { class: "me-dot", id: "dot-accounts" }, txt);
      meBtn.append(dot);
    } else {
      dot.hidden = false;
      dot.textContent = txt;
    }
    dot.setAttribute("aria-label", total + " tin chưa đọc ở tài khoản khác");
  } else if (dot) {
    dot.remove();
  }
}
async function refreshAccounts() {
  try {
    const r = await api("/api/accounts");
    if (r && !r.error && Array.isArray(r.accounts)) {
      S.accounts = r.accounts;
      syncAccountBadge();
    }
    return r;
  } catch (e) {
    return null;
  }
}
const VALID_QR_CLIENTS = new Set(["web", "pc"]);
const normQrClient = (c) => VALID_QR_CLIENTS.has(c) ? c : null;
const clientKindLabel = (c) => c === "pc" ? "PC" : c === "web" ? "Web" : "";
function webQrUserAgent(rawUa) {
  let ua = "";
  if (typeof rawUa === "string") ua = rawUa.trim();
  else if (typeof navigator !== "undefined" && navigator && typeof navigator.userAgent === "string") ua = navigator.userAgent.trim();
  if (!ua) return "";
  const isMacWk = /Macintosh/i.test(ua)
    && !/\b(?:iPhone|iPad|iPod)\b|like Mac OS X/i.test(ua)
    && !/\b(?:Safari|Chrome|Chromium|CriOS|Firefox|FxiOS|Edg|EdgA|EdgiOS|OPR|Opera)\//i.test(ua);
  const wk = isMacWk ? ua.match(/AppleWebKit\/(\d+(?:\.\d+)*)/i) : null;
  if (wk) {
    const wkVer = wk[1];
    if (/\bVersion\/[\d.]+/i.test(ua)) return `${ua} Safari/${wkVer}`;
    const os = ua.match(/Mac OS X (\d+)[_.](\d+)(?:[_.](\d+))?/i);
    let safariVer;
    if (os) {
      const maj = parseInt(os[1], 10), min = parseInt(os[2], 10), pat = parseInt(os[3] || "0", 10);
      if (maj === 10) safariVer = `${min}.${pat}`;
      else if (maj >= 11 && maj <= 15) safariVer = `${maj + 3}.${min}`;
      else safariVer = `${maj}.${min}`;
    } else {
      safariVer = parseInt(wkVer, 10) >= 605 ? "17.0" : "15.0";
    }
    return `${ua} Version/${safariVer} Safari/${wkVer}`;
  }
  return ua;
}
function qrNewPayload(client, extra) {
  const body = Object.assign({ client }, extra || null);
  if (client === "web") {
    const ua = webQrUserAgent();
    if (ua) body.user_agent = ua;
  }
  return body;
}
let reloadApp = (uid) => {
  try {
    if (typeof location !== "undefined" && location.search) {
      const u = new URL(location.href);
      if (u.searchParams.has("account")) {
        if (uid) u.searchParams.set("account", String(uid));
        else u.searchParams.delete("account");
        location.href = u.toString();
        return;
      }
    }
  } catch (e) { /* bỏ qua URL không hợp lệ */ }
  location.reload();
};
async function setAccounts() {
  const list = h("div", { id: "acc-list" }), note = h("p", { class: "inote", role: "status" }), addBox = h("div", { id: "acc-add" });
  let pollT = null, gen = 0;
  const stopPoll = () => { gen++; if (pollT) { clearInterval(pollT); pollT = null; } };
  const draw = async () => {
    let r;
    try { r = await api("/api/accounts"); } catch (e) {
      if (e && (e.message === "chua_dang_nhap_app" || e.message === "privacy_locked")) return;
      note.textContent = "Không tải được danh sách tài khoản: " + ((e && e.message) || "lỗi mạng");
      return;
    }
    const rows = (r && Array.isArray(r.accounts)) ? r.accounts : [];
    if (r && !r.error && Array.isArray(r.accounts)) {
      S.accounts = rows;
      syncAccountBadge();
    }
    list.replaceChildren(...(rows.length ? rows : [null]).map((a) => {
      if (!a) return h("p", { class: "inote" }, "Chưa có tài khoản nào. Bấm «Thêm tài khoản» để quét mã QR.");
      const name = accName(a);
      const subParts = [];
      if (a.display_name && a.display_name !== name) subParts.push(a.display_name);
      if (a.phonenum && a.phonenum !== name && a.phonenum !== a.display_name) subParts.push(a.phonenum);
      subParts.push("Mã Ralo: " + a.uid);
      const unreadNum = Number(a.unread || 0);
      return h("div", { class: "acc-row", "data-uid": a.uid, style: "display:grid;gap:.35rem;padding:.6rem 0;border-top:1px solid var(--line)" },
        h("div", { style: "display:flex;gap:.5rem;align-items:center;flex-wrap:wrap" },
          avatar({ id: a.uid, name, avatar: a.avatar || "" }, "sm"),
          h("strong", {}, name),
          unreadNum > 0 ? h("span", { class: "pop-acc-badge", title: unreadNum + " tin chưa đọc" }, unreadNum > 99 ? "99+" : String(unreadNum)) : null,
          a.default ? h("span", { class: "pill ok" }, "Đang dùng") : null,
          h("span", { class: "pill " + (a.login ? "ok" : "warn") }, a.login ? (clientKindLabel(a.client) ? "Đã đăng nhập kiểu " + clientKindLabel(a.client) : "Đã đăng nhập") : "Chưa đăng nhập")),
        h("div", { class: "inote" }, subParts.join(" · ")),
        h("div", { class: "field-row", style: "flex-wrap:wrap;gap:.4rem" },
          a.default ? null : h("button", { class: "btn sm primary", type: "button", onclick: async () => {
            try {
              const x = await api("/api/accounts/default", "POST", { uid: a.uid });
              if (!x || x.error) { note.textContent = "Không đổi được: " + ((x && x.error) || "lỗi không rõ"); return; }
              toast("Đã chuyển tài khoản"); setTimeout(() => reloadApp(a.uid), 400);
            } catch (e) {
              if (e && (e.message === "chua_dang_nhap_app" || e.message === "privacy_locked")) return;
              note.textContent = "Không đổi được: " + ((e && e.message) || "lỗi mạng");
            }
          } }, "Dùng tài khoản này"),
          a.login ? null : h("button", { class: "btn sm", type: "button", "data-relogin": "pc", onclick: () => showAdd("pc", a) }, "Đăng nhập lại (PC)"),
          a.login ? null : h("button", { class: "btn sm", type: "button", "data-relogin": "web", onclick: () => showAdd("web", a) }, "Đăng nhập lại (Web)"),
          h("button", { class: "btn sm", type: "button", onclick: async () => {
            const v = await uiPrompt("Tên gọi cho tài khoản này:", a.label || ""); if (v === null) return;
            try {
              const x = await api("/api/accounts/label", "POST", { uid: a.uid, label: v.trim() });
              if (!x || x.error) { note.textContent = "Không đổi được tên: " + ((x && x.error) || "lỗi không rõ"); return; }
              note.textContent = "Đã đổi tên gọi."; draw();
            } catch (e) {
              if (e && (e.message === "chua_dang_nhap_app" || e.message === "privacy_locked")) return;
              note.textContent = "Không đổi được tên: " + ((e && e.message) || "lỗi mạng");
            }
          } }, "Đổi tên gọi"),
          h("button", { class: "btn sm danger", type: "button", onclick: async () => {
            if (!(await uiConfirm("Đăng xuất tài khoản «" + name + "» khỏi app? Muốn dùng lại phải quét QR."))) return;
            try {
              const x = await api("/api/zalo/logout", "POST", { account: a.uid });
              if (!x || x.error) { note.textContent = "Không đăng xuất được: " + ((x && x.error) || "lỗi không rõ"); return; }
              note.textContent = "Đã đăng xuất."; draw();
            } catch (e) {
              if (e && (e.message === "chua_dang_nhap_app" || e.message === "privacy_locked")) return;
              note.textContent = "Không đăng xuất được: " + ((e && e.message) || "lỗi mạng");
            }
          } }, "Đăng xuất")));
    }));
  };
  const showAdd = (client, reloginAcc) => {
    const chosen = normQrClient(client);
    if (!chosen) { note.textContent = "Vui lòng chọn kiểu đăng nhập Web hoặc PC."; return; }
    stopPoll(); const myGen = gen;
    const kind = clientKindLabel(chosen);
    const slot = h("div", { id: "acc-qr", style: "min-height:12rem;display:grid;place-items:center" }, h("span", { class: "inote" }, "Đang tạo mã…")),
      st = h("p", { class: "inote", role: "status", id: "acc-qr-status" }),
      againBtn = h("button", { class: "btn sm primary", type: "button", id: "acc-qr-again", hidden: true, onclick: () => showAdd(chosen, reloginAcc) }, "Lấy mã mới (" + kind + ")");
    addBox.replaceChildren(
      h("p", { class: "inote", id: "acc-qr-banner" }, "Đăng nhập" + (reloginAcc ? " lại «" + accName(reloginAcc) + "»" : " thêm tài khoản") + " kiểu " + kind + " — Mở Ralo trên điện thoại → Quét mã QR."),
      slot, st,
      h("div", { class: "field-row", style: "gap:.4rem;flex-wrap:wrap" },
        againBtn,
        h("button", { class: "btn sm", type: "button", onclick: () => { stopPoll(); addBox.replaceChildren(); } }, "Huỷ")));
    api("/api/qr/new", "POST", qrNewPayload(chosen, { add: true })).then((x) => {
      if (myGen !== gen || !addBox.isConnected) return;
      if (x && x.error) { st.textContent = "Không tạo được mã: " + x.error; againBtn.hidden = false; return; }
      const poll = async () => {
        if (myGen !== gen || !addBox.isConnected) { stopPoll(); return; }
        let q;
        try { q = await api("/api/qr/status"); } catch (e) { return; }
        if (myGen !== gen || !addBox.isConnected) { stopPoll(); return; }
        if (q.client && q.client !== chosen && q.state !== "idle" && q.state !== "error") return;
        const doneKind = clientKindLabel(normQrClient(q.client) || chosen);
        if (q.qr_image) slot.replaceChildren(h("img", { src: q.qr_image, alt: "Mã QR thêm tài khoản Ralo", style: "max-width:14rem;width:100%" }));
        if (q.state === "scanned") st.textContent = "Đã quét. Bấm xác nhận trên điện thoại…";
        else if (q.state === "done") { stopPoll(); addBox.replaceChildren(); note.textContent = "Đã đăng nhập kiểu " + doneKind + (q.phonenum ? " (" + q.phonenum + ")" : "") + "."; draw(); }
        else if (["expired", "rejected", "error", "rate_limited"].includes(q.state)) {
          stopPoll();
          st.textContent = ({ expired: "Mã đã hết hạn.", rejected: "Bạn đã từ chối trên điện thoại.", rate_limited: "Tạo mã quá nhanh, chờ " + (q.wait_seconds || 90) + " giây.", error: "Lỗi: " + (q.error || "không rõ") })[q.state];
          againBtn.hidden = false;
        }
        else if (q.countdown) st.textContent = "Mã có hiệu lực khoảng " + q.countdown + " giây.";
      };
      pollT = setInterval(noOverlap(poll), 3000); poll();
    }).catch((e) => {
      if (myGen !== gen || !addBox.isConnected) return;
      st.textContent = "Không tạo được mã: " + ((e && e.message) || "lỗi mạng");
      againBtn.hidden = false;
    });
  };
  await draw();
  const add = h("div", { class: "field-row", style: "gap:.4rem;margin-top:.5rem;flex-wrap:wrap" }, h("span", {}, "Thêm tài khoản bằng QR:"),
    h("button", { class: "btn sm primary", type: "button", id: "acc-add-web", onclick: () => showAdd("web") }, "Kiểu Web"), h("button", { class: "btn sm", type: "button", id: "acc-add-pc", onclick: () => showAdd("pc") }, "Kiểu PC"));
  const addNote = h("p", { class: "inote" }, "Kiểu Web: nhắn tin, gửi tin thoại/tệp, dịch vụ và chạy song song với Zalo PC (không gọi thoại/video). Kiểu PC: đủ gọi thoại/video, nhưng mở Zalo PC cùng tài khoản nơi khác sẽ đá phiên này.");
  return section("set-accounts", "Tài khoản Ralo (nhiều tài khoản)",
    h("p", { class: "inote" }, "App chạy được nhiều tài khoản Ralo cùng lúc. «Đang dùng» là tài khoản app hiển thị; Home Assistant chọn tài khoản riêng theo từng mục."), list, add, addNote, addBox, note);
}
async function setAccount() {
  let st = S.status; try { const r = await api("/api/status"); if (r && !r.error) { st = r; S.status = r; } } catch (e) { /* giữ */ }
  if (!st) st = {};
  syncCallButtons();
  const lag = st.sync_lag_ms, note = h("p", { class: "inote", role: "status" }), endNote = sessionEndText(st);
  const clientKind = String(st.client || "").toLowerCase();
  const clientLabel = clientKindSuffix(st);
  const kindLabel = clientKindLabel(clientKind);
  let callEngineCells;
  if (clientKind === "web") {
    callEngineCells = [pillOf("chỉ PC", "warn"), " ", WEB_CALL_TOOLTIP];
  } else {
    let engPill = pillOf("lỗi", "warn");
    if (st.engine && st.engine.attached) engPill = pillOf("đang gọi", "ok");
    else if (st.engine && st.engine.ready) engPill = pillOf("sẵn sàng", "ok");
    callEngineCells = [engPill, " ", (st.engine && st.engine.detail) || ""];
  }
  const needRetry = st.login && st.sync !== "running" && st.sync !== "kicked_out" && st.sync !== "auth_failed";
  const fOld = h("input", { type: "password", id: "acc-old", autocomplete: "current-password" }), fNew = h("input", { type: "password", id: "acc-new", autocomplete: "new-password", minlength: "8" }), fNew2 = h("input", { type: "password", id: "acc-new2", autocomplete: "new-password", minlength: "8" });
  const change = async () => {
    if (fNew.value !== fNew2.value) { note.textContent = "Hai ô mật khẩu mới không giống nhau."; return; }
    const r = await fetch("/api/app/password", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ old_password: fOld.value, new_password: fNew.value }) });
    let d = {}; try { d = await r.json(); } catch (e) { /* không phải JSON */ }
    if (r.ok && d.ok) { note.textContent = "Đã đổi mật khẩu" + (d.other_sessions_revoked ? " (đã đăng xuất " + d.other_sessions_revoked + " phiên khác)." : "."); fOld.value = fNew.value = fNew2.value = ""; }
    else note.textContent = PW_ERRORS[d.error] || ("Không đổi được mật khẩu (" + (d.error || r.status) + ").");
  };
  const runConfirmedPost = async (btns, noteEl, confirmMsg, path, payload, okMsg, errPrefix, onSuccess) => {
    if (!(await uiConfirm(confirmMsg))) return false;
    const btnList = Array.isArray(btns) ? btns : [btns];
    btnList.forEach((b) => { if (b) b.disabled = true; });
    try {
      const res = await api(path, "POST", payload);
      if (res && res.error) {
        noteEl.textContent = errPrefix + ": " + res.error;
        toast(errPrefix + ": " + res.error, 6000);
        return false;
      }
      if (onSuccess) onSuccess(res);
      noteEl.textContent = okMsg;
      toast(okMsg);
      return true;
    } catch (e) {
      const msg = (e && e.message) || String(e);
      noteEl.textContent = errPrefix + ": " + msg;
      toast(errPrefix + ": " + msg, 6000);
      return false;
    } finally {
      btnList.forEach((b) => { if (b) b.disabled = false; });
    }
  };
  const avatarFile = h("input", { type: "file", id: "acc-avatar-file", accept: "image/jpeg,image/png,image/webp" });
  const avatarNote = h("p", { class: "inote", role: "status", style: "margin-top:.5rem" });
  const avatarListBox = h("div", { id: "acc-avatar-list", class: "avatar-hist-grid", style: "margin-top:.75rem" });
  const avatarUploadBtn = h("button", { class: "btn primary", type: "button", id: "acc-avatar-upload" }, "Đổi ảnh đại diện");
  avatarUploadBtn.addEventListener("click", async () => {
    const f = avatarFile.files && avatarFile.files[0];
    if (!f) {
      avatarNote.textContent = "Hãy chọn tệp ảnh trước.";
      toast("Hãy chọn tệp ảnh trước.");
      return;
    }
    if (!PHOTO.test(f.type)) {
      avatarNote.textContent = "Chỉ hỗ trợ ảnh JPEG, PNG hoặc WebP.";
      toast("Chỉ hỗ trợ ảnh JPEG, PNG hoặc WebP.", 5000);
      return;
    }
    if (f.size > 10 * 1024 * 1024) {
      avatarNote.textContent = "Ảnh vượt quá giới hạn 10 MB.";
      toast("Ảnh vượt quá giới hạn 10 MB.", 5000);
      return;
    }
    if (!(await uiConfirm("Thay đổi ảnh đại diện tài khoản Ralo của bạn? Mọi người sẽ thấy ảnh mới."))) return;
    avatarUploadBtn.disabled = true;
    avatarNote.textContent = "Đang tải ảnh đại diện lên…";
    try {
      const form = new FormData();
      form.append("confirm", "true");
      form.append("file", f, f.name);
      const r = await apiForm("/api/svc/change_account_avatar", form);
      if (r && r.error) {
        avatarNote.textContent = "Không đổi được ảnh đại diện: " + r.error;
        toast("Không đổi được ảnh đại diện: " + r.error, 6000);
        return;
      }
      avatarNote.textContent = "Đã đổi ảnh đại diện tài khoản.";
      toast("Đã đổi ảnh đại diện tài khoản.");
    } catch (e) {
      const msg = (e && e.message) || String(e);
      avatarNote.textContent = "Không đổi được ảnh đại diện: " + msg;
      toast("Không đổi được ảnh đại diện: " + msg, 6000);
    } finally {
      avatarFile.value = "";
      avatarUploadBtn.disabled = false;
    }
  });
  const avatarListBtn = h("button", { class: "btn", type: "button", id: "acc-avatar-list-btn" }, "Xem kho ảnh đại diện cũ");
  avatarListBtn.addEventListener("click", async () => {
    avatarListBtn.disabled = true;
    avatarNote.textContent = "Đang tải kho ảnh đại diện cũ…";
    try {
      const d = await svcRead("get_avatar_list", { page: 1, count: 20 });
      const items = (d && (d.items || d.list || d.avatars || d.photos)) || (Array.isArray(d) ? d : []);
      if (!items.length) {
        put(avatarListBox, h("p", { class: "inote" }, "Chưa có ảnh đại diện cũ nào trong kho."));
        avatarNote.textContent = "Kho ảnh đại diện cũ đang trống.";
        return;
      }
      const cards = items.map((item) => {
        const photoId = String((item && (item.photoId || item.id || item.photo_id)) || "").trim();
        const rawThumb = item && (item.avatar || item.photoUrl || item.url || item.thumb);
        const safe = safeUrl(rawThumb);
        const thumbUrl = /^https?:\/\//i.test(safe) ? safe : "";
        const reuseBtn = h("button", { class: "btn sm", type: "button" }, "Dùng lại");
        const delBtn = h("button", { class: "btn sm danger", type: "button" }, "Xóa");
        const card = h("div", { class: "avatar-hist-card" },
          thumbUrl ? h("img", { class: "avatar-hist-thumb", src: thumbUrl, alt: "Ảnh đại diện cũ", loading: "lazy", referrerpolicy: "no-referrer" }) : h("div", { class: "avatar-hist-thumb avatar-hist-empty" }, "Không có ảnh"),
          h("div", { class: "avatar-hist-id mono" }, photoId || "—"),
          h("div", { class: "field-row", style: "gap:.375rem;flex-wrap:wrap" }, reuseBtn, delBtn)
        );
        reuseBtn.addEventListener("click", () => {
          if (!photoId) return toast("Thiếu ID ảnh đại diện.");
          return runConfirmedPost(
            [reuseBtn, delBtn], avatarNote,
            "Đặt lại ảnh đại diện tài khoản bằng ảnh cũ này?",
            "/api/svc/reuse_avatar", { photoId, confirm: true },
            "Đã đặt lại ảnh đại diện tài khoản.", "Không đặt lại được ảnh"
          );
        });
        delBtn.addEventListener("click", () => {
          if (!photoId) return toast("Thiếu ID ảnh đại diện.");
          return runConfirmedPost(
            [reuseBtn, delBtn], avatarNote,
            "Xóa vĩnh viễn ảnh đại diện này khỏi kho ảnh? Không hoàn tác được.",
            "/api/svc/delete_avatar", { photoId, confirm: true },
            "Đã xóa ảnh đại diện khỏi kho.", "Không xóa được ảnh",
            () => card.remove()
          );
        });
        return card;
      });
      put(avatarListBox, cards);
      avatarNote.textContent = "Đã tải " + items.length + " ảnh đại diện cũ.";
    } catch (e) {
      const msg = (e && e.message) || String(e);
      avatarNote.textContent = "Không đọc được kho ảnh đại diện: " + msg;
      toast("Không đọc được kho ảnh đại diện: " + msg, 6000);
    } finally {
      avatarListBtn.disabled = false;
    }
  });
  const bizNote = h("p", { class: "inote", role: "status", style: "margin-top:.5rem" });
  const bizTrialBtn = h("button", { class: "btn", type: "button", id: "acc-biz-trial" }, "Đăng ký dùng thử Zalo Business");
  bizTrialBtn.addEventListener("click", () => runConfirmedPost(
    bizTrialBtn, bizNote,
    "Đăng ký dùng thử gói Zalo Business V2 cho tài khoản? Thao tác này thay đổi trạng thái gói dịch vụ của tài khoản.",
    "/api/svc/register_trial_biz_account", { confirm: true },
    "Đã gửi yêu cầu đăng ký dùng thử Zalo Business.", "Không đăng ký được dùng thử Business"
  ));
  const verifyProfileBtn = h("button", { class: "btn", type: "button", id: "acc-verify-profile" }, "Gửi tin nhắn xác minh tài khoản (eKYC)");
  verifyProfileBtn.addEventListener("click", () => runConfirmedPost(
    verifyProfileBtn, bizNote,
    "Gửi yêu cầu tin nhắn xác minh danh tính/hồ sơ thương mại (eKYC) từ Official Account tới tài khoản?",
    "/api/svc/push_profile_verification_message", { confirm: true },
    "Đã gửi yêu cầu tin nhắn xác minh tài khoản (eKYC).", "Không gửi được yêu cầu xác minh"
  ));
  return h("div", {},
    section("set-account", "Tài khoản và kết nối",
      endNote ? h("p", { class: st.sync === "kicked_out" || st.sync === "auth_failed" ? "notice bad" : "inote", role: "status" }, endNote) : null,
      h("dl", { class: "kv" },
        h("dt", {}, "Ralo"), h("dd", {}, st.login ? (st.phonenum || "") + " · " + st.uid + clientLabel : "Chưa đăng nhập", st.login && kindLabel ? " " : null, st.login && kindLabel ? pillOf("Đã đăng nhập kiểu " + kindLabel, "ok") : null),
        h("dt", {}, "Kênh nhận tin"), h("dd", {}, runPill(st.sync), st.sync_error ? " " + st.sync_error : ""),
        h("dt", {}, "Kênh điều khiển"), h("dd", {}, runPill(st.ctrl), st.ctrl_error ? " " + st.ctrl_error : ""),
        h("dt", {}, "WebSocket"), h("dd", {}, wsPill(st.ws), st.ws && st.ws.last_error ? " " + st.ws.last_error : ""),
        h("dt", {}, "Đẩy tức thì"), h("dd", {}, h("span", { class: "live" + (S.sse ? "" : " off") }), S.sse ? "đang nối (tin hiện ngay khi tới)" : "đang nối lại…"),
        h("dt", {}, "Độ trễ nhận tin"), h("dd", {}, lag ? lag.last + " ms gần nhất · trung bình " + lag.avg + " ms (" + lag.n + " tin)" : "chưa có tin nào trong phiên này"),
        h("dt", {}, "Tiếng cuộc gọi"), h("dd", {}, ...callEngineCells),
        h("dt", {}, "Phiên bản"), h("dd", { class: "mono" }, st.version || "")),
      needRetry ? h("button", { class: "btn sm", type: "button", style: "margin-top:.5rem", onclick: async () => { const r = await api("/api/sync/retry", "POST", {}); toast(r.ok ? "Đã thử nối lại kênh nhận." : "Chưa nối lại được: " + (r.sync_error || r.sync || r.error || ""), 4500); renderSettings("set-account"); } }, "Thử nối lại kênh") : null),
    section("set-account-avatar", "Ảnh đại diện tài khoản",
      h("p", { class: "inote" }, "Chọn ảnh JPEG, PNG hoặc WebP (tối đa 10 MB) để cập nhật ảnh đại diện tài khoản Ralo."),
      h("div", { class: "field", style: "margin-top:.5rem" }, h("label", { for: "acc-avatar-file" }, "Tệp ảnh đại diện"), avatarFile),
      h("div", { class: "field-row", style: "gap:.5rem;flex-wrap:wrap" }, avatarUploadBtn, avatarListBtn),
      avatarNote,
      avatarListBox),
    section("set-account-biz", "Gói Business & Xác minh tài khoản",
      h("p", { class: "inote" }, "Quản lý dùng thử gói Zalo Business V2 và yêu cầu xác minh hồ sơ thương mại (eKYC)."),
      h("div", { class: "field-row", style: "gap:.5rem;margin-top:.5rem;flex-wrap:wrap" }, bizTrialBtn, verifyProfileBtn),
      bizNote),
    section("set-password", "Đổi mật khẩu đăng nhập app",
      h("p", { class: "inote" }, "Đây là mật khẩu vào app này, không phải mật khẩu Ralo. Đổi xong, các thiết bị khác bị đăng xuất."),
      h("div", { class: "field" }, h("label", { for: "acc-old" }, "Mật khẩu hiện tại"), secretInput(fOld)),
      h("div", { class: "field" }, h("label", { for: "acc-new" }, "Mật khẩu mới (từ 8 ký tự)"), secretInput(fNew)),
      h("div", { class: "field" }, h("label", { for: "acc-new2" }, "Nhập lại mật khẩu mới"), secretInput(fNew2)),
      h("button", { class: "btn primary", type: "button", onclick: change }, "Đổi mật khẩu"), note));
}
// Quyền riêng tư: ĐỌC giá trị thật (get_settings = /api/setting/me); bật/tắt hoặc chọn là ÁP DỤNG NGAY (update_settings), không có nút Lưu,
// lỗi thì trả công tắc về như cũ. Ý nghĩa giá trị theo zca-js updateSettings (view_birthday 0 ẩn/1 đủ/2 ngày-tháng; receive_message 1 mọi người/
// 2 chỉ bạn bè; accept_stranger_call 2 bạn bè/3 mọi người/4 bạn bè và người từng liên hệ; còn lại 0 tắt/1 bật). Khóa chưa có nhãn thì chỉ liệt kê tên.
const PRIVACY_TOGGLES = [["show_online_status", "Hiện trạng thái hoạt động"], ["display_seen_status", "Hiện «Đã xem» cho người nhắn"],
  ["add_friend_via_phone", "Cho tìm và kết bạn qua số điện thoại"], ["add_friend_via_qr", "Cho kết bạn qua mã QR"], ["add_friend_via_group", "Cho kết bạn qua nhóm chung"],
  ["add_friend_via_contact", "Cho kết bạn qua danh bạ"], ["display_on_recommend_friend", "Hiện trong gợi ý kết bạn"]];
const PRIVACY_CHOICES = [["view_birthday", "Hiển thị ngày sinh", [[0, "Ẩn"], [1, "Ngày, tháng và năm"], [2, "Chỉ ngày và tháng"]]],
  ["receive_message", "Ai được nhắn tin cho bạn", [[1, "Mọi người"], [2, "Chỉ bạn bè"]]],
  ["accept_stranger_call", "Ai được gọi cho bạn", [[3, "Mọi người"], [2, "Chỉ bạn bè"], [4, "Bạn bè và người từng liên hệ"]]]];
const PRIVACY_VIEWONLY = [["setting_show_stranger_msg_directly", "Hiện thẳng tin nhắn người lạ"], ["quick_message_status", "Tin nhắn nhanh"],
  ["archived_chat_status", "Lưu trữ hội thoại"], ["setting_2FA_status", "Xác thực hai lớp (đổi trong Ralo trên điện thoại)"]];
async function setPrivacy() {
  const r = await api("/api/svc/get_settings", "POST", {}), d = r.error ? null : (r.data === undefined ? r : r.data);
  let privacySection;
  if (!d || typeof d !== "object") {
    privacySection = section("set-privacy", "Quyền riêng tư", h("p", { class: "notice bad" }, "Không đọc được cài đặt: " + (r.error || "phản hồi lạ")));
  } else {
    const num = (v) => (v === true ? 1 : v === false ? 0 : Number(v)), note = h("p", { class: "inote", role: "status" });
    const apply = async (key, label, value) => {
      const x = await api("/api/svc/update_settings", "POST", { setting_type: key, status: value });
      note.textContent = x.error ? "Không đổi được “" + label + "”: " + x.error : "Đã áp dụng: " + label + ".";
      return !x.error;
    };
    const row = (label, key, control) => h("div", { class: "field-row", style: "padding:.5rem 0;border-top:1px solid var(--line);align-items:center" }, h("div", { style: "flex:1;min-width:0" }, label), control);
    const toggles = PRIVACY_TOGGLES.filter(([k]) => k in d).map(([k, label]) => {
      const box = h("input", { type: "checkbox", class: "tog", id: "pv-" + k, role: "switch", "aria-label": label, checked: num(d[k]) === 1 });
      box.addEventListener("change", async () => { const want = box.checked; box.disabled = true; if (!(await apply(k, label, want ? 1 : 0))) box.checked = !want; box.disabled = false; });
      return row(label, k, box);
    });
    const choices = PRIVACY_CHOICES.filter(([k]) => k in d).map(([k, label, opts]) => {
      let cur = num(d[k]); const list = opts.some(([v]) => v === cur) ? opts : opts.concat([[cur, "Khác (mức " + cur + ")"]]);
      const sel = h("select", { id: "pv-" + k, "aria-label": label }, list.map(([v, t]) => h("option", { value: String(v), selected: v === cur }, t)));
      sel.addEventListener("change", async () => { const want = Number(sel.value); sel.disabled = true; if (await apply(k, label, want)) cur = want; else sel.value = String(cur); sel.disabled = false; });
      return row(label, k, sel);
    });
    const view = PRIVACY_VIEWONLY.filter(([k]) => k in d).map(([k, label]) => row(label, k, h("span", { class: "pill" }, num(d[k]) ? "Bật" : "Tắt")));
    const known = new Set([...PRIVACY_TOGGLES, ...PRIVACY_CHOICES, ...PRIVACY_VIEWONLY].map((x) => x[0])), extra = Object.keys(d).filter((k) => !known.has(k));
    privacySection = section("set-privacy", "Quyền riêng tư",
      h("p", { class: "inote" }, "Giá trị đọc trực tiếp từ Ralo. Bật/tắt hoặc chọn là áp dụng ngay, không cần lưu."),
      ...toggles, ...choices, view.length ? h("div", { class: "inote", style: "margin-top:.75rem" }, "Chỉ xem") : null, ...view,
      extra.length ? h("p", { class: "inote" }, "Cài đặt khác chưa có nhãn: " + extra.join(", ")) : null, note);
  }
  const pinNote = h("p", { class: "inote", role: "status", style: "margin-top:.5rem" });
  const fPin = h("input", { type: "password", id: "pv-hidden-pin", inputmode: "numeric", maxlength: "4", autocomplete: "new-password", placeholder: "4 chữ số" });
  const fPin2 = h("input", { type: "password", id: "pv-hidden-pin2", inputmode: "numeric", maxlength: "4", autocomplete: "new-password", placeholder: "Nhập lại 4 chữ số" });
  const pinSaveBtn = h("button", { class: "btn primary", type: "button", id: "pv-hidden-pin-save" }, "Đặt / đổi mã PIN");
  const pinResetBtn = h("button", { class: "btn danger", type: "button", id: "pv-hidden-pin-reset" }, "Gỡ mã PIN hội thoại ẩn");
  const runPinPost = async (btn, confirmMsg, path, payload, okMsg, errPrefix, onDone) => {
    if (!(await uiConfirm(confirmMsg))) return;
    btn.disabled = true;
    try {
      const res = await api(path, "POST", payload);
      if (res && res.error) {
        pinNote.textContent = errPrefix + ": " + res.error;
        toast(errPrefix + ": " + res.error, 6000);
        return;
      }
      pinNote.textContent = okMsg;
      toast(okMsg);
    } catch (e) {
      const msg = (e && e.message) || String(e);
      pinNote.textContent = errPrefix + ": " + msg;
      toast(errPrefix + ": " + msg, 6000);
    } finally {
      if (onDone) onDone();
      btn.disabled = false;
    }
  };
  pinSaveBtn.addEventListener("click", () => {
    const pin = String(fPin.value || "").trim();
    const pin2 = String(fPin2.value || "").trim();
    if (!/^\d{4}$/.test(pin)) {
      pinNote.textContent = "Mã PIN phải gồm đúng 4 chữ số.";
      return;
    }
    if (pin !== pin2) {
      pinNote.textContent = "Hai ô mã PIN không khớp.";
      return;
    }
    return runPinPost(
      pinSaveBtn,
      "Đặt hoặc thay đổi mã PIN bảo vệ hội thoại ẩn? Bạn sẽ cần mã PIN này để mở các hội thoại đã ẩn.",
      "/api/svc/update_hidden_convers_pin",
      { pin, confirm: true },
      "Đã đặt mã PIN bảo vệ hội thoại ẩn.",
      "Không đặt được mã PIN",
      () => { fPin.value = ""; fPin2.value = ""; }
    );
  });
  pinResetBtn.addEventListener("click", () => runPinPost(
    pinResetBtn,
    "Gỡ mã PIN bảo vệ hội thoại ẩn? Lớp khóa bảo vệ nội dung hội thoại ẩn sẽ bị xóa.",
    "/api/svc/reset_hidden_convers_pin",
    { confirm: true },
    "Đã gỡ mã PIN bảo vệ hội thoại ẩn.",
    "Không gỡ được mã PIN"
  ));
  const hiddenPinSection = section("set-hidden-pin", "Mã PIN hội thoại ẩn",
    h("p", { class: "inote" }, "Bảo vệ các cuộc trò chuyện đã ẩn bằng mã PIN 4 chữ số."),
    h("div", { class: "field", style: "margin-top:.5rem" }, h("label", { for: "pv-hidden-pin" }, "Mã PIN mới (4 chữ số)"), secretInput(fPin)),
    h("div", { class: "field" }, h("label", { for: "pv-hidden-pin2" }, "Nhập lại mã PIN"), secretInput(fPin2)),
    h("div", { class: "field-row", style: "gap:.5rem;flex-wrap:wrap" }, pinSaveBtn, pinResetBtn),
    pinNote);
  return h("div", {}, privacySection, hiddenPinSection);
}
// Đồng bộ lịch sử chat từ ĐIỆN THOẠI (cách Zalo PC lấy tin cũ): bấm bắt đầu → điện thoại hỏi xác nhận → app tải, giải mã, lưu các tệp SQLite.
const HS_STAGE = { idle: "Chưa chạy", requesting: "Đang gửi yêu cầu", waiting_phone: "Chờ bạn xác nhận trên điện thoại", waiting_confirm: "Chờ bạn xác nhận trên điện thoại", receiving: "Đang nhận dữ liệu từ điện thoại", draining_queues: "Đang nhận hàng đợi máy chủ", syncing_previews: "Đang đồng bộ hội thoại", syncing_cloud: "Đang đồng bộ Cloud & nhóm", importing_local: "Đang nhập tệp cục bộ", downloading: "Đang tải", decrypting: "Đang giải mã", done: "Xong", error: "Lỗi", cancelled: "Đã huỷ" };
let hsTimer = null;
// Trạng thái tìm lịch sử local (B7): chỉ tìm trong dữ liệu đã đồng bộ về máy này.
let hsSearch = { q: "", type: "", results: [], total: 0, scanned: 0, offset: 0, count: 20, hasMore: false, notice: "", busy: false };
// Dòng ghi chú phạm vi cho kết quả tìm lịch sử local: luôn nói rõ chỉ tìm trong
// dữ liệu đã lưu trên máy này, không phải toàn bộ lịch sử trên server/điện thoại.
function historySearchScopeNote(d) {
  if (!d || d.error) return "Không tìm được: " + ((d && d.error) || "lỗi kết nối");
  return "Tìm thấy " + (Number(d.total) || 0) + " kết quả trong " + (Number(d.scanned) || 0) + " tin đã quét trên máy này — không phải toàn bộ lịch sử trên server/điện thoại; tin chưa đồng bộ sẽ không xuất hiện.";
}
function historySearchRowText(m) {
  const when = m && m.time ? fmtTime(m.time) : "";
  const name = m ? String(m.sender_name || "") : "";
  const text = String((m && (m.text || m.file_name)) || "[Tin không có chữ]");
  return (when ? when + " · " : "") + (name ? name + ": " : "") + text;
}
function historySearchThreadLabel(m) {
  try {
    const name = displayName(m);
    if (name && name !== String((m && m.thread_id) || "")) return name;
  } catch (e) { /* dùng id thô */ }
  return (m && m.thread_type === "group" ? "Nhóm " : "") + String((m && m.thread_id) || "");
}
async function setHistory() {
  const box = h("div", {}), note = h("p", { class: "inote", role: "status" });
  // Đồng bộ hồ sơ bạn bè (RALO-TRIEN-KHAI-1-11, P1-12): nút tối thiểu gọi svc sync_profiles.
  // Không force: server giữ tối đa 1 lần mỗi 5 phút, bấm sớm thì báo chờ.
  const psNote = h("p", { class: "inote", role: "status" });
  let psBusy = false;
  const syncProfiles = async (ev) => {
    const btn = (ev && ev.currentTarget) || document.getElementById("ps-sync");
    if (psBusy) return;
    psBusy = true;
    if (btn) btn.disabled = true;
    psNote.textContent = "Đang đồng bộ hồ sơ…";
    try {
      const d = await svcRead("sync_profiles", {});
      if (!d) psNote.textContent = "Không đọc được kết quả.";
      else if (d.throttled) psNote.textContent = "Đã đồng bộ gần đây; thử lại sau " + Math.ceil(d.retry_after_seconds || 0) + " giây.";
      else if (d.partial) psNote.textContent = "Đồng bộ một phần: " + d.synced + " hồ sơ (" + d.changed + " đổi, " + d.unchanged + " không đổi)" + (d.error === "rate_limited" ? "; Zalo đang giới hạn, thử lại sau." : ".");
      else psNote.textContent = "Đã đồng bộ " + d.synced + " hồ sơ: " + d.changed + " đổi, " + d.unchanged + " không đổi" + (d.changes && d.changes.length ? " (" + d.changes.length + " thay đổi mới)." : ".");
    } catch (e) { psNote.textContent = "Không đồng bộ được: " + ((e && e.message) || e); }
    finally { psBusy = false; if (btn) btn.disabled = false; }
  };
  const psSection = section("set-profile-sync", "Đồng bộ hồ sơ bạn bè",
    h("p", { class: "inote" }, "Hỏi Zalo hồ sơ bạn bè qua getprofiles/v2 rồi lưu lại các thay đổi (tên, ảnh, ảnh bìa, trạng thái, sinh nhật, kết bạn mới). Tối đa một lần mỗi 5 phút. Chỉ thay đổi hồ sơ, không đọc Nhật ký."),
    h("div", { class: "field-row", style: "margin:.5rem 0" },
      h("button", { class: "btn primary", type: "button", id: "ps-sync", onclick: syncProfiles }, "Đồng bộ hồ sơ ngay")),
    psNote);
  let inFlight = false;
  const hsSearchMeta = h("p", { class: "inote", role: "status" });
  const hsSearchResults = h("div", { id: "hs-search-results" });
  const hsSearchMore = h("button", { class: "btn", type: "button", id: "hs-search-more", hidden: true, onclick: () => runHistorySearch(false) }, "Xem thêm");
  const hsSearchPanel = h("div", { class: "card", id: "set-history-search" },
    h("h3", {}, "Tìm trong lịch sử đã lưu"),
    h("p", { class: "inote" }, "Chỉ tìm trong dữ liệu đã đồng bộ về máy này — không phải toàn bộ lịch sử trên server/điện thoại. Tin chưa đồng bộ sẽ không xuất hiện."),
    h("div", { class: "field-row", style: "margin:.5rem 0" },
      h("input", { type: "search", id: "hs-search-q", placeholder: "Tìm tin nhắn đã lưu…", "aria-label": "Tìm trong lịch sử đã lưu", value: hsSearch.q,
        oninput: (e) => { hsSearch.q = e.target.value; },
        onkeydown: (e) => { if (e.key === "Enter") { e.preventDefault(); runHistorySearch(true); } } }),
      h("select", { id: "hs-search-type", "aria-label": "Phạm vi tìm",
        onchange: (e) => { hsSearch.type = e.target.value; if ((hsSearch.q || "").trim()) runHistorySearch(true); } },
        h("option", { value: "", selected: hsSearch.type === "" }, "Tất cả"),
        h("option", { value: "user", selected: hsSearch.type === "user" }, "Cá nhân"),
        h("option", { value: "group", selected: hsSearch.type === "group" }, "Nhóm")),
      h("button", { class: "btn primary", type: "button", id: "hs-search-go", onclick: () => runHistorySearch(true) }, "Tìm")),
    hsSearchMeta, hsSearchResults, hsSearchMore);
  async function runHistorySearch(reset) {
    const q = (hsSearch.q || "").trim();
    if (!q) { hsSearch.results = []; hsSearch.total = 0; hsSearch.scanned = 0; hsSearch.hasMore = false; hsSearch.notice = "Nhập từ khoá rồi bấm Tìm."; renderHistorySearch(); return; }
    if (hsSearch.busy) return;
    hsSearch.busy = true;
    hsSearch.notice = "Đang tìm…";
    renderHistorySearch();
    try {
      const off = reset ? 0 : hsSearch.offset;
      const params = new URLSearchParams({ q, count: String(hsSearch.count), offset: String(off) });
      if (hsSearch.type) params.set("type", hsSearch.type);
      const d = await api("/api/history/search?" + params.toString());
      if (!d || d.error) {
        hsSearch.notice = historySearchScopeNote(d);
      } else {
        hsSearch.results = reset ? (d.messages || []) : hsSearch.results.concat(d.messages || []);
        hsSearch.total = Number(d.total) || 0;
        hsSearch.scanned = Number(d.scanned) || 0;
        hsSearch.hasMore = !!d.has_more;
        hsSearch.offset = Number(d.next_offset) || 0;
        hsSearch.notice = historySearchScopeNote(d);
      }
    } catch (e) {
      hsSearch.notice = "Không tìm được: " + ((e && e.message) || "lỗi kết nối");
    } finally {
      hsSearch.busy = false;
      renderHistorySearch();
    }
  }
  function renderHistorySearch() {
    hsSearchMeta.textContent = hsSearch.notice || "";
    hsSearchMore.hidden = !hsSearch.hasMore;
    hsSearchMore.disabled = !!hsSearch.busy;
    const go = document.getElementById("hs-search-go");
    if (go) go.disabled = !!hsSearch.busy;
    put(hsSearchResults, hsSearch.results.map((m) => h("button", { class: "link hs-hit", type: "button",
      onclick: () => openThread({ type: m.thread_type === "group" ? "group" : "user", id: m.thread_id }) },
      h("div", { class: "hs-hit-thread" }, historySearchThreadLabel(m)),
      h("div", { class: "hs-hit-text" }, historySearchRowText(m)))));
  }
  const draw = async () => {
    if (inFlight) return;
    // Đang gõ/chọn trong ô tìm thì bỏ qua lượt làm mới 3 giây để khỏi mất con trỏ.
    const active = typeof document !== "undefined" ? document.activeElement : null;
    if (active && hsSearchPanel.contains(active)) return;
    inFlight = true;
    try {
      const st = await api("/api/history-sync/status");
      if (!st || st.error) { put(box, h("p", { class: "notice bad" }, "Không đọc được trạng thái: " + ((st && st.error) || "lỗi kết nối"))); return; }
      const busy = !!st.busy, tables = Object.entries(st.schema || {});
      const pct = Math.max(0, Math.min(100, Number(st.progress) || 0));
      const showProgress = busy || Number(st.progress) > 0;
      const kvRows = [
        h("dt", {}, "Trạng thái"), h("dd", {}, h("span", { class: "pill " + (st.stage === "done" ? "ok" : st.stage === "error" ? "bad" : busy ? "warn" : "") }, HS_STAGE[st.stage] || st.stage)),
        h("dt", {}, "Chi tiết"), h("dd", {}, st.detail || "—"),
      ];
      if (st.synced_threads != null) kvRows.push(h("dt", {}, "Hội thoại đã đồng bộ"), h("dd", {}, String(st.synced_threads)));
      if (st.added_messages != null) kvRows.push(h("dt", {}, "Tin nhắn đã thêm"), h("dd", {}, String(st.added_messages)));
      if (Number(st.enriched_messages) > 0) kvRows.push(h("dt", {}, "Tin đã làm giàu"), h("dd", {}, String(st.enriched_messages)));
      if (st.last_error) kvRows.push(h("dt", {}, "Lỗi gần nhất"), h("dd", { class: "mono" }, st.last_error));
      const runAction = async (ev, btnId, url, body, okMsg, errPrefix) => {
        const btn = (ev && ev.currentTarget) || document.getElementById(btnId);
        if (btn && btn.disabled) return;
        if (btn) btn.disabled = true;
        try {
          const r = await api(url, "POST", body);
          if (!r || r.error) note.textContent = errPrefix + ": " + ((r && r.error) || "lỗi kết nối");
          else if (okMsg) note.textContent = okMsg;
        } catch (e) {
          note.textContent = errPrefix + ": " + ((e && e.message) || String(e) || "lỗi kết nối");
        } finally {
          if (btn) btn.disabled = false;
          inFlight = false;
          await draw();
        }
      };
      put(box, section("set-history", "Đồng bộ lịch sử chat từ điện thoại",
        h("p", { class: "inote" }, "Tin nhắn cũ nằm trên điện thoại. Bấm bắt đầu rồi mở Ralo trên ĐIỆN THOẠI và xác nhận đồng bộ; app sẽ tải bản sao lưu, giải mã và lưu các tệp dữ liệu vào máy chủ này. Đồng bộ xong là tin cũ vào thẳng danh sách trò chuyện (chạy lại không nhân đôi tin)."),
        h("dl", { class: "kv" }, ...kvRows),
        showProgress ? h("div", { id: "hs-progress", role: "progressbar", "aria-valuemin": "0", "aria-valuemax": "100", "aria-valuenow": String(pct), style: "height:.5rem;border-radius:999px;background:var(--line);overflow:hidden;margin:.5rem 0" },
          h("div", { style: "height:100%;background:var(--accent);width:" + pct + "%;transition:width .25s ease" })) : null,
        h("div", { class: "field-row", style: "margin:.5rem 0" },
          h("button", { class: "btn primary", type: "button", id: "hs-start", disabled: busy, onclick: (ev) => runAction(ev, "hs-start", "/api/history-sync/start", {}, "Đã gửi yêu cầu.", "Không bắt đầu được") }, "Bắt đầu đồng bộ"),
          h("button", { class: "btn", type: "button", id: "hs-resync", disabled: busy, title: "Đồng bộ lại toàn bộ từ điện thoại để làm giàu ảnh, video, thẻ @tên và trích dẫn (không nhân đôi tin)", onclick: (ev) => runAction(ev, "hs-resync", "/api/history-sync/start", { full: true }, "Đã gửi yêu cầu đồng bộ lại toàn bộ.", "Không bắt đầu được") }, "Đồng bộ lại toàn bộ"),
          busy ? h("button", { class: "btn", type: "button", id: "hs-cancel", onclick: (ev) => runAction(ev, "hs-cancel", "/api/history-sync/cancel", {}, "", "Không huỷ được") }, "Huỷ") : null,
          st.can_retry ? h("button", { class: "btn", type: "button", id: "hs-retry", title: "Tải lại từ gói dữ liệu điện thoại đã gửi, không cần xác nhận lại", onclick: (ev) => runAction(ev, "hs-retry", "/api/history-sync/retry", {}, "Đang thử tải lại.", "Không thử lại được") }, "Thử tải lại") : null),
        st.stage === "done" && st.import_state ? h("div", { class: "field-row", style: "margin:.5rem 0;align-items:center" },
          h("span", { class: "inote" }, st.import_state.detail)) : null,
        st.files && st.files.length ? h("div", {}, h("h4", {}, "Đã giải mã " + st.files.length + " tệp"), tables.map(([name, tbs]) => h("div", { class: "inote" }, name + ": " + Object.entries(tbs).map(([t, v]) => t + " (" + v.rows + " dòng)").join(", ")))) : null,
        note), psSection);
      box.append(hsSearchPanel);
    } catch (e) {
      put(box, h("p", { class: "notice bad" }, "Không đọc được trạng thái: " + ((e && e.message) || String(e) || "lỗi kết nối")));
    } finally {
      inFlight = false;
    }
  };
  renderHistorySearch();
  await draw();
  clearInterval(hsTimer); hsTimer = setInterval(() => { if (!document.getElementById("set-history")) { clearInterval(hsTimer); return; } draw(); }, 3000);
  return box;
}
// Dữ liệu và tự xóa: đổi là áp dụng ngay (không nút Lưu); «Dọn ngay» chạy một lượt dọn.
const RET_OPTS = {
  messages_days: ["Xóa tin nhắn cũ hơn", [[0, "Không tự xóa"], [30, "30 ngày"], [90, "90 ngày"], [180, "6 tháng"], [365, "1 năm"], [730, "2 năm"]]],
  max_per_thread: ["Mỗi cuộc trò chuyện giữ tối đa", [[0, "Không giới hạn"], [1000, "1.000 tin"], [5000, "5.000 tin"], [20000, "20.000 tin"], [50000, "50.000 tin"]]],
  files_days: ["Xóa ảnh/tệp đã tải về cũ hơn", [[0, "Không tự xóa"], [7, "7 ngày"], [30, "30 ngày"], [90, "90 ngày"]]],
  sync_days: ["Xóa dữ liệu đồng bộ đã giải mã cũ hơn", [[0, "Không tự xóa"], [1, "1 ngày"], [7, "7 ngày"], [30, "30 ngày"]]] };
async function setData() {
  const r = await api("/api/retention");
  if (r.error) return section("set-data", "Dữ liệu và tự xóa", h("p", { class: "notice bad" }, "Không đọc được: " + r.error));
  const note = h("p", { class: "inote", role: "status" }), u = r.usage || {}, cfg = r.settings || {}, sz = (n) => (n ? fmtSize(n) : "0 B");
  const rows = Object.entries(RET_OPTS).map(([key, [label, opts]]) => {
    const cur = Number(cfg[key]), list = opts.some(([v]) => v === cur) ? opts : opts.concat([[cur, "Khác (" + cur + ")"]]);
    const sel = h("select", { id: "ret-" + key, "aria-label": label }, list.map(([v, t]) => h("option", { value: String(v), selected: v === cur }, t)));
    let last = cur;
    sel.addEventListener("change", async () => {
      const want = Number(sel.value), x = await api("/api/retention", "POST", { [key]: want });
      if (x.error) { sel.value = String(last); note.textContent = "Không đổi được: " + x.error; } else { last = want; note.textContent = "Đã áp dụng: " + label + "."; }
    });
    return h("div", { class: "field-row", style: "padding:.5rem 0;border-top:1px solid var(--line);align-items:center" }, h("div", { style: "flex:1;min-width:0" }, label), sel);
  });
  // Hai kiểu lưu trữ (như Tele): «Lưu trên máy chủ» tự tải tệp về và giữ theo số ngày; «Xem trực tuyến» không tự tải, chỉ xem từ Ralo khi mở.
  const save = async (patch, okText, undo) => { const x = await api("/api/retention", "POST", patch); if (x.error) { note.textContent = "Không đổi được: " + x.error; if (undo) undo(); return false; } note.textContent = okText; return true; };
  let mode = cfg.mode === "stream" ? "stream" : "local";
  const modeSel = h("select", { id: "ret-mode", "aria-label": "Kiểu lưu trữ tệp" }, [["local", "Lưu trên máy chủ (tự tải tệp, giữ theo ngày)"], ["stream", "Xem trực tuyến (không tự tải, không chiếm chỗ)"]].map(([v, t]) => h("option", { value: v, selected: v === mode }, t)));
  modeSel.value = mode;
  let lastMode = mode;
  const photo = h("input", { type: "checkbox", id: "ret-auto-photo", checked: !!(cfg.auto_download && cfg.auto_download.photo ? cfg.auto_download.photo.on : cfg.auto_photo), disabled: mode === "stream" });
  photo.addEventListener("change", () => save({ auto_download: { photo: { on: photo.checked } } }, "Đã áp dụng: tự tải ảnh " + (photo.checked ? "bật" : "tắt") + ".", () => { photo.checked = !photo.checked; }));
  const capOpts = [[0, "Không giới hạn"], [200, "200 MB"], [1000, "1 GB"], [5000, "5 GB"], [20000, "20 GB"]], capCur = Number(cfg.max_cache_mb || 0);
  const capSel = h("select", { id: "ret-max_cache_mb", "aria-label": "Trần dung lượng tệp đã tải" }, (capOpts.some(([v]) => v === capCur) ? capOpts : capOpts.concat([[capCur, capCur + " MB"]])).map(([v, t]) => h("option", { value: String(v), selected: v === capCur }, t)));
  let lastCap = capCur;
  capSel.addEventListener("change", async () => { if (await save({ max_cache_mb: Number(capSel.value) }, "Đã áp dụng trần dung lượng (tệp cũ nhất bị xóa trước).", () => { capSel.value = String(lastCap); })) lastCap = Number(capSel.value); });
  const row2 = (label, control) => h("div", { class: "field-row", style: "padding:.5rem 0;border-top:1px solid var(--line);align-items:center" }, h("div", { style: "flex:1;min-width:0" }, label), control);

  // Chỉ báo rõ ràng chế độ lưu local/stream: badge/nhãn + giải thích sự khác biệt + nút chuyển mode nhanh
  const modeBadge = h("span", { id: "ret-mode-badge", class: "pill " + (mode === "stream" ? "warn" : "ok") }, mode === "stream" ? "Truyền trực tuyến" : "Lưu cục bộ");
  const descFor = (m) => m === "stream"
    ? "Xem trực tuyến từ Ralo khi cần, không tự tải tệp về máy chủ; tệp tải tạm sẽ tự dọn sau " + Math.round((cfg.stream_ttl_s || 600) / 60) + " phút giúp tiết kiệm dung lượng ổ đĩa."
    : "Tự động tải tệp/ảnh về máy chủ và lưu theo số ngày quy định, giúp xem lại nhanh không cần tải lại từ Ralo.";
  const modeDesc = h("p", { id: "ret-mode-desc", class: "inote", style: "margin:.375rem 0 0" }, descFor(mode));
  const modeBtn = h("button", { class: "btn sm", type: "button", id: "ret-mode-switch", "aria-label": "Chuyển chế độ lưu trữ" }, mode === "stream" ? "Chuyển sang Lưu cục bộ" : "Chuyển sang Truyền trực tuyến");

  const syncModeControls = (m) => {
    const isStream = m === "stream";
    modeBadge.className = "pill " + (isStream ? "warn" : "ok");
    modeBadge.textContent = isStream ? "Truyền trực tuyến" : "Lưu cục bộ";
    modeDesc.textContent = descFor(m);
    modeBtn.textContent = isStream ? "Chuyển sang Lưu cục bộ" : "Chuyển sang Truyền trực tuyến";
    photo.disabled = isStream;
    for (const id of ["ret-auto-file", "ret-auto-video", "ret-auto-voice", "ret-ad-mb-photo", "ret-ad-mb-file", "ret-ad-mb-video", "ret-ad-mb-voice"]) {
      const el = document.getElementById(id);
      if (el) el.disabled = isStream;
    }
  };

  const tryChangeMode = async (want) => {
    if (want === lastMode) return;
    const prev = lastMode;
    const ok = await save({ mode: want }, want === "stream" ? "Đã chuyển sang xem trực tuyến." : "Đã chuyển sang lưu trên máy chủ.", () => {
      modeSel.value = prev;
      syncModeControls(prev);
    });
    if (ok) {
      lastMode = want;
      modeSel.value = want;
      syncModeControls(want);
    }
  };

  modeSel.addEventListener("change", () => tryChangeMode(modeSel.value));
  modeBtn.addEventListener("click", () => tryChangeMode(lastMode === "stream" ? "local" : "stream"));

  const modeBanner = h("div", { id: "ret-mode-banner", style: "padding:.625rem .75rem;margin:.5rem 0 .75rem;border-radius:.5rem;border:1px solid var(--line);background:var(--surface-2)" },
    h("div", { style: "display:flex;align-items:center;justify-content:space-between;gap:.5rem;flex-wrap:wrap" },
      h("div", { style: "display:flex;align-items:center;gap:.5rem" },
        h("strong", {}, "Chế độ lưu trữ:"),
        modeBadge
      ),
      modeBtn
    ),
    modeDesc
  );

  // Giữ tin theo loại hội thoại + ngoại lệ theo từng hội thoại (như Tele: «giữ theo loại chat» + «ngoại lệ»); 0 = dùng hạn chung.
  const KEEP = [[0, "Theo hạn chung"], [30, "30 ngày"], [90, "90 ngày"], [180, "6 tháng"], [365, "1 năm"], [730, "2 năm"]];
  const keepSel = (key, label) => { const c = Number(cfg[key] || 0), list = KEEP.some(([v]) => v === c) ? KEEP : KEEP.concat([[c, c + " ngày"]]);
    const sel = h("select", { id: "ret-" + key, "aria-label": label }, list.map(([v, t]) => h("option", { value: String(v), selected: v === c }, t))); let last = c;
    sel.addEventListener("change", async () => { if (await save({ [key]: Number(sel.value) }, "Đã áp dụng: " + label + ".", () => { sel.value = String(last); })) last = Number(sel.value); });
    return row2(label, sel); };
  let exc = Array.isArray(cfg.exceptions) ? cfg.exceptions.slice() : [];
  const excBox = h("div", { id: "ret-exceptions" });
  const nameOf = (e) => { const c = S.conv[e.thread_type + "|" + e.thread_id]; return (c && (c.name || c.peer || c.display_name)) || (e.thread_type === "group" ? "Nhóm " : "") + e.thread_id; };
  const saveExc = async (next, text) => { const ok = await save({ exceptions: next }, text); if (ok) { exc = next; drawExc(); } return ok; };
  function drawExc() {
    excBox.replaceChildren(...(exc.length ? exc : [null]).map((e) => e ? h("div", { class: "field-row", style: "padding:.35rem 0;align-items:center" },
      h("div", { style: "flex:1;min-width:0" }, nameOf(e), h("span", { class: "inote", style: "margin-left:.5rem" }, e.days ? "giữ " + e.days + " ngày" : "không bao giờ xóa")),
      h("button", { class: "btn sm", type: "button", "aria-label": "Bỏ ngoại lệ " + nameOf(e), onclick: () => saveExc(exc.filter((x) => x !== e), "Đã bỏ ngoại lệ.") }, "Bỏ")) : h("p", { class: "inote" }, "Chưa có hội thoại nào được giữ riêng.")));
  }
  drawExc();
  const addExc = h("button", { class: "btn sm", type: "button", id: "ret-exc-add", onclick: () => {
    if (!S.cur) { note.textContent = "Mở một cuộc trò chuyện trước, rồi quay lại đây để giữ riêng nó."; return; }
    const e = { thread_type: S.cur.type === "group" ? "group" : "user", thread_id: String(S.cur.id), days: 0 };
    if (exc.some((x) => x.thread_type === e.thread_type && x.thread_id === e.thread_id)) { note.textContent = "Hội thoại này đã có ngoại lệ."; return; }
    saveExc(exc.concat([e]), "Đã giữ riêng hội thoại đang mở (không bao giờ xóa).");
  } }, "Giữ riêng hội thoại đang mở");
  rows.push(keepSel("keep_user_days", "Hội thoại 1-1: xóa tin cũ hơn"), keepSel("keep_group_days", "Nhóm: xóa tin cũ hơn"),
    h("div", { style: "padding:.5rem 0;border-top:1px solid var(--line)" }, h("div", {}, "Ngoại lệ theo hội thoại (không bị xóa theo hạn chung)"), excBox, addExc));
  // Chế độ lưu trữ chỉ có MỘT điều khiển (khung «Chế độ lưu trữ» + nút chuyển ở trên); ô chọn modeSel giữ ẩn để đồng bộ trạng thái.
  // Tự tải theo LOẠI (như Tele): bật/tắt + giới hạn dung lượng từng tệp; máy chủ gộp từng phần nên mỗi lần chỉ gửi đúng ô vừa đổi.
  const AD = cfg.auto_download || {};
  const adRow = (kind, label, defMax, boxId) => {
    const cur = AD[kind] || {}, on = cur.on === undefined && kind === "photo" ? !!cfg.auto_photo : !!cur.on, mb = Number(cur.max_mb || defMax), opts = [5, 10, 20, 50, 100, 200];
    const chk = kind === "photo" ? photo : h("input", { type: "checkbox", id: boxId, checked: on, disabled: mode === "stream" });
    const sel = h("select", { id: "ret-ad-mb-" + kind, "aria-label": "Giới hạn dung lượng mỗi tệp khi tự tải " + label, disabled: mode === "stream" },
      (opts.includes(mb) ? opts : opts.concat([mb]).sort((x, y) => x - y)).map((v) => h("option", { value: String(v), selected: v === mb }, v + " MB")));
    let lastMb = mb;
    if (kind !== "photo") chk.addEventListener("change", () => save({ auto_download: { [kind]: { on: chk.checked } } }, "Đã áp dụng: tự tải " + label + (chk.checked ? " bật" : " tắt") + ".", () => { chk.checked = !chk.checked; }));
    sel.addEventListener("change", async () => { if (await save({ auto_download: { [kind]: { max_mb: Number(sel.value) } } }, "Đã áp dụng: giới hạn tự tải " + label + ".", () => { sel.value = String(lastMb); })) lastMb = Number(sel.value); });
    return row2("Tự tải " + label + " về máy chủ (tối đa)", h("div", { class: "field-row", style: "align-items:center;gap:.5rem" }, chk, sel));
  };
  rows.push(adRow("photo", "ảnh", 20), adRow("file", "tệp", 50, "ret-auto-file"), adRow("video", "video", 50, "ret-auto-video"), adRow("voice", "tin nhắn thoại", 10, "ret-auto-voice"), row2("Trần dung lượng tệp đã tải", capSel));
  const clean = h("button", { class: "btn", type: "button", onclick: async () => {
    clean.disabled = true;
    try {                                                      // xem trước: cho biết SẼ xóa gì, hỏi xác nhận rồi mới xóa thật (xóa là vĩnh viễn)
      const pv = await api("/api/retention/preview", "POST", {}), r = (pv && pv.report) || {};
      if (pv && pv.error) { note.textContent = "Không xem trước được: " + pv.error; clean.disabled = false; return; }
      if (!r.messages_deleted && !r.files_deleted) { note.textContent = "Không có gì để dọn theo cài đặt hiện tại."; clean.disabled = false; return; }
      if (!(await uiConfirm("Sẽ xóa vĩnh viễn khỏi máy chủ này: " + (r.messages_deleted || 0) + " tin nhắn và " + (r.files_deleted || 0) + " tệp (giải phóng " + sz(r.freed_bytes || 0) + "). Tin trên Ralo không mất. Tiếp tục?"))) { clean.disabled = false; return; }
    } catch (e) { note.textContent = "Không xem trước được: " + (e && e.message || e); clean.disabled = false; return; }
    const x = await api("/api/retention/run", "POST", {}); clean.disabled = false;
    const rep = x.report || {}; note.textContent = x.error ? "Không dọn được: " + x.error : "Đã dọn: " + (rep.messages_deleted || 0) + " tin, " + (rep.files_deleted || 0) + " tệp, " + (rep.sync_dirs_deleted || 0) + " thư mục đồng bộ; giải phóng " + sz(rep.freed_bytes || 0) + ".";
  } }, "Dọn ngay");
  return section("set-data", "Dữ liệu và tự xóa",
    modeBanner,
    h("p", { class: "inote" }, "Đổi là áp dụng ngay. App dọn mỗi 6 giờ; tin cũ bị xóa vĩnh viễn khỏi máy chủ này (tin trên Ralo vẫn còn, chạy lại Đồng bộ lịch sử để lấy lại nếu cần)."),
    h("dl", { class: "kv" }, h("dt", {}, "Tin nhắn đang lưu"), h("dd", {}, (u.messages || 0) + " tin · " + (u.threads || 0) + " cuộc trò chuyện · " + sz(u.messages_bytes || 0)),
      h("dt", {}, "Ảnh/tệp đã tải"), h("dd", {}, sz(u.files_bytes || 0)), h("dt", {}, "Dữ liệu đồng bộ đã giải mã"), h("dd", {}, sz(u.sync_bytes || 0))),
    ...rows, h("div", { style: "margin-top:.75rem" }, clean), note,
    typeof renderBackupSection === "function" ? renderBackupSection() : null);
}
function renderBackupSection() {
  const wrap = h("div", { id: "bak-section", class: "bak-card" },
    h("h4", {}, "Sao lưu tự động hằng ngày"),
    h("p", { class: "inote" }, "Đang tải cấu hình sao lưu…"));
  const drawList = (listEl, backups, noteEl) => {
    const arr = Array.isArray(backups) ? backups : [];
    if (!arr.length) {
      put(listEl, h("p", { class: "inote" }, "Chưa có bản sao lưu nào."));
      return;
    }
    put(listEl, arr.map((b) => {
      const name = String((b && b.name) || "");
      const sizeBytes = Number((b && (b.size != null ? b.size : b.bytes != null ? b.bytes : b.size_bytes)) || 0);
      const rawTs = Number((b && (b.ts != null ? b.ts : b.created_at != null ? b.created_at : b.mtime)) || 0);
      const tsSec = rawTs > 1e12 ? Math.floor(rawTs / 1000) : rawTs;
      const meta = [sizeBytes > 0 ? fmtSize(sizeBytes) : "", tsSec > 0 ? fmtDT(tsSec) : ""].filter(Boolean).join(" · ");
      const dlBtn = h("button", { class: "btn sm", type: "button", onclick: async () => {
        dlBtn.disabled = true;
        try {
          await downloadApiBlob(withAcct("/api/backup/download/" + encodeURIComponent(name)), name || "ralo-backup.tar.gz");
        } catch (e) {
          if (e && (e.message === "chua_dang_nhap_app" || e.message === "privacy_locked")) return;
          noteEl.textContent = "Không tải được bản sao lưu: " + ((e && e.message) || e);
        } finally {
          dlBtn.disabled = false;
        }
      } }, "Tải về");
      return h("div", { class: "bak-item" },
        h("div", { class: "bak-item-info" },
          h("div", { style: "font-weight:500" }, name),
          meta ? h("div", { class: "inote" }, meta) : null),
        dlBtn);
    }));
  };
  const load = async () => {
    let r;
    try { r = await api("/api/backup"); } catch (e) { r = { error: (e && e.message) || "lỗi mạng" }; }
    if (!r || r.error) {
      put(wrap, h("h4", {}, "Sao lưu tự động hằng ngày"),
        h("p", { class: "inote" }, "Chưa sẵn sàng: " + ((r && r.error) || "không rõ")));
      return;
    }
    const cfg = (r.config && typeof r.config === "object") ? r.config : (r.settings && typeof r.settings === "object") ? r.settings : r;
    const enabledIn = h("input", { type: "checkbox", id: "bak-enabled" });
    enabledIn.checked = !!cfg.enabled;
    const timeIn = h("input", { type: "time", id: "bak-time" });
    timeIn.value = String(cfg.time || cfg.schedule_time || "03:00");
    const keepIn = h("input", { type: "number", id: "bak-keep", min: "1", max: "30", style: "width:5.5rem" });
    keepIn.value = String(cfg.keep != null ? cfg.keep : (cfg.keep_days != null ? cfg.keep_days : 7));
    const noteEl = h("p", { class: "inote", role: "status" });
    const listEl = h("div", { id: "bak-list", class: "bak-list" });
    const saveCfg = async () => {
      const keepNum = Math.max(1, Math.min(30, parseInt(keepIn.value || "7", 10) || 7));
      keepIn.value = String(keepNum);
      const body = {
        enabled: !!enabledIn.checked,
        time: timeIn.value || "03:00",
        keep: keepNum,
        tz_offset_min: -new Date().getTimezoneOffset(),
      };
      try {
        const x = await api("/api/backup", "POST", body);
        if (!x || x.error) { noteEl.textContent = "Không lưu được cấu hình sao lưu: " + ((x && x.error) || "lỗi không rõ"); return; }
        noteEl.textContent = "Đã lưu cấu hình sao lưu.";
      } catch (e) {
        if (e && (e.message === "chua_dang_nhap_app" || e.message === "privacy_locked")) return;
        noteEl.textContent = "Không lưu được cấu hình sao lưu: " + ((e && e.message) || e);
      }
    };
    enabledIn.addEventListener("change", saveCfg);
    timeIn.addEventListener("change", saveCfg);
    keepIn.addEventListener("change", saveCfg);
    const runBtn = h("button", { class: "btn sm", type: "button", id: "bak-run-now", onclick: async () => {
      runBtn.disabled = true;
      noteEl.textContent = "Đang sao lưu…";
      try {
        const x = await api("/api/backup/run", "POST", {});
        if (x && x.error) { noteEl.textContent = "Không sao lưu được: " + x.error; return; }
        noteEl.textContent = "Đã tạo bản sao lưu mới.";
        const ref = await api("/api/backup");
        if (ref && !ref.error) drawList(listEl, ref.backups || ref.files || ref.items || [], noteEl);
      } catch (e) {
        noteEl.textContent = "Không sao lưu được: " + ((e && e.message) || e);
      } finally {
        runBtn.disabled = false;
      }
    } }, "Sao lưu ngay");
    drawList(listEl, r.backups || r.files || r.items || [], noteEl);
    put(wrap,
      h("h4", {}, "Sao lưu tự động hằng ngày"),
      h("p", { class: "inote" }, "Tự động đóng gói dữ liệu theo lịch hằng ngày và giữ số bản gần nhất."),
      h("label", { class: "field-row", style: "padding:.5rem 0;border-top:1px solid var(--line);align-items:center;justify-content:space-between" },
        h("span", {}, "Bật sao lưu tự động"), enabledIn),
      h("div", { class: "field-row", style: "padding:.5rem 0;border-top:1px solid var(--line);align-items:center;justify-content:space-between" },
        h("label", { for: "bak-time" }, "Giờ chạy hằng ngày"), timeIn),
      h("div", { class: "field-row", style: "padding:.5rem 0;border-top:1px solid var(--line);align-items:center;justify-content:space-between" },
        h("label", { for: "bak-keep" }, "Giữ tối đa (ngày/bản)"), keepIn),
      h("div", { class: "field-row", style: "margin-top:.625rem;gap:.5rem" }, runBtn),
      listEl,
      noteEl);
  };
  load();
  return wrap;
}
// «Thiết bị của máy này»: mic/camera/loa của máy đang mở WebUI (macOS, Windows, điện thoại). Nhãn thiết bị chỉ hiện sau khi cấp quyền một lần.
async function requestMediaPermission() {
  let st;
  try { st = await navigator.mediaDevices.getUserMedia({ audio: true, video: true }); }
  catch (e) {
    if (e && (e.name === "NotFoundError" || e.name === "OverconstrainedError")) st = await navigator.mediaDevices.getUserMedia({ audio: true });
    else throw e;
  }
  st.getTracks().forEach((t) => t.stop());
}
async function setBrowserDevices() {
  const dev = await listDevices(), labeled = [...dev.mic, ...dev.cam].some((d) => !/^(Mic|Camera) \d+$/.test(d.label));
  const rows = [deviceRow("Mic của máy này", "mic", dev.mic), deviceRow("Camera của máy này", "cam", dev.cam)];
  if (dev.spk.length && typeof AudioContext !== "undefined" && "setSinkId" in AudioContext.prototype) rows.push(deviceRow("Loa của máy này", "spk", dev.spk));
  const ask = labeled || !(navigator.mediaDevices && navigator.mediaDevices.getUserMedia) ? null : h("button", { class: "btn sm", type: "button", onclick: async () => {
    try { await requestMediaPermission(); } catch (e) { toast("Chưa được cấp quyền: " + ((e && e.name === "NotAllowedError") ? "hãy cho phép mic/camera cho trang này (macOS: Cài đặt hệ thống → Quyền riêng tư)." : (e.message || e)), 7000); }
    renderSettings();
  } }, "Cho phép để hiện tên thiết bị");
  return section("set-browser-dev", "Thiết bị của máy này",
    h("p", { class: "inote" }, "Dùng cho «Mic máy này», «Camera máy này» và «Nghe trên máy này» trong cuộc gọi. Lựa chọn nhớ riêng trên trình duyệt này; thiết bị đã rút ra thì tự về mặc định."),
    micInsecure() ? h("p", { class: "notice bad" }, micBlockedMsg()) : null, ask, ...rows);
}
async function setMacCallDevices() {
  const dev = await listDevices(true), labeled = [...dev.mic, ...dev.cam].some((d) => !/^(Mic|Camera) \d+$/.test(d.label));
  const ask = labeled || !(navigator.mediaDevices && navigator.mediaDevices.getUserMedia) ? null : h("button", { class: "btn sm", type: "button", onclick: async () => {
    try { await requestMediaPermission(); } catch (e) { toast("Chưa được cấp quyền: " + ((e && e.name === "NotAllowedError") ? "hãy cho phép mic/camera cho trang này (macOS: Cài đặt hệ thống → Quyền riêng tư)." : (e.message || e)), 7000); }
    renderSettings("set-calls");
  } }, "Cho phép để hiện tên thiết bị");
  const refresh = h("button", { class: "btn sm", type: "button", onclick: () => renderSettings("set-calls") }, "Làm mới danh sách");
  return section("set-browser-dev", "Thiết bị gọi",
    h("p", { class: "inote" }, "Chọn mic, loa và camera dùng cho cuộc gọi trên máy Mac. Ở chế độ Tự động, app ưu tiên thiết bị tích hợp của máy Mac rồi mới tới thiết bị USB; nếu thiết bị đổi mã sẽ tự nhận lại theo tên."),
    micInsecure() ? h("p", { class: "notice bad" }, micBlockedMsg()) : null,
    deviceRow("Mic", "mic", dev.mic),
    deviceRow("Loa", "spk", dev.spk),
    deviceRow("Camera", "cam", dev.cam),
    h("div", { class: "field-row", style: "gap:.5rem;margin-top:.5rem;flex-wrap:wrap" }, ask, refresh));
}
async function setCalls() {
  if (isMacDesktop()) return await setMacCallDevices();
  const r = await api("/api/settings/devices" + (S.devClient ? "?client=" + S.devClient : ""));
  if (r && r.error) throw new Error(r.error);
  const d = (r && r.devices) || {}, v = d.video || {}, note = h("p", { class: "inote", role: "status" });
  const KIND = { web: "Web (Qua Web)", pc: "PC (Ralo PC)" }, cur = (r && r.client) || "pc", act = (r && r.active) || cur;
  const txt = (id, label, val, ph) => h("div", { class: "field" }, h("label", { for: id }, label), h("input", { type: "text", id, value: val || "", placeholder: ph || "", spellcheck: "false", autocomplete: "off" }));
  const num = (id, label, val, min, max, step) => h("div", { class: "field" }, h("label", { for: id }, label), h("input", { type: "number", id, value: String(val), min, max, step }));
  const chk = (id, label, val) => h("label", { class: "chk" }, h("input", { type: "checkbox", id, checked: !!val }), label);
  const gainDb = (pct) => { const p = +pct || 0; return p <= 0 ? "giữ nguyên (0 dB)" : (20 * Math.log10(p / 100) >= 0 ? "+" : "") + (20 * Math.log10(p / 100)).toFixed(1).replace(".", ",") + " dB"; };
  const gainField = (id, label, val) => { const inp = h("input", { type: "number", id, value: String(val), min: 0, max: 300, step: 5 }), out = h("span", { class: "inote", "aria-live": "polite" }, gainDb(val));
    inp.addEventListener("input", () => { out.textContent = gainDb(inp.value); });
    return h("div", { class: "field" }, h("label", { for: id }, label + " (%, 0 = giữ nguyên · tối đa 300)"), h("div", { style: "display:flex;gap:.5rem;align-items:center" }, inp, out)); };
  const fmt = h("select", { id: "dev-mic-format" }, h("option", { value: "auto", selected: (d.mic_format || "auto") === "auto" }, "Tự nhận (rtsp, http, tệp)"), h("option", { value: "s16le16k", selected: d.mic_format === "s16le16k" }, "PCM16 mono 16 kHz thô (mic loa R1)"));
  const save = async () => {
    const g = (id) => $(id), body = { mic_url: g("dev-mic-url").value.trim(), mic_format: g("dev-mic-format").value, auto_mic: g("dev-auto-mic").checked, client: cur, speaker_url: g("dev-speaker-url").value.trim(), echo_guard: g("dev-echo-guard").checked,
      mic_gain: +g("dev-mic-gain").value || 0, speaker_gain: +g("dev-speaker-gain").value || 0,
      echo_delay_min_ms: g("dev-echo-min").value.trim(), echo_delay_max_ms: g("dev-echo-max").value.trim(), echo_ratio: g("dev-echo-ratio").value.trim(),
      camera_url: g("dev-camera-url").value.trim(), auto_video_on_request: g("dev-auto-video").checked, auto_video_delay: +g("dev-auto-delay").value || 0,
      video: { width: +g("dev-width").value, height: +g("dev-height").value, fps: +g("dev-fps").value, bitrate_kbps: +g("dev-bitrate").value } };
    const res = await api("/api/settings/devices", "POST", body);
    note.textContent = res.ok ? "Đã lưu." : "Không lưu được: " + (res.error || "không rõ");
  };
  return h("div", {},
    section("set-login-kind", "Kiểu đăng nhập",
      h("p", { class: "inote" }, "Web và PC là hai phiên Ralo riêng nên mỗi kiểu có bộ cài đặt thiết bị riêng. Đổi kiểu đăng nhập thì app tự dùng bộ của kiểu đó. Chọn kiểu ở dưới để xem hoặc sửa bộ của kiểu ấy (kể cả kiểu chưa đang dùng)."),
      h("div", { class: "seg", role: "group" }, ["web", "pc"].map((id) => h("button", { type: "button", "aria-pressed": String(cur === id), onclick: () => { S.devClient = id; renderSettings("set-calls"); } }, KIND[id] + (act === id ? " · đang dùng" : "")))),
      cur !== act ? h("p", { class: "inote", role: "status" }, "Đang xem bộ của kiểu " + KIND[cur] + " — chưa áp dụng vì app đang đăng nhập kiểu " + KIND[act] + ".") : null),
    await setBrowserDevices(),
    section("set-calls", "Mic (tiếng gửi sang bên kia)",
      txt("dev-mic-url", "Nguồn mic (URL)", d.mic_url, "rtsp://… (camera/go2rtc) · http://HA:8123/api/r1_speaker/mic/…?k=… (loa R1) · test"),
      h("div", { class: "field" }, h("label", { for: "dev-mic-format" }, "Định dạng"), fmt),
      chk("dev-auto-mic", "Tự phát mic khi cuộc gọi được nghe máy", d.auto_mic)),
    section("set-audio", "Độ to phần mềm và chống vọng",
      h("p", { class: "inote" }, "Cài đặt mặc định cho mọi cuộc gọi, đặt độc lập với cài đặt của loa R1. Quy tắc/automation và nút −/+ trong cuộc gọi ghi đè khi cần. Home Assistant đổi được cùng các giá trị này (dịch vụ zalo_call.set_app_settings, mục devices) nên hai bên luôn khớp."),
      gainField("dev-mic-gain", "Độ to mic gửi sang bên kia", d.mic_gain || 0),
      gainField("dev-speaker-gain", "Độ to tiếng bên kia ra loa", d.speaker_gain || 0),
      h("div", { class: "grid4" }, num("dev-echo-min", "Vọng trễ từ (ms)", d.echo_delay_min_ms == null ? "" : d.echo_delay_min_ms, 0, 3000, 10), num("dev-echo-max", "đến (ms)", d.echo_delay_max_ms == null ? "" : d.echo_delay_max_ms, 0, 3000, 10),
        num("dev-echo-ratio", "Ngưỡng vọng (×)", d.echo_ratio == null ? "" : d.echo_ratio, 0.5, 10, 0.1)),
      h("p", { class: "inote" }, "Vọng trễ: để trống cả ba ô = theo mặc định của máy chủ (300–750 ms, ngưỡng 2,0); hai ô trễ cùng 0 = tắt. Mic nhỏ hơn «ngưỡng × tiếng loa» trong khoảng trễ bị coi là vọng và không gửi; to hơn (người nhà nói chen) thì cho qua. Loa R1 song công đo được trễ 450–550 ms.")),
    section("set-speaker", "Loa (tiếng bên kia phát ra)",
      txt("dev-speaker-url", "URL bộ đàm (http/https, nhận A-law 8 kHz bằng POST)", d.speaker_url, "http://HA:8123/api/r1_speaker/intercom/…?k=… (loa R1)"),
      chk("dev-echo-guard", "Chống vọng: tạm ngừng gửi mic khi loa đang phát tiếng bên kia (dùng khi mic và loa là cùng một thiết bị)", d.echo_guard),
      h("p", { class: "inote" }, "Để trống = không dùng; loa HA bình thường vẫn do tích hợp Home Assistant điều khiển.")),
    section("set-camera", "Camera (hình gửi sang bên kia)",
      txt("dev-camera-url", "Nguồn camera (URL)", d.camera_url, "rtsp://… (go2rtc, nên dùng luồng -sub) · http(s)://… · test"),
      h("div", { class: "grid4" }, num("dev-width", "Rộng", v.width || 1280, 160, 1280, 2), num("dev-height", "Cao", v.height || 720, 120, 720, 2), num("dev-fps", "Khung/giây", v.fps || 24, 5, 30, 1), num("dev-bitrate", "Kbps", v.bitrate_kbps || 900, 50, 2000, 10)),
      chk("dev-auto-video", "Bên kia xin chuyển sang video: tự đồng ý và phát camera mặc định", d.auto_video_on_request),
      num("dev-auto-delay", "Chờ trước khi tự đồng ý (giây, 0 = ngay)", d.auto_video_delay || 0, 0, 120, 1)),
    h("button", { class: "btn primary", type: "button", onclick: save }, "Lưu cài đặt cuộc gọi"), note);
}
// Tuỳ chỉnh giao diện kiểu Tele (phông, cỡ chữ, màu nhấn, bong bóng, giãn dòng, nền chat): đổi là áp dụng ngay, nhớ theo trình duyệt này.
// Khối chọn phông + phạm vi + cỡ chữ: dùng ở Cài đặt → Giao diện (idp «look-») VÀ ở nút «Aa» trên khung chat (idp «fp-»), cùng một bộ Look.
function fontBlock(idp) {
  const L = Look, cur = L.get(), row = (label, ctl) => h("div", { class: "field" }, h("label", {}, label), ctl);
  // Chọn phông: mỗi dòng hiện bằng CHÍNH phông đó; phông chưa cài trên máy này bị mờ + ghi chú (vẫn chọn được, trình duyệt dùng phông dự phòng cùng họ).
  const fontSel = h("select", { id: idp + "font", "aria-label": "Phông chữ" }, L.OPTS.font.map(([v, t]) => {
    const ok = L.fontAvailable(v), o = h("option", { value: v, selected: v === cur.font }, ok ? t : t + " — chưa cài trên máy này");
    if (L.FONTS[v]) o.style.fontFamily = L.FONTS[v]; if (!ok) o.style.color = "gray"; return o; }));
  const fontPreview = h("p", { class: "look-sample", id: idp + "font-sample", style: "margin:.25rem 0 0;font-size:1.1rem" }, "Xin chào Việt Nam — Aa Ăă Ââ Êê Ôô Ơơ Ưư 0123456789");
  const showFont = () => { fontPreview.style.fontFamily = L.FONTS[fontSel.value] || ""; };
  fontSel.addEventListener("change", () => { L.set({ font: fontSel.value }); showFont(); }); showFont();
  const scope = h("select", { id: idp + "fscope", "aria-label": "Áp dụng phông cho" }, L.OPTS.fscope.map(([v, t]) => h("option", { value: v, selected: v === cur.fscope }, t)));
  scope.addEventListener("change", () => L.set({ fscope: scope.value }));
  const size = h("input", { type: "range", id: idp + "size", min: String(L.SIZE_MIN), max: String(L.SIZE_MAX), step: "1", value: String(cur.size || 15), "aria-label": "Cỡ chữ khung chat" });
  const sizeOut = h("span", { class: "inote", style: "margin-left:.5rem" }, cur.size ? cur.size + " px" : "mặc định");
  size.addEventListener("input", () => { L.set({ size: Number(size.value) }); sizeOut.textContent = size.value + " px"; });
  return [row("Phông chữ", h("div", {}, fontSel, fontPreview)), row("Áp dụng phông cho", scope), row("Cỡ chữ tin nhắn", h("div", {}, size, sizeOut))];
}
// Nút «Aa» trên khung chat (như Tele): bảng nhỏ chọn phông + cỡ chữ ngay tại chỗ, đóng bằng Esc / bấm ra ngoài / bấm Aa lần nữa.
// Màu chữ tin nhắn: Ralo CHỈ nhận đúng 4 mã này (xem src/zalo/rich_text.rs::COLORS) — không phải hex tuỳ ý.
const MSG_COLORS = [["Đỏ", "#db342e"], ["Cam", "#f27806"], ["Vàng", "#f7b503"], ["Xanh lá", "#15a85f"]];
function msgFormatRow() {
  const mk = (kind, glyph, title) => h("button", { type: "button", id: "fmt-" + kind, "aria-pressed": "false", title,
    onmousedown: (e) => { e.preventDefault(); saveComposerSelection($("msg-in")); }, onclick: () => applyComposerFormat(kind) }, glyph);
  const swatch = (hex, label) => h("button", { type: "button", class: "fmt-swatch" + (pendingColor === hex ? " pending" : ""), "data-color": hex, "aria-pressed": String(pendingColor === hex), style: "background:" + hex, "aria-label": "Màu chữ: " + label, title: label,
    onmousedown: (e) => { e.preventDefault(); saveComposerSelection($("msg-in")); }, onclick: () => applyComposerColor(hex) });
  const clearSwatch = h("button", { type: "button", class: "fmt-swatch", style: "background:var(--bg);color:var(--text);font-size:.7rem", "aria-label": "Bỏ màu chữ", title: "Mặc định (bỏ màu)",
    onmousedown: (e) => { e.preventDefault(); saveComposerSelection($("msg-in")); }, onclick: () => applyComposerColor("") }, "✕");
  return h("div", { class: "field" }, h("label", {}, "Định dạng tin nhắn (chọn chữ trước)"),
    h("div", { class: "fmt-row" },
      mk("bold", h("strong", {}, "B"), "Đậm"), mk("italic", h("em", {}, "I"), "Nghiêng"), mk("underline", h("u", {}, "U"), "Gạch chân"),
      ...MSG_COLORS.map(([label, hex]) => swatch(hex, label)), clearSwatch));
}
function toggleFontPop() {
  const old = $("font-pop"), btn = $("btn-font");
  if (old) { if (old._close) old._close(); else { old.remove(); btn.setAttribute("aria-expanded", "false"); } return; }
  if (!window.Look) { toast("Không tải được bộ tuỳ chỉnh giao diện.", 4000); return; }
  const pop = h("div", { id: "font-pop", class: "font-pop", role: "dialog", "aria-label": "Định dạng và phông chữ" }, msgFormatRow(), ...fontBlock("fp-"));
  document.body.append(pop); btn.setAttribute("aria-expanded", "true");
  updateComposerToolbar($("msg-in"));
  const r = btn.getBoundingClientRect(); pop.style.top = Math.min(r.bottom + 6, innerHeight - pop.offsetHeight - 8) + "px";
  const right = Math.max(8, Math.min(innerWidth - r.right, innerWidth - 8 - pop.offsetWidth));   // kẹp lề trái: màn hẹp thì bảng bị đẩy tràn khỏi mép trái
  pop.style.right = right + "px";
  const away = (e) => { if (!pop.contains(e.target) && e.target !== btn && !btn.contains(e.target)) close(); }, esc = (e) => { if (e.key === "Escape") { e.stopPropagation(); close(); btn.focus(); } };
  let awayT = null;
  function close() { if (awayT !== null) { clearTimeout(awayT); awayT = null; } pop.remove(); btn.setAttribute("aria-expanded", "false"); document.removeEventListener("mousedown", away, true); document.removeEventListener("keydown", esc, true); }
  pop._close = close;
  awayT = setTimeout(() => { awayT = null; if (pop.isConnected) document.addEventListener("mousedown", away, true); }, 0); document.addEventListener("keydown", esc, true);
}
function lookControls() {
  if (!window.Look) return h("p", { class: "inote" }, "Không tải được bộ tuỳ chỉnh giao diện.");
  const L = Look, cur = L.get(), row = (label, ctl) => h("div", { class: "field" }, h("label", {}, label), ctl);
  const pick = (key, label) => { const sel = h("select", { id: "look-" + key, "aria-label": label }, L.OPTS[key].map(([v, t]) => h("option", { value: v, selected: v === cur[key] }, t)));
    sel.addEventListener("change", () => L.set({ [key]: sel.value })); return row(label, sel); };

  const preview = h("div", { class: "look-preview", id: "look-preview" },
    h("div", { class: "msg in" },
      h("div", { class: "mcol" },
        h("div", { class: "who" }, "Bạn bè"),
        h("div", { class: "bub" },
          h("div", { class: "quote" },
            h("div", { class: "qwho" }, "Bạn"),
            h("div", { class: "qtxt" }, "Tin nhắn trích dẫn")
          ),
          "Chào ",
          h("button", { type: "button", class: "mention" }, "@bạn"),
          " xem ",
          h("a", { href: "#look-preview", onclick: (e) => e.preventDefault() }, "ralo.app"),
          h("span", { class: "bt" }, "10:25")
        ),
        h("div", { class: "rchips" },
          h("button", { type: "button", class: "rpill mine" },
            h("span", { class: "rx-e" }, "👍"),
            h("b", { class: "rpill-n" }, "2")
          ),
          h("button", { type: "button", class: "rquick", "aria-label": "Thả cảm xúc" }, "+")
        )
      )
    ),
    h("div", { class: "msg out" },
      h("div", { class: "mcol" },
        h("div", { class: "bub" },
          "Ô tin trong suốt nhìn rõ hình nền ",
          h("button", { type: "button", class: "mention" }, "@nhóm"),
          h("span", { class: "bt" }, "10:26")
        )
      )
    )
  );

  const bstyleCur = cur.bubble_style || "solid";
  const balphaCur = typeof cur.bubble_alpha === "number" ? cur.bubble_alpha : 55;
  const alphaIn = h("input", { type: "range", id: "look-balpha", min: "0", max: "100", step: "1", value: String(balphaCur), "aria-label": "Độ đục ô tin kính mờ" });
  alphaIn.value = String(balphaCur);
  const alphaVal = h("span", { id: "look-balpha-val", class: "inote", style: "margin-left:.5rem" }, balphaCur + "%");
  alphaIn.addEventListener("input", () => {
    L.set({ bubble_alpha: Number(alphaIn.value) });
    alphaVal.textContent = alphaIn.value + "%";
  });
  const alphaWrap = h("div", { class: "field", id: "look-balpha-wrap", hidden: bstyleCur !== "glass" },
    h("label", { for: "look-balpha" }, "Độ đục kính mờ"),
    h("div", {}, alphaIn, alphaVal)
  );
  const tsIn = h("input", { type: "checkbox", id: "look-tshadow", checked: Boolean(cur.text_shadow) });
  tsIn.checked = Boolean(cur.text_shadow);
  tsIn.addEventListener("change", () => L.set({ text_shadow: tsIn.checked }));
  const bstyleBtns = [];
  const bstyleSeg = h("div", { class: "seg", id: "look-bstyle", role: "group", "aria-label": "Kiểu ô tin nhắn" },
    (L.OPTS.bubble_style || [["solid", "Đặc"], ["glass", "Kính mờ"], ["clear", "Trong suốt"]]).map(([id, label]) => {
      const btn = h("button", {
        type: "button",
        "data-bstyle": id,
        "aria-pressed": String(bstyleCur === id),
        onclick: () => {
          L.set({ bubble_style: id });
          for (const b of bstyleBtns) b.setAttribute("aria-pressed", String(b.getAttribute("data-bstyle") === id));
          alphaWrap.hidden = id !== "glass";
          tsIn.checked = Boolean(L.get().text_shadow);
        }
      }, label);
      bstyleBtns.push(btn);
      return btn;
    })
  );

  const COLOR_ROWS = [
    ["c_text", "Chữ tin đến", "#141824"],
    ["c_text_out", "Chữ tin của mình", "#141824"],
    ["c_mention", "Thẻ @tag", "#ce422b"],
    ["c_link", "Liên kết", "#2563eb"],
    ["c_quote", "Trích dẫn", "#ce422b"],
    ["c_meta", "Giờ & tên người gửi", "#5c667a"],
    ["c_bubble_in", "Nền ô tin đến", "#ffffff"],
    ["c_bubble_out", "Nền ô tin của mình", "#f8e3df"]
  ];
  const colorGrid = h("div", { class: "look-colors" },
    COLOR_ROWS.map(([k, label, fallback]) => {
      const activeHex = L.strictHex ? L.strictHex(cur[k]) : (cur[k] || "");
      const inp = h("input", { type: "color", id: "look-" + k, value: activeHex || fallback });
      inp.value = activeHex || fallback;
      const valSpan = h("span", { class: "look-cval mono", id: "look-" + k + "-val" }, activeHex || "Theo chủ đề");
      const resetBtn = h("button", { type: "button", class: "btn sm look-creset", id: "look-" + k + "-reset", disabled: !activeHex }, "Theo chủ đề");
      resetBtn.disabled = !activeHex;
      inp.addEventListener("input", () => {
        const next = L.set({ [k]: inp.value });
        valSpan.textContent = next[k] || "Theo chủ đề";
        resetBtn.disabled = !next[k];
      });
      resetBtn.addEventListener("click", () => {
        L.set({ [k]: "" });
        valSpan.textContent = "Theo chủ đề";
        inp.value = fallback;
        resetBtn.disabled = true;
      });
      return h("div", { class: "look-crow" },
        h("label", { for: "look-" + k }, label),
        inp,
        valSpan,
        resetBtn
      );
    })
  );

  const reset = h("button", { class: "btn sm", type: "button", id: "look-reset", onclick: () => { L.reset(); applyScale(); renderSettings(); } }, "Đặt lại giao diện");
  return h("div", { class: "look" },
    preview,
    h("h4", { style: "margin:.75rem 0 .25rem" }, "Ô tin nhắn"),
    row("Kiểu ô tin nhắn", bstyleSeg),
    alphaWrap,
    h("label", { style: "display:flex;gap:.5rem;align-items:center;margin:.25rem 0 .5rem" }, tsIn, "Bóng chữ dễ đọc (khuyên dùng khi trong suốt)"),
    h("h4", { style: "margin:.75rem 0 .25rem" }, "Màu riêng"),
    h("p", { class: "inote" }, "Tách biệt khỏi chủ đề — đổi chủ đề vẫn giữ các màu bạn đã chọn."),
    colorGrid,
    h("h4", { style: "margin:.75rem 0 .25rem" }, "Khung chat"),
    ...fontBlock("look-"), pick("lh", "Giãn dòng"), pick("bubble", "Kiểu bong bóng"), pick("bg", "Nền khung chat"),
    h("h4", { style: "margin:.75rem 0 .25rem" }, "Màu"), pick("accent", "Màu nhấn"),
    h("p", { class: "inote" }, "Kéo mép phải cột danh sách (hoặc mép trái bảng thông tin) để đổi độ rộng; nhấp đúp để về mặc định."), reset);
}
async function setUi() {
  const cur = (window.Look ? Look.get().theme : root.dataset.theme) || "auto", sc = (window.Look && Look.get().fsize) || scalePref() || "auto", ts = await api("/api/settings/theme_sync").catch(() => ({}));
  const fsOpts = (window.Look && Look.OPTS && Look.OPTS.fsize) || [["auto", "Tự động"], ["sm", "Nhỏ"], ["md", "Vừa"], ["lg", "Lớn"], ["xl", "Rất lớn"]];
  return section("set-ui", "Giao diện",
    h("div", { class: "field" }, h("label", {}, "Chế độ màu"), h("div", { class: "seg", role: "group" }, (window.Look ? Look.OPTS.theme : [["auto", "Theo máy"], ["light", "Sáng"], ["dark", "Tối"]]).map(([id, l]) => h("button", { type: "button", "aria-pressed": String(cur === id), onclick: () => { applyTheme(id); renderSettings("set-ui"); } }, l)))),
    h("div", { class: "field" }, h("label", {}, "Cỡ chữ"), h("div", { class: "seg", id: "set-fsize", role: "group", "aria-label": "Cỡ chữ" }, fsOpts.map(([id, l]) => h("button", { type: "button", "data-fsize": id, "aria-pressed": String(sc === id), onclick: () => { setScale(id); renderSettings("set-ui"); } }, l))),
      h("p", { style: "color:var(--muted);margin:.375rem 0 0;font-size:.8rem" }, "Tự động: điện thoại giữ gọn; máy tính và màn rộng tự tăng cỡ chữ dễ đọc. Hiện " + (root.style.fontSize || "tự động") + " · " + (root.dataset.bp === "phone" ? "bố cục điện thoại" : root.dataset.bp === "mid" ? "bố cục vừa" : "bố cục rộng"))),
    lookControls(),
    h("div", { class: "field" }, h("label", {}, "Hình nền khung chat mặc định"), h("button", { class: "btn", type: "button", id: "wp-default", onclick: () => openWallpaperPicker("default") }, "Chọn hình nền…"),
      h("p", { class: "inote" }, "Áp cho mọi cuộc trò chuyện chưa có hình nền riêng. Muốn đặt riêng cho một người/nhóm: mở cuộc trò chuyện → Thông tin → «Hình nền cuộc trò chuyện». Lưu trên máy chủ theo tài khoản.")),
    h("label", { style: "display:flex;gap:.5rem;align-items:center;margin-bottom:.5rem" }, h("input", { type: "checkbox", id: "set-theme-sync", checked: ts.enabled !== false, onchange: async (e) => { const x = await api("/api/settings/theme_sync", "POST", { enabled: e.target.checked }); if (x.error) { e.target.checked = !e.target.checked; toast("Không đổi được: " + x.error, 5000); } } }), "Tự áp chủ đề khi bạn bè đổi chủ đề trò chuyện trên điện thoại (cả hai bên)"),
    (("Notification" in window) || isMacDesktop()) ? h("label", { style: "display:flex;gap:.5rem;align-items:center;margin-bottom:.5rem" }, h("input", { type: "checkbox", id: "set-notify", checked: notifyOn(), onchange: async (e) => { e.target.checked = await setNotifyPref(e.target.checked); } }), isMacDesktop() ? "Thông báo hệ thống macOS khi có tin mới (lúc cửa sổ đang ẩn)" : "Thông báo của trình duyệt khi có tin mới (lúc tab đang ẩn)") : null,
    // P3-5: tự khởi động cùng macOS — chỉ hiện trên app macOS; trạng thái là
    // lần yêu cầu cuối (localStorage), phía Rust không trả trạng thái plist về.
    isMacDesktop() ? h("label", { style: "display:flex;gap:.5rem;align-items:center;margin-bottom:.5rem" }, h("input", { type: "checkbox", id: "set-autostart", checked: autostartOn(), onchange: (e) => { try { localStorage.setItem("zalo-autostart", e.target.checked ? "1" : "0"); } catch (x) { /* bỏ qua */ } postMacIpc({ type: "set_autostart", enabled: e.target.checked }); } }), "Tự khởi động cùng macOS (mở Ralo khi đăng nhập)") : null,
    h("label", { style: "display:flex;gap:.5rem;align-items:center;margin-bottom:.5rem" }, h("input", { type: "checkbox", checked: S.sound, onchange: (e) => { S.sound = e.target.checked; try { localStorage.setItem("zalo-sound", S.sound ? "1" : "0"); } catch (x) { /* bỏ qua */ } } }), "Phát tiếng báo khi có tin mới lúc tab đang ẩn và khi có cuộc gọi đến"),
    (() => {
      const qh = typeof getQuietHours === "function" ? getQuietHours() : { enabled: false, from: "22:00", to: "07:00" };
      const enEl = h("input", { type: "checkbox", id: "set-quiet-enabled", checked: !!qh.enabled });
      const fromEl = h("input", { type: "time", id: "set-quiet-from", value: qh.from, "aria-label": "Giờ yên tĩnh từ" });
      const toEl = h("input", { type: "time", id: "set-quiet-to", value: qh.to, "aria-label": "Giờ yên tĩnh đến" });
      enEl.addEventListener("change", () => setQuietHours({ enabled: enEl.checked }));
      fromEl.addEventListener("change", () => {
        const next = setQuietHours({ from: fromEl.value });
        fromEl.value = next.from;
      });
      toEl.addEventListener("change", () => {
        const next = setQuietHours({ to: toEl.value });
        toEl.value = next.to;
      });
      return h("div", { class: "field quiet-hours" },
        h("label", { style: "display:flex;gap:.5rem;align-items:center" }, enEl, "Giờ yên tĩnh (tắt thông báo & âm thanh, vẫn đếm số chưa đọc)"),
        h("div", { class: "quiet-hours-row" },
          h("span", {}, "Từ"), fromEl, h("span", {}, "đến"), toEl),
        h("p", { class: "inote" }, "Hỗ trợ khung giờ qua nửa đêm (ví dụ 22:00 đến 07:00)."));
    })(),
    (() => {
      const domIn = h("input", {
        type: "text",
        id: "set-public-domain",
        value: getPublicDomain(),
        placeholder: "ralo.home-labs.io.vn",
        autocomplete: "off",
        spellcheck: "false",
        inputmode: "url",
        "aria-label": "Tên miền công khai",
      });
      const domSave = h("button", { class: "btn sm primary", type: "button", id: "set-public-domain-save" }, "Lưu");
      const domErr = h("p", { class: "notice bad", id: "set-public-domain-err", role: "alert", hidden: true });
      const commitPublicDomain = async () => {
        domErr.hidden = true;
        domErr.textContent = "";
        domSave.disabled = true;
        let res;
        try {
          res = await savePublicDomain(domIn.value);
        } finally {
          domSave.disabled = false;
        }
        if (!res || !res.ok) {
          const errCode = res && res.error ? res.error : "loi_luu";
          domErr.textContent = errCode === "ten_mien_khong_hop_le"
            ? "Tên miền không hợp lệ — chỉ nhập tên miền (vd ralo.home-labs.io.vn), không kèm https://, cổng hay đường dẫn."
            : errCode === "chi_quan_tri"
              ? "Chỉ quản trị viên mới được đổi tên miền công khai."
              : ("Không lưu được: " + errCode);
          domErr.hidden = false;
          return;
        }
        domIn.value = res.value || "";
        domErr.hidden = true;
        domErr.textContent = "";
      };
      domSave.addEventListener("click", commitPublicDomain);
      domIn.addEventListener("keydown", (e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          commitPublicDomain();
        }
      });
      domIn.addEventListener("input", () => {
        if (!domErr.hidden) {
          domErr.hidden = true;
          domErr.textContent = "";
        }
      });
      return h("div", { class: "field" },
        h("label", { for: "set-public-domain" }, "Tên miền công khai"),
        h("div", { class: "field-row" }, domIn, domSave),
        domErr,
        h("p", { class: "inote" }, "Dùng khi truy cập qua tên miền/Tunnel; để trống = dùng địa chỉ đang mở."));
    })());
}
async function setAi() {
  if (typeof window !== "undefined" && window.RaloAiSettings && typeof window.RaloAiSettings.renderAiSettings === "function") {
    return window.RaloAiSettings.renderAiSettings({ h, svg, api, apiForm, toast, uiConfirm, put, section, S, renderSettings });
  }
  return section("set-ai", "AI & API Keys", h("p", { class: "notice bad" }, "Không tải được mô-đun cài đặt AI."));
}
function openFeaturesMenu(anchorEl) {
  if (typeof window !== "undefined" && window.RaloAiSettings && typeof window.RaloAiSettings.openFeaturesMenu === "function") {
    return window.RaloAiSettings.openFeaturesMenu({
      h, svg, toast, S, setTab, openSettings, closePop,
      unreadTotal: () => (typeof unreadTotal === "function" ? unreadTotal() : 0),
      hasCloudTab: () => Boolean(document.querySelector('.rail-btn[data-tab="cloud"]') || (typeof findCloudRow === "function" && findCloudRow())),
    }, anchorEl || $("btn-features"));
  }
  return null;
}
function fillComposerDraft(text) {
  const ed = $("msg-in");
  if (!ed) return;
  clearComposer();
  insertPlainTextAtCursor(ed, String(text || ""));
  updateSendButtons();
}
async function setWebhook() {
  let wh = S.webhooks; try { const r = await api("/api/webhooks"); if (r && !r.error) { wh = r; S.webhooks = r; } } catch (e) { /* giữ */ }
  const kinds = [["message", "Tin nhắn"], ["group_event", "Sự kiện nhóm"], ["reaction", "Cảm xúc"], ["call", "Cuộc gọi"]], ins = {}, ens = {};
  return section("set-webhook", "Webhook (Home Assistant, n8n…)",
    h("p", { style: "color:var(--muted);margin:0 0 .75rem;font-size:.85rem" }, "App gửi sự kiện JSON tới các địa chỉ này. Tin nhắn có kèm tên người gửi (sender_name) và cờ người lạ (is_stranger). Tích hợp Home Assistant “Ralo Call” tự điền khi được thêm."),
    ...kinds.map(([k, label]) => {
      ins[k] = h("input", { type: "url", id: "wh-" + k, value: (wh && wh[k + "_webhook_url"]) || "", placeholder: "http://…" });
      ens[k] = h("input", { type: "checkbox", id: "wh-en-" + k, checked: !wh || wh[k + "_enabled"] !== false, "aria-label": "Bật " + label });
      return h("div", { class: "field" }, h("label", { for: "wh-" + k }, label), h("div", { class: "field-row" }, ins[k], ens[k], h("button", { class: "btn sm", type: "button", onclick: async () => {
        const r = await api("/api/webhooks/test", "POST", { kind: k });
        const msg = r.error ? "Gửi thử lỗi: " + r.error
          : (r.dispatched || r.ok) ? "Gửi thử thành công (HTTP " + (r.status || 200) + ")."
          : r.reason === "no_url" ? "Chưa có địa chỉ webhook — nhập URL và Lưu trước."
          : r.reason === "disabled" ? "Webhook loại này đang tắt."
          : "Gửi thử thất bại" + (r.status ? " (HTTP " + r.status + ")" : "") + ".";
        toast(msg, 4500);
      } }, "Gửi thử")));
    }),
    h("button", { class: "btn primary", type: "button", onclick: async () => { const cfg = {}; for (const [k] of kinds) { cfg[k + "_webhook_url"] = ins[k].value.trim(); cfg[k + "_enabled"] = ens[k].checked; } const r = await api("/api/webhooks", "POST", cfg); toast(r.error ? "Lưu lỗi: " + r.error : "Đã lưu webhook"); } }, "Lưu webhook"));
}
async function setProxy() {
  const px = await api("/api/proxy"), pUrl = h("input", { type: "text", id: "px-url", placeholder: "http://user:mật-khẩu@địa-chỉ:cổng", autocomplete: "off" }), pName = h("input", { type: "text", id: "px-name", placeholder: "Tên gợi nhớ (không bắt buộc)" });
  const pAct = async (body, okMsg) => { const r = await api("/api/proxy", "POST", body); if (r.error) return toast(r.error, 5000); if (okMsg) toast(okMsg); renderSettings("set-proxy"); };
  return section("set-proxy", "Proxy ra Ralo",
    h("p", { style: "color:var(--muted);margin:0 0 .75rem;font-size:.85rem" }, "Chỉ áp cho kết nối HTTPS tới Ralo (nhắn tin, danh bạ, báo hiệu gọi). Tiếng cuộc gọi (UDP) không đi qua proxy HTTP. Đổi proxy là đổi địa chỉ IP ra ngoài, Ralo có thể yêu cầu xác nhận lại."),
    !px.items || !px.items.length ? h("p", { style: "margin:0 0 .75rem" }, "Chưa có proxy nào. Đang đi thẳng ra Internet.") :
      h("div", {}, px.items.map((p) => h("div", { class: "prow" }, h("div", { class: "pmain" }, h("div", { style: "font-weight:500" }, p.name || p.display, p.id === px.active ? h("span", { class: "pill ok", style: "margin-left:.5rem" }, "đang dùng") : null), h("div", { class: "mono", style: "color:var(--muted)" }, p.display + (p.has_auth ? " · có tài khoản" : ""))),
        h("button", { class: "btn sm", type: "button", onclick: async () => { const r = await api("/api/proxy", "POST", { action: "test", id: p.id }); toast(r.ok ? "Proxy thông: HTTP " + r.status + " · " + r.ms + " ms" : "Proxy lỗi: " + (r.error || "không rõ"), 5000); } }, "Thử"),
        p.id === px.active ? h("button", { class: "btn sm", type: "button", onclick: () => pAct({ action: "deactivate" }, "Đã tắt proxy") }, "Tắt") : h("button", { class: "btn sm", type: "button", onclick: () => pAct({ action: "activate", id: p.id }, "Đã bật proxy") }, "Dùng"),
        h("button", { class: "btn sm danger", type: "button", onclick: async () => { if (await uiConfirm("Xoá proxy này?")) pAct({ action: "remove", id: p.id }); } }, "Xoá")))),
    h("div", { class: "field", style: "margin-top:.75rem" }, h("label", { for: "px-url" }, "Thêm proxy"), pUrl), h("div", { class: "field" }, pName),
    h("button", { class: "btn primary", type: "button", onclick: () => { if (!pUrl.value.trim()) return toast("Nhập địa chỉ proxy"); pAct({ action: "add", url: pUrl.value.trim(), name: pName.value.trim() }, "Đã thêm proxy"); } }, "Thêm"));
}
// Chẩn đoán: báo cáo chữ (phiên bản, kiểm chứng chỉ HTTPS, danh bạ, nhật ký gần nhất — đã che bí mật) để sao chép / tải về gửi người hỗ trợ; không cần Terminal.
async function setDiag() {
  const pre = h("pre", { class: "mono", style: "max-height:55vh;overflow:auto;white-space:pre-wrap;word-break:break-all;font-size:.75rem;padding:.75rem;border:1px solid var(--line, #ddd);border-radius:.5rem;margin:.75rem 0" }, "Đang thu thập…");
  let text = "";
  const load = async () => { pre.textContent = "Đang thu thập… (kiểm tra mạng tới Ralo, tối đa vài giây)"; const r = await api("/api/diagnostics"); text = r.text || ""; pre.textContent = text || (r.error ? "Lỗi: " + r.error : "Trống"); };
  const copy = async () => { try { await navigator.clipboard.writeText(text); toast("Đã sao chép"); } catch (e) { const range = document.createRange(); range.selectNodeContents(pre); const sel = getSelection(); sel.removeAllRanges(); sel.addRange(range); toast("Đã chọn sẵn toàn bộ chữ: bấm Cmd+C để sao chép", 5000); } };
  const save = () => { const url = URL.createObjectURL(new Blob([text], { type: "text/plain;charset=utf-8" })); const a = h("a", { href: url, download: "zalo-call-chan-doan.txt" }); document.body.append(a); a.click(); a.remove(); setTimeout(() => URL.revokeObjectURL(url), 10000); };
  load();
  return section("set-diag", "Chẩn đoán",
    h("p", { style: "color:var(--muted);margin:0 0 .5rem;font-size:.85rem" }, "Bấm «Sao chép» rồi dán cho người hỗ trợ. Mật khẩu, token, cookie đã được che; tên và nội dung tin nhắn không có trong báo cáo."),
    h("div", { class: "field-row", style: "flex-wrap:wrap" },
      h("button", { class: "btn primary", type: "button", onclick: copy }, "Sao chép"),
      h("button", { class: "btn", type: "button", onclick: save }, "Tải về"),
      h("button", { class: "btn", type: "button", onclick: load }, "Làm mới")),
    pre);
}
async function setSecurity() {
  const sec = await api("/api/security");
  if (sec && sec.error) throw new Error(sec.error);
  return section("set-security", "Bảo mật",
    h("dl", { class: "kv" }, h("dt", {}, "Tài khoản app"), h("dd", {}, sec.app_user || ""), h("dt", {}, "Thiết bị đang đăng nhập"), h("dd", {}, String(sec.sessions)), h("dt", {}, "Hạn phiên"), h("dd", {}, (sec.session_hours || "?") + " giờ"),
      h("dt", {}, "Chặn dò mật khẩu"), h("dd", {}, "sai " + (sec.login_max_fails || 5) + " lần thì khoá địa chỉ 15 phút" + (sec.blocked_ips ? " · đang khoá " + sec.blocked_ips + " địa chỉ" : "")),
      h("dt", {}, "Đổi mật khẩu"), h("dd", {}, "ở mục Tài khoản")),
    h("div", { class: "field-row", style: "margin-top:.75rem;flex-wrap:wrap" },
      h("button", { class: "btn", type: "button", onclick: async () => { const r = await api("/api/security", "POST", { action: "revoke_others" }); if (r && r.error) return toast("Lỗi: " + r.error, 5000); toast("Đã đăng xuất " + (r.revoked || 0) + " thiết bị khác"); renderSettings("set-security"); } }, "Đăng xuất thiết bị khác"),
      (isMacDesktop() || (S.status && S.status.native_app) ? null : h("button", { class: "btn", type: "button", onclick: async () => { const r = await api("/api/security", "POST", { action: "revoke_all" }); if (r && r.error) return toast("Lỗi: " + r.error, 5000); location.href = (window.__zIng || "") + "/login"; } }, "Đăng xuất mọi thiết bị")),
      (S.privacy && S.privacy.enabled ? h("button", { class: "btn", type: "button", onclick: async () => { await fetch("/api/privacy/lock", { method: "POST" }); location.reload(); } }, "🔒 Khoá màn hình") : null),
      h("button", { class: "btn danger", type: "button", onclick: async () => { if (await uiConfirm("Đăng xuất Ralo? Phải quét lại QR để vào lại.")) { const r = await api("/api/zalo/logout", "POST"); if (r && r.error) return toast("Lỗi: " + r.error, 5000); S.qrClient = null; location.reload(); } } }, "Đăng xuất Ralo (xoá phiên QR)")));
}

// ---- Tìm nhanh hội thoại (Ctrl/Cmd+K) & Bảng phím tắt dùng chung --------------------------------------------------
let _qsEl = null, _qsPrevFocus = null, _qsItems = [], _qsIdx = 0, _qsQuery = "";
function isTypingElement(el) {
  return Boolean(el && (/^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName || "") || el.isContentEditable));
}
function isQuickSwitcherBlocked() {
  const qr = $("qr");
  if (qr && !qr.hidden) return true;
  if ($("privacy-lock")) return true;
  return false;
}
function quickSwitcherItems(rawQuery) {
  const q = plain(String(rawQuery || "").trim());
  const convs = Object.values(S.conv || {}).filter((c) => c.count !== 0 || isCloudRow(c));
  convs.sort((a, b) => {
    const pinDiff = isPinnedConv(b) - isPinnedConv(a);
    if (pinDiff) return pinDiff;
    const ra = convRow(a), rb = convRow(b);
    const cloudPinDiff = (isCloudRow(rb) && isPinnedConv(b)) - (isCloudRow(a) && isPinnedConv(a));
    if (cloudPinDiff) return cloudPinDiff;
    return (b.last_ts || 0) - (a.last_ts || 0);
  });
  const have = new Set();
  const out = [];
  for (const c of convs) {
    const row = convRow(c);
    const key = rowKey(row);
    have.add(key);
    const name = convName(c);
    const sub = convSubtitle(c, row) || (row.type === "group" ? "Nhóm" : specialKindLabel(row));
    if (q && !matchesQuery(row, q, [name, c.last_text, sub].filter(Boolean).join(" "))) continue;
    out.push({ id: row.id, type: row.type, key, name, sub, row, isConv: true });
    if (out.length >= 30) return out;
  }
  const extra = allRows()
    .map((r, idx) => ({ r, idx, rk: rankOfRow(r) }))
    .filter(({ r }) => !have.has(rowKey(r)) && (!q || matchesQuery(r, q)))
    .sort((a, b) => (a.rk - b.rk) || (a.idx - b.idx));
  for (const { r } of extra) {
    const name = displayName(r);
    const sub = r.type === "group" ? "Nhóm" : (r.description || specialKindLabel(r) || ("Bạn bè · " + r.id));
    out.push({ id: r.id, type: r.type, key: rowKey(r), name, sub, row: r, isConv: false });
    if (out.length >= 30) break;
  }
  return out;
}
function isBlockingModalOpen() {
  if (isQuickSwitcherBlocked()) return true;
  if ($("ui-modal-dlg") || $("report-dlg") || $("rx-sheet")) return true;
  return false;
}
function renderQuickSwitcherList() {
  const listEl = $("qs-list");
  if (!listEl) return;
  _qsItems = quickSwitcherItems(_qsQuery);
  if (!_qsItems.length) {
    _qsIdx = 0;
    listEl.replaceChildren(h("p", { class: "inote qs-empty" }, "Không tìm thấy hội thoại nào."));
    return;
  }
  if (_qsIdx < 0) _qsIdx = 0;
  if (_qsIdx >= _qsItems.length) _qsIdx = _qsItems.length - 1;
  let activeBtn = null;
  listEl.replaceChildren(..._qsItems.map((it, idx) => {
    const active = idx === _qsIdx;
    const btn = h("button", {
      type: "button",
      class: "fwd-row qs-item" + (active ? " active" : ""),
      role: "option",
      "aria-selected": active ? "true" : "false",
      onclick: () => { closeQuickSwitcher(false); openThread(it.row); },
    },
      avatar(it.row),
      h("div", { class: "row-main" },
        h("div", { class: "row-name" }, it.name),
        it.sub ? h("div", { class: "row-sub" }, it.sub) : null));
    if (active) activeBtn = btn;
    return btn;
  }));
  if (activeBtn && typeof activeBtn.scrollIntoView === "function") activeBtn.scrollIntoView({ block: "nearest" });
}
function moveQuickSwitcher(delta) {
  if (!_qsItems.length) return;
  _qsIdx = (_qsIdx + delta + _qsItems.length) % _qsItems.length;
  renderQuickSwitcherList();
}
function confirmQuickSwitcher() {
  if (!_qsItems.length) return;
  const pick = _qsItems[_qsIdx] || _qsItems[0];
  if (!pick) return;
  closeQuickSwitcher(false);
  openThread(pick.row);
}
function closeQuickSwitcher(restoreFocus) {
  const el = _qsEl || $("quick-switcher");
  if (el && el.remove) el.remove();
  _qsEl = null;
  _qsItems = [];
  _qsIdx = 0;
  _qsQuery = "";
  const prev = _qsPrevFocus;
  _qsPrevFocus = null;
  if (restoreFocus !== false && prev && typeof prev.focus === "function" && prev.isConnected !== false) {
    prev.focus();
  }
}
function openQuickSwitcher() {
  if (isQuickSwitcherBlocked()) return false;
  if (_qsEl && _qsEl.isConnected !== false) {
    const inp = $("qs-input");
    if (inp && inp.focus) inp.focus();
    return true;
  }
  _qsPrevFocus = document.activeElement && document.activeElement !== document.body ? document.activeElement : null;
  _qsQuery = "";
  _qsIdx = 0;
  const inp = h("input", { id: "qs-input", type: "search", placeholder: "Tìm nhanh hội thoại hoặc bạn bè…", autocomplete: "off", "aria-label": "Tìm nhanh hội thoại" });
  const listEl = h("div", { id: "qs-list", class: "fwd-list qs-list", role: "listbox", "aria-label": "Kết quả hội thoại" });
  inp.addEventListener("input", () => {
    _qsQuery = inp.value;
    _qsIdx = 0;
    renderQuickSwitcherList();
  });
  inp.addEventListener("keydown", (e) => {
    if (e.isComposing || e.keyCode === 229) return;
    if ((e.ctrlKey || e.metaKey) && !e.altKey && (e.key || "").toLowerCase() === "k") {
      e.preventDefault();
      if (e.stopPropagation) e.stopPropagation();
      closeQuickSwitcher(true);
      return;
    }
    if (dispatchShortcut("quick-switcher", e, { typing: false }) && e.stopPropagation) {
      e.stopPropagation();
    }
  });
  const dlg = h("div", {
    id: "quick-switcher",
    class: "fwd-dlg qs-dlg",
    role: "dialog",
    "aria-modal": "true",
    "aria-label": "Tìm nhanh hội thoại",
    onclick: (e) => { if (e.target === dlg) closeQuickSwitcher(true); },
  },
    h("div", { class: "fwd-box qs-box" },
      h("div", { class: "fwd-t" }, "Chuyển nhanh hội thoại"),
      inp,
      listEl,
      h("div", { class: "qs-hint" }, "↑ ↓ chọn · Enter mở · Esc đóng")));
  _qsEl = dlg;
  document.body.append(dlg);
  renderQuickSwitcherList();
  if (inp.focus) inp.focus();
  return true;
}
function toggleQuickSwitcher() {
  if (_qsEl && _qsEl.isConnected !== false) { closeQuickSwitcher(true); return false; }
  return openQuickSwitcher();
}
function handleGlobalEscape(e) {
  if (S.cm.devMenu) { e.preventDefault(); S.cm.devMenu = ""; renderCallCard(); return true; }
  if (S.vv && (isVideoFullscreen(S.vv) || S.vv.expanded)) { e.preventDefault(); exitVideoZoom(S.vv); return true; }
  if (S.chatSvcOpen) { closeChatSvcPanel(); return true; }
  if (S.composerSvcAction) { closeComposerSvcForm(); return true; }
  if (S.chatSearch.open) { closeChatSearch(); return true; }
  if (document.activeElement === $("q")) { $("q").value = ""; S.q = ""; renderList(); $("q").blur(); return true; }
  return false;
}
const SHORTCUTS = [
  { id: "quick_switcher", scope: "global", group: "Điều hướng", keys: ["Ctrl/Cmd", "K"], label: "Mở / đóng tìm nhanh hội thoại", key: "k", ctrlOrMeta: true, shift: false, allowInInput: true, run: (e) => { if (isQuickSwitcherBlocked()) return false; e.preventDefault(); toggleQuickSwitcher(); } },
  { id: "focus_list_search", scope: "global", group: "Điều hướng", keys: ["/"], label: "Tìm nhanh trong danh sách bên trái", key: "/", ctrlOrMeta: false, shift: false, allowInInput: false, when: () => !isBlockingModalOpen() && LIST_TABS.has(S.tab), run: (e) => { e.preventDefault(); $("q").focus(); } },
  { id: "open_shortcuts", scope: "global", group: "Điều hướng", keys: ["?"], label: "Mở bảng phím tắt", key: "?", ctrlOrMeta: false, allowInInput: false, when: () => !isBlockingModalOpen(), run: (e) => { e.preventDefault(); openSettings("shortcuts"); } },
  { id: "global_escape", scope: "global", group: "Điều hướng", keys: ["Esc"], label: "Đóng hộp thoại, menu hoặc thu nhỏ khung video", key: "escape", ctrlOrMeta: false, shift: false, allowInInput: true, run: (e) => handleGlobalEscape(e) },
  { id: "qs_down", scope: "quick-switcher", group: "Tìm nhanh hội thoại (Ctrl/Cmd+K)", keys: ["↓"], label: "Chọn hội thoại tiếp theo", key: "arrowdown", ctrlOrMeta: false, allowInInput: true, run: (e) => { e.preventDefault(); moveQuickSwitcher(1); } },
  { id: "qs_up", scope: "quick-switcher", group: "Tìm nhanh hội thoại (Ctrl/Cmd+K)", keys: ["↑"], label: "Chọn hội thoại trước đó", key: "arrowup", ctrlOrMeta: false, allowInInput: true, run: (e) => { e.preventDefault(); moveQuickSwitcher(-1); } },
  { id: "qs_enter", scope: "quick-switcher", group: "Tìm nhanh hội thoại (Ctrl/Cmd+K)", keys: ["Enter"], label: "Mở hội thoại đang chọn", key: "enter", ctrlOrMeta: false, allowInInput: true, run: (e) => { e.preventDefault(); confirmQuickSwitcher(); } },
  { id: "qs_esc", scope: "quick-switcher", group: "Tìm nhanh hội thoại (Ctrl/Cmd+K)", keys: ["Esc"], label: "Đóng hộp tìm nhanh", key: "escape", ctrlOrMeta: false, allowInInput: true, run: (e) => { e.preventDefault(); closeQuickSwitcher(true); } },
  { id: "open_chat_search", scope: "global", group: "Tìm tin nhắn trong hội thoại", keys: ["Ctrl/Cmd", "F"], label: "Mở thanh tìm tin nhắn trong hội thoại đang xem", key: "f", ctrlOrMeta: true, shift: false, allowInInput: true, when: () => S.tab === "chats" && !!S.cur, run: (e) => { e.preventDefault(); openChatSearch(); } },
  { id: "cs_prev", scope: "chat-search", group: "Tìm tin nhắn trong hội thoại", keys: ["Enter"], label: "Nhảy tới kết quả cũ hơn", key: "enter", ctrlOrMeta: false, shift: false, allowInInput: true, run: (e) => { e.preventDefault(); stepChatSearch(-1); } },
  { id: "cs_next", scope: "chat-search", group: "Tìm tin nhắn trong hội thoại", keys: ["Shift", "Enter"], label: "Nhảy tới kết quả mới hơn", key: "enter", ctrlOrMeta: false, shift: true, allowInInput: true, run: (e) => { e.preventDefault(); stepChatSearch(1); } },
  { id: "cs_esc", scope: "chat-search", group: "Tìm tin nhắn trong hội thoại", keys: ["Esc"], label: "Đóng thanh tìm tin nhắn", key: "escape", ctrlOrMeta: false, allowInInput: true, run: (e) => { e.preventDefault(); closeChatSearch(); } },
  { id: "fmt_bold", scope: "composer", group: "Soạn tin nhắn", keys: ["Ctrl/Cmd", "B"], label: "In đậm chữ đang chọn", key: "b", ctrlOrMeta: true, shift: false, allowInInput: true, run: (e) => { e.preventDefault(); applyComposerFormat("bold"); } },
  { id: "fmt_italic", scope: "composer", group: "Soạn tin nhắn", keys: ["Ctrl/Cmd", "I"], label: "In nghiêng chữ đang chọn", key: "i", ctrlOrMeta: true, shift: false, allowInInput: true, run: (e) => { e.preventDefault(); applyComposerFormat("italic"); } },
  { id: "fmt_underline", scope: "composer", group: "Soạn tin nhắn", keys: ["Ctrl/Cmd", "U"], label: "Gạch chân chữ đang chọn", key: "u", ctrlOrMeta: true, shift: false, allowInInput: true, run: (e) => { e.preventDefault(); applyComposerFormat("underline"); } },
  { id: "send_msg", scope: "composer", group: "Soạn tin nhắn", keys: ["Enter"], label: "Gửi tin nhắn", key: "enter", ctrlOrMeta: false, shift: false, allowInInput: true, run: (e) => { e.preventDefault(); sendText(); } },
  { id: "newline_msg", scope: "composer", group: "Soạn tin nhắn", keys: ["Shift", "Enter"], label: "Xuống dòng khi soạn tin", key: "enter", ctrlOrMeta: false, shift: true, allowInInput: true, run: () => false },
  { id: "composer_slash", scope: "composer", group: "Soạn tin nhắn", keys: ["/"], label: "Gõ / ở đầu từ để mở gợi ý tin nhắn nhanh hoặc dịch vụ", key: "/", ctrlOrMeta: false, allowInInput: true, when: () => false },
  { id: "lb_prev", scope: "lightbox", group: "Xem ảnh (Lightbox)", keys: ["←"], label: "Xem ảnh trước", key: "arrowleft", ctrlOrMeta: false, allowInInput: true, when: (ctx) => !!(ctx && ctx.items && ctx.items.length > 1), run: (e, ctx) => { e.preventDefault(); ctx.step(-1); } },
  { id: "lb_next", scope: "lightbox", group: "Xem ảnh (Lightbox)", keys: ["→"], label: "Xem ảnh tiếp theo", key: "arrowright", ctrlOrMeta: false, allowInInput: true, when: (ctx) => !!(ctx && ctx.items && ctx.items.length > 1), run: (e, ctx) => { e.preventDefault(); ctx.step(1); } },
  { id: "lb_zoom_in", scope: "lightbox", group: "Xem ảnh (Lightbox)", keys: ["+"], label: "Phóng to ảnh", key: ["+", "="], ctrlOrMeta: false, allowInInput: true, run: (e, ctx) => { e.preventDefault(); ctx.setZoom(ctx.getZoom() + 0.25); } },
  { id: "lb_zoom_out", scope: "lightbox", group: "Xem ảnh (Lightbox)", keys: ["-"], label: "Thu nhỏ ảnh", key: ["-", "_"], ctrlOrMeta: false, allowInInput: true, run: (e, ctx) => { e.preventDefault(); ctx.setZoom(ctx.getZoom() - 0.25); } },
  { id: "lb_zoom_reset", scope: "lightbox", group: "Xem ảnh (Lightbox)", keys: ["0"], label: "Khôi phục kích thước ảnh gốc", key: "0", ctrlOrMeta: false, allowInInput: true, run: (e, ctx) => { e.preventDefault(); ctx.setZoom(1); } },
  { id: "lb_close", scope: "lightbox", group: "Xem ảnh (Lightbox)", keys: ["Esc"], label: "Đóng trình xem ảnh", key: "escape", ctrlOrMeta: false, allowInInput: true, run: (e, ctx) => { e.preventDefault(); ctx.closeLightbox(); } },
];
function matchShortcutEntry(entry, e, typing) {
  if (!entry || !e) return false;
  if (typing && !entry.allowInInput) return false;
  if (e.altKey && !entry.altKey) return false;
  if (entry.altKey && !e.altKey) return false;
  const hasMod = Boolean(e.ctrlKey || e.metaKey);
  if (entry.ctrlOrMeta === true && !hasMod) return false;
  if (entry.ctrlOrMeta === false && hasMod) return false;
  if (entry.shift === true && !e.shiftKey) return false;
  if (entry.shift === false && e.shiftKey) return false;
  const k = String(e.key || "").toLowerCase();
  if (Array.isArray(entry.key)) {
    if (!entry.key.some((x) => String(x).toLowerCase() === k)) return false;
  } else if (entry.key !== undefined) {
    if (String(entry.key).toLowerCase() !== k) return false;
  }
  return true;
}
function dispatchShortcut(arg1, arg2, arg3) {
  let scope = "global", e = arg1, ctx = arg3;
  if (typeof arg1 === "string") {
    scope = arg1;
    e = arg2;
    ctx = arg3;
  } else {
    scope = typeof arg2 === "string" ? arg2 : "global";
  }
  if (!e) return false;
  const typing = ctx && typeof ctx.typing === "boolean" ? ctx.typing : isTypingElement(document.activeElement);
  for (const entry of SHORTCUTS) {
    if ((entry.scope || "global") !== scope) continue;
    if (!matchShortcutEntry(entry, e, typing)) continue;
    if (typeof entry.when === "function" && !entry.when(ctx)) continue;
    let handler = null;
    if (typeof entry.run === "function") handler = entry.run;
    else if (typeof entry.action === "function") handler = entry.action;
    if (!handler) continue;
    const res = handler(e, ctx);
    if (res !== false) return true;
  }
  return false;
}
function renderShortcutKeys(keys) {
  const arr = Array.isArray(keys) ? keys : [String(keys || "")];
  const nodes = [];
  arr.forEach((k, i) => {
    if (i > 0) nodes.push(h("span", { class: "sc-plus" }, "+"));
    nodes.push(h("kbd", { class: "sc-kbd" }, String(k)));
  });
  return h("span", { class: "sc-keys" }, ...nodes);
}
async function setShortcuts() {
  const groups = new Map();
  for (const item of SHORTCUTS) {
    if (!item) continue;
    const g = item.group || "Khác";
    if (!groups.has(g)) groups.set(g, []);
    groups.get(g).push(item);
  }
  const blocks = [...groups.entries()].map(([title, items]) =>
    h("div", { class: "sc-group" },
      h("h4", { class: "sc-group-t" }, title),
      h("div", { class: "sc-list" },
        items.map((it) =>
          h("div", { class: "sc-row" },
            h("span", { class: "sc-desc" }, it.label || it.desc || it.title || it.id || ""),
            renderShortcutKeys(it.keys || (it.key ? [it.key] : [])))))));
  return section("set-shortcuts", "Phím tắt",
    h("p", { class: "inote", style: "margin:0 0 .75rem" }, "Trên macOS dùng phím Cmd thay cho Ctrl. Bấm ? ngoài ô nhập để mở nhanh bảng này."),
    ...blocks);
}

// ---- tin mới tức thì (SSE) -----------------------------------------------------------------------------------------------------------
let beepCtx = null;
// Chỉ tạo/resume AudioContext SAU thao tác đầu tiên của người dùng (Chrome policy): đặt cờ sau click/keydown đầu tiên, beep() chỉ hoạt động khi đã có cử chỉ.
let _userGestured = false;
function _markGesture() { if (!_userGestured) { _userGestured = true; if (beepCtx && beepCtx.state === "suspended") beepCtx.resume().catch(() => {}); } }
document.addEventListener("click", _markGesture, { once: true, capture: true });
document.addEventListener("keydown", _markGesture, { once: true, capture: true });
// ---- Thông báo trình duyệt (tuỳ chọn, tắt mặc định) + báo «đang soạn» cho người nhận ----------------------------------------------------
// P3-5: trên app macOS, thông báo đi qua UNUserNotificationCenter (native)
// nên chỉ cần cờ người dùng đã bật; quyền hệ thống do phía Rust xin (IPC
// request_notification_permission). Trên trình duyệt vẫn cần quyền Notification.
const QUIET_HOURS_KEY = "zalo-quiet-hours";
const DEFAULT_QUIET_HOURS = { enabled: false, from: "22:00", to: "07:00" };
function parseHmMinutes(str) {
  if (typeof str !== "string") return null;
  const m = /^([01]\d|2[0-3]):([0-5]\d)$/.exec(str.trim());
  return m ? Number(m[1]) * 60 + Number(m[2]) : null;
}
function normalizeQuietHours(raw) {
  const src = raw && typeof raw === "object" ? raw : {};
  const enabled = typeof src.enabled === "boolean" ? src.enabled : false;
  const from = parseHmMinutes(src.from) !== null ? String(src.from).trim() : DEFAULT_QUIET_HOURS.from;
  const to = parseHmMinutes(src.to) !== null ? String(src.to).trim() : DEFAULT_QUIET_HOURS.to;
  return { enabled, from, to };
}
function getQuietHours() {
  try {
    const raw = localStorage.getItem(QUIET_HOURS_KEY);
    if (!raw) return { ...DEFAULT_QUIET_HOURS };
    return normalizeQuietHours(JSON.parse(raw));
  } catch (e) {
    return { ...DEFAULT_QUIET_HOURS };
  }
}
function setQuietHours(patch) {
  const cur = getQuietHours();
  const src = patch && typeof patch === "object" ? patch : {};
  const next = normalizeQuietHours({
    enabled: typeof src.enabled === "boolean" ? src.enabled : cur.enabled,
    from: parseHmMinutes(src.from) !== null ? String(src.from).trim() : cur.from,
    to: parseHmMinutes(src.to) !== null ? String(src.to).trim() : cur.to,
  });
  try { localStorage.setItem(QUIET_HOURS_KEY, JSON.stringify(next)); } catch (e) { /* riêng tư */ }
  return next;
}
function isQuietHoursActive(nowDate, cfg) {
  const q = cfg && typeof cfg === "object" ? normalizeQuietHours(cfg) : getQuietHours();
  if (!q.enabled) return false;
  const fromMin = parseHmMinutes(q.from);
  const toMin = parseHmMinutes(q.to);
  if (fromMin === null || toMin === null || fromMin === toMin) return false;
  const d = nowDate instanceof Date ? nowDate : new Date();
  const curMin = d.getHours() * 60 + d.getMinutes();
  return fromMin < toMin ? (curMin >= fromMin && curMin < toMin) : (curMin >= fromMin || curMin < toMin);
}
const notifyOn = () => { try { if (isMacDesktop()) return localStorage.getItem("zalo-notify") === "1"; return localStorage.getItem("zalo-notify") === "1" && "Notification" in window && Notification.permission === "granted"; } catch (e) { return false; } };
// P3-5: trạng thái tự khởi động macOS đã yêu cầu lần cuối (lưu localStorage;
// phía Rust không trả trạng thái plist về trong phiên bản này).
const autostartOn = () => { try { return localStorage.getItem("zalo-autostart") === "1"; } catch (e) { return false; } };
async function setNotifyPref(on) {
  try {
    if (!on) { localStorage.setItem("zalo-notify", "0"); return false; }
    // P3-5: app macOS — quyền thông báo hệ thống do phía native xin
    // (UNUserNotificationCenter); WKWebView không dùng Notification.requestPermission cho việc này.
    if (isMacDesktop()) {
      localStorage.setItem("zalo-notify", "1");
      postMacIpc({ type: "request_notification_permission" });
      return true;
    }
    // Trình duyệt chỉ cho thông báo trên kết nối an toàn: mở qua http://<IP> thì Notification bị chặn sẵn, hỏi quyền cũng vô ích.
    if (window.isSecureContext === false) {
      const pub = publicOrigin();
      const safe = pub
        ? (pub + location.pathname + location.search + location.hash)
        : ("https://" + location.host + location.pathname + location.search + location.hash);
      toast(
        pub
          ? ("Thông báo chỉ chạy khi mở app qua https — mở " + safe + " rồi bật lại.")
          : ("Thông báo chỉ chạy khi mở app qua https — mở " + safe + " (cùng cổng, chứng chỉ tự ký) rồi bật lại."),
        8000
      );
      return false;
    }
    if (!("Notification" in window)) { toast("Trình duyệt này không hỗ trợ thông báo.", 4000); return false; }
    const p = Notification.permission === "granted" ? "granted" : await Notification.requestPermission();
    localStorage.setItem("zalo-notify", p === "granted" ? "1" : "0");
    if (p !== "granted") toast("Trình duyệt đang chặn thông báo — cho phép ở phần cài đặt của trang web.", 5000);
    return p === "granted";
  } catch (e) { return false; }
}
function notifyIncoming(c, msg, type, id) {          // chỉ khi tab đang ẩn: tab đang xem thì đã thấy tin
  if (!document.hidden || !notifyOn()) return;
  if (typeof isQuietHoursActive === "function" && isQuietHoursActive()) return;
  if (typeof isConvMuted === "function" && isConvMuted(type, id) && !(typeof isMentionOfMe === "function" && isMentionOfMe(msg, type))) return;
  const acct = typeof currentAccountLabel === "function" ? currentAccountLabel() : "";
  const title = acct ? "[" + acct + "] " + convName(c) : convName(c);
  const body = (msg.text || "[tệp]").slice(0, 120);
  const tag = (S.uid ? (S.uid + "|") : "") + type + "|" + id;
  // P3-5: app macOS — gửi qua IPC để Rust hiện thông báo hệ thống
  // (UNUserNotificationCenter) thay vì Notification của trình duyệt.
  // typeof-guard: một số test eval notifyIncoming tách rời khỏi app.js.
  if (typeof macVideoWinSupported === "function" && macVideoWinSupported()) {
    postMacIpc({ type: "notify_message", title, body, tag });
    return;
  }
  try { const n = new Notification(title, { body, tag }); n.onclick = () => { window.focus(); n.close(); }; } catch (e) { /* trình duyệt từ chối */ }
}
let typingAt = 0;
function sendTyping() {                              // nhịp 4 giây, chỉ khi ô soạn có chữ; lỗi mạng bỏ qua (không quan trọng)
  if (!S.cur || !$("msg-in").textContent.trim() || Date.now() - typingAt < 4000) return;
  typingAt = Date.now();
  api("/api/svc/send_typing_event", "POST", { thread_id: String(S.cur.id), type: S.cur.type }).catch(() => {});
}
function beep(opts) {
  if (!S.sound) return;
  if (typeof isQuietHoursActive === "function" && isQuietHoursActive()) return;
  if (opts && opts.type && opts.id && typeof isConvMuted === "function" && isConvMuted(opts.type, opts.id) && !(typeof isMentionOfMe === "function" && isMentionOfMe(opts.msg, opts.type))) return;
  // Chỉ dùng AudioContext sau khi người dùng đã thao tác (tránh lỗi "AudioContext not allowed to start").
  if (!_userGestured) return;   // chuông trước gesture đầu tiên: bỏ qua (thông báo hình đã thay thế)
  try { beepCtx = beepCtx || new (window.AudioContext || window.webkitAudioContext)(); if (beepCtx.state === "suspended") beepCtx.resume().catch(() => {}); const o = beepCtx.createOscillator(), g = beepCtx.createGain(); o.connect(g); g.connect(beepCtx.destination); o.frequency.value = 880; g.gain.value = 0.04; o.start(); o.stop(beepCtx.currentTime + 0.12); } catch (e) { /* không có âm thanh */ }
}
function onMessageEvent(ev) {
  const type = ev.thread_type, id = String(ev.thread_id), msg = ev.msg || {}, key = type + "|" + id, th = { type, id };
  const m = normMsg(msg, th);
  if (m._out && S.conv[key] && S.msgs.some((x) => x._id === m._id && (!m._album || x._album))) return;   // tin vừa tự gửi đã có
  const isCurThread = Boolean(S.cur && rowKey(S.cur) === key);
  const alreadyInCur = isCurThread && Boolean(m._id) && S.msgs.some((x) => x._id === m._id);
  const canReadNow = isCurThread && isActivelyViewingBottom($("msgs"));
  const c = touchConv(type, id, msg, { open: canReadNow || (alreadyInCur && !m._out), stranger: ev.stranger });
  const isSpecial = isSpecialRow(c) || isSpecialRow(convRow(c)) || isSpecialRow(msg);
  if (isSpecial) c.stranger = false;
  if (!m._out) notifyIncoming(c, msg, type, id);
  if (!m._out && typeof isMentionOfMe === "function" && isMentionOfMe(msg, type) && typeof loadNotifications === "function") loadNotifications(true);
  if (!m._out && document.hidden) beep({ type, id, msg });
  if (isCurThread) {
    const cur = S.cur;
    const box = $("msgs");
    const shouldStick = canReadNow || (m._out && isNearBottom(box) && isTabActive());
    const added = mergeMsgs([msg], th);
    if (shouldStick) setStickBottom(true, { force: true });
    else setStickBottom(false);
    if (!m._out && !canReadNow && (added || !alreadyInCur)) queueUnreadNewMsg(m);
    const prevFilesJson = JSON.stringify(S.files || {});
    loadFiles().then(() => { if (S.cur === cur && JSON.stringify(S.files || {}) !== prevFilesJson) { if (typeof syncMsgsIncremental === "function") syncMsgsIncremental(); else renderMsgs(); } });
    if (typeof syncMsgsIncremental === "function") syncMsgsIncremental();
    else renderMsgs();
    if (!m._out && canReadNow) api("/api/thread/" + encodeURIComponent(id) + "/seen", "POST", { type, msg_ids: [msg.id] }).catch(() => {});
    if (type === "group") {
      const raw = msg.raw || {};
      if (raw.msgType === "chat.topic" || raw.msgType === "chat.pin" || (msg.kind === "system" && msg.text && msg.text.toLowerCase().includes("ghim"))) {
        loadGroupPins(S.cur, true);
      }
    }
  } else if (!m._out) {
    if (ev.stranger && type === "user" && !isSpecial) toast("Người lạ nhắn: " + convName(c) + " — " + (msg.text || "[tệp]").slice(0, 60), 6000);
  }
  renderBadges(); if (S.tab === "chats") renderList(); if (S.tab === "watch") renderWatch();
}
let sseRecovery = null;
function flagMsgIds(set, ids) {      // tập id tin đã thu hồi/xoá có trần 5000 (bỏ id cũ nhất)
  for (const id of ids || []) { const k = String(id); set.delete(k); set.add(k); while (set.size > CAP_MSG_FLAGS) set.delete(set.values().next().value); }
}
let sseUid = "";
function removeThreadLocal(type, id, reason) {
  const tid = String(id || "");
  if (!type || !tid) return;
  const key = type + "|" + tid;
  (S.removedThreads || (S.removedThreads = new Set())).add(key);
  delete S.conv[key];
  if (Array.isArray(S.groups) && type === "group") {
    S.groups = S.groups.filter((g) => String(g.id) !== tid);
  }
  if (S.cur && S.cur.type === type && String(S.cur.id) === tid) {
    S.cur = null; S.msgs = []; S.info = false;
    if (typeof setStickBottom === "function") setStickBottom(false, { cancelSmooth: true });
    if (typeof resetScrollDownState === "function") resetScrollDownState();
    if (typeof closeLightbox === "function") closeLightbox();
    if (typeof closeChatSearch === "function") closeChatSearch(true);
    if (typeof hidePinBar === "function") hidePinBar();
    if (typeof stopPoll === "function") stopPoll();
    if (typeof showPane === "function") showPane("pane-empty");
    if (typeof syncInfo === "function") syncInfo();
    if (typeof toast === "function") {
      const msg = reason === "disperse" || reason === "disperse_group" || reason === "destroy"
        ? "Nhóm đã giải tán."
        : "Bạn đã rời khỏi nhóm này.";
      toast(msg, 4000);
    }
  }
  if (typeof renderBadges === "function") renderBadges();
  if (S.tab === "chats" && typeof renderList === "function") renderList();
  if (S.tab === "watch" && typeof renderWatch === "function") renderWatch();
}
function isSelfGroupLeaveEvent(ev) {
  if (!ev || typeof ev !== "object") return false;
  const act = String(ev.act || ev.type || "").trim().toLowerCase();
  const data = (ev.data && typeof ev.data === "object") ? ev.data : ev;
  if (["destroy", "disperse", "disperse_group", "delete", "dissolve", "group_disperse"].includes(act)) return true;
  const me = String(S.uid || "");
  if (!me) return false;
  const list = data.updateMembers || data.members || data.memberIds || data.uids || [];
  const hasMe = Array.isArray(list) && list.some((m) => String((m && typeof m === "object") ? (m.id || m.uid || m.userId || "") : m) === me);
  if (hasMe || [data.memberId, data.uid, data.targetId, data.removedUid].some((x) => String(x || "") === me)) {
    return ["leave", "leave_group", "out_group", "member_leave", "remove_member", "kick", "kick_member", "remove_user", "remove_mem", "block_member", "add_block_member"].includes(act);
  }
  if (["leave", "leave_group", "out_group", "member_leave"].includes(act) && (!Array.isArray(list) || !list.length)) {
    // không dùng creatorId: đó là người TẠO nhóm, không phải người rời (soát 29/11)
    return [data.sourceId, data.actorId, data.uidFrom].some((x) => String(x || "") === me || String(x || "") === "0");
  }
  return false;
}
function applyReactionEvent(raw) {
  const ev = (raw && raw.data && typeof raw.data === "object") ? raw.data : raw;
  if (!ev || typeof ev !== "object" || !S.cur) return false;
  const tt = (ev.thread_type === 1 || ev.thread_type === "1" || ev.thread_type === "group")
    ? "group"
    : ((ev.thread_type === 0 || ev.thread_type === "0" || ev.thread_type === "user") ? "user" : "");
  const tid = String(ev.thread_id != null ? ev.thread_id : "").replace(/^g(\d+)$/, "$1");
  if (S.cur.type !== tt || String(S.cur.id) !== tid) return false;
  const rawMid = String(ev.message_id != null ? ev.message_id : "");
  const rawCid = String(ev.cli_msg_id != null ? ev.cli_msg_id : "");
  const mid = rawMid === "0" ? "" : rawMid;
  const cid = rawCid === "0" ? "" : rawCid;
  const sender = String(ev.sender_id != null ? ev.sender_id : "");
  const icon = String(ev.icon != null ? ev.icon : "");
  if ((!mid && !cid) || !sender) return false;
  if (!S.reacts || typeof S.reacts !== "object") S.reacts = {};
  const keysOf = (msg) => {
    if (typeof reactKeys === "function") return reactKeys(msg);
    if (!msg) return [];
    const r = (msg.raw && typeof msg.raw === "object") ? msg.raw : {};
    return [r.msgId, r.globalMsgId, msg.global_msg_id, msg.id, r.cliMsgId, msg.client_id]
      .map((v) => (v == null ? "" : String(v)))
      .filter((k) => k && k !== "0");
  };
  let targetKey = "";
  if (mid && Object.prototype.hasOwnProperty.call(S.reacts, mid)) {
    targetKey = mid;
  } else {
    const matched = Array.isArray(S.msgs)
      ? S.msgs.find((msg) => {
          const ks = keysOf(msg);
          return (mid && ks.includes(mid)) || (cid && ks.includes(cid));
        })
      : null;
    if (matched) targetKey = (typeof reactKey === "function" ? reactKey(matched) : keysOf(matched)[0]) || mid || cid;
    else targetKey = mid || cid;
  }
  if (icon) {
    if (!S.reacts[targetKey] || typeof S.reacts[targetKey] !== "object") S.reacts[targetKey] = {};
    S.reacts[targetKey][sender] = icon;
    if (cid && cid !== targetKey && S.reacts[cid] && typeof S.reacts[cid] === "object" && Object.prototype.hasOwnProperty.call(S.reacts[cid], sender)) {
      S.reacts[cid][sender] = icon;
    }
  } else {
    for (const k of [targetKey, cid]) {
      if (!k || !S.reacts[k] || typeof S.reacts[k] !== "object") continue;
      delete S.reacts[k][sender];
      if (!Object.keys(S.reacts[k]).length) delete S.reacts[k];
    }
  }
  S._reactsJson = JSON.stringify(S.reacts);
  const changedKeys = new Set([targetKey, mid, cid].filter(Boolean));
  if (typeof patchMsgReactions === "function") patchMsgReactions(changedKeys);
  else if (typeof renderMsgs === "function") renderMsgs();
  if (typeof refreshReactionSheet === "function") refreshReactionSheet();
  return true;
}
function mobileRouteUidOf(mobSt) {
  if (!mobSt || mobSt.error || !mobSt.logged_in) return "";
  if (mobSt.account_uid != null && String(mobSt.account_uid).trim()) return String(mobSt.account_uid).trim();
  if (mobSt.uid != null && String(mobSt.uid).trim()) return String(mobSt.uid).trim();
  return "";
}
function sseAccountUid() {
  return String(S.uid || S.mobileAccountUid || "").trim();
}
function onMobileStatus(mobSt) {
  const nextUid = mobileRouteUidOf(mobSt);
  S.mobileAccountUid = nextUid;
  const acct = sseAccountUid();
  if (acct) {
    if (!sseRecovery || sseUid !== acct) {
      if (sseRecovery) { sseRecovery.stop(); sseRecovery = null; }
      connectSse();
    }
  } else if (!S.uid && sseRecovery && (!S.status || !S.status.login)) {
    sseRecovery.stop();
    sseRecovery = null;
    sseUid = "";
  }
}
// P3-7: ngủ/khóa máy — SSE tự nối lại qua ZaloSse.createSseRecovery (onRecover
// catch-up tin nhắn/cuộc gọi); không đổi logic reconnect. Cuộc gọi video đang
// diễn ra có thể mất hình tạm thời khi máy ngủ, webui tự nối lại khi mở máy.
function connectSse() {
  if (!window.ZaloSse || !window.EventSource) return;
  const acct = sseAccountUid();
  if (sseRecovery) {
    if (sseUid === acct) return;
    sseRecovery.stop();
    sseRecovery = null;
  }
  sseUid = acct;
  sseRecovery = window.ZaloSse.createSseRecovery({
    EventSource: window.EventSource,
    // Thiếu ?account= thì server trả về sự kiện của MỌI tài khoản đã đăng nhập (xem events.rs, test multi_tests.rs) — không phải lỗi
    // server, là thiết kế cho chỗ khác cần nhìn tất cả; web chỉ đang xem MỘT tài khoản (S.uid) nên phải khoá đúng tài khoản đó, nếu
    // không tin nhắn/cuộc gọi của tài khoản phụ sẽ lẫn vào danh sách của tài khoản đang mở (chủ máy báo 25/11 sáng).
    url: "/api/events" + (acct ? "?account=" + encodeURIComponent(acct) : ""),
    isVisible: () => !document.hidden,
    onSeen: (at) => { S.sseSeen = at; },
    onOpen: (reconnected) => { S.sse = true; if (typeof patchListFootStatus === "function") patchListFootStatus(); else if (S.tab === "chats") renderList(); if (!reconnected && (!S.status || S.status.login)) loadConversations(); },
    onClose: () => { S.sse = false; if (typeof patchListFootStatus === "function") patchListFootStatus(); else if (S.tab === "chats") renderList(); },
    onRecover: () => {
      if (!S.status || S.status.login) loadConversations();
      if (S.cur) {
        window.ZaloSse.catchUpThread({
          current: () => S.cur,
          lastTime: () => S.lastTime,
          api,
          mergeMsgs,
          loadFiles,
          renderMsgs: typeof syncMsgsIncremental === "function" ? syncMsgsIncremental : renderMsgs,
          shouldMarkRead: () => {
            if (typeof isActivelyViewingBottom !== "function") return !document.hidden;
            const box = typeof $ === "function" ? $("msgs") : null;
            return isActivelyViewingBottom(box);
          },
          onNewMessages: (messages, thread, markRead) => {
            if (markRead || typeof queueUnreadNewMsg !== "function") return;
            const tt = thread.type === "group" ? "group" : "user";
            for (const raw of messages || []) {
              const nm = typeof normMsg === "function" ? normMsg(raw, thread) : raw;
              if (nm && !nm._out) {
                queueUnreadNewMsg(nm);
                if (typeof touchConv === "function") touchConv(tt, thread.id, raw, { open: false });
              }
            }
            if (typeof renderBadges === "function") renderBadges();
            if (S.tab === "chats" && typeof renderList === "function") renderList();
            if (S.tab === "watch" && typeof renderWatch === "function") renderWatch();
          },
        }).catch(() => {});
        if (S.cur.type === "group") loadGroupPins(S.cur);
        if (typeof loadReactions === "function") loadReactions();
      }
      loadCalls();
    },
    listeners: {
      call: (e) => {
        try {
          const d = e && e.data ? JSON.parse(e.data) : null;
          if (d && d.web_only && d.call_id && S.ringId !== String(d.call_id)) {
            S.ringId = String(d.call_id);
            toast("Cuộc gọi đến" + (d.peer ? " từ " + d.peer : "") + " — nhận trên điện thoại/Zalo PC", 8000);
          }
        } catch (x) { /* bỏ sự kiện hỏng */ }
        loadCalls();
        if (typeof loadNotifications === "function") loadNotifications(true);
      },         // cuộc gọi vừa đến/đổi trạng thái: hiện popup ngay, không chờ vòng hỏi 2 giây
      video_upgrade_request: (e) => {
        try {
          const d = e && e.data ? JSON.parse(e.data) : null;
          if (d) applyVideoUpgradeEvent("video_upgrade_request", d);
          if (!S.calls.active) loadCalls();
        } catch (x) { /* bỏ sự kiện hỏng */ }
      },
      video_upgrade_response: (e) => {
        try {
          const d = e && e.data ? JSON.parse(e.data) : null;
          if (d) {
            applyVideoUpgradeEvent("video_upgrade_response", d);
            if (d.status === "accepted") loadCalls();
          }
        } catch (x) { /* bỏ sự kiện hỏng */ }
      },
      notifications_updated: () => { if (typeof loadNotifications === "function") loadNotifications(true); },
      board: () => { if (S.cur && S.cur.type === "group") loadGroupPins(S.cur, true); },
      pin: () => { if (S.cur && S.cur.type === "group") loadGroupPins(S.cur, true); },
      pin_topic: () => { if (S.cur && S.cur.type === "group") loadGroupPins(S.cur, true); },
      history_imported: () => { loadConversations(); if (S.cur) loadHistory(); },
      reaction: (e) => { try { const d = e && e.data ? JSON.parse(e.data) : {}; if (applyReactionEvent(d) && typeof loadReactions === "function") loadReactions(); } catch (x) { /* bỏ sự kiện hỏng */ } },
      recall: (e) => {            // tin bị thu hồi ở nơi khác (điện thoại/Zalo khác): đổi ngay thành «Tin nhắn đã được thu hồi»
        try {
          const d = JSON.parse(e.data);
          if (S.cur && S.cur.type === d.thread_type && String(S.cur.id) === String(d.thread_id)) { flagMsgIds(S.recalled, d.msg_ids); if (typeof syncMsgsIncremental === "function") syncMsgsIncremental(); else renderMsgs(); }
          loadConversations();
        } catch (x) { /* bỏ sự kiện hỏng */ }
      },
      delete: (e) => {           // tin bị xóa (tự xóa hẹn giờ / xóa ở nơi khác): bỏ bong bóng ngay
        try {
          const d = JSON.parse(e.data);
          if (S.cur && S.cur.type === d.thread_type && String(S.cur.id) === String(d.thread_id)) { flagMsgIds(S.deleted, d.msg_ids); if (typeof syncMsgsIncremental === "function") syncMsgsIncremental(); else renderMsgs(); }
          loadConversations();
        } catch (x) { /* bỏ sự kiện hỏng */ }
      },
      names: () => { loadConversations(); loadCalls(); },
      thread_removed: (e) => {
        try {
          const d = e && e.data ? JSON.parse(e.data) : {};
          removeThreadLocal(d.thread_type || "group", d.thread_id, d.reason || "");
          loadConversations();
        } catch (x) { /* bỏ sự kiện hỏng */ }
      },
      group_event: (e) => {
        try {
          const raw = e && e.data ? JSON.parse(e.data) : {};
          const ev = (raw && raw.data && typeof raw.data === "object") ? raw.data : raw;
          const gid = String(ev.threadId || ev.group_id || (ev.data && (ev.data.groupId || ev.data.group_id || ev.data.idTo)) || "").replace(/^g(\d+)$/, "$1");
          if (gid && isSelfGroupLeaveEvent(ev)) {
            removeThreadLocal("group", gid, ev.act || ev.type || "leave");
            loadConversations();
          }
        } catch (x) { /* bỏ sự kiện hỏng */ }
      },
      wallpaper: () => { loadWallpapers(); },          // hình nền đổi (ở trình duyệt khác, hoặc bạn bè đổi chủ đề trên điện thoại): tải lại ngay
      mark_seen: (e) => {          // đọc tin ở thiết bị/tab khác: hạ số chưa đọc + badge/tiêu đề ngay, rồi đồng bộ lại danh sách
        try {
          const d = e && e.data ? JSON.parse(e.data) : {};
          const key = d && d.thread_type && d.thread_id != null ? d.thread_type + "|" + d.thread_id : "";
          const unreadVal = typeof d.unread === "number" ? Math.max(0, d.unread) : 0;
          if (key && S.conv[key]) {
            S.conv[key].unread = unreadVal;
            renderBadges(); if (S.tab === "chats") renderList(); if (S.tab === "watch") renderWatch();
          } else if (!key && (d.unread === 0 || d.all)) {
            for (const c of Object.values(S.conv)) c.unread = 0;
            renderBadges(); if (S.tab === "chats") renderList(); if (S.tab === "watch") renderWatch();
          }
          if (((key && S.cur && typeof rowKey === "function" && rowKey(S.cur) === key && unreadVal === 0) || (!key && (d.unread === 0 || d.all))) && typeof clearUnreadNewBadge === "function") {
            clearUnreadNewBadge();
          }
          loadConversations();
        } catch (x) { /* bỏ sự kiện hỏng */ }
      },
      message: (e) => { try { onMessageEvent(JSON.parse(e.data)); } catch (x) { /* bỏ sự kiện hỏng */ } },
      mobile_notification: (e) => {
        try {
          const d = e && e.data ? JSON.parse(e.data) : null;
          if (!d) return;
          const expectedAcct = sseAccountUid();
          const evAcct = d && d.account != null ? String(d.account).trim() : "";
          if (evAcct && expectedAcct && evAcct !== expectedAcct) return;
          if (typeof window !== "undefined" && window.RaloTimeline && typeof window.RaloTimeline.onSseNotification === "function") {
            window.RaloTimeline.onSseNotification(d);
          }
        } catch (x) { /* bỏ sự kiện hỏng */ }
      },
    },
  });
  sseRecovery.start();
}
if (window.ZaloSse) window.ZaloSse.bindResumeEvents(document, window, () => sseRecovery);
async function loadConversations() {
  const prevPinsSig = [...(S.pins || [])].sort().join(",");
  loadPins().then(() => {
    const nextPinsSig = [...(S.pins || [])].sort().join(",");
    if (nextPinsSig !== prevPinsSig && S.tab === "chats") renderList();
  });
  const prevMutesSig = typeof muteSig === "function" ? muteSig() : "";
  if (typeof loadMutes === "function") {
    loadMutes().then(() => {
      const nextMutesSig = typeof muteSig === "function" ? muteSig() : "";
      if (nextMutesSig !== prevMutesSig) {
        if (typeof renderBadges === "function") renderBadges();
        if (S.tab === "chats") renderList();
      }
    });
  }
  let d; try { d = await api("/api/conversations"); } catch (e) { return; }
  if (d.error) return;
  if (d.send2me_id) S.send2meId = String(d.send2me_id);
  const next = {};
  const removed = S.removedThreads || (S.removedThreads = new Set());
  for (const t of d.threads || []) {
    const k = t.thread_type + "|" + t.thread_id;
    removed.delete(k);
    next[k] = t;
    if (t.thread_type === "user" && isRealName(t.name, t.thread_id)) {
      const tid = String(t.thread_id);
      const old = S.people.get(tid) || {};
      S.people.set(tid, { id: tid, name: String(t.name).trim(), avatar: old.avatar || "" });
    }
  }
  for (const [k, c] of Object.entries(S.conv)) if (!next[k] && c.count && !removed.has(k) && c._localAt && Date.now() - c._localAt < 10000) next[k] = c;   // chỉ giữ dòng vừa tạo cục bộ trong 10s, không giữ nhóm đã rời
  const canAutoReadCur = typeof isActivelyViewingBottom === "function" ? isActivelyViewingBottom() : !document.hidden;
  const hasPendingUnread = Array.isArray(S.unreadNewIds) && S.unreadNewIds.length > 0;
  if (S.cur && canAutoReadCur && !hasPendingUnread && next[rowKey(S.cur)]) next[rowKey(S.cur)].unread = 0;
  S.conv = next; S.convReady = true; renderBadges(); refreshPeople(); if (S.tab === "watch") renderWatch();
}

// ---- đăng nhập QR ----------------------------------------------------------------------------------------------------------------------------
async function pollQr(gen, expectedClient) {
  const myGen = gen === undefined ? S.qrGen : gen;
  const chosen = expectedClient || S.qrClient;
  let s;
  try { s = await api("/api/qr/status"); } catch (e) { return; }
  const st = $("qr-status");
  if (myGen !== S.qrGen || !S.qrClient || (chosen && S.qrClient !== chosen)) return;
  if (s.client && chosen && s.client !== chosen && s.state !== "idle" && s.state !== "error") return;
  const kind = clientKindLabel(normQrClient(s.client) || chosen);
  if (s.qr_image) {
    $("qr-slot").replaceChildren(h("img", { src: s.qr_image, alt: "Mã QR đăng nhập Ralo" }));
    st.textContent = "Mã có hiệu lực khoảng " + (s.countdown || 90) + " giây." + (s.warning ? " ⚠ " + s.warning : "");
    if ($("qr-client-badge") && kind) $("qr-client-badge").textContent = "Mã QR kiểu " + kind;
  }
  const stop = (msg) => { clearInterval(S.qrT); S.qrT = null; st.textContent = msg; $("qr-again").hidden = false; };
  if (s.state === "scanned") st.textContent = "Đã quét. Bấm xác nhận trên điện thoại…";
  else if (s.state === "done") {
    const doneKind = clientKindLabel(normQrClient(s.client) || chosen);
    clearInterval(S.qrT); S.qrT = null; S.qrClient = null; $("qr").hidden = true;
    if (doneKind) toast("Đã đăng nhập kiểu " + doneKind);
    boot();
  }
  else if (s.state === "expired") stop("Mã đã hết hạn."); else if (s.state === "rejected") stop("Bạn đã từ chối trên điện thoại.");
  else if (s.state === "rate_limited") stop("Tạo mã quá nhanh, chờ " + (s.wait_seconds || 90) + " giây rồi thử lại."); else if (s.state === "error") stop("Lỗi: " + (s.error || "không rõ"));
}
function qrView(scan) { $("qr-choose").hidden = scan; $("qr-scan").hidden = !scan; if (!scan && $("qr-client-badge")) $("qr-client-badge").textContent = ""; }
// Màn hình này CHẶN HẾT (overlay toàn màn hình, không có nút nào khác) — một tài khoản bị đá (remote_revoked…) ép
// người dùng quét QR lại dù tài khoản KHÁC vẫn còn đăng nhập bình thường (chủ máy báo thật: "có 1 tài khoản logout
// thôi mà, của tôi còn 1 tk"). Thêm lối tắt chuyển sang tài khoản còn sống, khỏi phải quét QR nếu không cần dùng NGAY
// đúng tài khoản vừa rớt.
async function loadQrSwitch() {
  const box = $("qr-switch"); if (!box) return;
  let r; try { r = await api("/api/accounts"); } catch (e) { box.hidden = true; return; }
  const others = ((r && r.accounts) || []).filter((a) => !a.default && a.login);
  if (!others.length) { box.hidden = true; return; }
  box.hidden = false;
  box.replaceChildren(h("p", { class: "inote" }, "Hoặc dùng tài khoản khác đang đăng nhập sẵn:"),
    ...others.map((a) => h("button", { class: "btn sm", type: "button", onclick: async () => {
      if (!(await uiConfirm("Chuyển sang tài khoản «" + accName(a) + "»? Việc này áp cho mọi trình duyệt đang dùng app (Home Assistant chọn tài khoản riêng nên không đổi)."))) return;
      try {
        const x = await api("/api/accounts/default", "POST", { uid: a.uid });
        if (!x || x.error) { toast("Không đổi được: " + ((x && x.error) || "lỗi không rõ")); return; }
        toast("Đã chuyển tài khoản"); setTimeout(() => reloadApp(a.uid), 400);
      } catch (e) {
        if (e && (e.message === "chua_dang_nhap_app" || e.message === "privacy_locked")) return;
        toast("Không đổi được: " + ((e && e.message) || "lỗi mạng"));
      }
    } }, accName(a))));
}
function openTimelineFromQr(mobSt) {
  if (mobSt && typeof mobSt === "object" && Object.prototype.hasOwnProperty.call(mobSt, "logged_in")) {
    S.mobileAccountUid = mobileRouteUidOf(mobSt);
  }
  S.qrGen = (S.qrGen || 0) + 1;
  clearInterval(S.qrT); S.qrT = null; S.qrClient = null;
  if ($("qr")) $("qr").hidden = true;
  syncAppearance();
  setTab("timeline");
  const acct = sseAccountUid();
  if (acct && (!sseRecovery || sseUid !== acct)) {
    if (sseRecovery) { sseRecovery.stop(); sseRecovery = null; }
    connectSse();
  }
}
function startQr(client) {
  $("qr").hidden = false; $("qr-again").hidden = true;
  if (!$("qr-open-timeline")) {
    const choose = $("qr-choose");
    if (choose) {
      const btn = h("button", { class: "btn sm", id: "qr-open-timeline", type: "button" }, "Vào Tường nhà (đăng nhập điện thoại)");
      btn.addEventListener("click", () => openTimelineFromQr());
      choose.append(h("div", { id: "qr-timeline-box", style: "margin-top:12px" }, btn));
    }
  }
  const reason = sessionEndText(S.status);
  let reasonEl = $("qr-reason");
  if (!reasonEl && reason) {
    reasonEl = h("p", { id: "qr-reason", class: "notice bad", role: "alert" });
    const choose = $("qr-choose");
    if (choose) choose.insertBefore(reasonEl, choose.firstChild);
  }
  if (reasonEl) {
    reasonEl.textContent = reason;
    reasonEl.hidden = !reason;
  }
  loadQrSwitch();
  if (client !== undefined) S.qrClient = normQrClient(client);
  for (const b of document.querySelectorAll("#qr [data-client]")) { const on = b.dataset.client === S.qrClient; b.classList.toggle("on", on); b.setAttribute("aria-checked", on ? "true" : "false"); }
  if (!S.qrClient) { clearInterval(S.qrT); S.qrT = null; qrView(false); return; }   // chưa chọn kiểu: chỉ hiện hai thẻ, KHÔNG tự tạo mã
  S.qrGen = (S.qrGen || 0) + 1;
  const myGen = S.qrGen;
  const chosen = S.qrClient;
  clearInterval(S.qrT); S.qrT = null;
  qrView(true); $("qr-status").textContent = "";
  if ($("qr-client-badge")) $("qr-client-badge").textContent = "Đang tạo mã QR kiểu " + clientKindLabel(chosen);
  $("qr-slot").replaceChildren(h("div", { class: "qrph" }, "Đang tạo mã…"));
  api("/api/qr/new", "POST", qrNewPayload(chosen)).then((x) => {
    if (myGen !== S.qrGen || S.qrClient !== chosen) return;
    if (x && x.error) { $("qr-status").textContent = "Không tạo được mã: " + x.error; $("qr-again").hidden = false; return; }
    clearInterval(S.qrT); S.qrT = setInterval(noOverlap(() => pollQr(myGen, chosen)), 3000); pollQr(myGen, chosen);
  }).catch((e) => {
    if (myGen !== S.qrGen || S.qrClient !== chosen) return;
    $("qr-status").textContent = "Không tạo được mã: " + ((e && e.message) || "lỗi mạng");
    $("qr-again").hidden = false;
  });
}
function qrBack() { S.qrGen = (S.qrGen || 0) + 1; clearInterval(S.qrT); S.qrT = null; S.qrClient = null; startQr(); }
for (const b of document.querySelectorAll("#qr [data-client]")) b.addEventListener("click", () => startQr(b.dataset.client));
if ($("qr-open-timeline")) $("qr-open-timeline").addEventListener("click", () => openTimelineFromQr());

// ---- khởi động ------------------------------------------------------------------------------------------------------------------------------------
let booted = false;
function cogMenu() {
  if (root.dataset.bp === "phone") { S.setOpen = false; setTab("settings"); return; }      // điện thoại: «Cài đặt» là danh sách mục, không popup
  const it = ([id, label, icon]) => ({ label: setGroupItemLabel(id, label), icon, run: () => openSettings(id) });
  popup($("btn-cog"), [
    ...SET_GROUPS.flatMap(([, items], i) => [...(i ? ["-"] : []), ...items.map(it)]), "-",
    { label: "Ngôn ngữ: Tiếng Việt", icon: "globe", run: () => toast("Hiện chỉ có Tiếng Việt.") },
    { label: "Hỗ trợ", icon: "help", run: () => window.open("https://github.com/TriTue2011/Raling/issues", "_blank", "noopener") },
    // Bản macOS: app chỉ có MỘT người dùng và tự đăng nhập; «Đăng xuất» sẽ đưa về trang mật khẩu của máy chủ ngầm nên không hiện (đóng cửa sổ là thoát).
    ...((isMacDesktop() || (S.status && S.status.native_app)) ? [] : ["-", { label: "Đăng xuất", icon: "logout", red: true, run: async () => { await api("/api/app/logout", "POST"); location.href = (window.__zIng || "") + "/login"; } }])], { right: true, up: true });
}
function syncSessionUi(st) {
  const meBtn = $("me-btn");
  if (meBtn) meBtn.title = "Tài khoản" + clientKindSuffix(st);
  syncCallButtons();
}
async function boot() {
  if (!S.uid && typeof location !== "undefined" && location.search) {
    try {
      const urlAcct = new URLSearchParams(location.search).get("account") || "";
      if (/^[A-Za-z0-9_-]{1,64}$/.test(urlAcct)) S.uid = urlAcct;
    } catch (e) { /* bỏ qua query không hợp lệ */ }
  }
  const [appSt, st] = await Promise.all([
    api("/api/app/status").catch(() => null),
    api("/api/status").catch(() => null),
  ]);
  if (appSt && !appSt.error && typeof appSt.logged_in === "boolean") {
    S.desktop = typeof appSt.desktop === "string" ? appSt.desktop : "";
  }
  if (!st || st.error) return;
  S.status = st;
  syncSessionUi(st);
  const uid = String(st.uid || "");
  if (S.uid !== uid) { S.mobileAccountUid = ""; S.people.clear(); S.profileUntil.clear(); profilePending.clear(); S.me = { id: uid, name: "Tôi", avatar: "" }; S.feed = null; S.feedErr = ""; S.feedLoading = false; S.feedFilter = "all"; S.feedBlocked = new Set(); S.notif = { items: [], counts: null, unread: 0, filter: "all", loading: false, loaded: false, err: "" }; notifLoadSeq++; if (typeof window !== "undefined" && window.RaloTimeline && typeof window.RaloTimeline.reset === "function") window.RaloTimeline.reset(); S.quickMsgs = null; S.quickMsgsUid = ""; S.quickMsgsErr = ""; _qmPending = null; wpLoadSeq++; S.wp = { chats: {}, default: null }; S.send2meId = ""; S.unpinnedLocal = new Set(); S.pins = new Set(); pinsAt = 0; S.mutes = new Map(); mutesAt = 0; mutesInflight = null; S.phoneLookup = emptyPhoneLookup(); S.publicDomain = ""; if (window.Wallpaper && $("msgs") && $("msgs").parentNode) applyWallpaper(); }
  if (!S.me || S.me.id !== uid) S.me = { id: uid, name: "Tôi", avatar: "" };
  S.uid = uid; if (st.send2me_id) S.send2meId = String(st.send2me_id); $("me-btn").replaceChildren(avatar(S.me)); syncAccountBadge(); syncNotifBadge();
  if (!st.login) {
    const mobSt = await api("/api/mobile/status").catch(() => null);
    if (mobSt && !mobSt.error && mobSt.logged_in) {
      openTimelineFromQr(mobSt);
      return;
    }
    return startQr();
  }
  $("qr").hidden = true;
  syncAppearance();
  loadWallpapers();
  loadMyProfile();
  refreshAccounts();
  loadNotifications(true);
  await Promise.all([loadContacts(false), loadCalls(), loadConversations(), typeof loadMutes === "function" ? loadMutes(true) : Promise.resolve()]);
  const m = /^#\/(user|group)\/(.+)$/.exec(location.hash);
  if (m) { const id = decodeURIComponent(m[2]), r = rowOf(m[1], id) || (S.conv[m[1] + "|" + id] ? convRow(S.conv[m[1] + "|" + id]) : null); if (r) openThread(r); }
  if (S.status && S.status.login && (!sseRecovery || sseUid !== sseAccountUid())) {
    if (sseRecovery) { sseRecovery.stop(); sseRecovery = null; }
    connectSse();
  }
  if (booted) return; booted = true;
  connectSse();
  setInterval(noOverlap(() => { if (!document.hidden) return loadConversations(); }), 20000);
  setInterval(noOverlap(() => { if (!document.hidden) return loadCalls(); }), 2000);
  setInterval(() => { if (!document.hidden && S.tab === "chats") patchListTimes(); }, 30000);   // "x phút" tự cũ đi
  setInterval(noOverlap(async () => {
    try {
      const wasLogin = !!(S.status && S.status.login);
      const prevUid = String(S.uid || "");
      const st = await api("/api/status");
      if (!st || st.error || typeof st.login !== "boolean") return;
      const nextUid = String(st.uid || "");
      if (nextUid !== prevUid) {
        if (wasLogin && !st.login) {
          if (sseRecovery) { sseRecovery.stop(); sseRecovery = null; }
          S.qrClient = null;
          toast(sessionEndText(st) || "Phiên Ralo đã kết thúc.", 8000);
        }
        await boot();
        return;
      }
      S.status = st;
      S.uid = nextUid;
      syncSessionUi(st);
      if (!document.hidden) refreshAccounts();
      if (wasLogin && !S.status.login) {
        if (sseRecovery) { sseRecovery.stop(); sseRecovery = null; }
        S.qrClient = null;
        toast(sessionEndText(S.status) || "Phiên Ralo đã kết thúc.", 8000);
        startQr();
      }
    } catch (e) { /* bỏ qua */ }
  }), 30000);
}
async function loadMyProfile() {
  const uid = S.uid;
  try {
    const data = await svcRead("get_my_profile"), profile = (data && data.profile) || data || {};
    if (S.uid !== uid) return;
    S.me = { id: uid, name: profile.displayName || profile.dName || profile.zaloName || profile.name || S.me.name || "Tôi", avatar: profile.avatar || profile.avt || profile.fullAvt || "" };
    const meBtn = $("me-btn"), curAv = meBtn && meBtn.querySelector ? meBtn.querySelector(".av") : null;
    if (curAv) syncAvatarEl(curAv, S.me, "");
    else if (meBtn) { meBtn.replaceChildren(avatar(S.me)); syncAccountBadge(); }
  } catch (e) { /* Hồ sơ lỗi không chặn danh bạ; giữ ảnh/tên đã có. */ }
}
async function loadContacts(force) {
  let d; try { d = await api("/api/contacts" + (force ? "?force=1" : "")); } catch (e) { return; }
  if (d.error) { S.contactsErr = "Lỗi tải danh bạ: " + d.error + (d.retry_after_seconds ? " (thử lại sau " + d.retry_after_seconds + " giây)" : ""); if (S.tab === "chats" || S.tab === "contacts") renderList(); return; }
  S.contactsErr = ""; S.contactsMeta = d;
  if (d.send2me_id) S.send2meId = String(d.send2me_id);
  const rows = (x) => (x && x.rows) || [];
  S.friends = rows(d.friends).map((r) => ({
    id: String(r.id), name: r.name || "", avatar: r.avatar || "", type: "user",
    ...(r.account_kind ? { account_kind: r.account_kind } : {}),
    ...(r.is_cloud ? { is_cloud: true } : {}),
    ...(r.is_oa ? { is_oa: true } : {}),
    ...(r.is_bot ? { is_bot: true } : {}),
    ...(r.verified ? { verified: true } : {}),
    ...(r.description ? { description: r.description } : {}),
    ...(r.pinned_default ? { pinned_default: true } : {}),
  }));
  S.groups = rows(d.groups).map((r) => ({ id: String(r.id), name: r.name || "", avatar: r.avatar || "", type: "group", members: r.members || [], member_ids: r.member_ids || [], top_members: (r.top_members || []).slice(0, 20), member_count: r.member_count || 0 }));
  if (S.cur) {
    const again = rowOf(S.cur.type, S.cur.id);
    const conv = S.conv[rowKey(S.cur)];
    if (again) {
      const merged = Object.assign({}, conv && conv.pinned_default ? { pinned_default: true } : {}, S.cur, again);
      if (!isRealName(merged.name, S.cur.id) && isRealName(S.cur.name, S.cur.id)) merged.name = S.cur.name;
      if (!merged.avatar && S.cur.avatar) merged.avatar = S.cur.avatar;
      for (const k of ["account_kind", "is_cloud", "is_oa", "is_bot", "verified", "description"]) {
        if (!merged[k] && conv && conv[k]) merged[k] = conv[k];
      }
      S.cur = merged;
    }
  }
  refreshPeople(); queueProfiles(S.groups.flatMap((r) => r.top_members.map((m) => personOf(m, r))));
  if (d.stale) setTimeout(() => loadContacts(false), 3000);
}

document.querySelectorAll(".rail-btn[data-tab]").forEach((b) => b.addEventListener("click", () => setTab(b.dataset.tab)));
async function avatarMenu(anchor) {
  // Bấm avatar ⇒ chuyển tài khoản NGAY tại chỗ (một cú bấm), không phải đi vào Cài đặt.
  let r; try { r = await api("/api/accounts"); } catch (e) { r = null; }
  const rows = (r && Array.isArray(r.accounts)) ? r.accounts : [];
  if (r && !r.error && Array.isArray(r.accounts)) {
    S.accounts = rows;
    syncAccountBadge();
  }
  const switchTo = (uid) => async () => {
    if (!(await uiConfirm("Chuyển sang tài khoản đã chọn? Việc này áp cho mọi trình duyệt đang dùng app (Home Assistant chọn tài khoản riêng nên không đổi)."))) return;
    try {
      const x = await api("/api/accounts/default", "POST", { uid });
      if (!x || x.error) { toast("Không đổi được: " + ((x && x.error) || "lỗi không rõ")); return; }
      toast("Đã chuyển tài khoản"); setTimeout(() => reloadApp(uid), 400);
    } catch (e) {
      if (e && (e.message === "chua_dang_nhap_app" || e.message === "privacy_locked")) return;
      toast("Không đổi được: " + ((e && e.message) || "lỗi mạng"));
    }
  };
  const curUid = (typeof S !== "undefined" && S && S.uid) ? String(S.uid) : "";
  const isCurrent = (a) => curUid ? String((a && a.uid) || "") === curUid : !!(a && a.default);
  const items = rows.length < 2
    ? [{ label: "Chưa có tài khoản khác để chuyển", icon: "user", run: () => {} }]
    : rows.map((a) => {
        const cur = isCurrent(a);
        return {
          avatarRow: { id: a.uid, name: accName(a), avatar: a.avatar || "" },
          label: (cur ? "✓ " : "") + accName(a),
          sub: accountSubtitle(a),
          badge: Number(a.unread || 0) > 0 ? Number(a.unread) : 0,
          run: cur ? () => {} : switchTo(a.uid),
        };
      });
  popup(anchor || $("me-btn"), [...items, "-", { label: "Quản lý tài khoản…", icon: "cog", run: () => openSettings("accounts") }]);
}
$("me-btn").addEventListener("click", () => avatarMenu()); $("me-btn").dataset.pop = "1";
$("btn-cog").addEventListener("click", cogMenu); $("btn-cog").dataset.pop = "1";
if ($("btn-features")) {
  $("btn-features").dataset.pop = "1";
  $("btn-features").addEventListener("click", () => openFeaturesMenu($("btn-features")));
}
document.querySelectorAll("[data-back]").forEach((b) => b.addEventListener("click", () => { if (S.tab === "settings" && root.dataset.bp === "phone" && S.setOpen) { S.setOpen = false; renderSettings(); return; } $("app").dataset.pane = "list"; if (WIDE.has(S.tab)) setTab("chats"); else toList(); }));
$("chat-back").addEventListener("click", toList);
$("q").addEventListener("input", (e) => { S.q = e.target.value; if (S.tab === "calls") { renderCallRows($("list")); renderCallsPage(); } else if (S.tab === "contacts") renderContactsPage(); else renderList(); });
$("btn-reload").addEventListener("click", async () => { toast("Đang tải lại…"); await Promise.all([loadContacts(true), loadConversations()]); });
if ($("btn-feed-refresh")) $("btn-feed-refresh").addEventListener("click", () => loadFeed(true));
if ($("btn-timeline-refresh")) $("btn-timeline-refresh").addEventListener("click", () => {
  if (typeof window !== "undefined" && window.RaloTimeline) {
    if (typeof window.RaloTimeline.refresh === "function") window.RaloTimeline.refresh();
    else if (typeof window.RaloTimeline.render === "function") window.RaloTimeline.render(true);
  }
});
if ($("btn-notif-refresh")) $("btn-notif-refresh").addEventListener("click", () => loadNotifications(false));
$("btn-font").addEventListener("mousedown", (e) => { e.preventDefault(); saveComposerSelection($("msg-in")); });
$("btn-font").addEventListener("click", toggleFontPop);
$("btn-call").addEventListener("click", () => startCall(false)); $("btn-video").addEventListener("click", () => startCall(true));
if ($("btn-chat-search")) $("btn-chat-search").addEventListener("click", () => { if (S.chatSearch.open) closeChatSearch(); else openChatSearch(); });
if ($("chat-search-in")) {
  $("chat-search-in").addEventListener("input", (e) => { S.chatSearch.q = e.target.value; runChatSearch(); });
  $("chat-search-in").addEventListener("keydown", (e) => {
    if (e.isComposing || e.keyCode === 229) return;
    if (dispatchShortcut("chat-search", e, { typing: true }) && e.stopPropagation) {
      e.stopPropagation();
    }
  });
}
if ($("chat-search-prev")) $("chat-search-prev").addEventListener("click", () => stepChatSearch(-1));
if ($("chat-search-next")) $("chat-search-next").addEventListener("click", () => stepChatSearch(1));
if ($("chat-search-more")) $("chat-search-more").addEventListener("click", () => loadMoreHistory());
if ($("chat-search-close")) $("chat-search-close").addEventListener("click", () => closeChatSearch());
$("btn-more").addEventListener("click", () => popup($("btn-more"), [
  { label: "Đính kèm tệp", icon: "clip", run: () => $("btn-attach").click() },
  { label: "Nhãn dán", icon: "sticker", run: () => $("btn-sticker").click() },
  { label: "Gửi 👍", icon: "thumb", run: () => $("btn-like").click() },
  { label: "Tin nhắn nhanh", icon: "bolt", run: () => openQuickMsgModal() },
  { label: "Gửi danh thiếp", icon: "user", run: () => openContactDialog() },
  { label: "Dịch vụ cho hội thoại này", icon: "grid", run: () => toggleChatSvcPanel() },
  { label: "Dịch vụ khác…", icon: "grid", run: () => openServicesForContext(S.cur) }], { up: true, right: false }));
document.querySelector("#pane-chat .head").addEventListener("click", (e) => { if (S.cur && e.target.closest("#chat-av, .head-main")) $("btn-info").click(); });
const msgsBoxEl = $("msgs");
if (msgsBoxEl) {
  msgsBoxEl.addEventListener("scroll", onMsgsScroll, { passive: true });
  msgsBoxEl.addEventListener("load", onMsgsLayoutChange, true);
  msgsBoxEl.addEventListener("error", onMsgsLayoutChange, true);
  msgsBoxEl.addEventListener("loadedmetadata", onMsgsLayoutChange, true);
  observeMsgsLayout(msgsBoxEl);
}
if (typeof document !== "undefined" && document.fonts && document.fonts.ready && typeof document.fonts.ready.then === "function") {
  document.fonts.ready.then(() => keepMsgsBottomIfSticking($("msgs")));
}
if ($("btn-scroll-bottom")) $("btn-scroll-bottom").addEventListener("click", () => scrollToBottom());
document.addEventListener("visibilitychange", onVisibilityOrFocus);
window.addEventListener("focus", onVisibilityOrFocus);
$("btn-info").addEventListener("click", () => { if (root.dataset.bp === "phone") { S.infoPage = !S.infoPage; syncInfo(); return; } S.info = !S.info; syncInfo(); });
$("btn-report").addEventListener("click", () => openReportDialog());
$("btn-thread-svc").addEventListener("click", () => toggleChatSvcPanel());
if ($("btn-ai-assist")) {
  $("btn-ai-assist").dataset.pop = "1";
  $("btn-ai-assist").addEventListener("click", () => {
    if (typeof window !== "undefined" && window.RaloAiChat && typeof window.RaloAiChat.openComposerMenu === "function") {
      window.RaloAiChat.openComposerMenu({ h, svg, api, toast, S, openSettings, fillDraft: fillComposerDraft, closePop }, $("btn-ai-assist"));
    }
  });
}
$("btn-send").addEventListener("click", sendText); $("btn-like").addEventListener("click", () => sendRaw("👍"));
$("btn-attach").addEventListener("click", () => $("file-in").click()); $("btn-img").addEventListener("click", () => $("img-in").click());
for (const id of ["file-in", "img-in"]) $(id).addEventListener("change", (e) => { const f = [...e.target.files]; e.target.value = ""; if (f.length) stageFiles(f); });
$("btn-sticker").addEventListener("click", toggleStickers); $("btn-rec").addEventListener("click", toggleRecord); if ($("btn-quickmsg")) $("btn-quickmsg").addEventListener("click", () => openQuickMsgModal()); $("btn-emoji").addEventListener("click", toggleEmoji); $("qr-again").addEventListener("click", () => startQr(S.qrClient)); $("qr-back").addEventListener("click", qrBack);
{ const comp = $("composer"); comp.insertBefore(h("div", { class: "attach-tray", id: "attach-tray", hidden: true }), comp.firstChild); comp.insertBefore(h("div", { class: "replybar", id: "reply-bar", hidden: true }), comp.firstChild); document.querySelector(".cinput").append(h("div", { class: "mentions", id: "mentions", role: "listbox", hidden: true }), h("div", { class: "quick-msgs", id: "quick-msgs", role: "listbox", hidden: true })); }
$("msg-in").addEventListener("beforeinput", () => { if (pendingColor || pendingClearColor) snapshotPendingColorAnchor($("msg-in")); });
$("msg-in").addEventListener("input", (e) => { applyPendingColorOnInput($("msg-in"), e); convertTypedMentions($("msg-in")); syncMentionsFromEditor($("msg-in")); });
$("msg-in").addEventListener("input", autosize);
$("msg-in").addEventListener("input", sendTyping);
$("msg-in").addEventListener("input", () => { saveComposerSelection($("msg-in")); syncComposerEmpty($("msg-in")); updateComposerToolbar($("msg-in")); });
for (const ev of ["input", "click", "keyup"]) $("msg-in").addEventListener(ev, () => { updateMentions(); updateQuickMsgSuggest(); });
$("msg-in").addEventListener("keyup", () => { saveComposerSelection($("msg-in")); updateComposerToolbar($("msg-in")); });
$("msg-in").addEventListener("mouseup", () => { saveComposerSelection($("msg-in")); updateComposerToolbar($("msg-in")); });
$("msg-in").addEventListener("focus", () => updateComposerToolbar($("msg-in")));
$("msg-in").addEventListener("compositionstart", () => { isComposing = true; $("msg-in").classList.remove("is-empty"); });
$("msg-in").addEventListener("compositionend", (e) => { isComposing = false; applyPendingColorOnInput($("msg-in"), e); convertTypedMentions($("msg-in")); syncMentionsFromEditor($("msg-in")); saveComposerSelection($("msg-in")); syncComposerEmpty($("msg-in")); updateComposerToolbar($("msg-in")); });
$("msg-in").addEventListener("keydown", (e) => {
  if (e.isComposing || isComposing || e.keyCode === 229) return;
  const qmBox = $("quick-msgs");
  if (qmBox && !qmBox.hidden) {
    const items = qmBox._items || [];
    if (e.key === "ArrowDown") {
      e.preventDefault();
      if (items.length) S.qmIdx = (S.qmIdx + 1) % items.length;
      updateQuickMsgSuggest();
      return;
    }
    if (e.key === "ArrowUp") {
      e.preventDefault();
      if (items.length) S.qmIdx = (S.qmIdx - 1 + items.length) % items.length;
      updateQuickMsgSuggest();
      return;
    }
    if (e.key === "Enter" || e.key === "Tab") {
      if (items.length) {
        e.preventDefault();
        pickQuickMessage(items[S.qmIdx] || items[0], qmBox._tokenLen || 1);
        return;
      }
    }
    if (e.key === "Escape") {
      e.preventDefault();
      qmBox.hidden = true;
      return;
    }
  }
  if (typeof handleMentionKeydown === "function" && handleMentionKeydown(e, $("msg-in"))) return;
  dispatchShortcut("composer", e, { typing: true });
});
$("msg-in").addEventListener("paste", (e) => {
  const cd = e.clipboardData;
  let f = [...(cd ? cd.files : [])];
  if (!f.length && cd && cd.items) {
    f = [...cd.items].filter((it) => it.kind === "file").map((it) => it.getAsFile()).filter(Boolean);
  }
  if (f.length) { e.preventDefault(); stageFiles(f); return; }
  if (!cd) return;
  e.preventDefault(); insertPlainTextAtCursor($("msg-in"), cd.getData("text/plain"));
});
document.addEventListener("click", (e) => { const st = $("stickers"); if (!st.hidden && !st.contains(e.target) && !e.target.closest("#btn-sticker")) st.hidden = true; });
document.addEventListener("click", (e) => { const em = $("emoji"); if (!em.hidden && !em.contains(e.target) && !e.target.closest("#btn-emoji")) em.hidden = true; });
document.addEventListener("click", (e) => { const qm = $("quick-msgs"); if (qm && !qm.hidden && !qm.contains(e.target) && e.target !== $("msg-in") && !(e.target && e.target.closest && e.target.closest("#msg-in"))) qm.hidden = true; });
document.addEventListener("click", (e) => {
  if (S.cm.devMenu && !(e.target && typeof e.target.closest === "function" && e.target.closest(".zcall-grp"))) {
    S.cm.devMenu = "";
    renderCallCard();
  }
});
const mp = $("mainpane"); let dragN = 0; const dz = h("div", { class: "dropzone", hidden: true }, "Thả tệp để gửi"); mp.append(dz);
mp.addEventListener("dragenter", (e) => { if (S.cur && S.tab === "chats" && e.dataTransfer && [...e.dataTransfer.types].includes("Files")) { dragN++; dz.hidden = false; } });
mp.addEventListener("dragleave", () => { dragN = Math.max(0, dragN - 1); if (!dragN) dz.hidden = true; });
mp.addEventListener("dragover", (e) => { if (S.cur) e.preventDefault(); });
mp.addEventListener("drop", (e) => { e.preventDefault(); dragN = 0; dz.hidden = true; if (S.cur && e.dataTransfer.files.length) stageFiles(e.dataTransfer.files); });
document.addEventListener("keydown", (e) => {
  if (_lbEl) return;
  if (_qmDlgEl && _qmDlgEl.isConnected !== false) {
    if (e.key === "Escape") { e.preventDefault(); closeQuickMsgModal(); }
    return;
  }
  if (_qsEl && _qsEl.isConnected !== false) {
    if (isQuickSwitcherBlocked()) { closeQuickSwitcher(false); return; }
    if (e.isComposing || e.keyCode === 229) return;
    if ((e.ctrlKey || e.metaKey) && !e.altKey && (e.key || "").toLowerCase() === "k") {
      e.preventDefault();
      closeQuickSwitcher(true);
      return;
    }
    dispatchShortcut("quick-switcher", e, { typing: false });
    return;
  }
  const typing = isTypingElement(document.activeElement);
  dispatchShortcut("global", e, { typing });
});
const GLOBAL_ERR_COOLDOWN_MS = 10000;
const GLOBAL_ERR_LOG_WINDOW_MS = 10000;
const GLOBAL_ERR_MAX_LOGS = 5;
const _globalErrState = { bannerShownAt: null, dismissedAt: null, logWindowStart: null, logCount: 0 };
function isIgnorableGlobalError(_kind, evOrErr) {
  if (evOrErr && evOrErr.target && evOrErr.target !== window && evOrErr.target.tagName) return true;
  const rawMsg = typeof evOrErr === "string" ? evOrErr
    : String((evOrErr && (evOrErr.message || (evOrErr.error && evOrErr.error.message) || (evOrErr.reason && evOrErr.reason.message) || evOrErr.reason)) || "");
  if (/ResizeObserver loop/i.test(rawMsg)) return true;
  return false;
}
function ensureGlobalErrorBanner() {
  let bar = $("global-err-bar");
  if (!bar) {
    bar = h("div", { id: "global-err-bar", class: "err-banner", role: "alert", "aria-live": "polite", hidden: true },
      h("span", { class: "err-banner-txt" }, "Có lỗi giao diện"),
      h("button", { type: "button", class: "btn sm primary", onclick: () => reloadApp() }, "Tải lại"),
      h("button", { type: "button", class: "icon-btn err-banner-close", "aria-label": "Đóng thông báo lỗi", title: "Đóng", onclick: () => hideGlobalErrorBanner() }, "×"));
    if (document.body) document.body.append(bar);
  }
  return bar;
}
function hideGlobalErrorBanner(nowMs) {
  const t = Number.isFinite(nowMs) ? nowMs : Date.now();
  _globalErrState.dismissedAt = t;
  const bar = $("global-err-bar");
  if (bar) bar.hidden = true;
}
function resetGlobalErrorState() {
  _globalErrState.bannerShownAt = null;
  _globalErrState.dismissedAt = null;
  _globalErrState.logWindowStart = null;
  _globalErrState.logCount = 0;
  const bar = $("global-err-bar");
  if (bar) bar.hidden = true;
}
function reportGlobalUiError(kindOrErr, errOrNow, maybeNow) {
  const hasKind = typeof kindOrErr === "string";
  const kind = hasKind ? kindOrErr : "error";
  const err = hasKind ? errOrNow : kindOrErr;
  const nowArg = hasKind ? maybeNow : errOrNow;
  const t = Number.isFinite(nowArg) ? nowArg : Date.now();
  if (isIgnorableGlobalError(kind, err)) return false;
  if (_globalErrState.logWindowStart === null || t - _globalErrState.logWindowStart >= GLOBAL_ERR_LOG_WINDOW_MS) {
    _globalErrState.logWindowStart = t;
    _globalErrState.logCount = 0;
  }
  if (_globalErrState.logCount < GLOBAL_ERR_MAX_LOGS) {
    _globalErrState.logCount++;
    try { console.error("[ralo-ui:" + kind + "]", err); } catch (e) { /* bỏ qua */ }
  }
  const bar = ensureGlobalErrorBanner();
  if (!bar) return true;
  const inDismissCooldown = _globalErrState.dismissedAt !== null && (t - _globalErrState.dismissedAt) < GLOBAL_ERR_COOLDOWN_MS;
  if (bar.hidden && !inDismissCooldown) {
    bar.hidden = false;
    _globalErrState.bannerShownAt = t;
  }
  return true;
}
function onGlobalError(ev) {
  if (isIgnorableGlobalError("error", ev)) return;
  reportGlobalUiError("error", (ev && (ev.error || ev.message)) || ev);
}
function onGlobalRejection(ev) {
  if (isIgnorableGlobalError("unhandledrejection", ev)) return;
  reportGlobalUiError("unhandledrejection", ev && "reason" in ev ? ev.reason : ev);
}
if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
  window.addEventListener("error", onGlobalError);
  window.addEventListener("unhandledrejection", onGlobalRejection);
}
try {
  if (!window.Look) applyTheme(localStorage.getItem("zalo-theme") || "auto");
  S.sound = localStorage.getItem("zalo-sound") !== "0";
} catch (e) { /* mặc định */ }
if (typeof window.__ZALO_TEST_HOOK__ === "function") window.__ZALO_TEST_HOOK__({ S, noOverlap, setCapped, addCapped, trimPeople, releaseMsgMedia, drainProfiles, ICONS, svg, setTab, syncRailButtons, displayName, peerName, convName, refreshPeople, avatar, loadMyProfile, memberRows, bubbleBody, renderMsgs, openMsgMenu, msgMenuItems, canReply, loadReactions, reactKeys, reactKey, reactionsForMsg, reactChips, myReactionKey, reactTo, removeReaction, normalizeReaction, summarizeReactions, openReactionSheet, closeReactionSheet, QUICK_KEYS, REACTIONS, reactionBarFor, REACT_EMOJI, applyReactionEvent, enterSelect, exitSelect, renderSelBar, selectedMsgs, normMsg, sendFiles, mediaToggles, startBrowserMic, toggleRecord, changeGain, mergeMsgs, startCall, openThread, videoView, showVideoWin, renderCallCard, applyCm, openCallWindow, closeCallWindow, callWinOpen, syncCallWinClosed, answerCall, setContacts, renderInfo, infoExtras, infoGroupSettings, infoGroupMembers, loadConversations, loadCalls, connectSse, onMessageEvent, renderCallsPage, renderWatch, renderFeed, loadFeed, feedImgUrl, toggleFeedBlock, renderCloud, cloudUsageNumbers, cloudFmtBytes, cloudSafeEntries, renderCloudMediaSearch, renderCloudDownloads, renderCloudVerify, cloudMediaList, cloudParseNoiseIds, cloudMediaUrls, openForward, openContactDialog, sessionEndText, runPill, wsPill, setAccount, setWebhook, startQr, openTimelineFromQr, boot, clearComposer, loadGroupPins, renderPinBar, jumpToPinMessage, hidePinBar, getPinBar, pinItemTitle, renderTray, isVideoFile, isVideoMsg, mediaSrc, albumOf, albumBody, beep, checkIncomingCallStale, removeThreadLocal, renderChips, renderList, syncChatHeadShadow, photoSrc, localSrc, viewUrl, downloadUrl, loadHistory, loadFiles, pickCallDevices, setCalls, setMacCallDevices, listDevices, loadDesktopDevices, matchDesktopTransport, pickAutoDevice, resolveCallDevice, getMedia, devPref, devPrefLabel, setDevPref, callDevices, startListen, startBrowserCam, applyCallDevices, loadMoreHistory, matchChatMessages, openChatSearch, closeChatSearch, runChatSearch, stepChatSearch, normalizeQuickMessages, loadQuickMessages, updateQuickMsgSuggest, pickQuickMessage, openQuickMsgModal, saveQuickMessage, deleteQuickMessage, collectThreadPhotos, collectThreadMedia, openLightbox, closeLightbox, withAcct, safeUrl, uiConfirm, uiPrompt, cancelRecord, callWinPref, saveToDevice, apiForm, applyComposerFormat, syncInfo, sendText, sendReply, undoMsg, undoMulti, deleteMine, toList, renderContactsPage, phoneLookupProfile, lookupPhoneByNumber, renderPhoneLookupCard, formatPhoneDisplay, toggleFontPop, setData, setUi, setDiag, setSecurity, cogMenu, setAccounts, svcBody, startListenWithSink, stopBrowserMic, stopBrowserCam, stopListen, replyAutoTag, setReply, syncAppearance, loadWallpapers, openWallpaperPicker, retryViewUrl, MEDIA_SLOW_MSG, MEDIA_PROCESSING_MSG, parseRetryAfterMs, mediaBoxSize, redownload, api, stickerMeta, isStickerMsg, resolveStickerUrl, openPinExternalUrl, cacheStickerItem, stickerSpecFromObj, createStickerVisual, loadStickers, toggleStickers, quoteBlock, msgThumbSrc, quoteThumbSrc, quoteMsgTypeOf, quoteContentOf, findQuotedMsg, applyScale, autoScale, setScale, scalePref, extractComposerContent, autoMentions, pickMention, updateMentions, createMentionTag, convertTypedMentions, syncMentionsFromEditor, handleMentionKeydown, insertPlainTextAtCursor, prepareMentionsForSend, reactionIconUrl, reactionIconEl, stickerDurationMs, STICKER_EXT, builtInStickerSpec, isCloudRow, isBotRow, isOaRow, isVerifiedRow, isSpecialRow, isPinnedConv, convRow, loadContacts, syncCloudHistory, strangerList, matchesQuery, specialKindLabel, threadKindLabel, isTabActive, distanceFromBottom, isNearBottom, isActivelyViewingBottom, isStickBottom, setStickBottom, keepMsgsBottomIfSticking, syncScrollDownBtn, scrollToBottom, flushPendingSeen, onMsgsScroll, onVisibilityOrFocus, resetScrollDownState, clearUnreadNewBadge, renderServices, updateServiceCountLabels, renderP2Invites, renderP2Pending, renderP2Labels, renderP2AutoReply, renderP2Catalog, renderP2Board, renderP2Screen, p2Hub, p2ListItems, p2ItemName, p2ItemId, normalizePollOptions, pollCardModel, P2_SCREENS, svcVerifyInfo, svcItem, encodeCanvasJpeg, dataUrlToJpegBytes, reportCamTrace, attachCamVideo, avatarSig, syncMsgsIncremental, patchMsgReactions, patchListTimes, patchListFootStatus, renderBadges, notifyIncoming, notifyOn, setNotifyPref, autostartOn, startPoll, pollQr, qrBack, SVC_PURPOSE_GROUPS, SVC_GROUP_MAP, svcPurposeGroup, svcHasSideEffect, isChatSvcAvailable, openServicesForContext, ensureCatalog, ensureSvcStatus, svcStatusBox, toggleChatSvcPanel, openChatSvcPanel, closeChatSvcPanel, chatSvcItemsFor, CHAT_SLASH_SERVICES, matchedSlashServices, openComposerSvcForm, closeComposerSvcForm, renderSvcResult, findCloudRow, saveMsgToCloud, webQrUserAgent, contactMenu, syncCallButtons, isWebSession, WEB_CALL_TOOLTIP, syncSelfVideo, setVideoSwap, setPipCorner, toggleVideoFullscreen, exitVideoZoom, shrinkVideoView, cleanupVideoView, macVideoWinSupported, macVideoWinOpen, isVideoCallActive, syncMacVideoWindow, openMacVideoWindow, focusMacVideoWindow, dockMacVideoWindow, supportsSpeakerSinkSelect, setCallGain, selectMacCallDevice, toggleMacSpeaker, buildMacVideoControlState, syncMacVideoControlState, handleMacVideoControl, macCallControlBar, FFMPEG_MISSING_MSG, isVideoFfmpegMissing, MEDIA_ERR, boardItemTopicId, boardItemTitle, boardItemTypeLabel, isBoardItemPinned, toggleBoardPin, unpinPinBarItem, normalizeBoardItem, p2HexToInt, p2IntToHex, rebasePartialComposerState, SET_GROUPS, renderSettings, muteEntry, applyMuteData, loadMutes, setLocalMute, isConvMuted, isMentionOfMe, unreadTotal, parseHmMinutes, normalizeQuietHours, getQuietHours, setQuietHours, isQuietHoursActive, QUIET_HOURS_KEY, SHORTCUTS, dispatchShortcut, setShortcuts, quickSwitcherItems, openQuickSwitcher, closeQuickSwitcher, toggleQuickSwitcher, reportGlobalUiError, hideGlobalErrorBanner, resetGlobalErrorState, onGlobalError, onGlobalRejection, requestVideoUpgrade, respondVideoUpgrade, getVideoUpgradeState, applyVideoUpgradeEvent, secretInput, fillComposerDraft, openFeaturesMenu, setAi, accName, accountSubtitle, avatarMenu, buildExportUrl, currentAccountLabel, downloadApiBlob, loadNotifications, markNotificationRead, openExportModal, openNotificationTarget, refreshAccounts, reloadApp, renderBackupSection, renderNotifications, syncAccountBadge, syncNotifBadge, normalizePublicDomain, getPublicDomain, publicOrigin, buildCallWindowUrl, savePublicDomain, RaloTimeline: typeof window !== "undefined" ? window.RaloTimeline : undefined });   // chỉ để kiểm thử giao diện
applyScale(); setTab("chats"); updateSendButtons(); privacyInit(); boot();
})();
