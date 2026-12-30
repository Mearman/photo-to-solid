// The tests of the suite `runtime` of T-009 in the browser of a mobile host. custom-models.mobile.conf.ts starts them.
import { execFileSync } from 'node:child_process';
import { browser } from '@wdio/globals';
import { NAMES, passes, serve } from './custom-models';

describe('custom-models', () => {
  for (const name of NAMES) {
    it(`runtime::${name}`, async () => {
      // The page of an earlier test goes first. After a test, a session that it broke would put an error of its own in the place of the test's.
      await browser.url('about:blank');
      const { address, server } = await serve();
      try {
        const { port } = new URL(address);
        // A simulator shares the network of this machine, and an emulator needs a way back to it.
        if (browser.isAndroid) execFileSync('adb', ['reverse', `tcp:${port}`, `tcp:${port}`]);
        await browser.url(`${address}/index.html`);
        // The conventions assure no mobile browser an adapter.
        await passes(name, false, 'Mobile', (code) => browser.execute(`return ${code}`));
      } finally {
        server.closeAllConnections();
        server.close();
      }
    });
  }
});
