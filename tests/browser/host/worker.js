// The script of every worker of a test application: `role=app` runs the orchestrator, and `role=boundary` one stage.
import init, { app_main, boundary_main } from './built/web_test_host.js';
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
  boundary: new URL(`worker.js?role=boundary&app=${app}`, location.href).href,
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
for (const name of JSON.parse(text).absent) {
  const [type, method] = name.split('.');
  if (method) delete self[type].prototype[method];
}
control.postMessage({ app, word: 'flags?' });
await flags;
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
} else {
  await init();
  await boundary_main(script, text);
}
