// What the suites `web` and `webmobile` of T-011 share: the pages and the tests.
import { readFile } from 'node:fs/promises';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { extname, join } from 'node:path';
import { RECONSTRUCTION, ROOT } from './build';

const TYPES: Record<string, string> = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm' };
// The names under which the worker asks for each file.
const FILES: Record<string, string> = {
  'index.html': join(ROOT, 'tests/browser/host/measured-recon.html'),
  'worker.js': join(ROOT, 'tests/browser/host/measured-recon.js'),
  ...Object.fromEntries(['scalar', 'simd'].flatMap((kind) => ['recon_test_host.js', 'recon_test_host_bg.wasm'].map((file) => [`${kind}/${file}`, join(RECONSTRUCTION, kind, file)]))),
};
// The whole scene on the processor of an engine without an adapter takes the most work. The runner ends a test later than this.
const PATIENCE = 1_500_000;

export const NAMES = ['matching_on_gpu', 'cpu_cross_isa', 'small_scene'];

/** Serves the pages to browsers on this machine. */
export async function serve(): Promise<{ address: string; server: Server }> {
  const server = createServer((request, response) => {
    const name = new URL(request.url ?? '/', 'http://localhost').pathname.slice(1);
    const path = Object.hasOwn(FILES, name) ? FILES[name] : undefined;
    const content = path === undefined ? Promise.reject(new Error(`no file ${name}`)) : readFile(path);
    content.then(
      (bytes) => response.writeHead(200, { 'Content-Type': TYPES[extname(name)] ?? 'application/octet-stream', 'Cache-Control': 'no-store' }).end(bytes),
      (error: Error) => response.writeHead(404).end(error.message),
    );
  });
  await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
  return { address: `http://localhost:${(server.address() as AddressInfo).port}`, server };
}

/** Runs one test in a worker of the open page, and fails with its reason if it does not pass. `required` says that the plan assures this engine an adapter. */
export async function passes(name: string, required: boolean, evaluate: (code: string) => Promise<unknown>): Promise<void> {
  await evaluate(`window.begin('${name}', ${required})`);
  const patience = Date.now() + PATIENCE;
  for (;;) {
    const ended = await evaluate('JSON.stringify(window.ended ?? null)');
    if (ended !== 'null') {
      const { error, lines, seconds } = JSON.parse(String(ended)) as { error?: string; lines: string[]; seconds?: number };
      if (error !== undefined) throw new Error(error);
      if (name === 'cpu_cross_isa' && lines.join() !== 'Scalar,Simd128') throw new Error(`the modules ran ${lines}`);
      console.log(`report: ${name}: ${lines.join(', ')}${seconds === undefined ? '' : `, in ${seconds.toFixed(0)} s`}`);
      return;
    }
    if (Date.now() > patience) throw new Error(`${name} does not finish`);
    await new Promise((done) => setTimeout(done, 100));
  }
}
