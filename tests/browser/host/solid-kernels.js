// Loads both kernels in a worker, as the application does, and runs their fixtures through the adapters.
const started = new Promise((done) => { onmessage = ({ data }) => done(data); });
const text = async (name) => (await fetch(name)).text();

async function run({ tolerance }) {
  const loaded = [];
  const engine = await import('./engine.js');
  await engine.default({ module_or_path: 'solid_test_host_bg.wasm' });
  const manifold = await (await import('./manifold/manifold.js')).default();
  manifold.setup();
  loaded.push('manifold');
  engine.booleans(manifold, await text('limits.json'), tolerance, await text('booleans.json'));
  const clipper = await (await import('./clipper/clipper2z.js')).default();
  loaded.push('clipper');
  return { loaded, statement: engine.offsets(clipper) };
}

started.then(run).then(postMessage, (error) => postMessage({ error: String(error?.stack ?? error), loaded: [] }));
