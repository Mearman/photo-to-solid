// The script of every worker of the web application: `role=app` runs the orchestrator, `role=boundary` one stage.
import init, { boundary_main, open } from './application_web.js';
// The build writes where the other modules lie, since each layout of the application puts them elsewhere.
import { bridge, licences, Module } from './modules.js';

const query = new URL(location.href).searchParams;
const role = query.get('role');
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
  // Whoever wants to know which workers the application starts can listen to this channel.
  const log = new BroadcastChannel('photo-to-solid log');
  const application = loaded.then((manifold) => open(new URL('worker.js?role=boundary', import.meta.url).href, manifold, exact, (line) => log.postMessage(line), Number(query.get('touch'))));
  // What the page can ask, by the name of the command.
  const answers = {
    licences: async () => {
      const list = await fetch(licences);
      if (!list.ok) throw new Error(`the list of licences is not there: ${list.status}`);
      return list.text();
    },
    cancel: (held) => { held.cancel(); return null; },
    standing: async (held) => JSON.parse(await held.standing()),
    submit: async (held, { photos, choices }) => JSON.parse(await held.submit(photos.map((photo) => photo.name), photos.map((photo) => Uint8Array.from(photo.file)), JSON.stringify(choices))),
    take: async (held, { action }) => JSON.parse(await held.take(action)),
    bring: async (held, { file }) => JSON.parse(await held.bring(Uint8Array.from(file))),
    object: (held, { view }) => held.object(view),
    measure: async (held, { view, places, millimetres }) => JSON.parse(await held.measure(view, Float64Array.from(places.flat()), millimetres)),
    export: async (held) => [await held.export_file()],
    save: (held, { action }) => held.save(action),
    // The web application ships no weight until it has a registry to fetch them from.
    components: () => [],
  };
  self.addEventListener('message', async ({ data }) => {
    if (data.id === undefined) return;
    try {
      const answer = answers[data.command];
      if (answer === undefined) throw new Error(`the web application has no ${data.command}`);
      self.postMessage({ id: data.id, result: await answer(await application, data.given) });
    } catch (reason) {
      self.postMessage({ id: data.id, error: String(reason) });
    }
  });
}
