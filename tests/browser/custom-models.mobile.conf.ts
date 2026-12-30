// The suite `runtime` of T-009: the tests of custom-models.spec.ts in the browser of a mobile host.
import { buildCustom } from './build';
import { configure } from './mobile.conf';

export const config = configure('custom-models.mobile.ts', buildCustom);
