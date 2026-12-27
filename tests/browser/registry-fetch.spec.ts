// The suite `web` of T-008 in desktop browsers.
import { test } from '@playwright/test';
import { NAMES, check, serve } from './registry-fetch';

for (const name of NAMES) {
  test(`web::${name}`, async ({ page }) => {
    test.setTimeout(300_000);
    const served = await serve();
    try {
      await page.goto(`${served.address}/index.html`);
      await check(name, served, (code) => page.evaluate(code));
    } finally {
      served.close();
    }
  });
}
