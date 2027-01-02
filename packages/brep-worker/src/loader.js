// Fetches the exact kernel's module and loader, holds both against their pinned digests each time before anything of them is compiled (A-029), and keeps the files that the user has picked in their place (A-016).

const MODULE = 'replicad_single.wasm';
const LOADER = 'replicad_single.js';
const CACHE = 'exact-kernel';
// A cache is read by address. These two are never fetched.
const pickedAt = (name) => new URL(`picked/${name}`, 'https://exact-kernel.invalid/').href;

/** The kernel cannot be had, or a picked one cannot take its place. The caller omits STEP (A-147) or goes on with the shipped files. */
export class Unavailable extends Error {}

const hexadecimal = (bytes) => Array.from(new Uint8Array(bytes), (byte) => byte.toString(16).padStart(2, '0')).join('');

/** The SHA-256 digest of some bytes in hexadecimal digits. */
export const digest = async (bytes) => hexadecimal(await crypto.subtle.digest('SHA-256', bytes));

/** One shipped file with the pinned digest and size, from the cache or the network. A copy that is wrong is removed and fetched once more. */
async function shipped({ url, sha256, bytes: size }, cache) {
  let reason = 'it is neither cached nor can it be fetched';
  for (let attempt = 0; attempt < 2; attempt += 1) {
    let answer = await cache.match(url);
    if (answer === undefined) {
      try {
        answer = await fetch(url, { cache: attempt === 0 ? 'default' : 'reload' });
      } catch (error) {
        throw new Unavailable(`${url}: ${reason} (${error.message})`);
      }
      if (!answer.ok) throw new Unavailable(`${url}: ${reason} (the server answered ${answer.status})`);
      await cache.put(url, answer.clone());
    }
    const bytes = await answer.arrayBuffer();
    if (bytes.byteLength === size && (await digest(bytes)) === sha256) return bytes;
    await cache.delete(url);
    reason = 'it has not the pinned digest';
  }
  throw new Unavailable(`${url}: ${reason}`);
}

/** Imports a loader from bytes that `shipped` has checked, or that the user picked. */
async function imported(bytes) {
  const address = URL.createObjectURL(new Blob([bytes], { type: 'text/javascript' }));
  try {
    return await import(address);
  } finally {
    URL.revokeObjectURL(address);
  }
}

/** Starts a kernel from the bytes of its two files. */
async function started({ module, loader }) {
  const { default: start } = await imported(loader);
  // The loader would fetch the module by itself, unchecked, so it is given the instance of these very bytes. It never learns of a failure, which therefore ends the wait here.
  return new Promise((done, failed) => {
    const instantiateWasm = (imports, receive) => {
      WebAssembly.instantiate(module, imports).then(({ instance }) => receive(instance)).catch(failed);
      return {};
    };
    start({ instantiateWasm, print: () => {}, printErr: () => {} }).then(done, failed);
  });
}

/** Keeps the user's files in the place of the shipped ones, also after a reload. `null` goes back to those. */
export async function pick(files) {
  const cache = await caches.open(CACHE);
  if (files === null) {
    await Promise.all([MODULE, LOADER].map((name) => cache.delete(pickedAt(name))));
    return;
  }
  await cache.put(pickedAt(MODULE), new Response(files.module));
  await cache.put(pickedAt(LOADER), new Response(files.loader));
}

/**
 * Loads the picked kernel, or the shipped one where none is picked or the picked one does not do.
 *
 * `pins` gives the address, the digest, and the size of both shipped files, and `lacks` names what a started kernel lacks, or nothing.
 */
export async function load(pins, lacks) {
  const cache = await caches.open(CACHE);
  const [module, loader] = await Promise.all([MODULE, LOADER].map((name) => cache.match(pickedAt(name))));
  let refused = null;
  if (module !== undefined && loader !== undefined) {
    const files = { module: await module.arrayBuffer(), loader: await loader.arrayBuffer() };
    try {
      const kernel = await started(files);
      const missing = lacks(kernel);
      if (missing.length > 0) throw new Error(`it lacks ${missing.join(', ')}`);
      return { kernel, files, picked: true, refused };
    } catch (error) {
      refused = `the picked kernel cannot be used: ${error.message ?? error}`;
      await pick(null);
    }
  }
  const [own, glue] = await Promise.all([shipped(pins.module, cache), shipped(pins.loader, cache)]);
  const files = { module: own, loader: glue };
  try {
    return { kernel: await started(files), files, picked: false, refused };
  } catch (error) {
    throw new Unavailable(`the exact kernel does not start: ${error.message ?? error}`);
  }
}
