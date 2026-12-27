// The browser suites of PLAN.md. Playwright reads this file only from the folder in which it is started.
import { defineConfig } from '@playwright/test';

export default defineConfig({
  testDir: 'tests/browser',
  globalSetup: './tests/browser/build.ts',
  outputDir: 'target/playwright',
  reporter: [['./scripts/reporters/playwright.ts']],
  projects: (['chromium', 'firefox', 'webkit'] as const).map((name) => ({
    name,
    metadata: { browser: name },
    // The browser of the `page` that a test asks for, which is Chromium otherwise.
    use: { browserName: name },
  })),
  fullyParallel: true,
  forbidOnly: true,
  retries: 0,
  // One suite's command serves clean runs and runs under a fault, for which the verifier names the only test that matters.
  grep: process.env.PHOTO_TO_SOLID_ONLY ? new RegExp(`${process.env.PHOTO_TO_SOLID_ONLY}$`) : undefined,
  // One browser and its stage workers keep two of a hosted runner's four processors busy, and WebKit then stops answering when there are more.
  workers: process.env.CI ? 2 : 3,
  // The harness bounds each step of a test itself, so this only ends a test that never stops taking steps. A test that kills the application at every write step starts it many times over.
  timeout: 1_800_000,
});
