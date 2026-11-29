((root, factory) => {
  const api = factory();
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.ZaloSse = api;
})(typeof window === "undefined" ? globalThis : window, () => {
  const STALE_MS = 45000;
  const WATCHDOG_MS = 10000;
  const CONNECT_TIMEOUT_MS = 20000;
  const RETRY_DELAYS = [1000, 2000, 5000, 10000, 15000, 30000];

  function createSseRecovery(options) {
    const EventSourceImpl = options.EventSource;
    const url = options.url || "/api/events";     // KHÔNG mặc định bỏ ?account=: thiếu nó thì server coi là "mọi tài khoản" (xem app.js connectSse).
    const now = options.now || Date.now;
    const setTimer = options.setTimeout || setTimeout;
    const clearTimer = options.clearTimeout || clearTimeout;
    const isVisible = options.isVisible || (() => true);
    const onOpen = options.onOpen || (() => {});
    const onClose = options.onClose || (() => {});
    const onSeen = options.onSeen || (() => {});
    const onRecover = options.onRecover || (() => {});
    const listeners = options.listeners || {};
    let source = null;
    let opened = false;
    let seenAt = 0;
    let watchdog = null;
    let retry = null;
    let retryIndex = 0;
    let stopped = false;
    let needsRecover = false;
    let connectTimer = null;
    let connectStartedAt = 0;
    let lastErrorAt = 0;

    function clearWatchdog() {
      if (watchdog !== null) { clearTimer(watchdog); watchdog = null; }
    }

    function clearConnectTimer() {
      if (connectTimer !== null) { clearTimer(connectTimer); connectTimer = null; }
    }

    function markSeen(es) {
      if (source !== es) return;
      seenAt = now();
      onSeen(seenAt);
      if (opened) scheduleWatchdog();
    }

    function scheduleWatchdog() {
      clearWatchdog();
      if (!opened || stopped) return;
      const elapsed = now() - seenAt;
      const delay = elapsed > STALE_MS ? WATCHDOG_MS : Math.min(WATCHDOG_MS, STALE_MS + 1 - elapsed);
      watchdog = setTimer(() => {
        watchdog = null;
        if (!opened || stopped) return;
        if (source && source.readyState === 2) {
          resume();
          return;
        }
        if (isVisible() && now() - seenAt > STALE_MS) {
          resume();
          return;
        }
        scheduleWatchdog();
      }, delay);
    }

    function closeCurrent() {
      clearWatchdog();
      clearConnectTimer();
      connectStartedAt = 0;
      const old = source;
      source = null;
      seenAt = 0;
      if (old) old.close();
      if (opened) { opened = false; onClose(); }
    }

    function scheduleRetry(markRecover) {
      if (markRecover) needsRecover = true;
      lastErrorAt = now();
      closeCurrent();
      if (retry !== null) { clearTimer(retry); retry = null; }
      const delay = RETRY_DELAYS[Math.min(retryIndex, RETRY_DELAYS.length - 1)];
      retryIndex++;
      retry = setTimer(() => { retry = null; connect(); }, delay);
    }

    function connect() {
      if (stopped || !EventSourceImpl) return;
      if (retry !== null) { clearTimer(retry); retry = null; }
      closeCurrent();
      let es;
      try {
        es = new EventSourceImpl(url);
      } catch (e) {
        scheduleRetry(true);
        return;
      }
      source = es;
      connectStartedAt = now();
      connectTimer = setTimer(() => {
        connectTimer = null;
        if (source !== es || opened || stopped) return;
        if (now() - connectStartedAt < CONNECT_TIMEOUT_MS / 2) return;
        scheduleRetry(true);
      }, CONNECT_TIMEOUT_MS);
      es.onopen = () => {
        if (source !== es || stopped) return;
        clearConnectTimer();
        connectStartedAt = 0;
        opened = true;
        retryIndex = 0;
        const reconnected = needsRecover;
        needsRecover = false;
        markSeen(es);
        onOpen(reconnected);
        if (reconnected) {
          Promise.resolve().then(onRecover).catch(() => {});
        }
      };
      es.onerror = () => {
        if (source !== es || stopped) return;
        scheduleRetry(true);
      };
      for (const [name, listener] of Object.entries(listeners)) {
        es.addEventListener(name, (event) => {
          if (source !== es || stopped) return;
          markSeen(es);
          listener(event);
        });
      }
      es.addEventListener("ping", () => markSeen(es));
    }

    function start() { stopped = false; connect(); }
    function resume() {
      if (stopped || !EventSourceImpl) return false;
      needsRecover = false;
      connect();
      Promise.resolve().then(onRecover).catch(() => {});
      return true;
    }
    function stop() {
      stopped = true;
      needsRecover = false;
      lastErrorAt = 0;
      if (retry !== null) { clearTimer(retry); retry = null; }
      clearConnectTimer();
      closeCurrent();
    }

    return {
      start,
      resume,
      stop,
      get source() { return source; },
      get connected() { return opened; },
      isStale: () => !stopped && (
        opened
          ? (now() - seenAt > STALE_MS || Boolean(source && source.readyState === 2))
          : ((retry !== null && now() - lastErrorAt >= 2000) || (connectStartedAt > 0 && now() - connectStartedAt > CONNECT_TIMEOUT_MS))
      ),
    };
  }

  function bindResumeEvents(doc, win, getRecovery) {
    const resume = () => {
      const recovery = getRecovery();
      if (!doc.hidden && recovery) recovery.resume();
    };
    const wakeIfStale = () => {
      const recovery = getRecovery();
      if (!doc.hidden && recovery && recovery.isStale && recovery.isStale()) {
        recovery.resume();
      }
    };
    doc.addEventListener("visibilitychange", resume);
    win.addEventListener("focus", resume);
    win.addEventListener("online", resume);
    win.addEventListener("pageshow", resume);
    if (doc && typeof doc.addEventListener === "function") {
      doc.addEventListener("pointerdown", wakeIfStale);
      doc.addEventListener("keydown", wakeIfStale);
    }
  }

  async function catchUpThread({ current, lastTime, api, mergeMsgs, loadFiles, renderMsgs, shouldMarkRead, onNewMessages }) {
    const thread = current();
    if (!thread) return false;
    const kind = thread.type === "group" ? "group" : "user";
    const markRead = typeof shouldMarkRead === "function" ? Boolean(shouldMarkRead(thread)) : true;
    const path = "/api/thread/" + encodeURIComponent(thread.id) + "/updates?type=" + kind + "&after=" + Math.max(0, lastTime() - 1) + (markRead ? "" : "&mark_read=0");
    const data = await api(path);
    if (current() !== thread || data.error) return false;
    const messages = data.messages || [];
    if (!messages.length) return false;
    const changed = mergeMsgs(messages);
    if (changed) {
      if (typeof onNewMessages === "function") onNewMessages(messages, thread, markRead);
      renderMsgs();
      await loadFiles();
      if (current() === thread) renderMsgs();
    }
    return changed;
  }

  return { createSseRecovery, bindResumeEvents, catchUpThread };
});
