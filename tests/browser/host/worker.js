// The script of every worker of a test application: `role=app` runs the orchestrator, `role=boundary` one stage, and `role=kernel` the tasks of a stage's kernels.
import { flip } from './store.js';

const parameters = new URL(location.href).searchParams;
const app = Number(parameters.get('app'));
const role = parameters.get('role');
const logs = new BroadcastChannel('log');
const control = new BroadcastChannel('control');

let released = false;
let healed = false;
let waiting = [];
let heard = () => {};
let synced;
const sync = new Promise((done) => { synced = done; });
let flagged;
const flags = new Promise((done) => { flagged = done; });

function go() {
  released = true;
  waiting.forEach((resolve) => resolve());
  waiting = [];
}

control.onmessage = ({ data }) => {
  if (data.app !== app) return;
  if (data.word === 'go') go();
  else if (data.word === 'healed') healed = true;
  else if (data.word === 'synced') synced();
  else if (data.word === 'flags') {
    healed ||= data.healed;
    if (data.released) go();
    flagged();
  } else heard(data.word);
};

const script = {
  log: (line) => logs.postMessage({ stamp: performance.timeOrigin + performance.now(), line }),
  go: () => (released ? Promise.resolve() : new Promise((resolve) => waiting.push(resolve))),
  healed: () => healed,
  heal: () => {
    healed = true;
    control.postMessage({ app, word: 'healed' });
  },
  // A stage that hangs is one whose computation does not end. Waiting on shared memory would be no stand-in for it: Safari 26.5 and later never end a terminated worker that does so, and whatever it held stays locked. No stage waits in that way.
  block: () => {
    for (;;);
  },
  download: (name, blob) => postMessage({ download: name, blob }),
  boundary: new URL(`worker.js?role=boundary&app=${app}&touches=${parameters.get('touches')}`, location.href).href,
  kernels: new URL(`worker.js?role=kernel&app=${app}`, location.href).href,
  touches: Number(parameters.get('touches')),
  countsAsMobile: false,
  listen: (listener) => { heard = listener; },
  bundle: async (write) => {
    const ask = (method, address, content) => {
      const request = new XMLHttpRequest();
      request.open(method, address, false);
      request.responseType = 'arraybuffer';
      request.send(content);
      if (request.status !== 200) throw new Error(`the harness's file: ${request.status}`);
      return new Uint8Array(request.response);
    };
    if (write) ask('DELETE', 'bundle');
    let at = 0;
    return {
      write: (bytes) => { ask('POST', 'bundle', bytes); },
      read: (length) => {
        const bytes = ask('GET', `bundle?from=${at}&length=${length}`);
        at += bytes.length;
        return bytes;
      },
      ended: () => ask('GET', `bundle?from=${at}&length=1`).length === 0,
    };
  },
};
self.flipStored = flip;

const text = await (await fetch(`scenario/${app}`)).text();
const { absent, own } = JSON.parse(text);
for (const name of absent) {
  const [type, method] = name.split('.');
  if (method) delete self[type].prototype[method];
}
if (absent.includes('SharedArrayBuffer')) delete self.SharedArrayBuffer;
script.countsAsMobile = absent.includes('desktop');

// A function that makes a vector, which only an engine with vectors accepts. The module exists in both forms where the suite needs both.
const VECTORS = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, 1, 5, 1, 96, 0, 1, 123, 3, 2, 1, 0, 10, 10, 1, 8, 0, 65, 0, 253, 15, 253, 98, 11]);
const vectors = !absent.includes('WebAssembly SIMD') && WebAssembly.validate(VECTORS) && (await (await fetch('built/variants.json')).json()).includes('simd');
const { default: init, app_main, boundary_main, kernel_main } = await import(vectors ? './built-simd/web_test_host.js' : './built/web_test_host.js');

// What the exact stages of T-007 find in their worker. Nothing of the exact kernel is fetched before a part is exported.
if (role === 'boundary' && own) {
  self.manifold = await (await import('./exact/manifold.js')).default();
  self.manifold.setup();
  self.exactNow = () => performance.now();
  self.exactKernel = async () => {
    const { open } = await import('./exact/bridge.js');
    const opened = await open(await (await fetch('exact/pins.json')).json());
    self.exactMemory = opened.memory;
    return opened;
  };
}

if (role === 'kernel') {
  await init();
  kernel_main();
  postMessage('ready');
}
if (role !== 'kernel') {
  control.postMessage({ app, word: 'flags?' });
  await flags;
}
if (role === 'app') {
  onmessage = ({ data }) => heard(data.word);
  // The harness waits for this lock to know that a tab that it closed is gone.
  await new Promise((held) => navigator.locks.request(`harness-app-${app}`, () => { held(); return new Promise(() => {}); }));
  // The browser may also end a worker that nobody refers to, in its own time, so the call itself is on record.
  const { terminate } = Worker.prototype;
  Worker.prototype.terminate = function () {
    script.log('call terminate');
    terminate.call(this);
  };
  await init();
  const error = await app_main(script, text).then(() => undefined, (failure) => String(failure?.message ?? failure));
  // The page is closed once the application has ended, and lines still on their way would go with it.
  logs.postMessage({ sync: app });
  await sync;
  postMessage({ ended: true, error });
} else if (role === 'boundary') {
  await init();
  await boundary_main(script, text);
}
