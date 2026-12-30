// The web application as a user meets it: built into a folder, served, and driven through its page alone.
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { extname, join } from 'node:path';
import { deflateSync, crc32 } from 'node:zlib';
import { expect, test } from '@playwright/test';
import { ROOT } from './build';

const FOLDER = join(ROOT, 'target/pwa');
const TYPES: Record<string, string> = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.css': 'text/css', '.json': 'application/json', '.webmanifest': 'application/manifest+json', '.png': 'image/png' };

let server: Server;
let address: string;

test.beforeAll(async () => {
  execFileSync('python3', [join(ROOT, 'scripts/build_pwa.py'), FOLDER], { cwd: ROOT, stdio: 'inherit' });
  server = createServer((request, response) => {
    const path = new URL(request.url ?? '/', 'http://localhost').pathname;
    try {
      const body = readFileSync(join(FOLDER, path === '/' ? 'index.html' : path));
      response.writeHead(200, { 'content-type': TYPES[extname(path) || '.html'] ?? 'application/octet-stream' }).end(body);
    } catch {
      response.writeHead(404).end();
    }
  });
  await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
  address = `http://127.0.0.1:${(server.address() as AddressInfo).port}/`;
});

test.afterAll(() => server.close());

/** A photograph of a dark square on a light ground, as a PNG. */
function photograph(width = 640, height = 480): Buffer {
  const chunk = (kind: string, data: Buffer) => {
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

test('a photograph becomes a printable file through the page', async ({ page }) => {
  await page.goto(address);
  await page.getByLabel('Photographs').setInputFiles({ name: 'square.png', mimeType: 'image/png', buffer: photograph() });
  await page.getByLabel('Depth in millimetres').fill('5');
  await page.getByRole('button', { name: 'Make' }).click();
  await expect(page.locator('#status')).toHaveText('completed', { timeout: 600_000 });
  const saved = page.waitForEvent('download');
  await page.getByRole('button', { name: 'Save the file' }).click();
  expect((await saved).suggestedFilename()).toBe('solid.3mf');
});
