// Reads and changes the store's bytes beneath the application, by the layout that crates/store-web gives them.
const settled = (request) => new Promise((done, failed) => {
  request.onsuccess = () => done(request.result);
  request.onerror = () => failed(request.error);
});

async function database() {
  // Opening with no version creates nothing that the application would miss, as long as it is closed and removed again.
  const known = await indexedDB.databases();
  if (!known.some(({ name }) => name === 'photo-to-solid')) return undefined;
  return settled(indexedDB.open('photo-to-solid'));
}

async function within(stores, mode, work) {
  const opened = await database();
  if (!opened) return undefined;
  try {
    if (!stores.every((store) => opened.objectStoreNames.contains(store))) return undefined;
    const transaction = opened.transaction(stores, mode);
    const ended = new Promise((done, failed) => {
      transaction.oncomplete = done;
      transaction.onabort = () => failed(transaction.error);
    });
    const result = await work(...stores.map((store) => transaction.objectStore(store)));
    await ended;
    return result;
  } finally {
    opened.close();
  }
}

const folder = async () => (await navigator.storage.getDirectory()).getDirectoryHandle('photo-to-solid');

function place(text) {
  const [kind, size, name] = text.split(' ');
  return { file: kind === 'file', size: Number(size), name };
}

const find = (key) => within(['items'], 'readonly', async (items) => {
  const found = await settled(items.get(key));
  return found && place(found);
});

/** The name and size of everything in the store, in the form that the tests read. */
export async function stored() {
  const listed = await within(['items', 'areas'], 'readonly', async (items, areas) => {
    const [keys, places, entries] = await Promise.all([settled(items.getAllKeys()), settled(items.getAll()), settled(areas.getAllKeys())]);
    return [
      ...keys.map((key, index) => [key, place(places[index]).size]),
      ...entries.map((entry) => [entry.startsWith('quarantine/') ? entry : `areas/${entry}`, 0]),
    ];
  });
  return listed ?? [];
}

export async function read(key) {
  const found = await find(key);
  if (!found) return null;
  if (!found.file) return within(['bytes'], 'readonly', (bytes) => settled(bytes.get(found.name)));
  try {
    const file = await (await (await folder()).getFileHandle(found.name)).getFile();
    return new Uint8Array(await file.arrayBuffer());
  } catch (error) {
    if (error.name === 'NotFoundError') return null;
    throw error;
  }
}

// How long a file may stay locked, in milliseconds. A browser closes a page before it ends the page's workers, and until then their handles lock their files.
const LOCKED = 10_000;

/** Repeats work that a locked file refuses until the lock is gone or has lasted too long. */
async function unlocked(work) {
  const started = Date.now();
  for (;;) {
    try {
      return await work();
    } catch (error) {
      const locked = ['NoModificationAllowedError', 'InvalidStateError'].includes(error.name);
      if (!locked || Date.now() - started > LOCKED) throw error;
      await new Promise((done) => setTimeout(done, 20));
    }
  }
}

/** Changes one bit of an item, in the middle unless a byte is named. */
export async function flip(key, byte) {
  const found = await find(key);
  const bytes = await read(key);
  if (!found || !bytes) throw new Error(`${key} is not stored`);
  const at = byte ?? Math.floor(bytes.length / 2);
  bytes[at] ^= 1;
  if (!found.file) {
    await within(['bytes'], 'readwrite', (store) => settled(store.put(bytes, found.name)));
    return;
  }
  const file = await (await folder()).getFileHandle(found.name);
  const handle = await unlocked(() => file.createSyncAccessHandle());
  handle.write(bytes.subarray(at, at + 1), { at });
  handle.flush();
  handle.close();
}

export async function remove(key) {
  const found = await find(key);
  if (!found) throw new Error(`${key} is not stored`);
  if (found.file) {
    const inside = await folder();
    await unlocked(() => inside.removeEntry(found.name));
  } else await within(['items', 'bytes'], 'readwrite', (items, bytes) => Promise.all([settled(items.delete(key)), settled(bytes.delete(found.name))]));
}

/** Holds the only synchronous handle of an item's file for as long as the worker lives. */
export async function hold(key) {
  const found = await find(key);
  if (!found?.file) throw new Error(`${key} has no file`);
  const file = await (await folder()).getFileHandle(found.name);
  self.held = await unlocked(() => file.createSyncAccessHandle());
}

/** Whether this browser gives a worker a synchronous handle. */
export async function handles() {
  try {
    const root = await navigator.storage.getDirectory();
    const handle = await (await root.getFileHandle('harness-trial', { create: true })).createSyncAccessHandle();
    handle.close();
    await root.removeEntry('harness-trial');
    return true;
  } catch {
    return false;
  }
}

/** Removes all that the origin holds, except that its databases stay with empty stores. */
export async function clear() {
  for (const name of await caches.keys()) await caches.delete(name);
  // Safari can leave a connection open when it terminates the worker that opens it. Deleting the database then never ends, while other connections still read and write it.
  for (const { name } of await indexedDB.databases()) {
    const opened = await settled(indexedDB.open(name));
    const stores = [...opened.objectStoreNames];
    if (stores.length > 0) {
      const transaction = opened.transaction(stores, 'readwrite');
      await new Promise((done, failed) => {
        transaction.oncomplete = done;
        transaction.onabort = () => failed(transaction.error);
        for (const store of stores) transaction.objectStore(store).clear();
      });
    }
    opened.close();
  }
  if (!navigator.storage.getDirectory) return;
  try {
    const root = await navigator.storage.getDirectory();
    for await (const name of root.keys()) await unlocked(() => root.removeEntry(name, { recursive: true }));
  } catch (error) {
    // A browser that refuses the file system has nothing in it.
    if (error.name === 'NoModificationAllowedError') throw error;
  }
}
