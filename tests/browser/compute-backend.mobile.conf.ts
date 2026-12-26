// The suite `webmobile` of T-003, on the hosts and with the runner of the suite of T-004.
import { join } from 'node:path';
import { config as shared } from './stage-runtime.mobile.conf';

export const config = { ...shared, specs: [join(__dirname, 'compute-backend.mobile.ts')] };
