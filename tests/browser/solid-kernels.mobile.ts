// The tests of the suite `webmobile` of T-006. solid-kernels.mobile.conf.ts starts them.
import { execFileSync } from 'node:child_process';
import { browser } from '@wdio/globals';
import { NAME, kernelsLoad, serve } from './solid-kernels';

describe('solid-kernels', () => {
  it(NAME, async () => {
    // The page of an earlier test goes first. After a test, a session that it broke would put an error of its own in the place of the test's.
    await browser.url('about:blank');
    const { address, server } = await serve();
    try {
      const { port } = new URL(address);
      // A simulator shares the network of this machine, and an emulator needs a way back to it.
      if (browser.isAndroid) execFileSync('adb', ['reverse', `tcp:${port}`, `tcp:${port}`]);
      await browser.url(`${address}/index.html`);
      await kernelsLoad((code) => browser.execute(`return ${code}`));
    } finally {
      server.closeAllConnections();
      server.close();
    }
  });
});
