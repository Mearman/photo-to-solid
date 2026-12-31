// The parity driver of the browser targets: `node tests/parity/browser.cjs ENGINE FIXTURE...` drives the web application through its page and prints what `scripts/parity.py` reads.
const { execFileSync } = require('node:child_process');
const { readFileSync } = require('node:fs');
const { createServer } = require('node:http');
const { extname, join } = require('node:path');
const playwright = require('@playwright/test');
const { ENDS, PHOTOGRAPH, ROOT, job, licences, report } = require('./jobs.cjs');

// The bundle that ships, and the place of the web application in it.
const FOLDER = join(ROOT, 'dist/pwa');
const PAGE = '/photo-to-solid/web/';
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.css': 'text/css', '.json': 'application/json', '.webmanifest': 'application/manifest+json', '.png': 'image/png' };

/** Makes the file of a job in a fresh profile, and gives it, or the state that the page shows instead. */
async function made(browser, address, asked, side) {
  const context = await browser.newContext();
  try {
    const page = await context.newPage();
    await page.goto(address);
    return await worked(page, asked, side);
  } finally {
    await context.close();
  }
}

/** Makes the file of a job through the page that is open. */
async function worked(page, { mode, format, route = '', unscaled = false, depth = 5, limits = {}, marks = [], regions = [], measured, level = true, cancel = false, way }, side) {
  await page.getByLabel('Photographs', { exact: true }).setInputFiles(PHOTOGRAPH);
  if (!unscaled) await page.getByLabel('Side of the printed marker in millimetres').fill(String(side));
  for (const [x, y, foreground] of marks) {
    await page.getByRole('radio', { name: foreground ? 'the object' : 'the background' }).check();
    const photograph = page.locator('#views img');
    const { width, height } = await photograph.boundingBox();
    await photograph.click({ position: { x: x * width, y: y * height } });
  }
  if (regions.length > 0) await page.getByRole('radio', { name: 'the corners of a region' }).check();
  for (const [x, y] of regions) {
    const photograph = page.locator('#views img');
    const { width, height } = await photograph.boundingBox();
    await photograph.click({ position: { x: x * width, y: y * height } });
  }
  await page.getByText('Limits of your printer').click();
  for (const [id, limit] of Object.entries(limits)) await page.locator(`#${id}`).fill(String(limit));
  if (level) await page.getByRole('checkbox').check();
  await page.getByLabel('Make').selectOption(mode);
  await page.getByLabel('Route').selectOption(route);
  await page.getByLabel('Format').selectOption(format);
  if (depth !== null) await page.getByLabel('Depth in millimetres').fill(String(depth));
  await page.getByRole('button', { name: 'Make' }).click();
  const finished = () => page.waitForFunction(() => !['', 'Working.'].includes(document.getElementById('status').textContent), null, { timeout: 600_000 });
  if (cancel) await page.getByRole('button', { name: 'Cancel' }).click();
  await finished();
  let before;
  if (way) {
    before = await page.locator('#status').textContent();
    await page.getByRole('button', { name: way, exact: true }).click();
    await finished();
  }
  if (measured) {
    const picture = page.locator('#object img');
    await picture.waitFor();
    for (const [x, y] of await page.evaluate(ENDS)) {
      const { width, height } = await picture.boundingBox();
      await picture.click({ position: { x: x * width, y: y * height } });
    }
    await page.getByLabel('Its length in millimetres').fill(String(measured));
    await page.getByRole('button', { name: 'Set the scale' }).click();
    await finished();
  }
  const state = await page.locator('#status').textContent();
  const said = await page.locator('#said li').allTextContents();
  if (state !== 'completed') return { state, said, before };
  const saved = page.waitForEvent('download');
  await page.getByRole('button', { name: 'Save the file' }).click();
  const file = await saved;
  await page.waitForFunction(() => document.getElementById('status').textContent !== 'completed');
  said.push(await page.locator('#status').textContent());
  return { name: file.suggestedFilename(), said, before, file: readFileSync(await file.path()) };
}

/** Serves the shipped bundle without a header for isolation, keeps the path of each request, and refuses the paths that `refused` accepts. */
async function serve(refused = () => false, port = 0) {
  const asked = [];
  const server = createServer((request, response) => {
    const path = new URL(request.url ?? '/', 'http://localhost').pathname;
    asked.push(path);
    try {
      if (refused(path)) throw new Error('refused');
      const body = readFileSync(join(FOLDER, path.endsWith('/') ? `${path}index.html` : path));
      response.writeHead(200, { 'content-type': TYPES[extname(path)] ?? 'text/html' });
      response.end(body);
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
const SOLID = { mode: 'parametric', format: 'stl' };
const STEP = { mode: 'parametric', format: 'step' };

/** Runs `work` on a page of a fresh profile and a server of its own. */
async function apart(browser, refused, work) {
  const served = await serve(refused);
  const context = await browser.newContext();
  try {
    return await work({ served, context, page: await context.newPage() });
  } finally {
    await context.close();
    await served.stop();
  }
}

const told = (page, words) => page.locator('#told li', { hasText: words }).waitFor({ timeout: 120_000 });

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
      return job(() => worked(page, STEP, 60), STEP);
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
  const served = await serve();
  const browser = await playwright[engine].launch();
  try {
    await report(identifiers, (asked, side) => made(browser, served.address, asked, side), () => ({ [engine]: [browser.version()] }), own(browser));
  } finally {
    await browser.close();
    await served.stop();
  }
}

main(process.argv.slice(2));
