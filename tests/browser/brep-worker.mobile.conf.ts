// The suite `webmobile` of T-007: the tests of brep-worker.spec.ts in the browser of a mobile host.
import { buildExact } from './build';
import { configure } from './mobile.conf';

export const config = configure('brep-worker.mobile.ts', buildExact);
