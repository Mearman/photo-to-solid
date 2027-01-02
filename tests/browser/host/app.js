// The page of one test application: it does what only a page can do, and starts the application's worker.
import init, { prepare_page } from './built/web_test_host.js';

const number = Number(new URL(location.href).searchParams.get('app'));
const logs = new BroadcastChannel('log');
const log = (line) => logs.postMessage({ stamp: performance.timeOrigin + performance.now(), line });
const scenario = await (await fetch(`scenario/${number}`)).json();

/** The number of downloads that the page has started. */
window.downloads = 0;

// The answer of a browser depends on its own rules and, in one of them, on a question to the user, so the test gives it.
const granted = !scenario.absent.includes('persist refuses');
StorageManager.prototype.persist = async () => {
  log('call persist');
  return granted;
};

// The harness begins the application. A page that it gave up, and that the browser shows late, would otherwise run the same one a second time.
const begun = new Promise((done) => { window.begin = done; });

window.ended = (async () => {
  await begun;
  await init();
  const event = await prepare_page();
  if (event) log(`event ${event}`);
  const worker = new Worker(`worker.js?role=app&app=${number}&touches=${navigator.maxTouchPoints}`, { type: 'module' });
  window.worker = worker;
  document.addEventListener('visibilitychange', () => worker.postMessage({ word: document.visibilityState }));
  await new Promise((done, failed) => {
    worker.onerror = (error) => failed(new Error(error.message));
    worker.onmessage = ({ data }) => {
      if (data.download) {
        const link = document.createElement('a');
        link.href = URL.createObjectURL(data.blob);
        link.download = data.download;
        link.click();
        window.downloads += 1;
      } else if (data.ended) {
        data.error ? failed(new Error(data.error)) : done();
      }
    };
  });
})().then(() => 'ended', (error) => {
  log(`broken ${error.message}`);
  return 'broken';
});
