// The parity driver of the browser targets: `node tests/parity/browser.cjs ENGINE FIXTURE...` drives the web application through its page and prints what `scripts/parity.py` reads.
// A fixture that has no script here has failed, with that as its reason.
const { execFileSync } = require('node:child_process');
const { readFileSync } = require('node:fs');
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
  'mode-organic': { mode: 'organic', format: '3mf' },
  'capability-organic-reconstruction': { mode: 'organic', format: '3mf' },
  // One photograph is enough for the route of single images, and too few for a relief, which says so.
  'capability-manual-route-override': { mode: 'organic', format: '3mf', route: 'single-image', refused: ['relief', 'route needs at least'] },
  'format-step': { mode: 'parametric', format: 'step' },
  'capability-exact-boundary-representation-export': { mode: 'parametric', format: 'step' },
  'capability-explicit-scale-calibration': { mode: 'parametric', format: 'stl', scaled: true },
  'signal-printed-scale-target': { mode: 'parametric', format: 'stl', scaled: true },
  'printed-target-marker': { mode: 'parametric', format: 'stl', scaled: true },
};
// How the content of each format begins or is laid out, so that a file of another kind is no pass.
const HOLDS = {
  '3mf': (file) => file.subarray(0, 4).toString('latin1') === 'PK\u0003\u0004',
  stl: (file) => file.length > 84 && file.length === 84 + 50 * file.readUInt32LE(80),
  step: (file) => file.subarray(0, 13).toString('latin1') === 'ISO-10303-21;' && file.includes('MANIFOLD_SOLID_BREP'),
};

/** The width and height of a binary STL file's solid in millimetres. */
function sides(file) {
  const low = [Infinity, Infinity];
  const high = [-Infinity, -Infinity];
  for (let corner = 0; corner < file.readUInt32LE(80) * 3; corner += 1) {
    const at = 84 + 50 * Math.floor(corner / 3) + 12 + 12 * (corner % 3);
    for (const axis of [0, 1]) {
      const value = file.readFloatLE(at + 4 * axis);
      low[axis] = Math.min(low[axis], value);
      high[axis] = Math.max(high[axis], value);
    }
  }
  return high.map((value, axis) => value - low[axis]);
}

/** Makes the file of a job through the page, and gives it, or the state that the page shows instead. */
async function made(browser, address, { mode, format, route = '' }, side) {
  const context = await browser.newContext();
  try {
    const page = await context.newPage();
    await page.goto(address);
    await page.getByLabel('Photographs').setInputFiles(PHOTOGRAPH);
    await page.getByLabel('Side of the printed marker in millimetres').fill(String(side));
    await page.getByRole('checkbox').check();
    await page.getByLabel('Make').selectOption(mode);
    await page.getByLabel('Route').selectOption(route);
    await page.getByLabel('Format').selectOption(format);
    await page.getByLabel('Depth in millimetres').fill('5');
    await page.getByRole('button', { name: 'Make' }).click();
    await page.waitForFunction(() => !['', 'Working.'].includes(document.getElementById('status').textContent), null, { timeout: 600_000 });
    const state = await page.locator('#status').textContent();
    if (state !== 'completed') return { state };
    const saved = page.waitForEvent('download');
    await page.getByRole('button', { name: 'Save the file' }).click();
    const file = await saved;
    return { name: file.suggestedFilename(), file: readFileSync(await file.path()) };
  } finally {
    await context.close();
  }
}

async function job(browser, address, asked) {
  const small = await made(browser, address, asked, 60);
  if (small.state !== undefined) return { passed: false, why: small.state };
  if (small.name !== `solid.${asked.format}` || !HOLDS[asked.format](small.file)) return { passed: false, why: `${small.name} is misnamed or no ${asked.format} file` };
  if (asked.refused) {
    const [route, words] = asked.refused;
    const other = await made(browser, address, { ...asked, route }, 60);
    if (other.state === undefined || !other.state.includes(words)) return { passed: false, why: `the route ${route} gave ${other.state ?? 'a file'}` };
  }
  if (!asked.scaled) return { passed: true };
  // The same photograph of a marker said to be twice as large shows a part twice as large.
  const large = await made(browser, address, asked, 120);
  if (large.state !== undefined) return { passed: false, why: large.state };
  const [before, after] = [sides(small.file), sides(large.file)];
  const right = before.every((side, axis) => side > 0 && Math.abs(after[axis] / side - 2) < 0.01);
  return right ? { passed: true } : { passed: false, why: `the sides are ${before} mm, and ${after} mm with a marker of twice the size` };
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
