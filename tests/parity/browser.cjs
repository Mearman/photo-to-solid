// The parity driver of the browser targets: `node tests/parity/browser.cjs ENGINE FIXTURE...` drives the web application through its page and prints what `scripts/parity.py` reads.
const { execFileSync } = require('node:child_process');
const { mkdtempSync, readFileSync, rmSync } = require('node:fs');
const { createServer } = require('node:http');
const { availableParallelism, tmpdir } = require('node:os');
const { extname, join } = require('node:path');
const playwright = require('@playwright/test');
const { ENDS, ROOM, ROOT, bounded, confined, everyRoute, faulted, faults, given, job, licences, report } = require('./jobs.cjs');

// The bundle that ships, and the place of the web application in it.
const FOLDER = join(ROOT, 'dist/pwa');
const PAGE = '/photo-to-solid/web/';
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.css': 'text/css', '.json': 'application/json', '.webmanifest': 'application/manifest+json', '.png': 'image/png' };

/** A fresh profile on the disk, as a user has one. What a browser keeps for a private window lies in memory, which has little room for photographs. All its processes together get no more than `memory` bytes where that is given. */
async function profile(browser, memory) {
  const folder = mkdtempSync(join(tmpdir(), 'profile-'));
  const { program, release } = confined(memory, browser.browserType().executablePath());
  const context = await browser.browserType().launchPersistentContext(folder, memory === undefined ? {} : { executablePath: program });
  // Several browsers compute at a time, so a page may answer late.
  context.setDefaultTimeout(120_000);
  const close = async () => {
    await context.close();
    release();
    rmSync(folder, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  };
  return { context, close };
}

/** A new page of the profile, which keeps what the application notes of its workers in `boundaries`. */
async function listening(context) {
  const page = await context.newPage();
  // A panic in a worker ends nothing that the page can see, so what the console says is kept.
  page.errors = [];
  page.on('console', (message) => { if (message.type() === 'error') page.errors.push(message.text()); });
  page.on('pageerror', (error) => page.errors.push(String(error)));
  await page.addInitScript(() => {
    window.boundaries = [];
    new BroadcastChannel('photo-to-solid log').addEventListener('message', ({ data }) => window.boundaries.push(data));
  });
  return page;
}

/** Makes the file of a job in a fresh profile, and gives it, or the state that the page shows instead. */
async function made(browser, address, asked, side) {
  const before = ['space', 'write'].includes(asked.refuses) ? refusing(asked.refuses) : asked.trial && `globalThis.trial = ${JSON.stringify(JSON.stringify(asked.trial))};\n`;
  if (before) return apart(browser, undefined, async ({ served, page }) => {
    await page.goto(served.address);
    return worked(page, asked, side);
  }, before, asked.trial ? faults('pwa') : FOLDER, asked.memory);
  const { context, close } = await profile(browser);
  try {
    const page = await listening(context);
    await page.goto(address);
    const result = await worked(page, asked, side);
    return asked.loses ? { ...result, again: await reopened(page, address, asked) } : result;
  } finally {
    await close();
  }
}

/** What runs before the script of every worker, and lets the browser refuse what is stored. For `space`, large writes are refused once they have filled a small room, and small ones, as the job's records are, still succeed, so the job can say what became of it. For `write`, every write of any bytes is refused from the moment the job is submitted, as the desktop driver does. */
const refusing = (what) => `{
  let left = ${what === 'space' ? ROOM : 0};
  // The application runs in a worker of its own, which stores the job once it is open and is told of the submission. The other workers start only for a submitted job.
  let armed = ${what === 'space'} || !location.search.includes('role=app');
  addEventListener('message', ({ data }) => { if (data?.command === 'submit') armed = true; });
  const guard = (holder, name, size) => {
    const own = holder.prototype[name];
    holder.prototype[name] = function (...given) {
      const bytes = size(given[0]);
      // A file is written in chunks, each of which is larger than any record.
      const counted = ${what === 'space'} && bytes <= 1 << 16 ? 0 : bytes;
      if (armed && counted > left) throw new DOMException('refused by the test', '${what === 'space' ? 'QuotaExceededError' : 'UnknownError'}');
      if (armed) left -= counted;
      return own.apply(this, given);
    };
  };
  const size = (value) => value?.byteLength ?? 0;
  if (globalThis.FileSystemSyncAccessHandle) guard(FileSystemSyncAccessHandle, 'write', size);
  guard(IDBObjectStore, 'put', size);
}
`;

/** Takes the files or the records of the finished job out of the browser's storage, and gives what the application shows once it is opened again. */
async function reopened(page, address, { loses, within }) {
  // Another document of the origin, since the application holds its storage while it runs.
  await page.goto(`${address}manifest.webmanifest`);
  await page.evaluate(async (records) => {
    const wait = (request) => new Promise((resolve, reject) => Object.assign(request, { onsuccess: () => resolve(request.result), onerror: () => reject(request.error) }));
    const database = await wait(indexedDB.open('photo-to-solid'));
    const items = database.transaction('items', 'readwrite').objectStore('items');
    const keys = await wait(items.getAllKeys());
    const [files, jobs] = ['blobs/', 'jobs/'].map((prefix) => keys.filter((key) => key.startsWith(prefix)));
    if (files.length === 0 || jobs.length === 0) throw new Error(`the application keeps only ${keys}`);
    // The content of another file is no record.
    const other = await wait(items.get(files[0]));
    if (records) for (const key of jobs) await wait(items.put(other, key));
    else for (const key of files) await wait(items.delete(key));
    database.close();
  }, loses === 'records');
  await page.goto(address);
  await page.waitForFunction(() => !['', 'Working.'].includes(document.getElementById('status').textContent), null, { timeout: within });
  return page.locator('#status').textContent();
}

/** Asks for the download of the chosen component, opens the application again, and gives what it said, the retries that it then offers, and how often the registry had been asked before and after. */
async function downloaded(page, within) {
  const requests = () => page.evaluate(() => window.boundaries.filter((line) => line.startsWith('request ')).length);
  await page.locator('#download').click();
  await page.waitForFunction(() => /trial\/\w+@int8: /.test(document.getElementById('status').textContent), null, { timeout: within });
  const told = await page.locator('#status').textContent();
  const first = await requests();
  await page.reload();
  const retry = page.locator('#retries button');
  await retry.first().waitFor({ state: 'attached' });
  // The list of boundaries starts anew with the page.
  return { downloaded: told, retries: await retry.allTextContents(), requests: [first, first + (await requests())] };
}

/** Makes the file of a job through the page that is open. */
async function worked(page, { mode, format, files, sides, corners, route = '', unscaled, depth = 5, limits = {}, times = {}, marks = [], marked, measured, level = true, cancel = false, ways = [], refuses, component, download, fetches, within }, side) {
  await page.getByLabel('Photographs', { exact: true }).setInputFiles(files);
  if (!unscaled) await page.getByLabel('Side of the printed marker in millimetres').fill(String(side));
  const click = async (picture, [x, y]) => {
    const { width, height } = await picture.boundingBox();
    await picture.click({ position: { x: x * width, y: y * height } });
  };
  const view = (photo) => page.locator('#views img').nth(photo);
  for (const [x, y, foreground] of marks) {
    await page.getByRole('radio', { name: foreground ? 'the object' : 'the background' }).check();
    await click(view(0), [x, y]);
  }
  if (corners.length > 0) await page.getByRole('radio', { name: 'the corners of a region' }).check();
  for (const [photo, place] of corners) await click(view(photo), place);
  if (marked) {
    await page.getByRole('radio', { name: 'both ends of a length' }).check();
    for (const [photo, place] of marked.spots) await click(view(photo), place);
    await page.locator('#marked').fill(String(marked.millimetres));
  }
  for (const [photo, name] of sides.entries()) await page.locator('#views select').nth(photo).selectOption(name);
  await page.getByText('Limits of your printer').click();
  await page.getByText('Time limits', { exact: true }).click();
  for (const [id, limit] of Object.entries({ ...limits, ...times })) await page.locator(`#${id}`).fill(String(limit));
  if (level) await page.getByRole('checkbox').check();
  await page.getByLabel('Make').selectOption(mode);
  await page.getByLabel('Route').selectOption(route);
  await page.getByLabel('Format').selectOption(format);
  if (depth !== null) await page.getByLabel('Depth in millimetres').fill(String(depth));
  if (component) await page.locator('#component').selectOption(component);
  if (fetches) {
    await page.locator('#download').click();
    await page.locator('#download').waitFor({ state: 'hidden', timeout: within });
  }
  await page.getByRole('button', { name: 'Make' }).click();
  const status = page.locator('#status');
  // A job that never ends is told apart from a slow one by what its workers did last.
  const finished = () => page.waitForFunction(() => !['', 'Working.'].includes(document.getElementById('status').textContent), null, { timeout: within }).catch(async (error) => {
    const noted = await page.evaluate(() => window.boundaries.slice(-30));
    // A worker that does not answer is held by its own computing, and one that answers waits for something.
    const answers = await Promise.all(page.workers().map((worker) => Promise.race([worker.evaluate(() => 'answers'), new Promise((resolve) => setTimeout(resolve, 5_000, 'is busy'))]).then((said) => `${worker.url().split('/').pop()} ${said}`, String)));
    throw new Error(`${error.message} The workers noted last: ${noted.join(' | ') || 'nothing'}. The console's errors: ${page.errors.slice(-3).join(' | ') || 'none'}. The workers: ${answers.join(', ') || 'none'}`);
  });
  const lacking = async (what) => { throw new Error(`the page has no ${what}, and shows: ${await status.textContent()}`); };
  if (cancel) await page.getByRole('button', { name: 'Cancel' }).click();
  await finished();
  let before;
  const offered = [];
  for (const way of ways) {
    before ??= await status.textContent();
    const button = page.locator('button', { hasText: way }).first();
    await button.waitFor().catch(() => lacking(`button "${way}"`));
    offered.push(await button.textContent());
    await button.click();
    await finished();
  }
  let picked;
  if (measured) {
    const picture = page.locator('#object img');
    await picture.waitFor().catch(() => lacking('picture to measure'));
    picked = await page.evaluate(ENDS);
    const { ends, share } = picked;
    for (const place of ends) await click(picture, place);
    await page.getByLabel('Its length in millimetres').fill((measured * share).toFixed(4));
    await page.getByRole('button', { name: 'Set the scale' }).click();
    await finished();
  }
  if (download) return { state: await status.textContent(), ...(await downloaded(page, within)) };
  const shown = await status.textContent();
  const said = await page.locator('#said li').allTextContents();
  const [state, ...notes] = shown.split('\n');
  if (state !== 'completed') return { state: shown, said, before, offered };
  if (refuses === 'delivery') {
    await page.evaluate(() => { HTMLAnchorElement.prototype.click = () => { throw new DOMException('refused by the test', 'NotAllowedError'); }; });
    await page.getByRole('button', { name: 'Save the file' }).click();
    await page.waitForFunction((last) => document.getElementById('status').textContent !== last, shown);
    return { state: await status.textContent(), said };
  }
  const saved = page.waitForEvent('download');
  await page.getByRole('button', { name: 'Save the file' }).click();
  const file = await saved;
  await page.waitForFunction((last) => document.getElementById('status').textContent !== last, shown);
  said.push(...notes, await status.textContent());
  return { name: file.suggestedFilename(), said, before, offered, picked, file: readFileSync(await file.path()), log: await page.evaluate(() => window.boundaries) };
}

/** Serves the shipped bundle without a header for isolation, keeps the path of each request, and refuses the paths that `refused` accepts. The script `before` runs in each worker first. */
async function serve(refused = () => false, port = 0, before = '', folder = FOLDER) {
  const asked = [];
  const server = createServer((request, response) => {
    const path = new URL(request.url ?? '/', 'http://localhost').pathname;
    asked.push(path);
    try {
      if (refused(path)) throw new Error('refused');
      const body = readFileSync(join(folder, path.endsWith('/') ? `${path}index.html` : path));
      response.writeHead(200, { 'content-type': TYPES[extname(path)] ?? 'text/html' });
      response.end(path.endsWith('/worker.js') ? before + body : body);
    } catch {
      response.writeHead(404).end();
    }
  });
  await new Promise((resolve, reject) => server.once('error', reject).listen(port, '127.0.0.1', resolve));
  const own = server.address().port;
  const stop = () => new Promise((resolve) => {
    server.close(resolve);
    server.closeAllConnections();
  });
  return { asked, own, address: `http://127.0.0.1:${own}${PAGE}`, stop };
}

const STORED = 'so it starts without a connection';
const LOST = 'The browser had removed the files of the application, but not your jobs.';
const SOLID = given({ mode: 'parametric', format: 'stl' });
const EXACT = { mode: 'parametric', format: 'step' };
const STEP = given(EXACT);

/** Runs `work` on a page of a fresh profile and a server of its own. */
async function apart(browser, refused, work, before, folder, memory) {
  const served = await serve(refused, 0, before, folder);
  const { context, close } = await profile(browser, memory);
  try {
    return await work({ served, context, page: await listening(context) });
  } finally {
    await close();
    await served.stop();
  }
}

/** Waits until the page says something. */
async function told(page, words) {
  try {
    await page.locator('#told li', { hasText: words }).waitFor({ timeout: 120_000 });
  } catch {
    throw new Error(`the page does not say "${words}", but: ${(await page.locator('#told li').allTextContents()).join(' ') || 'nothing'}`);
  }
}

/** Whether the page starts and makes a solid with no server there. */
async function startsAlone(page) {
  await page.reload();
  const { state } = await worked(page, SOLID, 60);
  if (state !== undefined) throw new Error(`without a server the job ends with: ${state}`);
}

/** The fixtures of what a browser alone does. */
function own(browser) {
  // The files that the exact kernel is loaded from.
  const kernel = Object.values(JSON.parse(readFileSync(join(FOLDER, PAGE, 'pins.json'), 'utf8'))).map(({ url }) => url.split('/').pop());
  const isKernel = (path) => kernel.includes(path.split('/').pop());
  const passed = { passed: true };
  return {
    'notice-first-visit-complete': () => apart(browser, undefined, async ({ served, page }) => {
      await page.goto(served.address);
      await told(page, STORED);
      return passed;
    }),
    'notice-licence-list-opened': () => apart(browser, undefined, async ({ served, page }) => {
      await page.goto(served.address);
      await page.getByRole('button', { name: 'Licences' }).click();
      const shown = page.locator('#notices details');
      await shown.first().waitFor();
      return licences(FOLDER, await shown.locator('summary').allTextContents(), (await shown.first().locator('pre').allTextContents()).join('\n'));
    }),
    // Every job is gone with the origin, so the application starts as on a first visit, and takes a job that was saved elsewhere.
    'notice-origin-cleared': () => apart(browser, undefined, async ({ served, page }) => {
      await page.goto(served.address);
      await told(page, STORED);
      const { state } = await worked(page, SOLID, 60);
      if (state !== undefined) return { passed: false, why: state };
      // Another document of the origin, since the application holds its storage while it runs.
      await page.goto(`${served.address}manifest.webmanifest`);
      await forget(page);
      await page.evaluate(async () => {
        const gone = (request) => new Promise((resolve, reject) => Object.assign(request, { onsuccess: resolve, onerror: () => reject(request.error), onblocked: () => reject(new Error('a database is still open')) }));
        for (const { name } of await indexedDB.databases()) await gone(indexedDB.deleteDatabase(name));
        const folder = await navigator.storage.getDirectory?.();
        if (folder) for await (const name of folder.keys()) await folder.removeEntry(name, { recursive: true });
      });
      await page.goto(served.address);
      await told(page, STORED);
      if (await page.locator('#told li', { hasText: LOST }).count() > 0) return { passed: false, why: 'the page says that the jobs are still there' };
      const shown = await page.locator('#status').textContent();
      if (shown !== '') return { passed: false, why: `the page shows: ${shown}` };
      if (!(await page.locator('#brought').isVisible())) return { passed: false, why: 'the page does not offer to open a saved job' };
      const again = await worked(page, SOLID, 60);
      return again.state === undefined ? passed : { passed: false, why: again.state };
    }),
    'offline-start': () => apart(browser, undefined, async ({ served, context, page }) => {
      await page.goto(served.address);
      await told(page, STORED);
      await served.stop();
      await startsAlone(page);
      // Only Chromium lets a client stop an idle service worker.
      if (browser.browserType().name() === 'chromium') {
        const client = await context.newCDPSession(page);
        await client.send('ServiceWorker.enable');
        await client.send('ServiceWorker.stopAllWorkers');
        await startsAlone(page);
      }
      await forget(page);
      await page.goto('about:blank');
      const again = await serve(undefined, served.own);
      try {
        await page.goto(again.address);
        await told(page, LOST);
        await told(page, STORED);
      } finally {
        await again.stop();
      }
      await startsAlone(page);
      return passed;
    }),
    // The exact kernel is stored at its first use, which needs the server once.
    'offline-use': () => apart(browser, undefined, async ({ served, context, page }) => {
      await page.goto(served.address);
      await told(page, STORED);
      const { state } = await worked(page, STEP, 60);
      if (state !== undefined) return { passed: false, why: state };
      const outside = [];
      context.on('request', (request) => { if (/^(http|ws)/.test(request.url()) && !request.url().startsWith(served.address.replace(PAGE, '/'))) outside.push(request.url()); });
      await served.stop();
      const result = await everyRoute(async (asked, side) => {
        await page.goto(served.address);
        return worked(page, asked, side);
      }, 'worker');
      if (!result.passed) return result;
      return outside.length === 0 ? passed : { passed: false, why: `the application asked for ${outside.join(', ')}` };
    }),
    'notice-caches-lost': () => apart(browser, undefined, async ({ served, page }) => {
      await page.goto(served.address);
      await told(page, STORED);
      await forget(page);
      await page.goto('about:blank');
      await page.goto(served.address);
      await told(page, LOST);
      await told(page, 'install the application for your computer or phone');
      return passed;
    }),
    'notice-persistence-refused': () => apart(browser, undefined, async ({ served, page }) => {
      await page.addInitScript(() => {
        StorageManager.prototype.persisted = async () => false;
        StorageManager.prototype.persist = async () => false;
      });
      await page.goto(served.address);
      const { state } = await worked(page, SOLID, 60);
      if (state !== undefined) return { passed: false, why: state };
      await told(page, 'The browser refuses to keep the data of the application for good');
      return passed;
    }),
    'kernel-not-loaded': () => apart(browser, undefined, async ({ served, page }) => {
      await page.goto(served.address);
      await told(page, STORED);
      const { state } = await worked(page, SOLID, 60);
      if (state !== undefined) return { passed: false, why: state };
      const early = served.asked.filter(isKernel);
      if (early.length > 0) return { passed: false, why: `a job without STEP fetched ${early}` };
      await page.goto(served.address);
      const exact = await worked(page, STEP, 60);
      if (exact.state !== undefined) return { passed: false, why: exact.state };
      const lacking = kernel.filter((name) => !served.asked.some((path) => path.endsWith(`/${name}`)));
      return lacking.length === 0 ? passed : { passed: false, why: `a STEP export did not fetch ${lacking}` };
    }),
    'step-without-isolation': () => apart(browser, undefined, async ({ served, page }) => {
      await page.goto(served.address);
      const [isolated, shared] = await page.evaluate(() => [window.crossOriginIsolated === true, typeof SharedArrayBuffer]);
      if (isolated || shared !== 'undefined') return { passed: false, why: `the page is isolated: ${isolated}, and SharedArrayBuffer is ${shared}` };
      return job((asked, side) => worked(page, asked, side), EXACT);
    }),
    'notice-exact-worker-unavailable': () => apart(browser, isKernel, async ({ served, page }) => {
      await page.goto(served.address);
      const { state = 'completed', said } = await worked(page, STEP, 60);
      const words = [state, ...said].join('\n');
      return words.includes('the STEP file is left out') ? passed : { passed: false, why: words };
    }),
  };
}

/** Takes the service worker and its cache away, as a browser does that needs the space, but leaves the jobs. */
async function forget(page) {
  await page.evaluate(async () => {
    for (const registration of await navigator.serviceWorker.getRegistrations()) await registration.unregister();
    for (const name of await caches.keys()) await caches.delete(name);
  });
}

async function main([engine, ...identifiers]) {
  // The report is the only thing on standard output.
  execFileSync('python3', [join(ROOT, 'scripts/build_dist.py'), 'pwa'], { cwd: ROOT, stdio: ['ignore', 2, 2] });
  // No page may wait while this runs.
  if (faulted(identifiers)) faults('pwa');
  const served = await serve();
  const browser = await playwright[engine].launch();
  try {
    await report(identifiers, bounded('desktop_browser', (asked, side) => made(browser, served.address, asked, side)), 'worker', () => ({ [engine]: [browser.version()] }), own(browser), Math.ceil(availableParallelism() / 2));
  } finally {
    await browser.close();
    await served.stop();
  }
}

main(process.argv.slice(2));
