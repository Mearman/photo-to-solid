// The suite `webmobile` of T-006: the tests of solid-kernels.spec.ts in the browser of a mobile host.
import { buildKernels } from './build';
import { configure } from './mobile.conf';

export const config = configure('solid-kernels.mobile.ts', buildKernels);
