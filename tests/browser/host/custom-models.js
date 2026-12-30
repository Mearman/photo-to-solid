// Runs one case of the custom models in a worker, as the application runs its stages.
const started = new Promise((done) => { onmessage = ({ data }) => done(data); });

// The cases read files where they need them, and a worker may wait for one.
globalThis.repositoryFile = (path) => {
  const request = new XMLHttpRequest();
  request.open('GET', `files/${path}`, false);
  request.responseType = 'arraybuffer';
  request.send();
  if (request.status === 404) return undefined;
  if (request.status !== 200) throw new Error(`${path}: ${request.status}`);
  return new Uint8Array(request.response);
};
globalThis.report = (line) => postMessage({ line });
globalThis.failed = (reason) => postMessage({ error: reason });

async function run({ name, required, touchPoints }) {
  const manifold = await (await import('./manifold/manifold.js')).default();
  manifold.setup();
  const engine = await import('./custom_test_host.js');
  await engine.default();
  await engine.run(name, manifold, required, touchPoints);
  return {};
}

started.then(run).then(postMessage, (error) => postMessage({ error: String(error?.stack ?? error) }));
