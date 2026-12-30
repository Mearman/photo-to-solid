// Keeps the application's own files for offline use (A-053, A-159). It holds no weight: only the files that the build lists (A-024).
const CACHE = 'application';

self.addEventListener('install', (event) => {
  event.waitUntil((async () => {
    const files = await (await fetch('files.json', { cache: 'no-store' })).json();
    await (await caches.open(CACHE)).addAll(files);
    await self.skipWaiting();
  })());
});

self.addEventListener('activate', (event) => event.waitUntil(self.clients.claim()));

self.addEventListener('fetch', (event) => {
  event.respondWith((async () => {
    const cache = await caches.open(CACHE);
    const kept = await cache.match(event.request, { ignoreSearch: true });
    // A cached response keeps the address that it was stored under, and a worker would take that for its own and lose its query. A response made anew has none.
    return kept ? new Response(kept.body, kept) : fetch(event.request);
  })());
});
