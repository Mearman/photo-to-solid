// Works the screen of the installed Android application as a user does, by what the system's accessibility service shows of it: `node tests/parity/android.cjs FIXTURE...`. tests/parity/android.sh installs the application first.
const { execFileSync } = require('node:child_process');
const { mkdtempSync, readFileSync, rmSync } = require('node:fs');
const { tmpdir } = require('node:os');
const { join } = require('node:path');
const { PHOTOGRAPH, ROOT, changes, endsIn, licences, report } = require('./jobs.cjs');

const PACKAGE = 'org.photo_to_solid.app';
const SHARED = '/sdcard/Download';
const DUMP = '/data/local/tmp/screen.xml';
const SCREEN_LIMIT = 90_000;
const JOB_LIMIT = 1_800_000;
const PRINTER = { wallMin: 'Thinnest wall in millimetres' };

const pause = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));
const adb = (...words) => execFileSync('adb', words, { encoding: 'utf8', maxBuffer: 1 << 28, stdio: ['ignore', 'pipe', 2] });
const shell = (command) => adb('shell', command).trim();
// The image of the emulator lets a shell be root, which the folder of an application needs.
const root = (command) => shell(`su 0 sh -c "${command}"`);
const plain = (text) => text.replace(/&#(\d+);/g, (_, code) => String.fromCodePoint(Number(code))).replace(/&quot;/g, '"').replace(/&apos;/g, "'").replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&amp;/g, '&');

/** Everything on the screen that has a text, a description, or a hint, from top to bottom. */
function screen() {
  try {
    shell(`uiautomator dump ${DUMP}`);
  } catch {
    // The service gives nothing while the screen moves.
    return [];
  }
  return [...shell(`cat ${DUMP}`).matchAll(/<node ([^>]*?)\/?>/g)].map(([, attributes]) => {
    const own = Object.fromEntries([...attributes.matchAll(/([\w-]+)="([^"]*)"/g)].map(([, name, value]) => [name, plain(value)]));
    const [left, top, right, bottom] = own.bounds.match(/-?\d+/g).map(Number);
    return { kind: own.class, text: own.text || own['content-desc'] || own.hint || '', left, top, right, bottom };
  });
}

const tap = (x, y) => shell(`input tap ${Math.round(x)} ${Math.round(y)}`);
const press = ({ left, top, right, bottom }) => tap((left + right) / 2, (top + bottom) / 2);
const named = (name) => ({ text }) => text.toLowerCase() === name.toLowerCase();
const [width, height] = shell('wm size').match(/(\d+)x(\d+)/).slice(1).map(Number);
const drag = (from, to) => shell(`input swipe ${width / 2} ${height * from} ${width / 2} ${height * to} 400`);

/** Waits until something on the screen fits. */
async function seen(what, fits, limit = SCREEN_LIMIT) {
  let last = [];
  for (const end = Date.now() + limit; Date.now() < end; await pause(500)) {
    last = screen();
    const found = last.find(fits);
    if (found) return found;
  }
  throw new Error(`${what} did not appear. The screen shows: ${last.map(({ text }) => text).filter(Boolean).join(' | ')}`);
}

/** Scrolls the application from its top until something fits that lies wholly between the bars of the system. */
async function reached(what, fits) {
  for (let turn = 0; turn < 4; turn += 1) drag(0.3, 0.9);
  let before;
  for (let turn = 0; turn < 14; turn += 1) {
    const items = screen();
    // At either end of the page nothing more can come out from under the bars of the system.
    const now = JSON.stringify(items);
    const end = turn === 0 || now === before;
    const found = items.find((item) => fits(item) && (end || (item.top > height * 0.05 && item.bottom < height * 0.93)));
    if (found) return found;
    before = now;
    drag(0.7, 0.45);
  }
  const crash = shell('logcat -d -b crash').split('\n').slice(-25).join('\n');
  throw new Error(`${what} is not in the application. The screen shows: ${screen().map(({ text }) => text).filter(Boolean).join(' | ')}. The last crash: ${crash}`);
}

async function fill(label, value) {
  press(await reached(label, named(label)));
  shell(`input text ${value}`);
}

async function choose(shown, wanted) {
  if (shown === wanted) return;
  press(await reached(shown, named(shown)));
  press(await seen(wanted, named(wanted)));
}

const scan = () => shell('content call --uri content://media --method scan_volume --arg external_primary');

async function made({ mode, format, route = '', unscaled = false, depth = 5, limits = {}, marks = [], regions = [], level = true, cancel = false, way, still = false, measured }, side) {
  shell(`rm -f ${SHARED}/solid*`);
  scan();
  shell(`pm clear ${PACKAGE}`);
  shell(`am start -W -n ${PACKAGE}/.MainActivity`);
  press(await reached('Photographs', named('Photographs')));
  press(await seen('the photograph', ({ text }) => text.startsWith('marker')));
  await seen('the preview', named('Photograph 1'));
  const taps = [...marks.map(([x, y, foreground]) => [x, y, foreground ? 'Mark the object' : 'Mark the background']), ...regions.map(([x, y]) => [x, y, 'Mark the corners of a region with exact faces'])];
  for (const [x, y, mark] of taps) {
    press(await reached(mark, named(mark)));
    const view = await reached('the preview', named('Photograph 1'));
    tap(view.left + x * (view.right - view.left), view.top + y * (view.bottom - view.top));
  }
  await choose('parametric', mode);
  await choose('chosen from the photographs', route || 'chosen from the photographs');
  if (depth !== null) await fill('Depth in millimetres', depth);
  if (!unscaled) await fill('Side of the printed marker in millimetres', side);
  if (level) press(await reached('the box of the level marker', ({ text }) => text.startsWith('The marker lies level')));
  await choose('3mf', format);
  for (const [name, limit] of Object.entries(limits)) await fill(PRINTER[name], limit);
  press(await reached('Make', named('Make')));
  // The line about the job stands just before the button that saves its file.
  const told = async () => {
    for (let turn = 0; turn < 6; turn += 1) {
      const items = screen().filter(({ text }) => text);
      const save = items.findIndex(named('Save the file'));
      if (save > 0) return items[save - 1].text;
      drag(0.7, 0.45);
    }
    throw new Error('the application does not say how the job stands');
  };
  const finished = async () => {
    let text = await told();
    for (const end = Date.now() + JOB_LIMIT; text === 'Working.' && Date.now() < end; await pause(2000)) text = await told();
    return text;
  };
  if (cancel) press(await seen('Cancel', named('Cancel')));
  let text = await finished();
  if (still) return { state: text, changed: await changes(async () => root(`find /data/data/${PACKAGE}/files -type f -exec stat -c '%n %s %Y' {} + | sort`)) };
  let before;
  if (way) {
    before = text;
    press(await reached(way, named(way)));
    text = await finished();
  }
  if (measured) {
    // The image is base64, since a shell of the emulator may change the ends of lines in other output.
    const picture = Buffer.from(root(`base64 /data/data/${PACKAGE}/cache/object.bmp`), 'base64');
    const view = await reached('the object', named('The object'));
    for (const [x, y] of endsIn(picture)) tap(view.left + x * (view.right - view.left), view.top + y * (view.bottom - view.top));
    await fill('Its length in millimetres', measured);
    press(await reached('Set the scale', ({ kind, text: label }) => kind === 'android.widget.Button' && label.toLowerCase() === 'set the scale'));
    text = await finished();
  }
  const [state, ...said] = text.split('\n');
  if (state !== 'completed') return { state: text, before };
  press(await seen('Save the file', named('Save the file')));
  press(await seen('the button of the system that saves', ({ kind, text: label }) => kind === 'android.widget.Button' && label.toLowerCase() === 'save'));
  said.push((await seen('the word about the hand-over', ({ text: label }) => label.startsWith('The file was handed over'))).text);
  const folder = mkdtempSync(join(tmpdir(), 'saved-'));
  try {
    let name = '';
    for (const end = Date.now() + SCREEN_LIMIT; !name && Date.now() < end; await pause(500)) name = shell(`ls -t ${SHARED} | grep '^solid' | head -n 1`);
    if (!name) throw new Error('no file was saved');
    adb('pull', `${SHARED}/${name}`, join(folder, 'file'));
    return { name, said, before, file: readFileSync(join(folder, 'file')) };
  } finally {
    rmSync(folder, { recursive: true });
  }
}

adb('push', PHOTOGRAPH, `${SHARED}/marker.png`);
scan();
// Text is typed as if from a keyboard, so none has to cover the screen.
for (const keyboard of shell('ime list -s').split('\n').filter(Boolean)) shell(`ime disable ${keyboard}`);
for (const kind of ['window_animation_scale', 'transition_animation_scale', 'animator_duration_scale']) shell(`settings put global ${kind} 0`);
report(process.argv.slice(2), made, () => ({ android: [shell('getprop ro.build.version.sdk')] }), {
  'notice-licence-list-opened': async () => {
    shell(`am force-stop ${PACKAGE}`);
    shell(`am start -W -n ${PACKAGE}/.MainActivity`);
    press(await reached('Licences', named('Licences')));
    await seen('the list', named('Licences'));
    // The list scrolls in a window of its own, which shows some components at a time.
    const names = new Set();
    for (let size = -1; names.size !== size;) {
      size = names.size;
      for (const { text } of screen()) names.add(text);
      drag(0.7, 0.4);
    }
    for (let turn = 0; turn < names.size; turn += 4) drag(0.3, 0.8);
    const [first] = JSON.parse(readFileSync(join(ROOT, 'dist/android/photo-to-solid/licences.json'), 'utf8'));
    press(await seen(first.name, ({ text }) => text.startsWith(first.name)));
    const shown = await seen('the texts', ({ text }) => Object.keys(first.texts).some((file) => text.startsWith(file)));
    return licences(join(ROOT, 'dist/android'), [...names], shown.text);
  },
  // tests/parity/android.sh names the key that signed the application.
  'sensor-bridge': async () => JSON.parse(execFileSync('python3', [join(__dirname, 'sensor.py'), 'android', process.env.PARITY_KEYSTORE], { encoding: 'utf8', stdio: ['ignore', 'pipe', 2] })),
});
