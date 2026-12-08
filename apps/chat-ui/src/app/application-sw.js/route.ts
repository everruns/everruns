import { hostOf } from "../../server/config";
import { applicationPresentation, installHeaders } from "../../server/application-pwa";

// THREAT[TM-WEB-023]: cache only the public offline document and immutable build assets. Authenticated
// API responses and navigations never enter CacheStorage; the reader owns its
// bounded, login-scoped text projection separately.
const worker = String.raw`const CACHE = "everruns-application-shell-v2";
let preparing;
function assetsIn(html) {
  return [...new Set([...html.matchAll(/(?:src|href)="(\/_next\/static\/[^"<>]+)"/g)].map(match => match[1].replaceAll("&amp;", "&")))];
}
function prepare() {
  if (preparing) return preparing;
  preparing = (async () => {
    const cache = await caches.open(CACHE);
    const document = await fetch("/offline", { cache: "reload", credentials: "omit" });
    if (!document.ok || !document.headers.get("content-type")?.includes("text/html")) throw new Error("Offline shell unavailable");
    const html = await document.clone().text();
    const assets = assetsIn(html);
    await Promise.all(assets.map(async path => {
      const response = await fetch(path, { credentials: "omit", cache: "reload" });
      if (!response.ok) throw new Error("Offline asset unavailable");
      await cache.put(path, response);
    }));
    await cache.put("/offline", document);
  })().finally(() => { preparing = undefined; });
  return preparing;
}
self.addEventListener("install", event => event.waitUntil(prepare().then(() => self.skipWaiting())));
self.addEventListener("activate", event => event.waitUntil((async () => {
  for (const name of await caches.keys()) if (name.startsWith("everruns-application-shell-") && name !== CACHE) await caches.delete(name);
  await self.clients.claim();
})()));
self.addEventListener("message", event => {
  if (event.data?.type === "PREPARE_OFFLINE" && event.source?.url && new URL(event.source.url).origin === self.location.origin) event.waitUntil(prepare().catch(() => {}));
});
self.addEventListener("fetch", event => {
  const url = new URL(event.request.url);
  if (url.origin !== self.location.origin || event.request.method !== "GET") return;
  if (url.pathname.startsWith("/_next/static/")) {
    event.respondWith((async () => {
      const cache = await caches.open(CACHE);
      const saved = await cache.match(event.request);
      if (saved) return saved;
      const response = await fetch(event.request);
      if (response.ok) {
        await cache.put(event.request, response.clone());
        const keys = await cache.keys();
        if (keys.length > 160) {
          const document = await cache.match("/offline");
          const keep = new Set(document ? assetsIn(await document.text()).map(path => new URL(path, self.location.origin).href) : []);
          let extra = keys.length - 160;
          for (const key of keys) {
            if (new URL(key.url).pathname !== "/offline" && !keep.has(key.url)) {
              await cache.delete(key);
              if (--extra <= 0) break;
            }
          }
        }
      }
      return response;
    })());
  } else if (event.request.mode === "navigate" && !url.searchParams.has("share") &&
    (url.pathname === "/" || url.pathname === "/offline" || /^\/(chats|rooms|memory)(\/[^/]+)?$/.test(url.pathname))) {
    event.respondWith(fetch(event.request).catch(async () => {
      const saved = await (await caches.open(CACHE)).match("/offline");
      return saved || new Response("Offline", { status: 503, headers: { "Content-Type": "text/plain" } });
    }));
  }
});`;

export async function GET(request: Request) {
  try {
    if (await applicationPresentation(hostOf(request)))
      return new Response(worker, {
        headers: {
          ...installHeaders,
          "Content-Type": "text/javascript",
          "Service-Worker-Allowed": "/",
        },
      });
  } catch {
    // Installation is available only on published Application hosts.
  }
  return new Response(null, { status: 404, headers: installHeaders });
}
