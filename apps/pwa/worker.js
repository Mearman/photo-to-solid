// The script of every worker of the web application: `role=app` runs the orchestrator, `role=boundary` one stage.
import init, { boundary_main, open } from './application_web.js';
// The build writes where the other modules lie, since each layout of the application puts them elsewhere.
import { bridge, licences, Module } from './modules.js';

const role = new URL(location.href).searchParams.get('role');
// A failure that nothing awaits would otherwise leave the page waiting without a word.
self.addEventListener('unhandledrejection', ({ reason }) => console.error(`${role} worker: ${reason}`));
const loaded = (async () => {
  await init();
  const manifold = await Module();
  manifold.setup();
  return manifold;
})();
const exact = async () => (await bridge()).open(await (await fetch('pins.json')).json());

if (role === 'boundary') {
  await boundary_main(await loaded, exact);
} else {
  const application = loaded.then((manifold) => open(new URL('worker.js?role=boundary', import.meta.url).href, manifold, exact));
  self.addEventListener('message', async ({ data }) => {
    if (data.id === undefined) return;
    try {
      const held = await application;
      if (data.command === 'licences') {
        const list = await fetch(licences);
        if (!list.ok) throw new Error(`the list of licences is not there: ${list.status}`);
        self.postMessage({ id: data.id, result: await list.text() });
        return;
      }
      if (data.command === 'cancel') {
        held.cancel();
        self.postMessage({ id: data.id, result: null });
        return;
      }
      if (data.command === 'export') {
        self.postMessage({ id: data.id, result: await held.export_file() });
        return;
      }
      // The web application ships no weight until it has a registry to fetch them from.
      if (data.command === 'components') {
        self.postMessage({ id: data.id, result: [] });
        return;
      }
      if (data.command === 'object') {
        self.postMessage({ id: data.id, result: await held.object(data.given.view) });
        return;
      }
      if (data.command === 'measure') {
        const { view, places, millimetres } = data.given;
        self.postMessage({ id: data.id, result: JSON.parse(await held.measure(view, Float64Array.from(places.flat()), millimetres)) });
        return;
      }
      if (data.command === 'take') {
        self.postMessage({ id: data.id, result: JSON.parse(await held.take(data.given.action)) });
        return;
      }
      const { photos, choices } = data.given;
      const status = await held.submit(photos.map((photo) => photo.name), photos.map((photo) => Uint8Array.from(photo.file)), JSON.stringify(choices));
      self.postMessage({ id: data.id, result: JSON.parse(status) });
    } catch (reason) {
      self.postMessage({ id: data.id, error: String(reason) });
    }
  });
}
