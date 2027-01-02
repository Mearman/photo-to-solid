// What a test runner gives the harness in crates/web-test-host/src/rig.rs, on any driver that can open pages and evaluate in them.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { gzipSync } from 'node:zlib';
import { RELEASE, ROOT, release } from './build';
import { Site } from './server';

/** One open page. */
export interface Tab {
  evaluate<T>(code: string): Promise<T>;
  close(): Promise<void>;
  /** Ends the worker of the application on this page as abruptly as closing the page does. It is there only for an engine that never frees a page whose worker still runs when it closes: Firefox, which then reaches the 2,044 MB of compiled code that it allows a process (https://github.com/Mearman/willeme/issues/38). */
  endWorker?: () => Promise<void>;
}

/** What Playwright and WebdriverIO do differently. */
export interface Browser {
  /** Opens a page. Once `over` is aborted, nobody waits for it any more, and it asks nothing of the browser, which another test may have by then. */
  open(address: string, over: AbortSignal): Promise<Tab>;
  /** Waits for downloads that a page has started, and returns each file's name and bytes. It ends soon after `over` is aborted. */
  downloaded(count: number, over: AbortSignal): Promise<[string, Uint8Array][]>;
  /** Gives up downloads that nobody waited for, as those of a page that was closed. */
  forget(): void;
  /** Stops every process of the browser for some milliseconds. */
  freeze(milliseconds: number): Promise<void>;
  /** Whether the plan requires this engine to expose an adapter for WebGPU. */
  requiresAdapter(): boolean;
  /** Whether the browser runs on a mobile host. */
  isMobile(): boolean;
  /** Hides a page for some milliseconds, with another application or by its own word. */
  hide(tab: Tab, milliseconds: number): Promise<void>;
}

const PATIENCE = 180_000;
// The time for one step of the harness itself, which waits for no stage.
export const STEP = 60_000;
/** The time in which a browser has to show a page before it is asked again, and how often a desktop browser is asked. All its tries together wait less than the step that opens the page may take. */
export const TRIES = 3;
export const ARRIVAL = STEP / (TRIES + 1);
// The time that a browser may take to release the locks of a worker that was terminated.
const TERMINATION = 10_000;
const sleep = (milliseconds: number) => new Promise((done) => setTimeout(done, milliseconds));

/** Waits for `work`, but no longer than a step may take, so that a test that hangs names the step. */
export async function within<T>(work: Promise<T>, step: string, limit = STEP): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise<never>((_, failed) => {
    timer = setTimeout(() => failed(new Error(`the browser does not finish: ${step}`)), limit);
  });
  try {
    return await Promise.race([work, late]);
  } finally {
    clearTimeout(timer);
  }
}

interface App {
  tab: Tab;
  ended: boolean;
}

export class Driver {
  private readonly site: Site;
  private readonly apps = new Map<number, App>();
  private bare?: Tab;
  private holder?: Tab;
  private address = '';
  private next = 0;
  private files: [string, Uint8Array][] = [];

  /** Drives the application whose module lies in `built`, or the stage runtime's own. */
  constructor(private readonly browser: Browser, built?: string) {
    this.site = new Site(built);
  }

  async open(): Promise<void> {
    this.address = `http://localhost:${await this.site.open()}`;
    this.bare = await this.page('bare.html', 'window.harness !== undefined');
    await this.fresh();
  }

  close(): void {
    this.site.close();
  }

  private async page(name: string, ready: string): Promise<Tab> {
    const over = new AbortController();
    // WebDriver carries out one command at a time, and one that it holds back delays every try after it.
    const limit = this.browser.isMobile() ? PATIENCE : STEP;
    const opened = this.browser.open(`${this.address}/${name}`, over.signal);
    const tab = await within(opened, `opening ${name}`, limit).finally(() => over.abort());
    const started = Date.now();
    while (!(await within(tab.evaluate<boolean>(ready), `starting ${name}`))) {
      if (Date.now() - started > PATIENCE) throw new Error(`${name} does not load`);
      await sleep(10);
    }
    return tab;
  }

  private harness<T>(call: string, ...parameters: unknown[]): Promise<T> {
    if (!this.bare) throw new Error('the harness is not open');
    const code = `window.harness.${call}(${parameters.map((value) => JSON.stringify(value)).join(', ')})`;
    return within(this.bare.evaluate<T>(code), code);
  }

  // ---- The interface of rig.rs

  async fresh(): Promise<void> {
    for (const number of [...this.apps.keys()]) await this.kill(number);
    await this.holder?.close();
    this.holder = undefined;
    await this.harness('call', 'clear');
    await this.harness('forget');
    if (await this.harness<boolean>('call', 'handles')) await this.harness('note', 'harness can have handles');
    await this.clearDelivered();
    this.site.kernelRequests = 0;
  }

  async kernelRequests(): Promise<number> {
    return this.site.kernelRequests;
  }

  async requiresAdapter(): Promise<boolean> {
    return this.browser.requiresAdapter();
  }

  async isMobile(): Promise<boolean> {
    return this.browser.isMobile();
  }

  /** The verdict on the size of the release compute module, with its compressed size for the record. */
  async bundleSize(): Promise<string> {
    release();
    const bytes = readFileSync(join(RELEASE, 'compute_web_bg.wasm'));
    const limits = JSON.parse(readFileSync(join(ROOT, 'configs/limits.json'), 'utf8')) as Record<string, { value: number }>;
    const bound = limits.gpu_bundle_max?.value ?? 0;
    const verdict = `${bytes.length <= bound ? 'within' : 'beyond'} ${bound} bytes: ${bytes.length}, compressed ${gzipSync(bytes, { level: 9 }).length}`;
    console.log(`the compute module is ${verdict}`);
    return verdict;
  }

  clearOrigin(): Promise<void> {
    return this.harness('call', 'clear');
  }

  async start(scenario: string): Promise<number> {
    const number = this.next;
    this.next += 1;
    this.site.scenarios.set(number, scenario);
    const { own } = JSON.parse(scenario) as { own?: string };
    if (own) this.site.kernel = String((JSON.parse(own) as { kernel: unknown }).kernel);
    const app = { tab: await this.page(`app.html?app=${number}`, 'window.ended !== undefined'), ended: false };
    await within(app.tab.evaluate('window.begin()'), `beginning application ${number}`);
    this.apps.set(number, app);
    // It settles when the page is closed, too, and nobody then waits for it.
    app.tab.evaluate('window.ended').then(() => { app.ended = true; }, () => { app.ended = true; });
    return number;
  }

  async log(): Promise<string> {
    // A line of one worker may arrive after a later one of another, so the last ones get a moment.
    await sleep(30);
    return JSON.stringify(await this.harness('log'));
  }

  private async lines(): Promise<string[]> {
    return JSON.parse(await this.log()) as string[];
  }

  async wait(number: number, text: string, from: number): Promise<number> {
    const started = Date.now();
    for (;;) {
      const ended = this.apps.get(number)?.ended ?? true;
      const lines = await this.lines();
      const index = lines.findIndex((line, at) => at >= from && line.includes(text));
      if (index >= 0) return index;
      const tail = JSON.stringify(lines.slice(-12), undefined, 1);
      if (ended) {
        await this.finish(number);
        throw new Error(`the application ended without ${text}: ${tail}`);
      }
      if (Date.now() - started > PATIENCE) throw new Error(`no ${text} came: ${tail}`);
    }
  }

  private async finish(number: number): Promise<void> {
    const app = this.apps.get(number);
    if (!app) return;
    this.apps.delete(number);
    if (app.tab.endWorker) {
      await within(app.tab.endWorker(), `ending the worker of application ${number}`);
      await this.harness('gone', number);
    }
    await within(app.tab.close(), `closing application ${number}`);
    await this.harness('gone', number);
  }

  /** What an application's page has handed over to the browser. */
  private async handedOver(app: App): Promise<[string, Uint8Array][]> {
    const count = await within(app.tab.evaluate<number>('window.downloads'), 'counting downloads');
    if (count === 0) return [];
    const over = new AbortController();
    const work = this.browser.downloaded(count, over.signal);
    try {
      return await within(work, 'downloading');
    } finally {
      // A mobile browser is asked for its own buttons meanwhile, and a session that went on with that would fail every later test.
      over.abort();
      await Promise.allSettled([work]);
    }
  }

  async kill(number: number): Promise<void> {
    const app = this.apps.get(number);
    // The browser goes on with a download when its page is gone, so its file could otherwise come among those of a later application.
    if (app) await this.handedOver(app);
    await this.finish(number);
  }

  async ended(number: number): Promise<void> {
    const started = Date.now();
    const app = this.apps.get(number);
    if (!app) return;
    while (!app.ended) {
      if (Date.now() - started > PATIENCE) {
        throw new Error(`the application does not end: ${JSON.stringify((await this.lines()).slice(-12), undefined, 1)}`);
      }
      await sleep(10);
    }
    this.files.push(...(await this.handedOver(app)));
    await this.finish(number);
  }

  /** The stage workers that still live once the browser has had time to end the terminated ones. */
  async workers(): Promise<number> {
    const started = Date.now();
    for (;;) {
      const count = await this.harness<number>('workers');
      if (count === 0 || Date.now() - started > TERMINATION) return count;
      await sleep(30);
    }
  }

  say(number: number, word: string): Promise<void> {
    return this.harness('say', number, word);
  }

  async release(): Promise<void> {
    for (const number of this.apps.keys()) await this.say(number, 'go');
  }

  freeze(_number: number, milliseconds: number): Promise<void> {
    return this.browser.freeze(milliseconds);
  }

  async hide(number: number, milliseconds: number): Promise<void> {
    const app = this.apps.get(number);
    if (app) await this.browser.hide(app.tab, milliseconds);
  }

  async stored(): Promise<string> {
    return JSON.stringify(await this.harness('call', 'stored'));
  }

  async read(key: string): Promise<Uint8Array | null> {
    const bytes = await this.harness<number[] | null>('call', 'read', key);
    return bytes && Uint8Array.from(bytes);
  }

  flip(key: string): Promise<void> {
    return this.harness('call', 'flip', key);
  }

  remove(key: string): Promise<void> {
    return this.harness('call', 'remove', key);
  }

  async hold(key: string): Promise<void> {
    this.holder = await this.page('bare.html#holder', 'window.harness !== undefined');
    await this.holder.evaluate(`window.harness.call('hold', ${JSON.stringify(key)})`);
  }

  async delivered(): Promise<[string, Uint8Array][]> {
    return this.files;
  }

  async clearDelivered(): Promise<void> {
    this.files = [];
    this.browser.forget();
  }
}
