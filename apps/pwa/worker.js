// The script of every worker of the web application: `role=app` runs the orchestrator, `role=boundary` one stage.
import init, { boundary_main, open } from './application_web.js';
import Module from './manifold.js';

const role = new URL(location.href).searchParams.get('role');
// A failure that nothing awaits would otherwise leave the page waiting without a word.
self.addEventListener('unhandledrejection', ({ reason }) => console.error(`${role} worker: ${reason}`));
const loaded = (async () => {
  await init();
  const manifold = await Module();
  manifold.setup();
  return manifold;
})();
const exact = async () => (await import('./bridge.js')).open(await (await fetch('pins.json')).json());

if (role === 'boundary') {
  await boundary_main(await loaded, exact);
} else {
  const application = loaded.then((manifold) => open(new URL('worker.js?role=boundary', import.meta.url).href, manifold, exact));
  self.addEventListener('message', async ({ data }) => {
    if (data.id === undefined) return;
    try {
      const held = await application;
      if (data.command === 'export') {
        self.postMessage({ id: data.id, result: await held.export_file() });
        return;
      }
      const { photos, mode, format, depth, markerSide, markerLevel } = data.given;
      const status = await held.submit(photos.map((photo) => photo.name), photos.map((photo) => Uint8Array.from(photo.file)), mode, format, depth ?? undefined, markerSide ?? undefined, markerLevel);
      self.postMessage({ id: data.id, result: JSON.parse(status) });
    } catch (reason) {
      self.postMessage({ id: data.id, error: String(reason) });
    }
  });
}
