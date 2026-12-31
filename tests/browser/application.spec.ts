// The web application as a user meets it: the shipped bundle, served as it is, and driven through its page alone.
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { extname, join } from 'node:path';
import { expect, test } from '@playwright/test';
import { ROOT } from './build';

const FOLDER = join(ROOT, 'dist/pwa');
const PAGE = 'photo-to-solid/web/';
// A photograph of a printed marker, which gives the job its scale.
const PHOTOGRAPH = join(ROOT, 'tests/fixtures/marker/marker.png');
const TYPES: Record<string, string> = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.css': 'text/css', '.json': 'application/json', '.webmanifest': 'application/manifest+json', '.png': 'image/png' };

let server: Server;
let address: string;

test.beforeAll(async () => {
  execFileSync('python3', [join(ROOT, 'scripts/build_dist.py'), 'pwa'], { cwd: ROOT, stdio: 'inherit' });
  server = createServer((request, response) => {
    const path = new URL(request.url ?? '/', 'http://localhost').pathname;
    try {
      const body = readFileSync(join(FOLDER, path.endsWith('/') ? `${path}index.html` : path));
      response.writeHead(200, { 'content-type': TYPES[extname(path) || '.html'] ?? 'application/octet-stream' }).end(body);
    } catch {
      response.writeHead(404).end();
    }
  });
  await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
  address = `http://127.0.0.1:${(server.address() as AddressInfo).port}/`;
});

test.afterAll(() => server.close());

test('a photograph becomes a printable file through the page', async ({ page }) => {
  page.on('console', (message) => console.log(message.text()));
  page.on('pageerror', (error) => console.log(String(error)));
  await page.goto(address + PAGE);
  await page.getByLabel('Photographs', { exact: true }).setInputFiles(PHOTOGRAPH);
  await page.getByLabel('Side of the printed marker in millimetres').fill('60');
  await page.getByRole('checkbox').check();
  await page.getByLabel('Depth in millimetres').fill('5');
  await page.getByRole('button', { name: 'Make' }).click();
  await expect(page.locator('#status')).toHaveText('completed', { timeout: 600_000 });
  const saved = page.waitForEvent('download');
  await page.getByRole('button', { name: 'Save the file' }).click();
  expect((await saved).suggestedFilename()).toBe('solid.3mf');
});
