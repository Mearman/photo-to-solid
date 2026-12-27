// Prints one line for each test in the form that scripts/verify_task.py reads: `test <suite>::<name> [<browser>] ... ok`.
import type { FullResult, Reporter, TestCase, TestResult } from '@playwright/test/reporter';

const OUTCOMES = { passed: 'ok', failed: 'FAILED', timedOut: 'FAILED', interrupted: 'FAILED', skipped: 'ignored' };

export default class Lines implements Reporter {
  onTestEnd(test: TestCase, result: TestResult): void {
    const browser = test.parent.project()?.name ?? 'unknown';
    console.log(`test ${test.title} [${browser}] ... ${OUTCOMES[result.status]}`);
    for (const error of result.errors) console.log(error.message ?? error.value ?? 'no message');
  }

  // What a test measured, which scripts/verify_task.py keeps in the report.
  onStdOut(chunk: string | Buffer): void {
    process.stdout.write(chunk);
  }

  onStdErr(chunk: string | Buffer): void {
    process.stderr.write(chunk);
  }

  // An error outside every test, such as a build that fails, must not look like an empty suite.
  onError(error: { message?: string }): void {
    console.log(error.message ?? 'an error without a message');
  }

  onEnd(result: FullResult): void {
    console.log(`test result: ${result.status}`);
  }

  printsToStdio(): boolean {
    return true;
  }
}
