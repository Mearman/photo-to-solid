// Runs the tests of the module in desktop browsers, for every suite `web`.
import { execFileSync } from 'node:child_process';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { type BrowserContext, type Download, type Page, chromium, errors, firefox, test, webkit } from '@playwright/test';
import { BUILT } from './build';
import { requiresAdapter } from './conventions';
import { ARRIVAL, type Browser, Driver, TRIES, type Tab, within } from './driver';

const ENGINES = { chromium, firefox, webkit };
const NAMES = 'nodejs/web_test_host.js';

/** The processes of the browser that uses a profile: the one that names it, and all that this one has started. */
function processes(profile: string): number[] {
  const listed = execFileSync('ps', ['-axww', '-o', 'pid=,ppid=,command='], { encoding: 'utf8', maxBuffer: 1 << 28 });
  const all = listed.split('\n').map((line) => /^\s*(\d+)\s+(\d+)\s+(.*)$/.exec(line)).filter((found) => found !== null);
  const found = new Set(all.filter(([, , , command]) => command.includes(profile)).map(([, pid]) => Number(pid)));
  for (let before = -1; before !== found.size;) {
    before = found.size;
    for (const [, pid, parent] of all) if (found.has(Number(parent))) found.add(Number(pid));
  }
  return [...found].filter((pid) => pid !== process.pid);
}

/** Sends a signal to each process that is still there: a browser ends processes of its own at any time. */
function signal(all: number[], name: NodeJS.Signals): void {
  for (const pid of all) {
    try {
      process.kill(pid, name);
    } catch (error) {
      if (!(error instanceof Error && 'code' in error && error.code === 'ESRCH')) throw error;
    }
  }
}

class Desktop implements Browser {
  private readonly waiting: Download[] = [];

  constructor(private readonly context: BrowserContext, private readonly profile: string, private readonly engine: string) {}

  requiresAdapter(): boolean {
    return requiresAdapter(this.engine);
  }

  isMobile(): boolean {
    return false;
  }

  async open(address: string, over: AbortSignal): Promise<Tab> {
    const page = await this.arrive(address, over);
    return {
      evaluate: <T>(code: string) => page.evaluate<T>(code),
      close: () => page.close({ runBeforeUnload: false }),
    };
  }

  /** Opens a page, and a fresh one in its place where the browser shows nothing of it in time. WebKit sometimes never does, although the server has sent the page (https://github.com/Mearman/photo-to-solid/issues/56). A page that is given up can still come late, and does nothing then, since nobody begins its application. */
  private async arrive(address: string, over: AbortSignal): Promise<Page> {
    for (let tries = 1; ; tries += 1) {
      const page = await this.context.newPage();
      page.on('download', (download) => this.waiting.push(download));
      try {
        await page.goto(address, { waitUntil: 'commit', timeout: ARRIVAL });
      } catch (error) {
        if (!(error instanceof errors.TimeoutError)) throw error;
        // A machine that stood still can report the time first and the page just after it.
        await new Promise((done) => setTimeout(done, 100));
        if (page.url() === address) {
          await page.waitForLoadState();
          return page;
        }
        if (tries === TRIES || over.aborted) throw error;
        console.warn(`${this.engine} did not show ${address} within ${ARRIVAL} ms, so a fresh page opens it`);
        // The browser may not answer for this page any more, so nothing waits for its end.
        page.close().catch(() => {});
        continue;
      }
      await page.waitForLoadState();
      return page;
    }
  }

  async downloaded(count: number, over: AbortSignal): Promise<[string, Uint8Array][]> {
    while (this.waiting.length < count && !over.aborted) await new Promise((done) => setTimeout(done, 10));
    const files: [string, Uint8Array][] = [];
    for (const download of this.waiting.splice(0, count)) {
      files.push([download.suggestedFilename(), new Uint8Array(await readFile(await download.path()))]);
    }
    return files;
  }

  forget(): void {
    this.waiting.length = 0;
  }

  async freeze(milliseconds: number): Promise<void> {
    // There the system itself starts the processes that run pages, and nothing public tells which browser they serve.
    if (this.engine === 'webkit' && process.platform === 'darwin') throw new Error('WebKit cannot be frozen on macOS: run this test on Linux');
    const all = processes(this.profile);
    if (all.length === 0) throw new Error('no process of the browser was found');
    // Nothing is asked of the browser while it stands still, so the runner's own connection does not notice.
    signal(all, 'SIGSTOP');
    await new Promise((done) => setTimeout(done, milliseconds));
    signal(all, 'SIGCONT');
  }

  // Playwright cannot hide a page, so the page says that it is hidden and the browser's event is fired by hand.
  async hide(tab: Tab, milliseconds: number): Promise<void> {
    const report = (state: string) => `
      Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => '${state}' });
      Object.defineProperty(document, 'hidden', { configurable: true, get: () => ${state === 'hidden'} });
      document.dispatchEvent(new Event('visibilitychange'));`;
    await tab.evaluate(report('hidden'));
    await new Promise((done) => setTimeout(done, milliseconds));
    await tab.evaluate(report('visible'));
  }
}

// WebGPU of a hosted Linux runner has only a software adapter, which Chromium uses under these flags alone.
const SOFTWARE = ['--enable-unsafe-webgpu', '--enable-features=Vulkan', '--use-vulkan=swiftshader', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'];

/** How each engine starts so that it offers what it has of WebGPU. */
function launch(engine: string): Parameters<typeof chromium.launchPersistentContext>[1] {
  if (engine === 'chromium') {
    // The small headless program has no GPU process of its own, so the whole browser runs without a window.
    return { channel: 'chromium', args: process.platform === 'linux' ? SOFTWARE : ['--enable-unsafe-webgpu'] };
  }
  return engine === 'firefox' ? { firefoxUserPrefs: { 'dom.webgpu.enabled': true, 'dom.webgpu.workers.enabled': true } } : {};
}

/** What the module gives in Node. It is read when the runner collects the tests, after the build. */
export const loaded = <T>(built = BUILT) => require(join(built, NAMES)) as T;

/** Declares a test for each name, which `run` carries out on a driver of a fresh browser. */
export function declare(names: string[], run: (name: string, driver: Driver, engine: string) => Promise<void>, gpu = false, built = BUILT): void {
  for (const name of names) {
    test(name, async ({}, information) => {
      const engine = ENGINES[information.project.name as keyof typeof ENGINES];
      const profile = await mkdtemp(join(tmpdir(), 'photo-to-solid-'));
      const options = gpu ? launch(information.project.name) : {};
      const context = await engine.launchPersistentContext(profile, { acceptDownloads: true, ...options });
      const driver = new Driver(new Desktop(context, profile, information.project.name), built);
      try {
        await driver.open();
        await run(name, driver, information.project.name);
      } finally {
        driver.close();
        // A browser that does not close would hide what went wrong in the test.
        await within(context.close(), 'closing the browser').catch((error: Error) => {
          console.warn(`${name} [${information.project.name}]: ${error.message}`);
          signal(processes(profile), 'SIGKILL');
        });
        await rm(profile, { recursive: true, force: true });
      }
    });
  }
}

/** Declares every test of a suite of the kit's own, whose names the module lists, so that no test can be missing here. */
export function declareSuite(suite: string): void {
  const module = loaded<{ test_names(suite: string): string; run_test(name: string, driver: Driver): Promise<void> }>();
  declare(JSON.parse(module.test_names(suite)) as string[], (name, driver) => module.run_test(name, driver));
}
