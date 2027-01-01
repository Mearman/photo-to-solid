// Works the screen of the iOS application as a user does, through Appium: `node tests/parity/ios.cjs SIMULATOR APPLICATION FAULTY AGENT GUARD FIXTURE...`. tests/parity/ios.sh builds the application, its test build where a fixture names faults, Appium's agent, and tests/parity/network.c, and starts the simulator and Appium first.
// "Save the file" opens the system's sheet for sharing, which hands on the file that the application has written. The driver sees that it is offered, and reads that file.
const { execFileSync } = require('node:child_process');
const { chmodSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } = require('node:fs');
const { request } = require('node:http');
const { tmpdir } = require('node:os');
const { basename, join, sep } = require('node:path');
const { ROOM, ROOT, bounded, changes, endsIn, everyRoute, licences, report, stored } = require('./jobs.cjs');

const [simulator, application, faulty, agent, guard, ...identifiers] = process.argv.slice(2);
const BUNDLE = 'org.phototosolid.app';
const APPIUM = 'http://127.0.0.1:4723';
const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';
const START_LIMIT = 900_000;
const SCREEN_LIMIT = 90_000;
const MODES = { parametric: 'a parametric part', organic: 'an organic solid', hybrid: 'a hybrid' };
const ROUTES = { '': 'chosen from the photographs', measured: 'measured from many photographs', 'sparse-view': 'from a few photographs', 'single-image': 'from one photograph', relief: 'a relief, from one viewpoint under several lights' };
const FORMATS = { '3mf': '3MF', stl: 'STL', step: 'STEP' };
const PRINTER = { wallMin: 'Thinnest wall in millimetres' };
const TIMES = { stage: 'Seconds that a stage may take', exactExport: 'Seconds that a STEP export may take' };
const SIDES = { front: 'the front', back: 'the back', left: 'the left side', right: 'the right side', above: 'the top, with the front at the bottom', below: 'the underside, with the front at the top' };
const REGION = "a region's corner";
const LENGTH = "a length's end";

const pause = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));
const simctl = (...words) => execFileSync('xcrun', ['simctl', ...words], { encoding: 'utf8', stdio: ['ignore', 'pipe', 2] }).trim();

/** Asks Appium. `fetch` gives up after five minutes without an answer, which the start of a session may take longer than. */
async function call(method, path, body) {
  const [code, text] = await new Promise((resolve, reject) => {
    const asked = request(`${APPIUM}${path}`, { method, timeout: START_LIMIT, headers: { 'content-type': 'application/json' } }, async (answer) => {
      resolve([answer.statusCode, (await answer.toArray()).map(String).join('')]);
    });
    asked.once('timeout', () => asked.destroy(new Error(`${path}: Appium gives no answer`)));
    asked.once('error', reject);
    asked.end(body && JSON.stringify(body));
  });
  const { value } = JSON.parse(text);
  if (code !== 200) throw new Error(`${path}: ${value.error}: ${value.message}`);
  return value;
}

const version = () => Object.entries(JSON.parse(simctl('list', 'devices', 'booted', '--json')).devices).find(([, devices]) => devices.some(({ name }) => name === simulator))[0].match(/iOS-(\d+)-(\d+)/).slice(1).join('.');
const udid = () => Object.values(JSON.parse(simctl('list', 'devices', 'booted', '--json')).devices).flat().find(({ name }) => name === simulator).udid;

/** The screen of the application in one session. */
class Screen {
  constructor(at) {
    this.at = at;
  }

  async find(predicate) {
    const found = await call('POST', `${this.at}/elements`, { using: '-ios predicate string', value: predicate });
    return found.length === 0 ? undefined : `${this.at}/element/${found[0][ELEMENT]}`;
  }

  async seen(what, predicate, limit = SCREEN_LIMIT) {
    for (const end = Date.now() + limit; Date.now() < end; await pause(500)) {
      const found = await this.find(predicate);
      if (found) return found;
    }
    const names = [...(await call('GET', `${this.at}/source`)).matchAll(/ (?:label|value)="([^"]+)"/g)].map(([, name]) => name);
    throw new Error(`${what} did not appear. The screen shows: ${[...new Set(names)].join(' | ')}`);
  }

  command(name, own) {
    return call('POST', `${this.at}/execute/sync`, { script: `mobile: ${name}`, args: [own] });
  }

  /** Scrolls the application from its top until something fits that can be tapped. */
  async reached(what, predicate) {
    for (let turn = 0; turn < 4; turn += 1) await this.command('swipe', { direction: 'down' });
    for (let turn = 0; turn < 10; turn += 1) {
      const found = await this.find(`${predicate} AND visible == 1`);
      if (found) return found;
      await this.command('swipe', { direction: 'up', velocity: 600 });
    }
    return this.seen(what, predicate, 1000);
  }

  async tap(element) {
    await call('POST', `${element}/click`, {});
  }

  async fill(label, value) {
    const field = await this.reached(label, `type == "XCUIElementTypeTextField" AND placeholderValue == "${label}"`);
    await this.tap(field);
    await call('POST', `${field}/clear`, {});
    await call('POST', `${field}/value`, { text: String(value) });
  }

  async choose(shown, wanted) {
    if (shown === wanted) return;
    await this.tap(await this.reached(shown, `type == "XCUIElementTypeButton" AND (label CONTAINS "${shown}" OR value CONTAINS "${shown}")`));
    await this.tap(await this.seen(wanted, `type == "XCUIElementTypeButton" AND label == "${wanted}" AND visible == 1`));
  }
}

/** Starts the application as if newly installed, with these variables in its environment, and gives `work` its screen. */
async function opened(work, own = application, environment = {}) {
  try {
    simctl('uninstall', simulator, BUNDLE);
  } catch {
    // It is not there before the first job.
  }
  const capabilities = { platformName: 'iOS', 'appium:automationName': 'XCUITest', 'appium:udid': udid(), 'appium:app': own, 'appium:usePrebuiltWDA': true, 'appium:derivedDataPath': agent, 'appium:simulatorStartupTimeout': START_LIMIT, 'appium:wdaLaunchTimeout': START_LIMIT, 'appium:newCommandTimeout': 0, 'appium:processArguments': { env: environment } };
  const { sessionId } = await call('POST', '/session', { capabilities: { alwaysMatch: capabilities } });
  try {
    return await work(new Screen(`/session/${sessionId}`));
  } finally {
    await call('DELETE', `/session/${sessionId}`);
  }
}

/** Every file and folder below a folder. */
const below = (folder) => readdirSync(folder, { recursive: true }).map((name) => join(folder, name));

/** Makes the file of a job. Where its fixture wants that, storage takes no write or has little space meanwhile, or the application is then opened again without some of what it stored. */
function made(asked, side) {
  supply(asked.files);
  return opened(async (screen) => {
    const kept = join(simctl('get_app_container', simulator, BUNDLE, 'data'), 'Library/Application Support');
    const again = (change) => {
      simctl('terminate', simulator, BUNDLE);
      change();
      simctl('launch', simulator, BUNDLE);
    };
    const [folder, folders] = [mkdtempSync(join(tmpdir(), 'room-')), []];
    try {
      if (asked.trial) {
        again(() => {
          mkdirSync(kept, { recursive: true });
          writeFileSync(join(kept, 'trial.json'), JSON.stringify(asked.trial));
        });
      }
      if (asked.refuses === 'space') {
        const image = join(folder, 'room.dmg');
        execFileSync('hdiutil', ['create', '-quiet', '-size', `${Math.ceil(ROOM / 2 ** 20) + 4}m`, '-fs', 'HFS+', '-volname', 'room', image], { stdio: ['ignore', 2, 2] });
        again(() => execFileSync('hdiutil', ['attach', '-quiet', '-nobrowse', '-mountpoint', kept, image], { stdio: ['ignore', 2, 2] }));
      }
      if (asked.refuses === 'delivery') {
        folders.push(join(simctl('get_app_container', simulator, BUNDLE, 'data'), 'Documents'));
        for (const own of folders) chmodSync(own, 0o500);
      }
      if (asked.refuses === 'write') {
        folders.push(...['durable', 'purgeable'].map((name) => join(kept, name)).flatMap((name) => [name, ...below(name)]).filter((name) => statSync(name).isDirectory()));
        for (const own of folders) chmodSync(own, 0o500);
      }
      const result = await worked(screen, asked, side);
      if (!asked.loses) return result;
      again(() => {
        const [part, spoil] = asked.loses === 'files' ? ['blobs', rmSync] : ['manifest', (file) => writeFileSync(file, 'damaged')];
        const lost = below(kept).filter((file) => file.split(sep).includes(part) && statSync(file).isFile());
        if (lost.length === 0) throw new Error(`the application keeps no ${part}`);
        lost.forEach((file) => spoil(file));
      });
      return { ...result, again: await stood(screen, asked.within) };
    } finally {
      for (const own of folders) chmodSync(own, 0o700);
      if (asked.refuses === 'space') execFileSync('hdiutil', ['detach', '-quiet', '-force', kept], { stdio: ['ignore', 2, 2] });
      rmSync(folder, { recursive: true });
    }
  }, asked.trial && faulty, asked.environment);
}

/** Runs every route while the application can reach no other machine, and lists what tried to. */
async function offline() {
  const folder = mkdtempSync(join(tmpdir(), 'network-'));
  const told = join(folder, 'told.txt');
  try {
    const environment = { DYLD_INSERT_LIBRARIES: guard, PARITY_NETWORK: told };
    const result = await everyRoute((asked, side) => made({ ...asked, environment }, side), 'thread');
    if (!result.passed) return result;
    const lines = readFileSync(told, 'utf8').trim().split('\n');
    const [tried, starts] = [lines.filter((line) => line !== 'watching'), lines.filter((line) => line === 'watching').length];
    if (starts === 0) return { passed: false, why: 'nothing watched the connections of the application' };
    return tried.length === 0 ? { passed: true } : { passed: false, why: `the application tried to reach another machine: ${tried.join(', ')}` };
  } finally {
    rmSync(folder, { recursive: true });
  }
}

/** What the application says of the job once it has ended. */
async function stood(screen, within) {
  let text = 'Working.';
  for (const end = Date.now() + within; ['', 'Working.'].includes(text) && Date.now() < end; await pause(1000)) {
    text = await call('GET', `${await screen.reached('the line about the job', 'name == "status"')}/attribute/label`);
  }
  return text;
}

/** The names of the listed components, and the texts of the first. */
async function readLicences(screen) {
  await screen.tap(await screen.reached('Licences', 'type == "XCUIElementTypeButton" AND label == "Licences"'));
  await screen.seen('the list', 'type == "XCUIElementTypeNavigationBar" AND name == "Licences"');
  const labels = async (type) => [...(await call('GET', `${screen.at}/source`)).matchAll(new RegExp(`<${type} [^>]*?label="([^"]*)"`, 'g'))].map(([, label]) => label.replace(/&#10;/g, '\n').replace(/&quot;/g, '"').replace(/&apos;/g, "'").replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&amp;/g, '&'));
  const names = new Set();
  for (let size = -1; names.size !== size;) {
    size = names.size;
    for (const label of await labels('XCUIElementTypeButton')) names.add(label);
    await screen.command('swipe', { direction: 'up', velocity: 600 });
  }
  const [first] = JSON.parse(readFileSync(join(ROOT, 'dist/ios/photo-to-solid/licences.json'), 'utf8'));
  await screen.tap(await screen.reached(first.name, `type == "XCUIElementTypeButton" AND label BEGINSWITH "${first.name}"`));
  await screen.seen('the texts', `type == "XCUIElementTypeNavigationBar" AND name == "${first.name}"`);
  return licences(join(ROOT, 'dist/ios'), [...names], (await labels('XCUIElementTypeStaticText')).join('\n'));
}

let added = [];

/** Puts photographs into the library of the simulator, each by itself, so that the library holds them in their order. Those of the last job are still the latest. */
function supply(files) {
  if (JSON.stringify(files) === JSON.stringify(added)) return;
  for (const file of files) simctl('addmedia', simulator, file);
  added = files;
}

/** Chooses the photographs that were added last, the earliest first, since the application takes them in the order in which they are tapped. */
async function pick(screen, count) {
  await screen.tap(await screen.seen('Photographs', 'type == "XCUIElementTypeButton" AND label == "Photographs"'));
  // Those that a new simulator holds are years old. A run may last into the next year.
  const recent = [0, 1].map((ago) => `label CONTAINS "${new Date().getFullYear() - ago}"`).join(' OR ');
  await screen.seen('the photograph', `type == "XCUIElementTypeImage" AND (${recent})`);
  const find = (more) => call('POST', `${screen.at}/elements`, { using: '-ios predicate string', value: `type == "XCUIElementTypeImage" AND label CONTAINS "20"${more}` });
  const [every, ours] = [await find(''), await find(` AND (${recent})`)];
  if (ours.length < count) throw new Error(`the picker shows ${ours.length} of ${count} photographs`);
  // The old ones stand where the latest do not.
  const latestFirst = every[0][ELEMENT] === ours[0][ELEMENT] && ours.length < every.length;
  const wanted = latestFirst ? ours.slice(0, count).reverse() : ours.slice(-count);
  for (const one of wanted) await screen.tap(`${screen.at}/element/${one[ELEMENT]}`);
  await screen.tap(await screen.seen('the button that ends the choice', 'type == "XCUIElementTypeButton" AND label IN {"Add", "Done"}'));
}

/** Asks for the download of the chosen component, opens the application again, and gives what it said, the retries that it then offers, and how often the registry had been asked before and after. */
async function downloaded(screen, within) {
  const requests = () => readFileSync(join(simctl('get_app_container', simulator, BUNDLE, 'data'), 'Library/Application Support/requests.txt'), 'utf8').trim().split('\n').length;
  await screen.tap(await screen.reached('Download it', 'type == "XCUIElementTypeButton" AND label == "Download it"'));
  let told = '';
  for (const end = Date.now() + within; !told.includes('@int8: ') && Date.now() < end; await pause(1000)) told = await stood(screen, within);
  const first = requests();
  simctl('terminate', simulator, BUNDLE);
  simctl('launch', simulator, BUNDLE);
  const retries = [];
  for (const weight of ['first', 'second']) {
    const button = await screen.reached(`the retry of the ${weight} weight`, `type == "XCUIElementTypeButton" AND label CONTAINS "trial/${weight}@int8"`);
    retries.push(await call('GET', `${button}/attribute/label`));
  }
  return { downloaded: told, retries, requests: [first, requests()] };
}

async function worked(screen, { mode, format, files, sides, corners, route = '', unscaled, depth = 5, limits = {}, times = {}, marks = [], marked, level = true, cancel = false, ways = [], still = false, measured, component, download, within }, side) {
  await pick(screen, files.length);
  await screen.seen('the preview', 'label == "Photograph 1"', within);
  const taps = [...marks.map(([x, y, foreground]) => [0, [x, y], foreground ? 'the object' : 'the background']), ...corners.map(([photo, place]) => [photo, place, REGION]), ...(marked?.spots ?? []).map(([photo, place]) => [photo, place, LENGTH])];
  let marking = 'the object';
  for (const [photo, [x, y], kind] of taps) {
    await screen.choose(marking, kind);
    marking = kind;
    const view = await call('GET', `${await screen.reached('the preview', `label == "Photograph ${photo + 1}"`)}/rect`);
    await screen.command('tap', { x: view.x + x * view.width, y: view.y + y * view.height });
  }
  for (const [photo, name] of sides.entries()) {
    await screen.tap(await screen.reached(`the side of photograph ${photo + 1}`, `type == "XCUIElementTypeButton" AND label BEGINSWITH "Photograph ${photo + 1} shows"`));
    await screen.tap(await screen.seen(name, `type == "XCUIElementTypeButton" AND label == "${SIDES[name]}" AND visible == 1`));
  }
  await screen.choose(MODES.parametric, MODES[mode]);
  await screen.choose(ROUTES[''], ROUTES[route]);
  if (depth !== null) await screen.fill('Depth in millimetres', depth);
  if (!unscaled) await screen.fill('Side of the printed marker in millimetres', side);
  if (marked) await screen.fill('Marked length in millimetres', marked.millimetres);
  if (level) await screen.tap(await screen.reached('the switch of the level marker', 'type == "XCUIElementTypeSwitch"'));
  await screen.choose(FORMATS['3mf'], FORMATS[format]);
  if (Object.keys(limits).length > 0) await screen.tap(await screen.reached('the limits', 'label == "Limits of your printer"'));
  for (const [name, limit] of Object.entries(limits)) await screen.fill(PRINTER[name], limit);
  if (Object.keys(times).length > 0) await screen.tap(await screen.reached('the time limits', 'label == "Time limits"'));
  for (const [name, limit] of Object.entries(times)) await screen.fill(TIMES[name], limit);
  if (component) await screen.choose('the best that is on this device', `${component} (needs a download)`);
  await screen.tap(await screen.reached('Make', 'type == "XCUIElementTypeButton" AND label == "Make"'));
  const finished = () => stood(screen, within);
  if (cancel) await screen.tap(await screen.seen('Cancel', 'type == "XCUIElementTypeButton" AND label == "Cancel"'));
  let text = await finished();
  if (still) return { state: text, changed: await changes(() => stored(simctl('get_app_container', simulator, BUNDLE, 'data'))) };
  let before;
  const offered = [];
  for (const way of ways) {
    before ??= text;
    const button = await screen.reached(way, `type == "XCUIElementTypeButton" AND label BEGINSWITH "${way}"`);
    offered.push(await call('GET', `${button}/attribute/label`));
    await screen.tap(button);
    text = await finished();
  }
  if (measured) {
    // The newest picture that the application drew is the one that it shows.
    const caches = join(simctl('get_app_container', simulator, BUNDLE, 'data'), 'Library/Caches');
    const [newest] = readdirSync(caches).filter((file) => file.endsWith('.bmp')).map((file) => join(caches, file)).sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs);
    const shown = await screen.reached('the object', 'label == "The object"');
    const { ends, share } = endsIn(readFileSync(newest));
    for (const [x, y] of ends) {
      const view = await call('GET', `${shown}/rect`);
      await screen.command('tap', { x: view.x + x * view.width, y: view.y + y * view.height });
    }
    await screen.fill('Its length in millimetres', (measured * share).toFixed(4));
    await screen.tap(await screen.reached('Set the scale', 'type == "XCUIElementTypeButton" AND label == "Set the scale"'));
    text = await finished();
  }
  if (download) return { state: text, ...(await downloaded(screen, within)) };
  const [state, ...said] = text.split('\n');
  if (state !== 'completed') return { state: text, before, offered };
  await screen.reached('Save the file', 'label == "Save the file"');
  const handed = await screen.reached('the word about the hand-over', 'label CONTAINS "handed over"');
  said.push(await call('GET', `${handed}/attribute/label`));
  const container = simctl('get_app_container', simulator, BUNDLE, 'data');
  const folder = join(container, 'Documents');
  const [log] = readdirSync(container, { recursive: true }).filter((file) => basename(file) === 'log.txt');
  const name = readdirSync(folder).find((file) => /^solid\.\w+$/.test(file));
  if (name === undefined) throw new Error('the application wrote no file');
  return { name, said, before, offered, file: readFileSync(join(folder, name)), log: readFileSync(join(container, log), 'utf8').split('\n') };
}

(async () => {
  for (const end = Date.now() + START_LIMIT; !(await call('GET', '/status').then(() => true, () => false)); await pause(500)) {
    if (Date.now() > end) throw new Error('Appium does not start');
  }
  await report(identifiers, bounded('mobile', made), 'thread', () => ({ ios: [version()] }), {
    'offline-use': offline,
    'notice-licence-list-opened': () => opened(readLicences),
    'sensor-bridge': async () => JSON.parse(execFileSync('python3', [join(__dirname, 'sensor.py'), 'ios', simulator], { encoding: 'utf8', stdio: ['ignore', 'pipe', 2] })),
  });
})();
