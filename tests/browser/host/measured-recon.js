// Runs one test of measured reconstruction in a worker, as the application runs its stages.
const started = new Promise((done) => { onmessage = ({ data }) => done(data); });

/** The module compiled with or without vectors. */
async function engine(kind) {
  const loaded = await import(`./${kind}/recon_test_host.js`);
  await loaded.default();
  return loaded;
}

async function run({ name, required }) {
  // Both forms ship, so the processor's kernels are checked in both. The scene takes the one that engines with vectors load.
  if (name === 'cpu_cross_isa') {
    return { lines: [await (await engine('scalar')).cpu_cross_isa(), await (await engine('simd')).cpu_cross_isa()] };
  }
  const test = (await engine('simd'))[name];
  const began = performance.now();
  const lines = [await test(required)];
  return { lines, seconds: (performance.now() - began) / 1000 };
}

started.then(run).then(postMessage, (error) => postMessage({ error: String(error?.stack ?? error) }));
