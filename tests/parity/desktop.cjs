// The parity driver of the desktop shell on Linux: `node tests/parity/desktop.cjs FIXTURE...` works the page of the shipped program through the WebDriver of its web view and prints what `scripts/parity.py` reads.
const { execFileSync, spawn } = require('node:child_process');
const { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } = require('node:fs');
const { createServer } = require('node:net');
const { tmpdir } = require('node:os');
const { basename, join, sep } = require('node:path');
const { ENDS, ROOM, ROOT, bounded, changes, confined, everyRoute, faults, licences, report, stored } = require('./jobs.cjs');

const program = (bundle) => join(bundle, 'photo-to-solid/desktop/photo-to-solid');
// The name under which WebDriver gives an element.
const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';
const START_LIMIT = 60_000;

const pause = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));

/** Asks until `ask` gives something, or fails once the time is over. */
async function until(limit, what, ask) {
  for (const end = Date.now() + limit; Date.now() < end; await pause(200)) {
    const found = await ask();
    if (found !== undefined) return found;
  }
  throw new Error(`${what} took longer than ${limit / 1000} seconds`);
}

const freePort = () => new Promise((resolve) => {
  const server = createServer().listen(0, '127.0.0.1', () => {
    const { port } = server.address();
    server.close(() => resolve(port));
  });
});

// The folder in which the program keeps its data, below that of all programs.
const DATA = 'org.phototosolid.app';

/** Every file and folder below a folder. */
const below = (folder) => readdirSync(folder, { recursive: true }).map((name) => join(folder, name));

/** Starts the program in a home of its own, whose data get a file system of `room` bytes where that is given, and hands `work` what works its page. All its processes together get no more than `memory` bytes where that is given. A `trial` names the faults of the test build. */
async function opened(work, { room, trial, memory } = {}) {
  // A home of its own, so that no job finds what another one stored.
  const home = mkdtempSync(join(tmpdir(), 'parity-'));
  mkdirSync(join(home, '.config'));
  mkdirSync(join(home, 'Downloads'));
  writeFileSync(join(home, '.config/user-dirs.dirs'), 'XDG_DOWNLOAD_DIR="$HOME/Downloads"\n');
  const environment = { ...process.env, HOME: home, XDG_CONFIG_HOME: join(home, '.config'), XDG_DATA_HOME: join(home, 'data'), XDG_CACHE_HOME: join(home, 'cache'), TAURI_WEBVIEW_AUTOMATION: 'true' };
  const binary = program(trial ? faults('linux') : join(ROOT, 'dist/linux'));
  mkdirSync(join(home, 'data'));
  if (room) execFileSync('sudo', ['-n', 'mount', '-t', 'tmpfs', '-o', `size=${room},uid=${process.getuid()},mode=700`, 'tmpfs', join(home, 'data')]);
  if (trial) {
    mkdirSync(join(home, 'data', DATA));
    writeFileSync(join(home, 'data', DATA, 'trial.json'), JSON.stringify(trial));
  }
  const port = await freePort();
  // In a group of its own, so that the display and the program end with the driver.
  const { program: display, release } = confined(memory, 'xvfb-run');
  const driver = spawn(display, ['--auto-servernum', 'WebKitWebDriver', `--port=${port}`], { env: environment, stdio: ['ignore', 2, 2], detached: true });
  const call = async (method, path, body) => {
    const answer = await fetch(`http://127.0.0.1:${port}${path}`, { method, ...(body && { body: JSON.stringify(body), headers: { 'content-type': 'application/json' } }) });
    const { value } = await answer.json();
    if (!answer.ok) throw new Error(`${path}: ${value.error}: ${value.message}`);
    return value;
  };
  try {
    await until(START_LIMIT, 'the start of the driver', () => call('GET', '/status').catch(() => undefined));
    const start = async () => {
      const session = await call('POST', '/session', { capabilities: { alwaysMatch: { 'webkitgtk:browserOptions': { binary, args: [] } } } });
      const at = `/session/${session.sessionId}`;
      const find = async (selector) => `${at}/element/${(await call('POST', `${at}/element`, { using: 'css selector', value: selector }))[ELEMENT]}`;
      const click = async (selector) => call('POST', `${await find(selector)}/click`, {});
      const type = async (selector, text) => call('POST', `${await find(selector)}/value`, { text });
      const status = async () => call('GET', `${await find('#status')}/text`);
      await until(START_LIMIT, 'the page', () => find('#photos').catch(() => undefined));
      return { home, at, call, find, click, type, status, start };
    };
    return await work(await start());
  } finally {
    process.kill(-driver.pid, 'SIGTERM');
    if (driver.exitCode === null) await new Promise((resolve) => driver.once('exit', resolve));
    release();
    if (room) execFileSync('sudo', ['-n', 'umount', join(home, 'data')]);
    rmSync(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  }
}

/** Takes the files or the records of the finished job away, and gives what the program shows once it is started again. */
async function reopened({ home, at, call, start }, { loses, within }) {
  await call('DELETE', at);
  const [folder, spoil] = loses === 'files' ? ['blobs', rmSync] : ['manifest', (file) => writeFileSync(file, 'damaged')];
  const lost = below(join(home, 'data')).filter((file) => file.split(sep).includes(folder) && statSync(file).isFile());
  if (lost.length === 0) throw new Error(`the program keeps no ${folder}`);
  lost.forEach((file) => spoil(file));
  const { status } = await start();
  return until(within, 'the last job', async () => { const text = await status(); return ['', 'Working.'].includes(text) ? undefined : text; });
}

async function made(asked, side) {
  return opened(async (page) => {
    const kept = ['durable', 'purgeable'].map((name) => join(page.home, 'data', DATA, name));
    await until(START_LIMIT, 'the store', () => (kept.every((folder) => existsSync(folder)) ? true : undefined));
    const folders = { write: () => [...kept, ...kept.flatMap(below)].filter((name) => statSync(name).isDirectory()), delivery: () => [join(page.home, 'Downloads')] }[asked.refuses]?.() ?? [];
    folders.forEach((folder) => chmodSync(folder, 0o500));
    try {
      const result = await worked(page, asked, side);
      return asked.loses ? { ...result, again: await reopened(page, asked) } : result;
    } finally {
      folders.forEach((folder) => chmodSync(folder, 0o700));
    }
  }, { room: asked.refuses === 'space' && ROOM, trial: asked.trial, memory: asked.memory });
}

/** Makes the file of a job through the page, and gives it, or the state that the page shows instead. */
async function worked({ home, at, call, find, click, type, status, start }, { mode, format, files, sides, corners, route = '', unscaled, depth = 5, limits = {}, times = {}, marks = [], marked, measured, level = true, cancel = false, ways = [], still = false, component, download, within }, side) {
  // WebDriver takes several files as lines.
  await type('#photos', files.join('\n'));
  if (!unscaled) await type('#marker', String(side));
  // WebDriver counts from the centre of the element.
  const point = async (selector, x, y) => {
    const image = (await find(selector)).split('/').pop();
    const { width, height } = await call('GET', `${at}/element/${image}/rect`);
    const move = { type: 'pointerMove', duration: 0, origin: { [ELEMENT]: image }, x: Math.round((x - 0.5) * width), y: Math.round((y - 0.5) * height) };
    await call('POST', `${at}/actions`, { actions: [{ type: 'pointer', id: 'mouse', actions: [move, { type: 'pointerDown', button: 0 }, { type: 'pointerUp', button: 0 }] }] });
  };
  const view = (photo) => `#views > :nth-child(${photo + 1}) img`;
  for (const [x, y, foreground] of marks) {
    await click(`input[name=mark][value=${foreground ? 'object' : 'background'}]`);
    await point(view(0), x, y);
  }
  if (corners.length > 0) await click('input[name=mark][value=region]');
  for (const [photo, [x, y]] of corners) await point(view(photo), x, y);
  if (marked) {
    await click('input[name=mark][value=length]');
    for (const [photo, [x, y]] of marked.spots) await point(view(photo), x, y);
    await type('#marked', String(marked.millimetres));
  }
  for (const [photo, name] of sides.entries()) await click(`#views > :nth-child(${photo + 1}) option[value="${name}"]`);
  for (const [own, wanted] of [['wallMin', limits], ['heartbeat', times]]) if (Object.keys(wanted).length > 0) await click(`details:has(#${own}) summary`);
  for (const [id, limit] of Object.entries({ ...limits, ...times })) await type(`#${id}`, String(limit));
  if (level) await click('#level');
  for (const [list, chosen] of [['mode', mode], ['route', route], ['format', format]]) await click(`#${list} option[value="${chosen}"]`);
  if (depth !== null) await type('#depth', String(depth));
  if (component) await until(START_LIMIT, 'the component', () => click(`#component option[value="${component}"]`).then(() => true, () => undefined));
  await click('#job button[type=submit]');
  const finished = () => until(within, 'the job', async () => { const text = await status(); return ['', 'Working.'].includes(text) ? undefined : text; });
  if (cancel) await click('#cancel');
  let state = await finished();
  if (still) return { state, changed: await changes(() => stored(join(home, 'data'))) };
  let before;
  const offered = [];
  for (const way of ways) {
    before ??= state;
    const button = await call('POST', `${at}/element`, { using: 'xpath', value: `//button[starts-with(., "${way}")]` }).catch(() => { throw new Error(`the page has no button "${way}", and shows: ${state}`); });
    offered.push(await call('GET', `${at}/element/${button[ELEMENT]}/text`));
    await call('POST', `${at}/element/${button[ELEMENT]}/click`, {});
    state = await finished();
  }
  let picked;
  if (measured) {
    await until(START_LIMIT, `the picture of a job that says "${state}"`, () => find('#object img').catch(() => undefined));
    picked = await call('POST', `${at}/execute/sync`, { script: `return ${ENDS}`, args: [] });
    const { ends, share } = picked;
    for (const [x, y] of ends) await point('#object img', x, y);
    await type('#length', (measured * share).toFixed(4));
    await click('#measure');
    state = await finished();
  }
  if (download) {
    const asked = () => readFileSync(join(home, 'data', DATA, 'requests.txt'), 'utf8').trim().split('\n').length;
    await click('#download');
    const downloaded = await until(within, 'the download', async () => { const text = await status(); return /trial\/\w+@int8: /.test(text) ? text : undefined; });
    const first = asked();
    await call('DELETE', at);
    const again = await start();
    const retries = await until(START_LIMIT, 'the retries', async () => { const found = await again.call('POST', `${again.at}/execute/sync`, { script: "return [...document.querySelectorAll('#retries button')].map((item) => item.textContent)", args: [] }); return found.length > 0 ? found : undefined; });
    return { state, downloaded, retries, requests: [first, asked()] };
  }
  const said = await call('POST', `${at}/execute/sync`, { script: "return [...document.querySelectorAll('#said li')].map((item) => item.textContent)", args: [] });
  const [ended, ...notes] = state.split('\n');
  if (ended !== 'completed') return { state, said, before, offered };
  said.push(...notes);
  await click('#export');
  const saved = await until(START_LIMIT, 'the export', async () => { const text = await status(); return text === state ? undefined : text; });
  if (!saved.startsWith('Saved as ')) return { state: saved };
  const file = saved.slice('Saved as '.length);
  const [log] = readdirSync(join(home, 'data'), { recursive: true }).filter((name) => basename(name) === 'log.txt');
  return { name: basename(file), said, before, offered, picked, file: readFileSync(file), log: readFileSync(join(home, 'data', log), 'utf8').split('\n') };
}

/** Runs every route in a network of this process alone, which holds nothing but the machine itself, and lists what tried to leave it. The kernel counts each packet that has no way out, and each one that nobody on the machine takes, such as a question to its name server. */
function offline() {
  const counts = `awk '/^(Ip|Udp):/ { if (!($1 in names)) names[$1] = $0; else { split(names[$1], name); for (at = 2; at <= NF; at += 1) if (name[at] == "OutNoRoutes" || name[at] == "NoPorts") print name[at], $at } }' /proc/net/snmp`;
  const own = [process.execPath, __filename, '--routes'].map((word) => `'${word}'`).join(' ');
  const told = execFileSync('sudo', ['-nE', 'unshare', '--net', 'sh', '-c', `ip link set lo up && setpriv --reuid ${process.getuid()} --regid ${process.getgid()} --init-groups env HOME="$PARITY_HOME" PATH="$PARITY_PATH" ${own} && ${counts}`], { encoding: 'utf8', stdio: ['ignore', 'pipe', 2], env: { ...process.env, PARITY_HOME: process.env.HOME, PARITY_PATH: process.env.PATH } });
  const [result, ...left] = told.trim().split('\n');
  const { passed, why } = JSON.parse(result);
  if (!passed) return { passed, why };
  if (left.length !== 2) return { passed: false, why: `the kernel does not count what leaves: ${left.join(', ')}` };
  return left.every((line) => line.endsWith(' 0')) ? { passed } : { passed: false, why: `the application tried to reach another host: ${left.join(', ')}` };
}

// The report is the only thing on standard output.
if (process.argv[2] === '--routes') {
  everyRoute(made, 'process').then((result) => process.stdout.write(`${JSON.stringify(result)}\n`));
  return;
}
execFileSync('python3', [join(ROOT, 'scripts/build_dist.py'), 'linux'], { cwd: ROOT, stdio: ['ignore', 2, 2] });
const system = /^VERSION_ID="?([^"\n]+)/m.exec(readFileSync('/etc/os-release', 'utf8'))[1];
// The version that WebDriver gives is that of the library between the shell and the web view.
const webview = execFileSync('dpkg-query', ['--show', '--showformat=${source:Upstream-Version}', 'libwebkit2gtk-4.1-0'], { encoding: 'utf8' });
report(process.argv.slice(2), bounded('desktop', made), 'process', () => ({ os: [system], webview: [webview] }), {
  'offline-use': async () => offline(),
  'notice-licence-list-opened': () => opened(async ({ at, call, click }) => {
    await click('#licences');
    const read = (selector) => call('POST', `${at}/execute/sync`, { script: `return [...document.querySelectorAll('${selector}')].map((item) => item.textContent)`, args: [] });
    const names = await until(START_LIMIT, 'the list', async () => { const found = await read('#notices summary'); return found.length > 0 ? found : undefined; });
    return licences(join(ROOT, 'dist/linux'), names, (await read('#notices details:first-child pre')).join('\n'));
  }),
});
