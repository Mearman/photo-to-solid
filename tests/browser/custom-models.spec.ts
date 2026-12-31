// The suite `runtime` of T-009 in desktop browsers.
import { chromium, firefox, test, webkit } from '@playwright/test';
import { requiresAdapter } from './conventions';
import { launch } from './engines';
import { NAMES, passes, serve } from './custom-models';

const ENGINES = { chromium, firefox, webkit };

// One case runs every network of every checkpoint, which on a software adapter can take longer than the limit of playwright.config.ts. `passes` ends a case that stops.
test.setTimeout(3_600_000);

for (const name of NAMES) {
  test(`runtime::${name}`, async ({}, information) => {
    const engine = information.project.name as keyof typeof ENGINES;
    const { address, server } = await serve();
    const browser = await ENGINES[engine].launch(launch(engine));
    try {
      const page = await browser.newPage();
      await page.goto(`${address}/index.html`);
      await passes(name, requiresAdapter(engine), 'Larger', (code) => page.evaluate(code));
    } finally {
      await browser.close();
      server.closeAllConnections();
      server.close();
    }
  });
}
