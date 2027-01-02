// What the suites `web` and `webmobile` of T-006 share: the pages and the one test.
import { readFileSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { extname, join } from 'node:path';
import { ROOT } from './build';

const TYPES: Record<string, string> = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json' };
// The names under which the worker asks for each file.
const FILES: Record<string, string> = {
  'index.html': 'tests/browser/host/solid-kernels.html',
  'worker.js': 'tests/browser/host/solid-kernels.js',
  'engine.js': 'target/solid-test-host/web/solid_test_host.js',
  'solid_test_host_bg.wasm': 'target/solid-test-host/web/solid_test_host_bg.wasm',
  'manifold/manifold.js': 'crates/manifold-adapter/node_modules/manifold-3d/manifold.js',
  'manifold/manifold.wasm': 'crates/manifold-adapter/node_modules/manifold-3d/manifold.wasm',
  'clipper/clipper2z.js': 'crates/clipper-adapter/node_modules/clipper2-wasm/dist/es/clipper2z.js',
  'clipper/clipper2z.wasm': 'crates/clipper-adapter/node_modules/clipper2-wasm/dist/es/clipper2z.wasm',
  'limits.json': 'configs/limits.json',
  'booleans.json': 'tests/fixtures/solid/booleans.json',
};

export const NAME = 'web::kernels_load';

/** Serves the pages to browsers on this machine. */
export async function serve(): Promise<{ address: string; server: Server }> {
  const server = createServer((request, response) => {
    const name = new URL(request.url ?? '/', 'http://localhost').pathname.slice(1);
    const path = Object.hasOwn(FILES, name) ? FILES[name] : undefined;
    const content = path === undefined ? Promise.reject(new Error(`no file ${name}`)) : readFile(join(ROOT, path));
    content.then(
      (bytes) => response.writeHead(200, { 'Content-Type': TYPES[extname(name)] ?? 'application/octet-stream', 'Cache-Control': 'no-store' }).end(bytes),
      (error: Error) => response.writeHead(404).end(error.message),
    );
  });
  await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
  return { address: `http://localhost:${(server.address() as AddressInfo).port}`, server };
}

/** Waits until the worker has run its fixtures, and fails with its reason if one did not pass. */
export async function kernelsLoad(evaluate: (code: string) => Promise<unknown>): Promise<void> {
  const tolerances = JSON.parse(readFileSync(join(ROOT, 'configs/parity_tolerances.json'), 'utf8'));
  const tolerance = tolerances.fields_and_meshes.values.surface_deviation_p95_max.value as number;
  await evaluate(`window.begin(${tolerance})`);
  const patience = Date.now() + 600_000;
  for (;;) {
    const ended = await evaluate('JSON.stringify(window.ended ?? null)');
    if (ended !== 'null') {
      const { error, loaded, statement } = JSON.parse(String(ended)) as { error?: string; loaded: string[]; statement: string };
      if (error !== undefined) throw new Error(error);
      if (loaded.join() !== 'manifold,clipper') throw new Error(`the worker loaded only ${loaded}`);
      console.log(`report: ${statement}, in this browser`);
      return;
    }
    if (Date.now() > patience) throw new Error('the worker does not finish');
    await new Promise((done) => setTimeout(done, 100));
  }
}
