//! Minimal PWA served by `mu-push` when `[web_push]` is enabled.
//!
//! Installable on the iOS Home Screen from Safari, subscribes via PushManager
//! using a short-lived pairing code from the native mu app, and bounces tapped
//! notifications to `mu://push?registration=...&event=...`.

pub struct Asset {
    pub content_type: &'static str,
    pub cache_control: &'static str,
    pub service_worker_allowed: bool,
    pub body: &'static [u8],
}

pub fn get(path: &str) -> Option<Asset> {
    match path {
        "/" | "/index.html" => Some(Asset {
            content_type: "text/html; charset=utf-8",
            cache_control: "no-cache",
            service_worker_allowed: false,
            body: INDEX_HTML.as_bytes(),
        }),
        "/open" => Some(Asset {
            content_type: "text/html; charset=utf-8",
            cache_control: "no-store",
            service_worker_allowed: false,
            body: OPEN_HTML.as_bytes(),
        }),
        "/manifest.webmanifest" => Some(Asset {
            content_type: "application/manifest+json; charset=utf-8",
            cache_control: "no-cache",
            service_worker_allowed: false,
            body: MANIFEST_JSON.as_bytes(),
        }),
        "/sw.js" => Some(Asset {
            content_type: "application/javascript; charset=utf-8",
            cache_control: "no-cache",
            service_worker_allowed: true,
            body: SW_JS.as_bytes(),
        }),
        "/icon.png" => Some(Asset {
            content_type: "image/png",
            cache_control: "public, max-age=86400",
            service_worker_allowed: false,
            body: ICON_PNG,
        }),
        _ => None,
    }
}

const ICON_PNG: &[u8] = include_bytes!("../../../ios/App/Assets.xcassets/AppIcon.appiconset/mu.png");

const MANIFEST_JSON: &str = r##"{
  "name": "mu Push",
  "short_name": "mu Push",
  "start_url": "/",
  "scope": "/",
  "display": "standalone",
  "background_color": "#111216",
  "theme_color": "#111216",
  "icons": [
    { "src": "/icon.png", "sizes": "512x512", "type": "image/png", "purpose": "any maskable" }
  ]
}
"##;

const SW_JS: &str = r#"self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (event) => event.waitUntil(self.clients.claim()));

function parse(event) {
  try {
    return event.data ? event.data.json() : null;
  } catch {
    return null;
  }
}

// Every push must show a notification: iOS revokes permission after silent pushes.
self.addEventListener("push", (event) => {
  const n = parse(event) || {};
  const title = typeof n.title === "string" && n.title ? n.title : "mu";
  const options = {
    body: typeof n.body === "string" && n.body ? n.body : "A session needs your attention",
    icon: "/icon.png",
    data: {
      registration: typeof n.registration === "string" ? n.registration : "",
      event: typeof n.event === "string" ? n.event : "",
    },
  };
  if (typeof n.tag === "string" && n.tag) {
    options.tag = n.tag;
    options.renotify = true;
  }
  event.waitUntil(self.registration.showNotification(title, options));
});

async function openTarget(data) {
  const reg = data && data.registration ? data.registration : "";
  const ev = data && data.event ? data.event : "";
  const path =
    reg && ev
      ? `/open?registration=${encodeURIComponent(reg)}&event=${encodeURIComponent(ev)}`
      : "/";
  const url = new URL(path, self.location.origin).href;
  const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
  const existing = windows.find((w) => new URL(w.url).origin === self.location.origin);
  if (!existing) {
    await self.clients.openWindow(url);
    return;
  }
  await existing.focus();
  if (existing.url !== url && "navigate" in existing) {
    await existing.navigate(url);
  }
}

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  event.waitUntil(openTarget(event.notification.data));
});
"#;

const INDEX_HTML: &str = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<meta name="apple-mobile-web-app-capable" content="yes">
<meta name="apple-mobile-web-app-status-bar-style" content="black-translucent">
<meta name="apple-mobile-web-app-title" content="mu Push">
<link rel="manifest" href="/manifest.webmanifest">
<link rel="apple-touch-icon" href="/icon.png">
<title>mu Push</title>
<style>
  :root { color-scheme: light dark; font-family: -apple-system, BlinkMacSystemFont, system-ui, sans-serif; }
  body { margin: 0; padding: env(safe-area-inset-top) 20px env(safe-area-inset-bottom); min-height: 100dvh; display: flex; align-items: center; justify-content: center; background: Canvas; color: CanvasText; box-sizing: border-box; }
  main { width: 100%; max-width: 400px; }
  .head { display: flex; align-items: center; gap: 12px; margin-bottom: 16px; }
  .head img { width: 44px; height: 44px; border-radius: 10px; }
  h1 { font-size: 22px; margin: 0; }
  p { line-height: 1.45; margin: 0 0 14px; opacity: 0.85; font-size: 15px; }
  .card { border: 1px solid color-mix(in srgb, CanvasText 15%, transparent); border-radius: 14px; padding: 16px; margin-bottom: 14px; }
  label { display: block; font-size: 13px; font-weight: 600; margin-bottom: 6px; opacity: 0.8; }
  input { width: 100%; box-sizing: border-box; font: 600 18px/1.3 ui-monospace, SFMono-Regular, Menlo, monospace; letter-spacing: 0.08em; text-transform: uppercase; padding: 12px; border-radius: 10px; border: 1px solid color-mix(in srgb, CanvasText 22%, transparent); background: transparent; color: inherit; }
  button { width: 100%; margin-top: 12px; padding: 13px 16px; border: 0; border-radius: 10px; font: 600 16px/1.2 inherit; cursor: pointer; background: #0a84ff; color: #fff; }
  button:disabled { opacity: 0.5; cursor: default; }
  button.secondary { background: color-mix(in srgb, CanvasText 12%, transparent); color: inherit; }
  .status { font-size: 14px; margin-top: 12px; min-height: 1.4em; }
  .err { color: #ff453a; }
  .ok { color: #30d158; }
  .hidden { display: none; }
</style>
</head>
<body>
<main>
  <div class="head">
    <img src="/icon.png" alt="mu">
    <h1>mu Push</h1>
  </div>

  <div id="install-hint" class="card hidden">
    <p><strong>Add to Home Screen first.</strong> On iPhone and iPad, Safari only delivers Web Push notifications to web apps opened from the Home Screen.</p>
    <p style="margin-bottom:0">Tap <strong>Share</strong> → <strong>Add to Home Screen</strong>, then open <strong>mu Push</strong> from your Home Screen.</p>
  </div>

  <div id="pair-card" class="card">
    <p>In the <strong>mu</strong> app, open a saved connection's <strong>⋯</strong> menu, choose <strong>Enable Notifications</strong>, and paste the pairing code here.</p>
    <label for="code">Pairing code</label>
    <input id="code" type="text" autocomplete="off" autocorrect="off" autocapitalize="characters" spellcheck="false" placeholder="XXXX-XXXX-XXXX">
    <button id="enable" type="button">Enable Notifications</button>
    <div id="status" class="status" role="status"></div>
  </div>

  <div id="active-card" class="card hidden">
    <p class="ok" style="font-weight:600">Notifications are active on this device.</p>
    <p>Tapping a notification opens the session in the <strong>mu</strong> app. You can keep this icon in a folder, but removing it from the Home Screen turns off notifications.</p>
    <button id="relink" type="button" class="secondary">Pair with a new code</button>
    <button id="disable" type="button" class="secondary">Unsubscribe this browser</button>
  </div>
</main>
<script>
const $ = (id) => document.getElementById(id);

function decodeKey(b64) {
  const padded = b64 + "=".repeat((4 - (b64.length % 4)) % 4);
  const bin = atob(padded.replace(/-/g, "+").replace(/_/g, "/"));
  return Uint8Array.from(bin, (c) => c.charCodeAt(0));
}

function sameBytes(buf, bytes) {
  if (!buf) return false;
  const a = new Uint8Array(buf);
  return a.length === bytes.length && a.every((v, i) => v === bytes[i]);
}

function setStatus(text, kind) {
  const el = $("status");
  el.textContent = text;
  el.className = "status" + (kind ? " " + kind : "");
}

function isIOS() {
  return /iPhone|iPad|iPod/.test(navigator.userAgent) ||
    (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
}

function isStandalone() {
  return window.matchMedia("(display-mode: standalone)").matches || navigator.standalone === true;
}

const PAIRED_KEY = "mu_push_paired";
let swRegPromise = null;

function ensureServiceWorker() {
  if (!swRegPromise) {
    swRegPromise = navigator.serviceWorker.register("/sw.js", { scope: "/" }).then((reg) => {
      if (reg.active) return reg;
      return Promise.race([
        navigator.serviceWorker.ready,
        new Promise((_, reject) =>
          setTimeout(() => reject(new Error("Service worker did not activate. Check HTTPS and /sw.js.")), 10000)
        ),
      ]);
    });
  }
  return swRegPromise;
}

async function init() {
  if (isIOS() && !isStandalone()) {
    $("install-hint").classList.remove("hidden");
  }
  if ("serviceWorker" in navigator && "PushManager" in window) {
    try {
      const reg = await ensureServiceWorker();
      const sub = await reg.pushManager.getSubscription();
      if (sub && Notification.permission === "granted" && localStorage.getItem(PAIRED_KEY) === "1") {
        $("active-card").classList.remove("hidden");
        $("pair-card").classList.add("hidden");
      }
    } catch {}
  }
}

$("relink").addEventListener("click", () => {
  $("active-card").classList.add("hidden");
  $("pair-card").classList.remove("hidden");
  $("code").focus();
});

$("disable").addEventListener("click", async () => {
  try {
    const reg = await ensureServiceWorker();
    const sub = await reg.pushManager.getSubscription();
    if (sub) await sub.unsubscribe();
    localStorage.removeItem(PAIRED_KEY);
    $("active-card").classList.add("hidden");
    $("pair-card").classList.remove("hidden");
    setStatus("Browser subscription removed. Also disable notifications on the connection in mu to revoke it at the broker.", "");
  } catch (e) {
    setStatus(String(e), "err");
  }
});

$("enable").addEventListener("click", async () => {
  const code = $("code").value.trim();
  if (!code) {
    setStatus("Paste the pairing code from the mu app first.", "err");
    return;
  }
  if (!("serviceWorker" in navigator) || !("PushManager" in window) || !("Notification" in window)) {
    setStatus("Web Push is unavailable here. On iOS, add this page to your Home Screen and open it from there.", "err");
    return;
  }
  $("enable").disabled = true;
  setStatus("Requesting notification permission…", "");
  try {
    const permission = await Notification.requestPermission();
    if (permission !== "granted") {
      throw new Error("Notification permission was " + permission + ".");
    }
    setStatus("Subscribing…", "");
    const keyRes = await fetch("/web/vapid-key", { cache: "no-store" });
    if (!keyRes.ok) throw new Error("Could not fetch broker VAPID key (" + keyRes.status + ").");
    const { public_key } = await keyRes.json();
    const key = decodeKey(public_key);
    const reg = await ensureServiceWorker();
    let sub = await reg.pushManager.getSubscription();
    if (sub && !sameBytes(sub.options.applicationServerKey, key)) {
      await sub.unsubscribe();
      sub = null;
    }
    if (!sub) {
      sub = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key });
    }
    const json = sub.toJSON();
    const res = await fetch("/web/subscribe", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        code,
        endpoint: json.endpoint,
        p256dh: json.keys && json.keys.p256dh,
        auth: json.keys && json.keys.auth,
      }),
    });
    if (!res.ok) {
      localStorage.removeItem(PAIRED_KEY);
      const err = await res.json().catch(() => ({}));
      throw new Error("Pairing failed: " + (err.error || res.status));
    }
    localStorage.setItem(PAIRED_KEY, "1");
    $("code").value = "";
    setStatus("Paired! Notifications are enabled.", "ok");
    $("pair-card").classList.add("hidden");
    $("active-card").classList.remove("hidden");
  } catch (e) {
    swRegPromise = null;
    setStatus((e && e.message) || String(e), "err");
  } finally {
    $("enable").disabled = false;
  }
});

init();
</script>
</body>
</html>
"##;

const OPEN_HTML: &str = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<title>Opening mu…</title>
<style>
  :root { color-scheme: light dark; font-family: -apple-system, BlinkMacSystemFont, system-ui, sans-serif; }
  body { margin: 0; padding: 24px; min-height: 100dvh; display: flex; align-items: center; justify-content: center; background: Canvas; color: CanvasText; box-sizing: border-box; text-align: center; }
  main { max-width: 340px; width: 100%; }
  a.btn { display: block; margin-top: 16px; padding: 14px 18px; border-radius: 12px; background: #0a84ff; color: #fff; font: 600 17px/1.2 inherit; text-decoration: none; }
  p { opacity: 0.8; font-size: 15px; line-height: 1.45; }
</style>
</head>
<body>
<main>
  <p id="msg">Opening session in mu…</p>
  <a id="open" class="btn" href="mu://">Open in mu</a>
</main>
<script>
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const params = new URLSearchParams(window.location.search);
const reg = params.get("registration") || "";
const ev = params.get("event") || "";
if (uuid.test(reg) && uuid.test(ev)) {
  const target = `mu://push?registration=${encodeURIComponent(reg)}&event=${encodeURIComponent(ev)}`;
  document.getElementById("open").href = target;
  window.location.replace(target);
} else {
  document.getElementById("msg").textContent = "Invalid notification target.";
}
</script>
</body>
</html>
"##;
