// The tests of the suite `webmobile` of T-003: those of compute-backend.spec.ts, and those that only a mobile host runs. compute-backend.mobile.conf.ts starts them.
import type { Driver } from './driver';
import { declare, loaded } from './mobile';

const module = loaded<{ compute_test_names(): string; run_compute_test(name: string, driver: Driver): Promise<void> }>();
const names = JSON.parse(module.compute_test_names()) as Record<string, string[]>;
const all = Object.entries(names).flatMap(([prefix, own]) => own.map((name) => `${prefix}::${name}`));
declare('compute-backend', all, (name, driver) => module.run_compute_test(name.replace(/^\w+::/, ''), driver));
