// Pages of the harness as frames of one page. A mobile browser suspends every tab but the one in front, and WebDriver runs one command at a time, so neither tabs nor scripts that wait can be used there.
import { ARRIVAL, type Tab } from './driver';

/** Runs the body of a function in the page that a browser shows, and returns its value. It must not wait. */
export type Run = <T>(body: string) => Promise<T>;

type Outcome<T> = { value: T } | { error: string } | null;

// The first look at a result comes at once, and later ones come less often, since each is a command to a device.
const FIRST_PAUSE = 5;
const LONGEST_PAUSE = 200;

export class Frames {
  private next = 0;

  constructor(private readonly run: Run, private readonly navigate: (address: string) => Promise<void>) {}

  async open(address: string, over: AbortSignal): Promise<Tab> {
    if (this.next === 0) await this.arrive(new URL('frames.html', address).href, over);
    if (over.aborted) throw new Error(`nobody waits for ${address} any more`);
    const frame = `frame-${this.next}`;
    this.next += 1;
    await this.run(`
      window.outcomes ??= {};
      const frame = document.createElement('iframe');
      frame.id = '${frame}';
      frame.src = ${JSON.stringify(address)};
      document.body.append(frame);`);
    return {
      evaluate: <T>(code: string) => this.evaluate<T>(frame, code),
      // The browser ends the workers of a frame that is removed, as it does with those of a tab that is closed.
      close: () => this.run(`document.getElementById('${frame}')?.remove();`),
    };
  }

  /** Opens the page of the frames. WebDriver's own command can return while Safari still shows the page before, and frames added to that one would go with it. It can also lose the command, so Safari is sent there again until `over` is aborted. */
  private async arrive(address: string, over: AbortSignal): Promise<void> {
    while (!over.aborted) {
      const asked = Date.now();
      await this.navigate(address);
      const started = Date.now();
      while (!over.aborted && Date.now() - started < ARRIVAL) {
        if (await this.run<boolean>(`return location.href === ${JSON.stringify(address)} && document.readyState === 'complete';`)) return;
        await new Promise((done) => setTimeout(done, LONGEST_PAUSE));
      }
      console.warn(`the browser did not show ${address} within ${ARRIVAL} ms of a command that took ${started - asked} ms`);
    }
    throw new Error(`the browser does not arrive at ${address}`);
  }

  /** Evaluates `code` in a frame, waits for the promise that it may give, and fails if the frame goes first. */
  private async evaluate<T>(frame: string, code: string): Promise<T> {
    const slot = `outcome-${this.next}`;
    this.next += 1;
    await this.run(`
      const frame = document.getElementById('${frame}');
      (async () => frame.contentWindow.eval(${JSON.stringify(code)}))().then(
        (value) => { window.outcomes['${slot}'] = { value }; },
        (error) => { window.outcomes['${slot}'] = { error: String(error?.message ?? error) }; },
      );`);
    for (let pause = FIRST_PAUSE; ; pause = Math.min(2 * pause, LONGEST_PAUSE)) {
      const outcome = await this.run<Outcome<T>>(`
        const outcome = window.outcomes['${slot}'];
        delete window.outcomes['${slot}'];
        if (outcome) return outcome;
        return document.getElementById('${frame}') ? null : { error: 'the frame is closed' };`);
      if (outcome !== null) {
        if ('error' in outcome) throw new Error(outcome.error);
        return outcome.value;
      }
      await new Promise((done) => setTimeout(done, pause));
    }
  }
}
