// The suite `web` of T-007 in desktop browsers: the tests that need a page alone, and those that need the whole application.
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { chromium, firefox, test, webkit } from '@playwright/test';
import { TESTS, type Exact, hosted } from './brep-worker';
import { EXACT } from './build';
import { declare, loaded } from './desktop';

const ENGINES = { chromium, firefox, webkit };

async function onPage(name: string, engine: string): Promise<void> {
  // A browser without a profile on disk forgets what a worker has stored as soon as that worker ends.
  const profile = await mkdtemp(join(tmpdir(), 'photo-to-solid-'));
  const context = await ENGINES[engine as keyof typeof ENGINES].launchPersistentContext(profile);
  try {
    const page = await context.newPage();
    await TESTS[name]({ go: async (address) => { await page.goto(address); }, evaluate: (code) => page.evaluate(code) });
  } finally {
    await context.close();
    await rm(profile, { recursive: true, force: true });
  }
}

const module = loaded<Exact>(EXACT);
const names = JSON.parse(module.exact_test_names()) as string[];
declare(names, async (name, driver, engine) => {
  await hosted(module, name, driver);
  if (Object.hasOwn(TESTS, name)) await onPage(name, engine);
}, false, EXACT);

for (const name of Object.keys(TESTS).filter((name) => !names.includes(name))) {
  test(name, ({}, { project }) => onPage(name, project.name));
}
