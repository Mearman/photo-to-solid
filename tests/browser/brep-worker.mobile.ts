// The tests of the suite `webmobile` of T-007. brep-worker.mobile.conf.ts starts them.
import { execFileSync } from 'node:child_process';
import { browser } from '@wdio/globals';
import { TESTS, type Exact, hosted } from './brep-worker';
import { EXACT } from './build';
import { declare, loaded } from './mobile';

const onPage = (name: string) => TESTS[name]({
  go: async (address) => {
    const { port } = new URL(address);
    // A simulator shares the network of this machine, and an emulator needs a way back to it.
    if (browser.isAndroid) execFileSync('adb', ['reverse', `tcp:${port}`, `tcp:${port}`]);
    await browser.url(address);
  },
  evaluate: (code) => browser.execute(`return ${code}`),
});

const module = loaded<Exact>(EXACT);
const names = JSON.parse(module.exact_test_names()) as string[];
declare('brep-worker', names, async (name, driver) => {
  await hosted(module, name, driver);
  if (Object.hasOwn(TESTS, name)) await onPage(name);
}, EXACT);

describe('brep-worker', () => {
  for (const name of Object.keys(TESTS).filter((name) => !names.includes(name))) it(name, () => onPage(name));
});
