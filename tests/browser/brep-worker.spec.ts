// The suite `web` of T-007 in desktop browsers.
import { test } from '@playwright/test';
import { TESTS } from './brep-worker';

for (const [name, check] of Object.entries(TESTS)) {
  test(name, async ({ page, browserName }, { project }) => {
    if (project.name !== browserName) throw new Error(`the project ${project.name} runs in ${browserName}`);
    await check({ go: async (address) => { await page.goto(address); }, evaluate: (code) => page.evaluate(code) });
  });
}
