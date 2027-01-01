// Keeps the application's own files for offline use (A-053, A-159). It holds no weight: only the files that the build writes into the two lists (A-024).
const CACHE = 'application';
// The exact kernel is weak copyleft, so nothing fetches it before a STEP export does (A-097). It is kept from then on.
const ON_DEMAND = [];
let precached = [];

// The list stands in this call, in the form in which the licence gate reads it.
function precacheAndRoute(files) {
  precached = files.map((file) => file.url);
}

precacheAndRoute([]);

self.addEventListener('install', (event) => {
  event.waitUntil((async () => {
    await (await caches.open(CACHE)).addAll(precached);
    await self.skipWaiting();
  })());
});

// A browser may remove the cache and leave the worker, which is then not installed again. So the page asks at each visit that the files be there, and hears once they are.
self.addEventListener('message', (event) => event.waitUntil((async () => {
  const cache = await caches.open(CACHE);
  const held = new Set((await cache.keys()).map(({ url }) => url));
  await cache.addAll(precached.filter((file) => !held.has(new URL(file, self.location.href).href)));
  return {};
})().catch((reason) => ({ reason: String(reason) })).then((ended) => event.ports[0].postMessage(ended))));

self.addEventListener('activate', (event) => event.waitUntil(self.clients.claim()));

self.addEventListener('fetch', (event) => {
  event.respondWith((async () => {
    const cache = await caches.open(CACHE);
    const kept = await cache.match(event.request, { ignoreSearch: true });
    // A cached response keeps the address that it was stored under, and a worker would take that for its own and lose its query. A response made anew has none.
    if (kept) return new Response(kept.body, kept);
    const response = await fetch(event.request);
    if (response.ok && ON_DEMAND.some((address) => new URL(address, self.location.href).href === event.request.url)) await cache.put(event.request, response.clone());
    return response;
  })());
});
