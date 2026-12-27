// Runs the tests of the module in the browser of a mobile host, for every suite `webmobile`.
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, readdirSync, rmSync, statSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { browser } from '@wdio/globals';
import { BUILT } from './build';
import { type Browser, Driver, type Tab } from './driver';
import { Frames } from './frames';

const sleep = (milliseconds: number) => new Promise((done) => setTimeout(done, milliseconds));

// The page is driven by WebDriver BiDi, which knows neither the system's own controls nor a `mobile:` command. Both go by the commands of classic WebDriver, which `$` and `execute` would translate.
const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';

/** Presses a button of the browser itself, where it shows one. */
async function press(using: string, value: string): Promise<void> {
  const page = await browser.getContext();
  await browser.switchContext('NATIVE_APP');
  try {
    for (const button of await browser.findElements(using, value)) {
      try {
        await browser.elementClick(button[ELEMENT]);
      } catch (error) {
        // The browser may take its question away between the two commands. Its caller looks again.
        if (!(error instanceof Error) || error.name !== 'stale element reference') throw error;
      }
    }
  } finally {
    await browser.switchContext(String(page));
  }
}

/** What differs between the two mobile hosts below their browsers. */
interface Device {
  /** Makes a port of this machine reachable as the device's own. */
  reach(port: string): void;
  /** The files that the browser has downloaded, the oldest first. */
  files(): string[];
  bytes(name: string): Uint8Array;
  remove(name: string): void;
  /** Answers the browser's question whether to download, where it asks one. */
  agree(): Promise<void>;
  /** Sends a signal to every process of the browser. */
  signal(name: 'STOP' | 'CONT'): void;
}

class Android implements Device {
  // The folder itself, which root may read. The view of it at /sdcard still leads from a name to a deleted file after a new one has taken the name.
  private readonly folder = '/data/media/0/Download';

  private adb(...parameters: string[]): Buffer {
    return execFileSync('adb', parameters, { maxBuffer: 1 << 30 });
  }

  private lines(command: string): string[] {
    return this.adb('shell', command).toString('utf8').split('\n').map((line) => line.trim()).filter((line) => line !== '');
  }

  reach(port: string): void {
    this.adb('reverse', `tcp:${port}`, `tcp:${port}`);
  }

  files(): string[] {
    return this.lines(`ls -tr ${this.folder}`).filter((name) => !name.endsWith('.crdownload') && !name.startsWith('.'));
  }

  bytes(name: string): Uint8Array {
    const copy = join(mkdtempSync(join(tmpdir(), 'delivered-')), 'file');
    // Unlike a program that prints the file, this fails where the file cannot be read.
    this.adb('pull', `${this.folder}/${name}`, copy);
    const bytes = new Uint8Array(readFileSync(copy));
    rmSync(dirname(copy), { recursive: true });
    return bytes;
  }

  remove(name: string): void {
    // The media store deletes the file with its record. A record without a file would have Chrome give the next file of that name another one.
    this.adb('shell', `content delete --uri content://media/external/downloads --where "_display_name='${name}'"`);
  }

  /** Chrome asks before the second download of a page. */
  agree(): Promise<void> {
    return press('-android uiautomator', 'new UiSelector().text("Allow")');
  }

  signal(name: 'STOP' | 'CONT'): void {
    // Only root may signal another application's processes, which mobile.conf.ts has the device be.
    const processes = this.lines('ps -A -o PID,NAME').filter((line) => line.includes('com.android.chrome'));
    const numbers = processes.map((line) => line.split(/\s+/)[0]);
    if (numbers.length === 0) throw new Error('no process of the browser was found');
    this.adb('shell', `kill -${name} ${numbers.join(' ')}`);
  }
}

class Simulator implements Device {
  constructor(private readonly udid: string) {}

  /** A simulator shares the network of this machine. */
  reach(): void {}

  /** Safari saves to the folder that the Files application shows as Downloads. */
  private folder(): string | undefined {
    const groups = join(homedir(), 'Library/Developer/CoreSimulator/Devices', this.udid, 'data/Containers/Shared/AppGroup');
    const folders = readdirSync(groups).map((group) => join(groups, group, 'File Provider Storage/Downloads'));
    return folders.find((folder) => statSync(folder, { throwIfNoEntry: false })?.isDirectory());
  }

  files(): string[] {
    const folder = this.folder();
    if (folder === undefined) return [];
    const names = readdirSync(folder).filter((name) => !name.endsWith('.download') && !name.startsWith('.'));
    return names.sort((left, right) => statSync(join(folder, left)).mtimeMs - statSync(join(folder, right)).mtimeMs);
  }

  private path(name: string): string {
    const folder = this.folder();
    if (folder === undefined) throw new Error('the simulator has no folder of downloads');
    return join(folder, name);
  }

  bytes(name: string): Uint8Array {
    return new Uint8Array(readFileSync(this.path(name)));
  }

  remove(name: string): void {
    rmSync(this.path(name), { force: true });
  }

  agree(): Promise<void> {
    return press('accessibility id', 'Download');
  }

  signal(name: 'STOP' | 'CONT'): void {
    const listed = execFileSync('ps', ['-axww', '-o', 'pid=,ppid=,command='], { encoding: 'utf8', maxBuffer: 1 << 28 });
    const all = listed.split('\n').map((line) => /^\s*(\d+)\s+(\d+)\s+(.*)$/.exec(line)).filter((found) => found !== null);
    // Every process of a simulator is a child of its own launchd, which names the device.
    const parent = all.find(([, , , command]) => command.includes('launchd_sim') && command.includes(this.udid))?.[1];
    const browsers = all.filter(([, , owner, command]) => owner === parent && /MobileSafari|com\.apple\.WebKit/.test(command));
    if (parent === undefined || browsers.length === 0) throw new Error('no process of the browser was found');
    for (const [, pid] of browsers) process.kill(Number(pid), `SIG${name}`);
  }
}

class Mobile implements Browser {
  private readonly frames = new Frames(
    (body) => browser.execute(body),
    async (address) => {
      this.device.reach(new URL(address).port);
      await browser.url(address);
    },
  );

  constructor(private readonly device: Device) {
    this.forget();
  }

  requiresAdapter(): boolean {
    return false;
  }

  isMobile(): boolean {
    return true;
  }

  open(address: string, over: AbortSignal): Promise<Tab> {
    return this.frames.open(address, over);
  }

  async downloaded(count: number, over: AbortSignal): Promise<[string, Uint8Array][]> {
    while (this.device.files().length < count) {
      if (over.aborted) return [];
      await this.device.agree();
      await sleep(100);
    }
    return this.device.files().slice(0, count).map((name) => {
      const bytes = this.device.bytes(name);
      this.device.remove(name);
      return [name, bytes];
    });
  }

  forget(): void {
    this.device.files().forEach((name) => this.device.remove(name));
  }

  async freeze(milliseconds: number): Promise<void> {
    // No command goes to the browser while it stands still.
    this.device.signal('STOP');
    try {
      await sleep(milliseconds);
    } finally {
      this.device.signal('CONT');
    }
  }

  // The whole browser goes to the background, which hides every page of it.
  async hide(_tab: Tab, milliseconds: number): Promise<void> {
    await browser.executeScript('mobile: backgroundApp', [{ seconds: milliseconds / 1000 }]);
  }
}

/** What the module gives in Node. */
export const loaded = <T>(built = BUILT) => require(join(built, 'nodejs/web_test_host.js')) as T;

/** Declares a test for each name, which `run` carries out on a driver of the session's browser. */
export function declare(suite: string, names: string[], run: (name: string, driver: Driver) => Promise<void>, built = BUILT): void {
  describe(suite, () => {
    for (const name of names) {
      it(name, async () => {
        // The page of the last test goes first. After a test, a session that it broke would put an error of its own in the place of the test's.
        await browser.url('about:blank');
        const device = browser.isAndroid ? new Android() : new Simulator(String((browser.capabilities as Record<string, unknown>)['udid']));
        const driver = new Driver(new Mobile(device), built);
        try {
          await driver.open();
          await run(name, driver);
        } finally {
          driver.close();
        }
      });
    }
  });
}

/** Declares every test of a suite of the kit's own, whose names the module lists, so that no test can be missing here. */
export function declareSuite(suite: string): void {
  const module = loaded<{ test_names(suite: string): string; run_test(name: string, driver: Driver): Promise<void> }>();
  declare(suite, JSON.parse(module.test_names(suite)) as string[], (name, driver) => module.run_test(name, driver));
}
