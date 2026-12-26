// The suite `web` of T-004: the `host::` tests of the kit and the `web::` tests, in desktop browsers.
import { declare, loaded } from './desktop';
import type { Driver } from './driver';

// The list of tests comes from the module itself, so no test can be missing here.
const module = loaded<{ test_names(): string; run_test(name: string, driver: Driver): Promise<void> }>();
declare(JSON.parse(module.test_names()) as string[], (name, driver) => module.run_test(name, driver));
