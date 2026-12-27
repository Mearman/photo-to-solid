// The suite `web` of T-007 in desktop browsers.
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { chromium, firefox, test, webkit } from '@playwright/test';
import { TESTS } from './brep-worker';

const ENGINES = { chromium, firefox, webkit };

for (const [name, check] of Object.entries(TESTS)) {
  test(name, async ({}, { project }) => {
    // A browser without a profile on disk forgets what a worker has stored as soon as that worker ends.
    const profile = await mkdtemp(join(tmpdir(), 'photo-to-solid-'));
    const context = await ENGINES[project.name as keyof typeof ENGINES].launchPersistentContext(profile);
    try {
      const page = await context.newPage();
      await check({ go: async (address) => { await page.goto(address); }, evaluate: (code) => page.evaluate(code) });
    } finally {
      await context.close();
      await rm(profile, { recursive: true, force: true });
    }
  });
}
