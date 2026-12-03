// Keeps the website, above all the /open/ redirect, available offline: a link
// in a "Blocked" entry of Google Calendar still opens Kaboome without network.
//
// - /open/ is served from the cache first (it only reads the #reference, which
//   never reaches any server) and refreshed in the background.
// - Everything else is fetched from the network first, the cache is the fallback.
// - Caches of other versions, including the old Kaboome demo that once had a
//   service worker at this path, are deleted on activation.
const CACHE = "kaboome-site-v2";
const CORE = ["./", "./de/", "./open/", "./style.css", "./favicon.svg"];
const scoped = (path) => new URL(path, self.registration.scope).href;

self.addEventListener("install", (event) => {
  event.waitUntil(
    (async () => {
      const cache = await caches.open(CACHE);
      await cache.addAll(CORE.map(scoped));
      await self.skipWaiting();
    })(),
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    (async () => {
      for (const key of await caches.keys()) if (key !== CACHE) await caches.delete(key);
      await self.clients.claim();
    })(),
  );
});

self.addEventListener("fetch", (event) => {
  const req = event.request;
  if (req.method !== "GET" || !req.url.startsWith(self.registration.scope)) return;
  const url = new URL(req.url);
  const isOpen = url.href.startsWith(scoped("./open/"));
  event.respondWith(isOpen ? cacheFirst(event, req) : networkFirst(req));
});

async function cacheFirst(event, req) {
  const cache = await caches.open(CACHE);
  const hit = await cache.match(req, { ignoreSearch: true });
  const refresh = fetch(req)
    .then((res) => (res.ok ? cache.put(req, res.clone()).then(() => res) : res))
    .catch(() => undefined);
  if (hit) {
    event.waitUntil(refresh);
    return hit;
  }
  return (await refresh) || Response.error();
}

async function networkFirst(req) {
  const cache = await caches.open(CACHE);
  try {
    const res = await fetch(req);
    if (res.ok) await cache.put(req, res.clone());
    return res;
  } catch {
    return (await cache.match(req, { ignoreSearch: true })) || Response.error();
  }
}
