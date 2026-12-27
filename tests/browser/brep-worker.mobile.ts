// The tests of the suite `webmobile` of T-007. brep-worker.mobile.conf.ts starts them.
import { execFileSync } from 'node:child_process';
import { browser } from '@wdio/globals';
import { TESTS } from './brep-worker';

describe('brep-worker', () => {
  for (const [name, check] of Object.entries(TESTS)) {
    it(name, async () => {
      await check({
        go: async (address) => {
          const { port } = new URL(address);
          // A simulator shares the network of this machine, and an emulator needs a way back to it.
          if (browser.isAndroid) execFileSync('adb', ['reverse', `tcp:${port}`, `tcp:${port}`]);
          await browser.url(address);
        },
        evaluate: (code) => browser.execute(`return ${code}`),
      });
    });
  }
});
