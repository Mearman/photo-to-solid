// The tests of the suite `webmobile` of T-008. registry-fetch.mobile.conf.ts starts them.
import { execFileSync } from 'node:child_process';
import { browser } from '@wdio/globals';
import { NAMES, check, serve } from './registry-fetch';

describe('registry-fetch', () => {
  for (const name of NAMES) {
    it(`web::${name}`, async () => {
      // The page of an earlier test goes first. After a test, a session that it broke would put an error of its own in the place of the test's.
      await browser.url('about:blank');
      const served = await serve();
      try {
        // A simulator shares the network of this machine, and an emulator needs a way back to it.
        if (browser.isAndroid) for (const port of served.ports) execFileSync('adb', ['reverse', `tcp:${port}`, `tcp:${port}`]);
        await browser.url(`${served.address}/index.html`);
        await check(name, served, (code) => browser.execute(`return ${code}`));
      } finally {
        served.close();
      }
    });
  }
});
