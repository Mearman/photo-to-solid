// A page of the harness on the application's origin, with nothing of the application in it.
const worker = new Worker('bare-worker.js', { type: 'module' });
const waiting = new Map();
let next = 0;
let ready;
const started = new Promise((done) => { ready = done; });
worker.onmessage = ({ data }) => {
  if (data.ready) return ready();
  const { resolve, reject } = waiting.get(data.id);
  waiting.delete(data.id);
  data.error ? reject(new Error(data.error)) : resolve(data.value);
};

const logs = new BroadcastChannel('log');
const control = new BroadcastChannel('control');
const entries = [];
const flags = new Map();
const flagsOf = (app) => flags.get(app) ?? flags.set(app, { released: false, healed: false }).get(app);

// A second page that only holds a file must not answer in the harness's place.
if (location.hash !== '#holder') {
  logs.onmessage = ({ data }) => {
    if (data.sync === undefined) entries.push(data);
    else control.postMessage({ app: data.sync, word: 'synced' });
  };
  control.onmessage = ({ data: { app, word } }) => {
    if (word === 'flags?') control.postMessage({ app, word: 'flags', ...flagsOf(app) });
    if (word === 'healed') flagsOf(app).healed = true;
  };
}

window.harness = {
  /** Calls a function of store.js. Bytes cross to the test runner as an array of numbers. */
  call: async (call, ...parameters) => {
    await started;
    const value = await new Promise((resolve, reject) => {
      waiting.set(next, { resolve, reject });
      worker.postMessage({ id: next, call, parameters });
      next += 1;
    });
    return value instanceof Uint8Array ? Array.from(value) : value;
  },
  /** Every line so far. The clock that stamps them is the same for all pages and workers of a browser. */
  log: () => entries.toSorted((left, right) => left.stamp - right.stamp).map(({ line }) => line),
  forget: () => { entries.length = 0; flags.clear(); },
  note: (line) => entries.push({ stamp: performance.timeOrigin + performance.now(), line }),
  say: (app, word) => {
    if (word === 'go') flagsOf(app).released = true;
    control.postMessage({ app, word });
  },
  /** How many stage workers of any application live, by the lock that each of them holds until it dies. */
  workers: async () => (await navigator.locks.query()).held.filter(({ name }) => name.startsWith('life-')).length,
  /** Resolves once an application's worker is gone. */
  gone: (app) => navigator.locks.request(`harness-app-${app}`, () => {}),
};
