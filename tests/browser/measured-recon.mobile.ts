// The tests of the suite `webmobile` of T-011. measured-recon.mobile.conf.ts starts them.
import { execFileSync } from 'node:child_process';
import { browser } from '@wdio/globals';
import { NAMES, passes, serve } from './measured-recon';

describe('measured-recon', () => {
  for (const name of NAMES) {
    it(`web::${name}`, async () => {
      const { address, server } = await serve();
      try {
        const { port } = new URL(address);
        // A simulator shares the network of this machine, and an emulator needs a way back to it.
        if (browser.isAndroid) execFileSync('adb', ['reverse', `tcp:${port}`, `tcp:${port}`]);
        await browser.url(`${address}/index.html`);
        // The conventions assure no mobile browser an adapter.
        await passes(name, false, (code) => browser.execute(`return ${code}`));
      } finally {
        server.closeAllConnections();
        server.close();
        await browser.url('about:blank');
      }
    });
  }
});
