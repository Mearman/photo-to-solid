// Runs one check of the exact kernel in a worker, as an export attempt does, and records what the kernel does to the worker on the way.
const started = new Promise((done) => { onmessage = ({ data }) => done(data); });
const text = async (name) => (await fetch(name)).text();

// Every source that is compiled, and every piece of shared memory.
const compiled = [];
let shared = 0;
const Original = Function;
globalThis.Function = new Proxy(Original, {
  construct: (target, parameters) => { compiled.push(parameters.join('\n')); return Reflect.construct(target, parameters); },
  apply: (target, that, parameters) => { compiled.push(parameters.join('\n')); return Reflect.apply(target, that, parameters); },
});
const address = URL.createObjectURL;
URL.createObjectURL = (blob) => { compiled.push(blob); return address.call(URL, blob); };
if (globalThis.SharedArrayBuffer) {
  globalThis.SharedArrayBuffer = new Proxy(SharedArrayBuffer, { construct: (target, parameters) => { shared += 1; return Reflect.construct(target, parameters); } });
}
const { Memory } = WebAssembly;
WebAssembly.Memory = new Proxy(Memory, { construct: (target, [description]) => { shared += description.shared ? 1 : 0; return new target(description); } });

async function run({ check, pins, bridge, picked }) {
  const host = await import('./host.js');
  await host.default({ module_or_path: 'cad_test_host_bg.wasm' });
  const limits = await text('limits.json');
  let loads = 0;
  const load = async () => {
    loads += 1;
    const { open } = await import('./bridge.js');
    const opened = await open(pins);
    if (bridge === undefined) return opened;
    return { identity: JSON.stringify({ ...JSON.parse(opened.identity), bridge }), solid: () => { throw new Error('the kernel was asked for a solid'); } };
  };
  const result = await {
    conformance: async () => host.conformance(load, limits, await text('conformance.json')),
    step_sidecar: () => host.step_sidecar(load, limits),
    exact_report: () => host.exact_report(load, limits),
    exact_gate: () => host.exact_gate(load, limits),
    cancelled_between_features: () => host.cancelled_between_features(load, limits),
    marker_before_feature: () => host.marker_before_feature(load, limits),
    pick: async () => { await (await import('./bridge.js')).pick({ module: await (await fetch(picked.module)).arrayBuffer(), loader: await (await fetch(picked.loader)).arrayBuffer() }); },
    repeat_compile: () => host.repeat_compile(load, limits),
    omitted: () => host.omitted(load, limits),
  }[check]();
  const sources = await Promise.all(compiled.map((source) => (typeof source === 'string' ? source : source.text())));
  return { result: result ?? null, loads, shared, offered: Boolean(globalThis.SharedArrayBuffer) && globalThis.crossOriginIsolated, planted: sources.some((source) => /PLANTED-MARKER|2\.015625/.test(source)), sources: sources.length };
}

started.then(run).then(postMessage, (error) => postMessage({ error: `${error?.message ?? error}\n${error?.stack ?? ''}` }));
