// The parity driver of the browser targets: `node tests/parity/browser.cjs ENGINE FIXTURE...` drives the web application through its page and prints what `scripts/parity.py` reads.
// A fixture that has no script here has failed, with that as its reason.
const { execFileSync } = require('node:child_process');
const { readFileSync, statSync } = require('node:fs');
const { createServer } = require('node:http');
const { extname, join } = require('node:path');
const { deflateSync, crc32 } = require('node:zlib');
const playwright = require('@playwright/test');

const ROOT = join(__dirname, '../..');
const FOLDER = join(ROOT, 'target/pwa');
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.css': 'text/css', '.json': 'application/json', '.webmanifest': 'application/manifest+json', '.png': 'image/png' };
// The job that each fixture asks of the page.
const JOBS = {
  'capability-image-ingestion': { mode: 'parametric', format: '3mf' },
  'capability-parametric-reconstruction': { mode: 'parametric', format: '3mf' },
  'capability-printable-solid-export': { mode: 'parametric', format: '3mf' },
  'mode-parametric': { mode: 'parametric', format: '3mf' },
  'format-3mf': { mode: 'parametric', format: '3mf' },
  'format-stl': { mode: 'parametric', format: 'stl' },
  'state-completed': { mode: 'parametric', format: '3mf' },
};

/** A photograph of a dark square on a light ground, as a PNG. */
function photograph(width = 640, height = 480) {
  const chunk = (kind, data) => {
    const framed = Buffer.concat([Buffer.from(kind), data]);
    const length = Buffer.alloc(4);
    length.writeUInt32BE(data.length);
    const check = Buffer.alloc(4);
    check.writeUInt32BE(crc32(framed));
    return Buffer.concat([length, framed, check]);
  };
  const rows = Buffer.alloc((width + 1) * height, 220);
  for (let row = 0; row < height; row += 1) {
    rows[row * (width + 1)] = 0;
    if (row >= 90 && row < 390) rows.fill(40, row * (width + 1) + 171, row * (width + 1) + 471);
  }
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header.set([8, 0, 0, 0, 0], 8);
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', header), chunk('IDAT', deflateSync(rows)), chunk('IEND', Buffer.alloc(0))]);
}

async function job(browser, address, { mode, format }) {
  const context = await browser.newContext();
  try {
    const page = await context.newPage();
    await page.goto(address);
    await page.getByLabel('Photographs').setInputFiles({ name: 'square.png', mimeType: 'image/png', buffer: photograph() });
    await page.getByLabel('Make').selectOption(mode);
    await page.getByLabel('Format').selectOption(format);
    await page.getByLabel('Depth in millimetres').fill('5');
    await page.getByRole('button', { name: 'Make' }).click();
    await page.waitForFunction(() => !['', 'Working.'].includes(document.getElementById('status').textContent), null, { timeout: 600_000 });
    const state = await page.locator('#status').textContent();
    if (state !== 'completed') return { passed: false, why: state };
    const saved = page.waitForEvent('download');
    await page.getByRole('button', { name: 'Save the file' }).click();
    const file = await saved;
    if (file.suggestedFilename() !== `solid.${format}` || statSync(await file.path()).size === 0) return { passed: false, why: 'the saved file is empty or misnamed' };
    return { passed: true };
  } finally {
    await context.close();
  }
}

async function main([engine, ...identifiers]) {
  // The report is the only thing on standard output.
  execFileSync('python3', [join(ROOT, 'scripts/build_pwa.py'), FOLDER], { cwd: ROOT, stdio: ['ignore', 2, 2] });
  const server = createServer((request, response) => {
    const path = new URL(request.url ?? '/', 'http://localhost').pathname;
    try {
      const body = readFileSync(join(FOLDER, path === '/' ? 'index.html' : path));
      response.writeHead(200, { 'content-type': TYPES[extname(path)] ?? 'text/html' });
      response.end(body);
    } catch {
      response.writeHead(404).end();
    }
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const browser = await playwright[engine].launch();
  const results = {};
  try {
    for (const identifier of identifiers) {
      if (!(identifier in JOBS)) results[identifier] = { passed: false, why: 'the driver has no script for this fixture' };
      else results[identifier] = await job(browser, `http://127.0.0.1:${server.address().port}/`, JOBS[identifier]).catch((error) => ({ passed: false, why: String(error) }));
    }
    process.stdout.write(`${JSON.stringify({ versions: { [engine]: [browser.version()] }, values: {}, results })}\n`);
  } finally {
    await browser.close();
    server.close();
  }
}

main(process.argv.slice(2));
