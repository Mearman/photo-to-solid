// Configures the browser of a mobile host, through Appium. scripts/verify_task.py names the environment in PHOTO_TO_SOLID_ENVIRONMENT, which decides the browser.
import { type ChildProcess, execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, globSync, mkdirSync, readFileSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import buildSuite, { ROOT } from './build';

const APPIUM = 4723;
const LINES = join(ROOT, 'target/wdio');
// A cold emulator on a shared runner boots in a few minutes.
const BOOT = 900_000;
// A session begins with up to three such waits: for the device, for the driver on it, and for its browser.
const SESSION = 3 * BOOT;
// Restarting the device's end of adb takes seconds.
const ROOTED = 60_000;
// As in playwright.config.ts, the harness bounds each step itself, so this only ends a test that never stops taking steps.
const TEST = 1_800_000;
// Safari's inspector reports the body of every request to Appium, which ends the connection at a message above its limit of 20 MiB. A job bundle travels in pieces of up to 4 MiB, and a byte that is no printable character takes 7 in the message (`\\u0000`), so 8 leave room for the rest of it.
const INSPECTED = 8 * (4 << 20);

const HOSTS = {
  'linux-ci': {
    host: 'android-chrome',
    capabilities: {
      platformName: 'Android',
      browserName: 'Chrome',
      'appium:automationName': 'UiAutomator2',
      // Appium's own limits are for a real device, and an emulator without an accelerated processor or screen can take longer.
      'appium:adbExecTimeout': BOOT,
      'appium:uiautomator2ServerInstallTimeout': BOOT,
      'appium:uiautomator2ServerLaunchTimeout': BOOT,
      'goog:chromeOptions': { args: ['--disable-fre', '--no-first-run', '--disable-popup-blocking'] },
    },
  },
  'macos-ci': {
    host: 'mobile-safari',
    capabilities: {
      platformName: 'iOS',
      browserName: 'Safari',
      'appium:automationName': 'XCUITest',
      'appium:deviceName': 'iPhone 17',
      'appium:simulatorStartupTimeout': BOOT,
      'appium:wdaLaunchTimeout': BOOT,
      // On a simulator that has just booted, Safari can take longer to appear than the few seconds that Appium allows.
      'appium:webviewConnectTimeout': BOOT,
      'appium:safariWebInspectorMaxFrameLength': INSPECTED,
    },
  },
};

const environment = process.env.PHOTO_TO_SOLID_ENVIRONMENT ?? (process.platform === 'darwin' ? 'macos-ci' : 'linux-ci');
const chosen = HOSTS[environment as keyof typeof HOSTS];
if (chosen === undefined) throw new Error(`${environment} has no mobile browser`);

let appium: ChildProcess | undefined;
let emulator: ChildProcess | undefined;

function bootAndroid(): void {
  const adb = (...parameters: string[]) => execFileSync('adb', parameters, { encoding: 'utf8' }).trim();
  if (!/\tdevice$/m.test(adb('devices'))) {
    // The name of a package is its folder with semicolons.
    const image = globSync('system-images/*/*/*', { cwd: process.env.ANDROID_HOME }).sort().at(-1)?.replaceAll('/', ';');
    if (image === undefined) throw new Error('no Android system image is installed');
    execFileSync('avdmanager', ['create', 'avd', '--force', '--name', 'photo-to-solid-web', '--package', image], { input: 'no\n' });
    // The memory is that of the mobile reference host.
    const { reference_hosts: hosts } = JSON.parse(readFileSync(join(ROOT, 'configs/benchmark.json'), 'utf8')) as { reference_hosts: { mobile: { memory_gib: number } } };
    emulator = spawn('emulator', ['-avd', 'photo-to-solid-web', '-memory', String(hosts.mobile.memory_gib * 1024), '-no-window', '-no-audio', '-no-boot-anim', '-gpu', 'swiftshader_indirect'], { stdio: 'ignore' });
  }
  const booted = 'while [ "$(getprop sys.boot_completed)" != 1 ]; do sleep 1; done';
  execFileSync('adb', ['wait-for-device', 'shell', booted], { timeout: BOOT });
  // A test stops the browser's processes, which only root may do, and an emulator without the Play Store allows.
  // Just after a boot the device's end of adb can close the connection that asks for root ("unable to connect for root: closed"), so it is asked again until it answers. Asking a shell that is root's already succeeds.
  execFileSync('sh', ['-c', 'until adb root; do adb wait-for-device; sleep 1; done'], { timeout: ROOTED });
  // Becoming root restarts the device's end of adb some time after the command has returned. A session that began before then would lose its device, so nothing goes on until a shell is root's.
  const root = 'until [ "$(adb shell id -u)" = 0 ]; do sleep 1; done';
  execFileSync('sh', ['-c', root], { timeout: ROOTED });
}

/** Ends a server and waits until its process is gone. Appium answers, and adb lists an emulator, until then, and the next run would take one that is shutting down for its own. */
async function end(server: ChildProcess | undefined): Promise<void> {
  if (server === undefined || server.exitCode !== null || server.signalCode !== null) return;
  const ended = once(server, 'exit');
  server.kill();
  await ended;
}

async function startAppium(): Promise<void> {
  // Appium ends a connection that carries nothing for ten minutes, which the request for a session on a cold device can take.
  const parameters = ['--port', String(APPIUM), '--keep-alive-timeout', String(SESSION / 1000), '--log-level', 'error', '--allow-insecure', 'uiautomator2:chromedriver_autodownload'];
  appium = spawn('appium', parameters, { stdio: ['ignore', 'inherit', 'inherit'] });
  for (const started = Date.now(); ;) {
    const ready = await fetch(`http://127.0.0.1:${APPIUM}/status`).then((answer) => answer.ok, () => false);
    if (ready) return;
    if (appium.exitCode !== null || Date.now() - started > 120_000) throw new Error('Appium does not start');
    await new Promise((done) => setTimeout(done, 200));
  }
}

/** The configuration that runs one file of tests, for which `build` makes what the browser loads. */
export const configure = (specs: string, build: () => void = buildSuite) => ({
  runner: 'local',
  hostname: '127.0.0.1',
  port: APPIUM,
  specs: [join(__dirname, specs)],
  // The reporter names the host in each line.
  host: chosen.host,
  // A test may wait for longer than any limit on the time between two commands, which would end the session.
  capabilities: [{ ...chosen.capabilities, 'appium:newCommandTimeout': 0 }],
  maxInstances: 1,
  logLevel: 'error',
  connectionRetryTimeout: SESSION,
  connectionRetryCount: 0,
  framework: 'mocha',
  mochaOpts: {
    timeout: TEST,
    grep: process.env.PHOTO_TO_SOLID_ONLY ? new RegExp(`${process.env.PHOTO_TO_SOLID_ONLY}$`) : undefined,
  },
  reporters: [[join(ROOT, 'scripts/reporters/wdio.ts'), { logFile: join(LINES, `${chosen.host}.txt`) }]],

  async onPrepare(): Promise<void> {
    try {
      rmSync(LINES, { recursive: true, force: true });
      mkdirSync(LINES, { recursive: true });
      build();
      if (chosen.host === 'android-chrome') bootAndroid();
      await startAppium();
    } catch (error) {
      // WebdriverIO only logs an error of this hook, and its tests would then begin without a browser.
      console.error(error);
      await end(appium);
      await end(emulator);
      process.exit(1);
    }
  },

  async onComplete(code: number): Promise<void> {
    await end(appium);
    await end(emulator);
    const lines = join(LINES, `${chosen.host}.txt`);
    // A session that never began leaves no lines, and must not look like an empty suite.
    console.log(existsSync(lines) ? readFileSync(lines, 'utf8') : 'the mobile browser ran no test');
    console.log(`test result: ${code === 0 ? 'passed' : 'failed'}`);
  },
});
