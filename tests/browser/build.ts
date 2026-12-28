// Builds the WebAssembly module that the browser suites run, once for pages and once for Node, where the harness runs.
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';

export const ROOT = join(__dirname, '../..');
export const BUILT = join(ROOT, 'target/web-test-host');

/** The compute module's release form, which a test measures. Playwright's workers build it at the same time, so each has a folder of its own, and none reads a file that another is writing. */
export const RELEASE = join(ROOT, 'target/compute-web', process.env.TEST_PARALLEL_INDEX ?? 'alone');
// The instructions of the build that engines with vectors load.
const SIMD = '-Ctarget-feature=+simd128';

const run = (program: string, parameters: string[], environment: NodeJS.ProcessEnv = {}): string =>
  execFileSync(program, parameters, { cwd: ROOT, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'], maxBuffer: 1 << 28, env: { ...process.env, ...environment } });

/** Builds one module, and writes its glue for each kind of host. */
function module(name: string, profile: string, kinds: Record<string, string>, flags?: string): void {
  // Each set of flags has a folder of its own, so that a change of flags does not build everything again.
  const place = flags === undefined ? [] : ['--target-dir', join(ROOT, 'target/simd')];
  const target = ['--target', 'wasm32-unknown-unknown', '--package', name, ...place];
  const environment = flags === undefined ? {} : { RUSTFLAGS: flags };
  const file = `${name.replaceAll('-', '_')}.wasm`;
  const messages = run('cargo', ['build', '--profile', profile, '--locked', '--message-format', 'json', ...target], environment);
  const made = messages.split('\n').filter((line) => line.includes(file)).flatMap((line) => JSON.parse(line).filenames as string[]);
  const found = made.find((path) => path.endsWith('.wasm'));
  if (found === undefined) throw new Error(`cargo built no ${name}`);
  for (const [kind, folder] of Object.entries(kinds)) run('wasm-bindgen', ['--target', kind, '--out-dir', folder, found]);
}

/** Builds the compute module as it ships, with vectors. */
export function release(): void {
  module('compute-web', 'release', { web: RELEASE }, SIMD);
}

/** Builds the test application, with vectors too if a suite of kernels runs. */
export default function build(): void {
  const kernels = process.argv.some((argument) => argument.includes('compute-backend'));
  module('web-test-host', 'browser-test', { web: join(BUILT, 'web'), nodejs: join(BUILT, 'nodejs') });
  if (kernels) module('web-test-host', 'browser-test', { web: join(BUILT, 'simd') }, SIMD);
  writeFileSync(join(BUILT, 'web', 'variants.json'), JSON.stringify(kernels ? ['simd'] : []));
}
