// Runs the tests of a Node suite and prints one line for each in the form that scripts/verify_task.py reads: `test <suite>::<name> ... ok`. `node --test` passes on what a test file prints.
import test from 'node:test';

const only = process.env.PHOTO_TO_SOLID_ONLY;

/** Defines a test by its full name. Under a fault the verifier names the only one that runs. */
export function check(name, run) {
  if (only && only !== name) return;
  test(name, async () => {
    try {
      await run();
      console.log(`test ${name} ... ok`);
    } catch (error) {
      console.log(`test ${name} ... FAILED\n${error?.stack ?? error}`);
      throw error;
    }
  });
}
