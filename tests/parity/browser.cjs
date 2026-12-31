// The parity driver of the browser targets: `node tests/parity/browser.cjs ENGINE FIXTURE...` drives the web application through its page and prints what `scripts/parity.py` reads.
const { execFileSync } = require('node:child_process');
const { readFileSync } = require('node:fs');
const { createServer } = require('node:http');
const { extname, join } = require('node:path');
const playwright = require('@playwright/test');
const { ENDS, PHOTOGRAPH, ROOT, report } = require('./jobs.cjs');

// The bundle that ships, and the place of the web application in it.
const FOLDER = join(ROOT, 'dist/pwa');
const PAGE = '/photo-to-solid/web/';
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.css': 'text/css', '.json': 'application/json', '.webmanifest': 'application/manifest+json', '.png': 'image/png' };

/** Makes the file of a job through the page, and gives it, or the state that the page shows instead. */
async function made(browser, address, { mode, format, route = '', unscaled = false, depth = 5, limits = {}, marks = [], regions = [], measured }, side) {
  const context = await browser.newContext();
  try {
    const page = await context.newPage();
    await page.goto(address);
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
    await page.getByRole('checkbox').check();
    await page.getByLabel('Make').selectOption(mode);
    await page.getByLabel('Route').selectOption(route);
    await page.getByLabel('Format').selectOption(format);
    if (depth !== null) await page.getByLabel('Depth in millimetres').fill(String(depth));
    await page.getByRole('button', { name: 'Make' }).click();
    const finished = () => page.waitForFunction(() => !['', 'Working.'].includes(document.getElementById('status').textContent), null, { timeout: 600_000 });
    await finished();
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
    if (state !== 'completed') return { state, said };
    const saved = page.waitForEvent('download');
    await page.getByRole('button', { name: 'Save the file' }).click();
    const file = await saved;
    return { name: file.suggestedFilename(), said, file: readFileSync(await file.path()) };
  } finally {
    await context.close();
  }
}

async function main([engine, ...identifiers]) {
  // The report is the only thing on standard output.
  execFileSync('python3', [join(ROOT, 'scripts/build_dist.py'), 'pwa'], { cwd: ROOT, stdio: ['ignore', 2, 2] });
  const server = createServer((request, response) => {
    const path = new URL(request.url ?? '/', 'http://localhost').pathname;
    try {
      const body = readFileSync(join(FOLDER, path.endsWith('/') ? `${path}index.html` : path));
      response.writeHead(200, { 'content-type': TYPES[extname(path)] ?? 'text/html' });
      response.end(body);
    } catch {
      response.writeHead(404).end();
    }
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const browser = await playwright[engine].launch();
  const address = `http://127.0.0.1:${server.address().port}${PAGE}`;
  try {
    await report(identifiers, (asked, side) => made(browser, address, asked, side), () => ({ [engine]: [browser.version()] }));
  } finally {
    await browser.close();
    server.close();
  }
}

main(process.argv.slice(2));
