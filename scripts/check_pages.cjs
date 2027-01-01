'use strict';
// `node scripts/check_pages.cjs URL` loads the application at URL and fails unless it renders and its service worker registers and stores every file of the application.
const { chromium } = require('@playwright/test');

// What the page says once its service worker has stored every file.
const STORED = 'so it starts without a connection';
// A deployment reaches every edge of the network a while after it is reported.
const ATTEMPTS = 10;
const BETWEEN = 30_000;

async function loaded(browser, address) {
  const page = await browser.newPage();
  const errors = [];
  page.on('pageerror', (error) => errors.push(String(error)));
  try {
    const response = await page.goto(address);
    if (!response.ok()) throw new Error(`${address} answers ${response.status()}`);
    await page.locator('#job').waitFor({ state: 'visible' });
    await page.getByText(STORED).waitFor({ timeout: 300_000 });
    const scope = await page.evaluate(async () => (await navigator.serviceWorker.ready).scope);
    if (!scope.startsWith(address)) throw new Error(`the service worker serves ${scope}, which is outside ${address}`);
    if (errors.length > 0) throw new Error(errors.join('\n'));
    console.log(`The application at ${page.url()} renders, and its service worker serves ${scope}.`);
  } finally {
    await page.close();
  }
}

async function main(address) {
  const browser = await chromium.launch();
  try {
    for (let attempt = 1; ; attempt += 1) {
      try {
        return await loaded(browser, address);
      } catch (error) {
        if (attempt === ATTEMPTS) throw error;
        console.log(`attempt ${attempt}: ${error.message}`);
        await new Promise((resolve) => setTimeout(resolve, BETWEEN));
      }
    }
  } finally {
    await browser.close();
  }
}

main(process.argv[2]).catch((error) => {
  console.error(error);
  process.exit(1);
});
