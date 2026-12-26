// The suite `web` of T-006 in desktop browsers.
import { test } from '@playwright/test';
import { NAME, kernelsLoad, serve } from './solid-kernels';

test(NAME, async ({ page }) => {
  const { address, server } = await serve();
  try {
    await page.goto(`${address}/index.html`);
    await kernelsLoad((code) => page.evaluate(code));
  } finally {
    server.closeAllConnections();
    server.close();
  }
});
