// Works the screen of the installed Android application as a user does, by what the system's accessibility service shows of it: `node tests/parity/android.cjs FIXTURE...`. tests/parity/android.sh installs the application first.
const { execFileSync } = require('node:child_process');
const { mkdtempSync, readFileSync, rmSync, writeFileSync } = require('node:fs');
const { tmpdir } = require('node:os');
const { basename, join } = require('node:path');
const { ROOM, ROOT, bounded, changes, endsIn, everyRoute, licences, report } = require('./jobs.cjs');

const PACKAGE = 'org.willeme.app';
const SHARED = '/sdcard/Download';
const DUMP = '/data/local/tmp/screen.xml';
const SCREEN_LIMIT = 90_000;
// How long a keyboard has to come up after a field is filled, before it counts as not coming.
const KEYBOARD_LIMIT = 5_000;
// A swipe this short throws the page far, which is enough on the way back to its top.
const FLING = 80;
// How long a control may be scrolled for: a page of the most photographs that a job takes is followed to its end in less.
const SCROLL_LIMIT = 10 * SCREEN_LIMIT;
// What takes the space of the device, and what is left where a finished file has no room: enough for its name, and less than an organic solid.
const FILLER = '/data/local/tmp/filler';
const SCRAP = 2 ** 18;
const LIMITS = { wallMin: 'Thinnest wall in millimetres', stage: 'Seconds that a stage may take', exactExport: 'Seconds that a STEP export may take' };
const SIDES = { front: 'Shows the front', back: 'Shows the back', left: 'Shows the left side', right: 'Shows the right side', above: 'Shows the top', below: 'Shows the underside' };
const MARK = 'Mark the corners of a region with exact faces';
const LENGTH = 'Mark both ends of a length, in the same order on two photographs';
const BEST = 'the best that is on this device';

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
const drag = (from, to, milliseconds = 400) => shell(`input swipe ${width / 2} ${height * from} ${width / 2} ${height * to} ${milliseconds}`);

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

/** Scrolls the application until something fits that lies wholly between the bars of the system: onward from where it is, and then once more from its top. A page with many photographs is long, and what is looked for mostly lies below what was used last. */
async function reached(what, fits) {
  const deadline = Date.now() + SCROLL_LIMIT;
  const onTime = () => {
    if (Date.now() > deadline) throw new Error(`the page did not come to rest in looking for ${what}. The screen shows: ${screen().map(({ text }) => text).filter(Boolean).join(' | ')}`);
    return true;
  };
  for (const fromTop of [false, true]) {
    if (fromTop) for (let before, now = JSON.stringify(screen()); now !== before && onTime(); before = now, now = JSON.stringify(screen())) drag(0.3, 0.9, FLING);
    let before;
    for (let turn = 0, end = false; !end && onTime(); turn += 1) {
      const items = screen();
      // At either end of the page nothing more can come out from under the bar of the system on that side. The bounds of what lies partly under one are cut off, so a place worked out from them would be wrong.
      const now = JSON.stringify(items);
      end = now === before;
      const found = items.find((item) => fits(item) && ((fromTop && turn === 0) || end || item.top > height * 0.05) && (end || item.bottom < height * 0.93));
      if (found) return found;
      before = now;
      // Less than the room between the bars of the system, so nothing passes by unseen.
      drag(0.8, 0.3);
    }
  }
  const crash = shell('logcat -d -b crash').split('\n').slice(-25).join('\n');
  const events = shell('logcat -d -s ActivityTaskManager ActivityManager').split('\n').filter((line) => line.includes(PACKAGE)).slice(-15).join('\n');
  throw new Error(`${what} is not in the application. The screen shows: ${screen().map(({ text }) => text).filter(Boolean).join(' | ')}. The last crash: ${crash}. What the system did with the application: ${events}`);
}

async function fill(label, value) {
  press(await reached(label, named(label)));
  shell(`input text ${value}`);
  await dismissKeyboard();
}

/** Closes the keyboard that a field brings up, which would take the drags that scroll the application. Back closes it and leaves the application, but only while it shows. */
async function dismissKeyboard() {
  const shows = () => shell('dumpsys input_method').includes('mInputShown=true');
  for (const end = Date.now() + KEYBOARD_LIMIT; !shows(); await pause(250)) if (Date.now() >= end) return;
  shell('input keyevent BACK');
  for (const end = Date.now() + SCREEN_LIMIT; shows(); await pause(250)) if (Date.now() >= end) throw new Error('the keyboard does not close');
}

/** Takes an entry from the open list of a choice, and waits until the list is gone. A drag over a list that is still open chooses what lies where it ends. */
async function take(what, fits) {
  press(await seen(what, fits));
  // A list holds only its entries, and the page behind it also holds fields or buttons.
  await seen(`the page behind the list of ${what}`, ({ kind }) => /\.(EditText|Button|RadioButton)$/.test(kind));
}

async function choose(shown, wanted) {
  if (shown === wanted) return;
  press(await reached(shown, named(shown)));
  await take(wanted, named(wanted));
  await reached(`${wanted}, as the choice that was made`, named(wanted));
}

const scan = () => shell('content call --uri content://media --method scan_volume --arg external_primary');

/** Lets the picker of the system give these files, in their order. */
async function pick(files) {
  const names = files.map((file) => basename(file));
  press(await reached('Photographs', named('Photographs')));
  // The first is held until the picker lets several be chosen, which a tap then adds. A tap alone may open a viewer. The rest may lie below the end of the screen.
  for (const [at, name] of names.entries()) {
    const item = await listed(name);
    const [x, y] = [(item.left + item.right) / 2, (item.top + item.bottom) / 2].map(Math.round);
    if (at === 0) shell(`input swipe ${x} ${y} ${x} ${y} 1200`);
    else tap(x, y);
  }
  press(await seen('the button that ends the choice', ({ text }) => ['select', 'open'].includes(text.toLowerCase())));
}

/** A file in the picker, which is scrolled down until it shows. */
async function listed(name) {
  await seen('the first photograph', ({ text }) => text.endsWith('.png'));
  // The list is followed to its end, which is where a drag changes nothing.
  for (let before, now = '', still = 0; still < 2; before = now, now = JSON.stringify(screen()), still = now === before ? still + 1 : 0) {
    // A row of the list view reads its name, then its size and time.
    // At the end of the list its last row stays by the bottom of the screen.
    const found = screen().find((item) => (item.text === name || item.text.startsWith(`${name}, `)) && (item.bottom < height * 0.9 || now === before));
    if (found) return found;
    drag(0.7, 0.5);
  }
  const shown = screen().map(({ text, top, bottom }) => text && `${text} (${top}-${bottom})`).filter(Boolean);
  throw new Error(`the picker does not list ${name}. The screen, ${height} high, shows: ${shown.join(' | ')}`);
}

/** Opens the application on a store that lacks the files or the records of the finished job, and gives what it shows of it. */
async function reopened(loses, words) {
  shell(`am force-stop ${PACKAGE}`);
  const spoil = loses === 'files' ? `-path '*/blobs/*' -delete` : `-path '*/manifest/*' -exec sh -c 'echo damaged > {}' ';'`;
  root(`find /data/data/${PACKAGE}/files -type f ${spoil}`);
  shell(`am start -W -n ${PACKAGE}/.MainActivity`);
  return (await reached('the last job', ({ text }) => words.test(text))).text;
}

let installed = 0;

/** Puts the application that ships on the device, or the test build in its place, which is the second one that tests/parity/android.sh signed. */
function install(number) {
  if (number !== installed) adb('install', '-r', '--abi', 'arm64-v8a', `${process.env.PARITY_APPLICATION}-${number}.apk`);
  installed = number;
}

/** Refuses and counts every packet that this user of the device would send, over both protocols. */
function firewall(user) {
  const tables = ['iptables', 'ip6tables'];
  const rule = `OUTPUT -m owner --uid-owner ${user} -j REJECT`;
  for (const table of tables) root(`${table} -I ${rule}`);
  const counted = (table) => root(`${table} -L OUTPUT -v -x -n`).split('\n').filter((line) => line.includes(`owner UID match ${user}`)).reduce((sum, line) => sum + Number(line.trim().split(/\s+/)[0]), 0);
  const refused = () => tables.reduce((sum, table) => sum + counted(table), 0);
  refused.user = user;
  return {
    refused,
    cleared: () => tables.forEach((table) => root(`${table} -Z OUTPUT`)),
    ended: () => tables.forEach((table) => root(`${table} -D ${rule}`)),
  };
}

/** Names the faults of the test build in the folder of its data, before it is opened for the first time. */
function afflict(trial) {
  const folder = mkdtempSync(join(tmpdir(), 'trial-'));
  writeFileSync(join(folder, 'trial.json'), JSON.stringify(trial));
  adb('push', join(folder, 'trial.json'), '/data/local/tmp/trial.json');
  rmSync(folder, { recursive: true });
  const own = `/data/data/${PACKAGE}`;
  const user = root(`stat -c %u ${own}`);
  root(`mkdir -p ${own}/files && cp /data/local/tmp/trial.json ${own}/files && chown -R ${user}:${user} ${own}/files && restorecon -R ${own}/files`);
}

/** Makes the file of a job. Where its fixture wants that, storage takes no write or has little space meanwhile, or the application is then opened again without some of what it stored. */
async function made(asked, side) {
  const free = () => Number(shell('df -k /data').trim().split('\n').pop().split(/\s+/)[3]) * 1024;
  install(asked.trial ? 1 : 0);
  try {
    const full = () => shell(`fallocate -l ${free() - SCRAP} ${FILLER}`);
    const result = await worked({ ...asked, full: asked.refuses === 'delivery' && full }, side, () => {
      if (asked.refuses === 'write') root(`chmod -R a-w /data/data/${PACKAGE}/files`);
      if (asked.refuses !== 'space') return;
      shell(`fallocate -l ${free() - ROOM} ${FILLER}`);
    });
    return asked.loses ? { ...result, again: await reopened(asked.loses, asked.again) } : result;
  } finally {
    shell(`rm -f ${FILLER}`);
  }
}

async function worked({ mode, format, files, sides, corners, route = '', unscaled, depth = 5, limits = {}, times = {}, marks = [], level = true, cancel = false, ways = [], still = false, marked, measured, trial, full, component, download, within }, side, begin) {
  shell(`rm -f ${SHARED}/*`);
  // The newest file comes first in the picker, whose list of recent files leaves out those of more than a few weeks ago.
  const now = Number(shell('date +%s').trim());
  for (const [at, file] of files.entries()) {
    adb('push', file, `${SHARED}/${basename(file)}`);
    shell(`touch -d @${now - at * 60} ${SHARED}/${basename(file)}`);
  }
  scan();
  // What an earlier fixture left open would cover the application.
  shell('input keyevent HOME');
  shell(`pm clear ${PACKAGE}`);
  if (trial) afflict(trial);
  shell(`am start -W -n ${PACKAGE}/.MainActivity`);
  await pick(files);
  await seen('the preview', named('Photograph 1'));
  const taps = [...marks.map(([x, y, foreground]) => [0, [x, y], foreground ? 'Mark the object' : 'Mark the background']), ...corners.map(([photo, place]) => [photo, place, MARK]), ...(marked?.spots ?? []).map(([photo, place]) => [photo, place, LENGTH])];
  let marking;
  for (const [photo, [x, y], mark] of taps) {
    if (mark !== marking) press(await reached(mark, named(mark)));
    marking = mark;
    const view = await reached('the preview', named(`Photograph ${photo + 1}`));
    tap(view.left + x * (view.right - view.left), view.top + y * (view.bottom - view.top));
  }
  for (const [photo, name] of sides.entries()) {
    // Every photograph above has its side chosen by now, so the first list without one is that of this photograph.
    press(await reached(`the side of photograph ${photo + 1}`, named('Shows no side in particular')));
    await take(name, ({ text }) => text.startsWith(SIDES[name]));
  }
  await choose('parametric', mode);
  await choose('chosen from the photographs', route || 'chosen from the photographs');
  if (depth !== null) await fill('Depth in millimetres', depth);
  if (!unscaled) await fill('Side of the printed marker in millimetres', side);
  if (marked) await fill('Marked length in millimetres', marked.millimetres);
  if (level) press(await reached('the box of the level marker', ({ text }) => text.startsWith('The marker lies level')));
  await choose('3mf', format);
  if (component) await choose(BEST, `${component} (needs a download)`);
  for (const [name, limit] of Object.entries({ ...limits, ...times })) await fill(LIMITS[name], limit);
  const make = await reached('Make', named('Make'));
  begin();
  press(make);
  // The line about the job stands just before the button that saves its file.
  const told = async () => {
    for (let turn = 0; turn < 6; turn += 1) {
      const items = screen().filter(({ text }) => text);
      const save = items.findIndex(named('Save the file'));
      if (save > 0) return items[save - 1].text;
      drag(0.7, 0.45);
    }
    throw new Error(`the application does not say how the job stands. The screen shows: ${screen().map(({ text }) => text).filter(Boolean).join(' | ')}. The last crash: ${shell('logcat -d -b crash').split('\n').slice(-25).join('\n')}`);
  };
  const finished = async () => {
    let text = await told();
    for (const end = Date.now() + within; text === 'Working.' && Date.now() < end; await pause(2000)) text = await told();
    return text;
  };
  if (cancel) press(await seen('Cancel', named('Cancel')));
  let text = await finished();
  if (still) return { state: text, changed: await changes(async () => root(`find /data/data/${PACKAGE}/files -type f -exec stat -c '%n %s %Y' {} + | sort`)) };
  let before;
  const offered = [];
  for (const way of ways) {
    before ??= text;
    const button = await reached(way, ({ kind, text: label }) => kind === 'android.widget.Button' && label.toLowerCase().startsWith(way.toLowerCase()));
    offered.push(button.text);
    press(button);
    text = await finished();
  }
  if (measured) {
    // The image is base64, since a shell of the emulator may change the ends of lines in other output.
    const picture = Buffer.from(root(`base64 /data/data/${PACKAGE}/cache/object.bmp`), 'base64');
    const view = await reached('the object', named('The object'));
    const { ends, share } = endsIn(picture);
    for (const [x, y] of ends) tap(view.left + x * (view.right - view.left), view.top + y * (view.bottom - view.top));
    await fill('Its length in millimetres', (measured * share).toFixed(4));
    press(await reached('Set the scale', ({ kind, text: label }) => kind === 'android.widget.Button' && label.toLowerCase() === 'set the scale'));
    text = await finished();
  }
  if (download) return { state: text, ...(await downloaded(within)) };
  const [state, ...said] = text.split('\n');
  if (state !== 'completed') return { state: text, before, offered };
  press(await seen('Save the file', named('Save the file')));
  const save = await seen('the button of the system that saves', ({ kind, text: label }) => kind === 'android.widget.Button' && label.toLowerCase() === 'save');
  if (full) full();
  press(save);
  if (full) return { state: (await reached('the word about the hand-over', ({ text: label }) => label.startsWith('The file '))).text };
  said.push((await reached('the word about the hand-over', ({ text: label }) => label.startsWith('The file was handed over'))).text);
  const folder = mkdtempSync(join(tmpdir(), 'saved-'));
  try {
    let name = '';
    for (const end = Date.now() + SCREEN_LIMIT; !name && Date.now() < end; await pause(500)) name = shell(`ls -t ${SHARED} | grep '^solid' | head -n 1`);
    if (!name) throw new Error('no file was saved');
    adb('pull', `${SHARED}/${name}`, join(folder, 'file'));
    return { name, said, before, offered, file: readFileSync(join(folder, 'file')), log: root(`find /data/data/${PACKAGE}/files -name log.txt -exec cat {} +`).split('\n') };
  } finally {
    rmSync(folder, { recursive: true });
  }
}

/** Asks for the download of the chosen component, opens the application again, and gives what it said, the retries that it then offers, and how often the registry had been asked before and after. */
async function downloaded(within) {
  const requests = () => root(`cat /data/data/${PACKAGE}/files/requests.txt`).split('\n').length;
  press(await reached('Download it', named('Download it')));
  const told = (await reached('the failed download', ({ text }) => /trial\/\w+@int8: /.test(text))).text;
  const first = requests();
  shell(`am force-stop ${PACKAGE}`);
  shell(`am start -W -n ${PACKAGE}/.MainActivity`);
  const retries = [];
  for (const weight of ['first', 'second']) retries.push((await reached(`the retry of the ${weight} weight`, ({ text }) => text.toLowerCase().includes(`trial/${weight}@int8`))).text);
  return { downloaded: told, retries, requests: [first, requests()] };
}

for (const kind of ['window_animation_scale', 'transition_animation_scale', 'animator_duration_scale']) shell(`settings put global ${kind} 0`);
report(process.argv.slice(2), bounded('mobile', made), 'process', () => ({ android: [shell('getprop ro.build.version.sdk')] }), {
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
    const [first] = JSON.parse(readFileSync(join(ROOT, 'dist/android/willeme/licences.json'), 'utf8'));
    press(await seen(first.name, ({ text }) => text.startsWith(first.name)));
    const shown = await seen('the texts', ({ text }) => Object.keys(first.texts).some((file) => text.startsWith(file)));
    return licences(join(ROOT, 'dist/android'), [...names], shown.text);
  },
  'offline-use': async () => {
    const { refused, cleared, ended } = firewall(root(`stat -c %u /data/data/${PACKAGE}`));
    try {
      // The count is believed only once it has seen an attempt of the application's own user.
      root(`su ${refused.user} nc -w 2 10.0.2.2 9 || true`);
      if (refused() === 0) return { passed: false, why: 'the system does not count what the application may not send' };
      cleared();
      const result = await everyRoute(made, 'process');
      const attempts = refused();
      return attempts === 0 ? result : { passed: false, why: `the application tried to send ${attempts} packets` };
    } finally {
      ended();
    }
  },
  // tests/parity/android.sh names the key that signed the application.
  'sensor-bridge': async () => JSON.parse(execFileSync('python3', [join(__dirname, 'sensor.py'), 'android', process.env.PARITY_KEYSTORE], { encoding: 'utf8', stdio: ['ignore', 'pipe', 2] })),
});
