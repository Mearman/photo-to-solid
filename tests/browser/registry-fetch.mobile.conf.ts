// The suite `webmobile` of T-008: the tests of registry-fetch.spec.ts in the browser of a mobile host.
import { buildDownloads } from './build';
import { configure } from './mobile.conf';

export const config = configure('registry-fetch.mobile.ts', buildDownloads);
