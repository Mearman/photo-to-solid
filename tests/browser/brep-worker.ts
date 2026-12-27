// What the suites `web` and `webmobile` of T-007 share: the pages and the tests.
import { createHash } from 'node:crypto';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { extname, join } from 'node:path';
import { BRIDGE, MARKED, ROOT, pinned } from './build';
import type { Driver } from './driver';

const TYPES: Record<string, string> = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json' };
const KERNEL = 'packages/brep-worker/node_modules/replicad-opencascadejs/dist';
const FILES: Record<string, string> = {
  'index.html': 'tests/browser/host/brep-worker.html',
  'worker.js': 'tests/browser/host/brep-worker.js',
  'host.js': 'target/cad-test-host/web/cad_test_host.js',
  'cad_test_host_bg.wasm': 'target/cad-test-host/web/cad_test_host_bg.wasm',
  'bridge.js': 'target/brep-worker/bridge.js',
  'kernel/replicad_single.js': `${KERNEL}/replicad_single.js`,
  'kernel/replicad_single.wasm': `${KERNEL}/replicad_single.wasm`,
  'limits.json': 'configs/limits.json',
  'conformance.json': 'tests/fixtures/brep/conformance.json',
};

interface Ended {
  error?: string;
  result: string | null;
  loads: number;
  shared: number;
  offered: boolean;
  planted: boolean;
  sources: number;
}

/** A page's server, which can isolate its pages, spoil its next answers, and refuse. */
export class Pages {
  requests: string[] = [];
  /** How many more answers for a file have a flipped byte. */
  spoiled: Record<string, number> = {};
  refused = new Set<string>();
  private constructor(
    readonly address: string,
    private readonly server: Server,
  ) {}

  static async open(isolated: boolean): Promise<Pages> {
    let pages: Pages;
    const server = createServer((request, response) => {
      const name = new URL(request.url ?? '/', 'http://localhost').pathname.slice(1);
      pages.requests.push(name);
      const headers: Record<string, string> = { 'Content-Type': TYPES[extname(name)] ?? 'application/octet-stream', 'Cache-Control': 'no-store' };
      if (isolated) Object.assign(headers, { 'Cross-Origin-Opener-Policy': 'same-origin', 'Cross-Origin-Embedder-Policy': 'require-corp' });
      if (pages.refused.has(name) || !Object.hasOwn(FILES, name)) {
        response.writeHead(503, headers).end();
        return;
      }
      void readFile(join(ROOT, FILES[name])).then((bytes) => {
        if ((pages.spoiled[name] ?? 0) > 0) {
          pages.spoiled[name] -= 1;
          bytes[bytes.length >> 1] ^= 1;
        }
        response.writeHead(200, headers).end(bytes);
      });
    });
    await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
    pages = new Pages(`http://localhost:${(server.address() as AddressInfo).port}`, server);
    return pages;
  }

  /** How often a file was asked for. */
  asked(name: string): number {
    return this.requests.filter((request) => request === name).length;
  }

  close(): void {
    this.server.closeAllConnections();
    this.server.close();
  }
}

/** What the harness needs of a browser. */
export interface Tab {
  go(address: string): Promise<void>;
  evaluate(code: string): Promise<unknown>;
}

/** The loaders that no kernel answers to, or one that lacks an operation. The build makes them from the shipped one. */
for (const name of ['broken', 'lacking']) FILES[`picked/${name}.js`] = `target/brep-worker/${name}.js`;
// The two files of a kernel that was really built again.
for (const end of ['js', 'wasm']) FILES[`picked/marked.${end}`] = `target/brep-worker/marked/replicad_single.${end}`;

const MODULE = 'kernel/replicad_single.wasm';
const LOADER = 'kernel/replicad_single.js';

/** The pins of the manifest, with the addresses at which the server has the files. */
function pins(pages: Pages): Record<string, { url: string; sha256: string; bytes: number }> {
  const files = pinned();
  const pin = (name: string) => {
    const file = files.find(({ path }) => name.endsWith(path.replace('dist/', '')));
    if (file === undefined) throw new Error(`the manifest pins no ${name}`);
    return { url: `${pages.address}/${name}`, sha256: file.sha256, bytes: file.bytes };
  };
  return { module: pin(MODULE), loader: pin(LOADER) };
}

async function run(tab: Tab, pages: Pages, check: string, more: Record<string, unknown> = {}): Promise<Ended> {
  await tab.go(`${pages.address}/index.html`);
  await tab.evaluate(`window.begin(${JSON.stringify({ check, pins: pins(pages), ...more })})`);
  const patience = Date.now() + 900_000;
  for (;;) {
    const text = String(await tab.evaluate('JSON.stringify(window.ended)'));
    if (text !== 'null') {
      const ended = JSON.parse(text) as Ended;
      if (ended.error !== undefined) throw new Error(ended.error);
      return ended;
    }
    if (Date.now() > patience) throw new Error('the worker does not finish');
    await new Promise((done) => setTimeout(done, 100));
  }
}

function equal(found: unknown, right: unknown, what: string): void {
  if (JSON.stringify(found) !== JSON.stringify(right)) throw new Error(`${what}: ${JSON.stringify(found)} where ${JSON.stringify(right)} is right`);
}

async function withPages(isolated: boolean, act: (pages: Pages) => Promise<void>): Promise<void> {
  const pages = await Pages.open(isolated);
  try {
    await act(pages);
  } finally {
    pages.close();
  }
}

/** What the module of `crates/exact-test-host` gives in Node. */
export interface Exact {
  exact_test_names(): string;
  run_exact_test(name: string, driver: Driver): Promise<string | undefined>;
}

/** Runs a test that needs the whole application. The kernel's digest and size that it measured have to be those of the files that were built. */
export async function hosted(module: Exact, name: string, driver: Driver): Promise<void> {
  const text = await module.run_exact_test(name, driver);
  if (text === undefined) return;
  const { kernel } = JSON.parse(text) as { kernel: { digest: string; payload: number } };
  const [loader, wasm] = [LOADER, MODULE].map((file) => readFileSync(join(ROOT, FILES[file])));
  equal(kernel, { ...kernel, digest: createHash('sha256').update(wasm).digest('hex'), payload: wasm.length + loader.length }, 'the measured kernel');
  // scripts/verify_task.py puts this line into the report of the environment.
  console.log(`measured web ${text}`);
}

/** The tests that need a page alone, by name. */
export const TESTS: Record<string, (tab: Tab) => Promise<void>> = {
  'web::conformance': (tab) => withPages(false, async (pages) => { await run(tab, pages, 'conformance'); }),
  'web::step_sidecar': (tab) => withPages(false, async (pages) => { await run(tab, pages, 'step_sidecar'); }),
  'web::step_provenance': (tab) => withPages(false, async (pages) => { await run(tab, pages, 'step_sidecar'); }),
  'web::exact_report': (tab) => withPages(false, async (pages) => { await run(tab, pages, 'exact_report'); }),
  'web::exact_gate': (tab) => withPages(false, async (pages) => { await run(tab, pages, 'exact_gate'); }),
  'web::export_timeout': (tab) => withPages(false, async (pages) => { await run(tab, pages, 'cancelled_between_features'); }),
  'web::export_rerun': (tab) => withPages(false, async (pages) => { await run(tab, pages, 'cancelled_between_features'); }),
  'web::marker_before_feature': (tab) => withPages(false, async (pages) => { await run(tab, pages, 'marker_before_feature'); }),
  'web::swap_kernel_module': (tab) =>
    withPages(false, async (pages) => {
      const kernel = async (): Promise<{ version: string; digest: string; refused: string | null }> => JSON.parse((await run(tab, pages, 'step_sidecar')).result ?? '{}');
      const pick = (loader: string, module = MODULE) => run(tab, pages, 'pick', { picked: { module, loader } });
      const missing = join(MARKED, 'missing.txt');
      if (existsSync(missing)) throw new Error(readFileSync(missing, 'utf8'));
      // The build gave the names inside other letters, which the imports of the module show.
      const imports = (file: string) => WebAssembly.Module.imports(new WebAssembly.Module(readFileSync(join(ROOT, FILES[file])))).map(({ module, name }) => `${module}.${name}`);
      equal(JSON.stringify(imports(MODULE)) === JSON.stringify(imports('picked/marked.wasm')), false, 'the rebuilt module has the names of the shipped one');
      const shipped = await kernel();
      equal(shipped.refused, null, 'a refusal without a pick');
      // The rebuilt kernel carries a marker. It counts from the next export on, also after the page was loaded anew, and nothing shipped is loaded for it.
      await pick('picked/marked.js', 'picked/marked.wasm');
      for (let turn = 0; turn < 2; turn += 1) {
        const { version, refused } = await kernel();
        equal([version, refused], ['replicad 1.2.2 with replicad-opencascadejs picked by the user marked by the user', null], `export ${turn} with the picked kernel`);
      }
      // One that does not load, and one that lacks an operation, are each named, and the shipped kernel exports.
      for (const [loader, reason] of [['picked/broken.js', 'cannot be used'], ['picked/lacking.js', 'STEPControl_Writer']]) {
        await pick(loader);
        const used = await kernel();
        equal(used.version, shipped.version, `the kernel after ${loader}`);
        equal(String(used.refused).includes(reason), true, `the reason ${used.refused}`);
        equal((await kernel()).refused, null, 'a refusal that was told already');
      }
    }),
  'web::repeat_compile': (tab) => withPages(false, async (pages) => { await run(tab, pages, 'repeat_compile'); }),
  'web::no_shared_memory': async (tab) => {
    let offered = false;
    for (const isolated of [false, true]) {
      await withPages(isolated, async (pages) => {
        const ended = await run(tab, pages, 'step_sidecar');
        equal(ended.shared, 0, 'pieces of shared memory');
        if (!isolated) equal(ended.offered, false, 'the page is isolated without its headers');
        offered ||= ended.offered;
      });
    }
    equal(offered, true, 'no page was offered shared memory');
  },
  'web::lazy_worker': (tab) =>
    withPages(false, async (pages) => {
      // The kernel that runs is the pinned one, in a worker.
      const ended = await run(tab, pages, 'step_sidecar');
      const identity = JSON.parse(ended.result ?? '{}') as { version: string; boundary: string; payload: number };
      equal(identity.version, 'replicad 1.2.2 with replicad-opencascadejs 1.2.1', 'version');
      equal(identity.boundary, 'worker', 'boundary');
      equal(identity.payload, 22_942_327 + 60_483, 'bytes');
      // The loader compiles its own type names and nothing of a part.
      equal(ended.sources > 1, true, 'the loader compiled nothing');
      equal(ended.planted, false, 'a source holds text of the part');
      const shipped = readdirSync(join(ROOT, 'target/brep-worker'));
      equal(shipped.filter((name) => name.includes('multi')), [], 'multi-threaded files');
      equal(readFileSync(BRIDGE, 'utf8').includes('replicad_multi'), false, 'the bridge names the multi-threaded build');
      // A kernel of another major version is asked for nothing.
      const other = await run(tab, pages, 'omitted', { bridge: { major: 2, minor: 0 } });
      equal(String(other.result).includes('version') || String(other.result).includes('bridge'), true, `the reason ${other.result}`);
    }).then(async () => {
      for (const name of [MODULE, LOADER]) {
        // One spoiled copy is fetched again, and what was wrong is never compiled. A second one leaves no kernel.
        await withPages(false, async (pages) => {
          pages.spoiled[name] = 1;
          equal((await run(tab, pages, 'omitted')).result, null, `${name} spoiled once`);
          equal(pages.asked(name), 2, `requests for ${name}`);
        });
        await withPages(false, async (pages) => {
          pages.spoiled[name] = 2;
          const ended = await run(tab, pages, 'omitted');
          equal(String(ended.result).includes('has not the pinned digest'), true, `the reason ${ended.result}`);
          equal(ended.sources, 0, 'sources compiled of a spoiled kernel');
        });
        // Nor does one that the server refuses while the browser is online.
        await withPages(false, async (pages) => {
          pages.refused.add(name);
          equal(String((await run(tab, pages, 'omitted')).result).includes('the server answered 503'), true, `${name} refused by the server`);
        });
      }
    }),
};
