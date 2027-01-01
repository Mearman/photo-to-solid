// What the browsers of the suite `runtime` of T-009 share: the pages and the tests.
import { readFile } from 'node:fs/promises';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { extname, join } from 'node:path';
import { CUSTOM, MANIFOLD, ROOT } from './build';

const TYPES: Record<string, string> = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm' };
// The names under which the worker asks for each file.
const FILES: Record<string, string> = {
  'index.html': join(ROOT, 'tests/browser/host/custom-models.html'),
  'worker.js': join(ROOT, 'tests/browser/host/custom-models.js'),
  'custom_test_host.js': join(CUSTOM, 'custom_test_host.js'),
  'custom_test_host_bg.wasm': join(CUSTOM, 'custom_test_host_bg.wasm'),
  'manifold/manifold.js': join(MANIFOLD, 'manifold.js'),
  'manifold/manifold.wasm': join(MANIFOLD, 'manifold.wasm'),
};
// The files of the repository that the cases read.
const READ = /^files\/((?:configs\/(?:limits|checkpoints)\.json|manifests\/deps\.json|reports\/custom_models\.json)|(?:tests\/fixtures\/custom|target\/checkpoints)\/[\w.-]+)$/;
// The time in which a case has to report something more or end. The largest network on the software adapter of an engine takes the most work between two reports.
const PATIENCE = 1_500_000;

export const NAMES = ['slot_swap', 'sparse_dispatch', 'parametric_dispatch', 'kernels_on_gpu', 'generated_is_inferred', 'tier_selection', 'grammar_masking', 'decoder_depth', 'mobile_peak'];

/** Where the file of a request lies. */
function place(name: string): string | undefined {
  const read = READ.exec(name)?.[1];
  if (read !== undefined) return join(ROOT, read);
  return Object.hasOwn(FILES, name) ? FILES[name] : undefined;
}

/** Serves the pages to browsers on this machine. */
export async function serve(): Promise<{ address: string; server: Server }> {
  const server = createServer((request, response) => {
    const name = new URL(request.url ?? '/', 'http://localhost').pathname.slice(1);
    const path = place(name);
    const content = path === undefined ? Promise.reject(new Error(`no file ${name}`)) : readFile(path);
    content.then(
      (bytes) => response.writeHead(200, { 'Content-Type': TYPES[extname(name)] ?? 'application/octet-stream', 'Cache-Control': 'no-store' }).end(bytes),
      (error: Error) => response.writeHead(404).end(error.message),
    );
  });
  await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
  return { address: `http://localhost:${(server.address() as AddressInfo).port}`, server };
}

/** Runs one test in a worker of the open page, and fails with its reason if it does not pass. `required` says that the plan assures this engine an adapter, and `tier` is the one that the application has to find for this host. A case may take any number of reports, but none of them longer than `PATIENCE`. */
export async function passes(name: string, required: boolean, tier: 'Larger' | 'Mobile', evaluate: (code: string) => Promise<unknown>): Promise<void> {
  await evaluate(`window.begin('${name}', ${required})`);
  let patience = Date.now() + PATIENCE;
  let known = 0;
  for (;;) {
    const told = await evaluate('JSON.stringify([window.ended ?? null, window.lines])');
    const [ended, lines] = JSON.parse(String(told)) as [{ error?: string } | null, string[]];
    for (const line of lines.slice(known)) console.log(`report: ${name}: ${line}`);
    if (lines.length > known) patience = Date.now() + PATIENCE;
    known = lines.length;
    if (ended !== null) {
      if (ended.error !== undefined) throw new Error(ended.error);
      if (!lines.includes(`${tier} tier`)) throw new Error(`the host is not of the ${tier} tier`);
      return;
    }
    if (Date.now() > patience) throw new Error(`${name} does not go on after ${known} lines`);
    await new Promise((done) => setTimeout(done, 100));
  }
}
