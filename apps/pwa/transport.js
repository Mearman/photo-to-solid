// The web application's transport: the page talks to the orchestrator's worker, and offers the calls that the desktop shell's page finds in Tauri. It also tells the user what the browser does with the application's files.
const waiting = new Map();
let next = 0;

const told = Object.assign(document.createElement('ul'), { id: 'told' });
document.querySelector('main').append(told);
const tell = (sentence) => told.append(Object.assign(document.createElement('li'), { textContent: sentence }));

/** Whether the browser still holds something that the application stored. */
async function holdsJobs() {
  const databases = await indexedDB.databases();
  if (databases.length > 0) return true;
  // A browser without this file system holds the jobs in a database.
  if (navigator.storage.getDirectory === undefined) return false;
  const folder = await navigator.storage.getDirectory();
  for await (const _ of folder.keys()) return true;
  return false;
}

// Before the worker opens the store, which would make an empty one.
const lost = (async () => !(await caches.has('application')) && holdsJobs())();
const worker = lost.catch(() => false).then(() => {
  const started = new Worker(new URL(`worker.js?role=app&touch=${navigator.maxTouchPoints}`, import.meta.url), { type: 'module' });
  started.onmessage = ({ data }) => {
    const call = waiting.get(data.id);
    if (call === undefined) return;
    waiting.delete(data.id);
    if (data.error === undefined) call.resolve(data.result);
    else call.reject(new Error(data.error));
  };
  return started;
});

/** Stores the application for use without a connection, and says so once every file is there (A-159). */
async function provision() {
  const again = await lost;
  await navigator.serviceWorker.register('service-worker.js');
  const { active } = await navigator.serviceWorker.ready;
  const { reason } = await new Promise((resolve) => {
    const { port1, port2 } = new MessageChannel();
    port1.onmessage = ({ data }) => resolve(data);
    active.postMessage('store', [port2]);
  });
  if (reason !== undefined) throw new Error(reason);
  if (again) tell('The browser had removed the files of the application, but not your jobs. The files are stored again. If this happens repeatedly, install the application for your computer or phone, whose files no browser removes.');
  tell('Every file of the application is stored on this device, so it starts without a connection. Only the kernel for STEP files is fetched when you first need it.');
}

provision().catch((reason) => tell(`The application is not stored for use without a connection: ${reason}`));

let asked = false;
/** Asks once, before the first job, that the browser keep what the application stores (A-027). The answer may wait for the user, so the job does not wait for it. */
async function keep() {
  if (asked) return;
  asked = true;
  if ((await navigator.storage.persisted()) || (await navigator.storage.persist())) return;
  tell('The browser refuses to keep the data of the application for good, and may remove your jobs when it needs space. Save the files that you want to keep.');
}

const ask = async (command, given) => {
  const own = await worker;
  return new Promise((resolve, reject) => {
    next += 1;
    waiting.set(next, { resolve, reject });
    own.postMessage({ id: next, command, given });
  });
};

window.__TAURI__ = {
  core: {
    invoke: async (command, given) => {
      if (command === 'submit' || command === 'bring') keep().catch((reason) => tell(`The browser does not say whether it keeps the data of the application: ${reason}`));
      const result = await ask(command, given);
      if (command !== 'export' && command !== 'save') return result;
      const link = document.createElement('a');
      try {
        link.href = URL.createObjectURL(new Blob(result));
        link.download = given.name;
        link.click();
      } catch (reason) {
        throw new Error(`The file could not be handed over to the browser as ${given.name}: ${reason}`);
      } finally {
        URL.revokeObjectURL(link.href);
      }
      return `${given.name} was handed over to the browser, which does not say whether it was saved. Save the file again if it is not among your downloads.`;
    },
  },
};
