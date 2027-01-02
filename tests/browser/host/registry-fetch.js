// Runs one check of weight downloads in a worker, as the application downloads. The registry has another origin than this page.
import start, { check } from './engine.js';

/** How many requests the registry has seen since it was last asked, by their addresses. */
let registry;
const log = async () => (await fetch(`${registry}/log`, { cache: 'no-store' })).text();

/** Reads an address in a way that prefers any copy that the browser has. An answer that never ends is given up. */
async function read(address, cache) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 1500);
  try {
    const answer = await fetch(address, { cache, credentials: 'omit', signal: controller.signal });
    await answer.arrayBuffer();
  } catch { /* what matters is whether the registry was asked */ } finally {
    clearTimeout(timer);
  }
}

/** Whether a request that prefers a copy reached the registry after a download, and one after a request that may be cached did not. */
async function again(behaviour, weight) {
  const path = `${behaviour}/${encodeURIComponent(weight)}`;
  await log();
  await read(`${registry}/${path}`, 'force-cache');
  const asked = (await log()).split('\n').filter(Boolean);
  if (asked.join() !== path) return `a request that prefers a copy was answered without the registry, which saw [${asked}]`;
  const control = `whole/control-${behaviour}`;
  await read(`${registry}/${control}`, 'default');
  await log();
  await read(`${registry}/${control}`, 'force-cache');
  const seen = (await log()).split('\n').filter(Boolean);
  // WebKit may ask again even for what it may keep. Then only the storage of this origin could hold the weight.
  const webkit = navigator.userAgent.includes('AppleWebKit') && !navigator.userAgent.includes('Chrome');
  if (seen.length > 0 && !webkit) return `this browser caches nothing, so the check says nothing: the registry saw [${seen}]`;
  return stored();
}

/** Names what the storage of this origin holds, in which the checks themselves write nothing. */
async function stored() {
  const found = [...await caches.keys(), ...(await indexedDB.databases()).map(({ name }) => name)];
  for await (const name of (await navigator.storage.getDirectory()).keys()) found.push(name);
  return found.length === 0 ? '' : `the storage of this origin holds ${found}`;
}

const ask = async (question) => {
  const [kind, ...rest] = question.split(' ');
  return kind === 'log' ? log() : again(...rest);
};

onmessage = async ({ data }) => {
  try {
    ({ registry } = data);
    await start({ module_or_path: 'fetch_test_host_bg.wasm' });
    await check(data.name, registry, data.refused, ask);
    postMessage({});
  } catch (error) {
    postMessage({ error: String(error?.message ?? error) });
  }
};
