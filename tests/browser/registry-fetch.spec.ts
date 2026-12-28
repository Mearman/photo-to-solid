// The suite `web` of T-008 in desktop browsers.
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from '@playwright/test';
import { NAMES, check, serve } from './registry-fetch';

for (const name of NAMES) {
  test(`web::${name}`, async ({ playwright }, information) => {
    test.setTimeout(300_000);
    const served = await serve();
    // WebKit gives a page the storage of its origin only in a browser with a profile on the disk.
    const profile = await mkdtemp(join(tmpdir(), 'photo-to-solid-'));
    try {
      const engine = playwright[information.project.name as 'chromium' | 'firefox' | 'webkit'];
      const context = await engine.launchPersistentContext(profile);
      try {
        const page = await context.newPage();
        await page.goto(`${served.address}/index.html`);
        await check(name, served, (code) => page.evaluate(code));
      } finally {
        await context.close();
      }
    } finally {
      served.close();
      await rm(profile, { recursive: true, force: true });
    }
  });
}
