// Writes one line for each test in the form that scripts/verify_task.py reads: `test <suite>::<name> [<browser>] ... ok`. WebdriverIO puts a prefix before what a runner prints, so the lines go to the reporter's log file, which the configuration prints at the end.
import WDIOReporter, { type RunnerStats, type SuiteStats, type TestStats } from '@wdio/reporter';

const OUTCOMES: Record<string, string> = { passed: 'ok', failed: 'FAILED', skipped: 'ignored', pending: 'ignored' };

export default class Lines extends WDIOReporter {
  private host = 'unknown';

  override onRunnerStart(runner: RunnerStats): void {
    this.host = String((runner.config as { host?: string }).host ?? 'unknown');
  }

  private report(test: TestStats): void {
    this.write(`test ${test.title} [${this.host}] ... ${OUTCOMES[test.state] ?? 'FAILED'}\n`);
    for (const error of test.errors ?? []) this.write(`${error.message}\n`);
  }

  override onTestPass(test: TestStats): void { this.report(test); }
  override onTestFail(test: TestStats): void { this.report(test); }
  override onTestSkip(test: TestStats): void { this.report(test); }

  // A hook that fails, such as the start of the browser, must not look like an empty suite.
  override onSuiteEnd(suite: SuiteStats): void {
    for (const hook of suite.hooks) if (hook.error) this.write(`${hook.title}: ${hook.error.message}\n`);
  }
}
