// The suite `webmobile` of T-003, with the runner of the suite of T-004. Safari runs on an iPad here, whose page claims to be a desktop's and whose host has to count as mobile all the same (`A-126`). The suite of T-004 runs on an iPhone.
import { join } from 'node:path';
import { config as shared } from './stage-runtime.mobile.conf';

const IPAD = { 'appium:deviceName': 'iPad (A16)' };

export const config = {
  ...shared,
  specs: [join(__dirname, 'compute-backend.mobile.ts')],
  capabilities: shared.capabilities.map((one) => (one.platformName === 'iOS' ? { ...one, ...IPAD } : one)),
};
