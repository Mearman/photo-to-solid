// What the suites `web` and `webmobile` of T-008 share: the page, the registry, and the names of the checks, which are in crates/runtime-testkit/src/fetch_cases.rs.
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { extname, join } from 'node:path';
import { ROOT } from './build';

const TYPES: Record<string, string> = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm' };
const FILES: Record<string, string> = {
  'index.html': 'tests/browser/host/registry-fetch.html',
  'worker.js': 'tests/browser/host/registry-fetch.js',
  'engine.js': 'target/fetch-test-host/web/fetch_test_host.js',
  'fetch_test_host_bg.wasm': 'target/fetch-test-host/web/fetch_test_host_bg.wasm',
};

export const NAMES = ['rejected_downloads', 'media_types', 'slow_link', 'selected_form', 'manual_retry_only', 'queue_survives'];

/** Where the registry listens. */
interface Registry {
  registry: string;
  refused: string;
  ports: number[];
  close(): void;
}

export interface Served {
  address: string;
  /** Every port of this machine that the browser needs. */
  ports: number[];
  registry: Registry;
  close(): void;
}

/** Serves the page, and beside it the registry, which has another origin. */
export async function serve(): Promise<Served> {
  const { serve: start } = (await import(join(__dirname, 'registry.mjs'))) as { serve(): Promise<Registry> };
  const registry = await start();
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
  const { port } = server.address() as AddressInfo;
  return {
    address: `http://localhost:${port}`,
    ports: [port, ...registry.ports],
    registry,
    close() {
      registry.close();
      server.closeAllConnections();
      server.close();
    },
  };
}

/** Runs one check in a page, and fails with its reason. */
export async function check(name: string, { registry }: Served, evaluate: (code: string) => Promise<unknown>): Promise<void> {
  await evaluate(`window.begin(${JSON.stringify({ name, registry: registry.registry, refused: registry.refused })})`);
  const patience = Date.now() + 240_000;
  for (;;) {
    const ended = await evaluate('JSON.stringify(window.ended ?? null)');
    if (ended !== 'null') {
      const { error } = JSON.parse(String(ended)) as { error?: string };
      if (error !== undefined) throw new Error(error);
      return;
    }
    if (Date.now() > patience) throw new Error('the worker does not finish');
    await new Promise((done) => setTimeout(done, 100));
  }
}
