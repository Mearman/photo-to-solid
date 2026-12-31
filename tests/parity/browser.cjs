// The parity driver of the browser targets: `node tests/parity/browser.cjs ENGINE FIXTURE...` drives the web application through its page and prints what `scripts/parity.py` reads.
// A fixture that has no script here has failed, with that as its reason.
const { execFileSync } = require('node:child_process');
const { readFileSync, statSync } = require('node:fs');
const { createServer } = require('node:http');
const { extname, join } = require('node:path');
const playwright = require('@playwright/test');

const ROOT = join(__dirname, '../..');
// The bundle that ships, and the place of the web application in it.
const FOLDER = join(ROOT, 'dist/pwa');
const PAGE = '/photo-to-solid/web/';
// A photograph of a printed marker, which gives the job its scale.
const PHOTOGRAPH = join(ROOT, 'tests/fixtures/marker/marker.png');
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

async function job(browser, address, { mode, format }) {
  const context = await browser.newContext();
  try {
    const page = await context.newPage();
    await page.goto(address);
    await page.getByLabel('Photographs').setInputFiles(PHOTOGRAPH);
    await page.getByLabel('Side of the printed marker in millimetres').fill('60');
    await page.getByRole('checkbox').check();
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
  const results = {};
  try {
    for (const identifier of identifiers) {
      if (!(identifier in JOBS)) results[identifier] = { passed: false, why: 'the driver has no script for this fixture' };
      else results[identifier] = await job(browser, `http://127.0.0.1:${server.address().port}${PAGE}`, JOBS[identifier]).catch((error) => ({ passed: false, why: String(error) }));
    }
    process.stdout.write(`${JSON.stringify({ versions: { [engine]: [browser.version()] }, values: {}, results })}\n`);
  } finally {
    await browser.close();
    server.close();
  }
}

main(process.argv.slice(2));
