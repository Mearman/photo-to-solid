// The suite `webmobile` of T-011: the tests of measured-recon.spec.ts in the browser of a mobile host.
import { buildReconstruction } from './build';
import { configure } from './mobile.conf';

export const config = configure('measured-recon.mobile.ts', buildReconstruction);
