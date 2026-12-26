// The suite `web` of T-003, in desktop browsers.
import { declare, loaded } from './desktop';
import type { Driver } from './driver';

const module = loaded<{ compute_test_names(): string; run_compute_test(name: string, driver: Driver): Promise<void> }>();
const { web } = JSON.parse(module.compute_test_names()) as { web: string[] };
declare(web.map((name) => `web::${name}`), (name, driver) => module.run_compute_test(name.slice('web::'.length), driver), true);
