// The tests of the suite `webmobile` of T-004. stage-runtime.mobile.conf.ts starts them.
import type { Driver } from './driver';
import { declare, loaded } from './mobile';

const module = loaded<{ test_names(): string; run_test(name: string, driver: Driver): Promise<void> }>();
declare('stage-runtime', JSON.parse(module.test_names()) as string[], (name, driver) => module.run_test(name, driver));
