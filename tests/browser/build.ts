// Builds the WebAssembly modules that the browser suites run, for pages and, where the harness needs it, for Node.
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

export const ROOT = join(__dirname, '../..');
export const BUILT = join(ROOT, 'target/web-test-host');

/** The compute module's release form, which a test measures. Playwright's workers build it at the same time, so each has a folder of its own, and none reads a file that another is writing. */
export const RELEASE = join(ROOT, 'target/compute-web', process.env.TEST_PARALLEL_INDEX ?? 'alone');
// The instructions of the build that engines with vectors load.
const SIMD = '-Ctarget-feature=+simd128';

const run = (program: string, parameters: string[], environment: NodeJS.ProcessEnv = {}, folder = ROOT): string =>
  execFileSync(program, parameters, { cwd: folder, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'], maxBuffer: 1 << 28, env: { ...process.env, ...environment } });

/** Builds one module, and writes its glue for each kind of host. */
function module(name: string, profile: string, kinds: Record<string, string>, flags?: string, as = name.replaceAll('-', '_')): void {
  // Each set of flags has a folder of its own, so that a change of flags does not build everything again.
  const place = flags === undefined ? [] : ['--target-dir', join(ROOT, 'target/simd')];
  const target = ['--target', 'wasm32-unknown-unknown', '--package', name, ...place];
  const environment = flags === undefined ? {} : { RUSTFLAGS: flags };
  const file = `${name.replaceAll('-', '_')}.wasm`;
  const messages = run('cargo', ['build', '--profile', profile, '--locked', '--message-format', 'json', ...target], environment);
  const made = messages.split('\n').filter((line) => line.includes(file)).flatMap((line) => JSON.parse(line).filenames as string[]);
  const found = made.find((path) => path.endsWith('.wasm'));
  if (found === undefined) throw new Error(`cargo built no ${name}`);
  for (const [kind, folder] of Object.entries(kinds)) run('wasm-bindgen', ['--target', kind, '--out-dir', folder, '--out-name', as, found]);
}

/** Builds the compute module as it ships, with vectors. */
export function release(): void {
  module('compute-web', 'release', { web: RELEASE }, SIMD);
}

/** Builds the module of the solid kernels' tests and installs the packages that it loads. */
export function buildKernels(): void {
  for (const folder of ['crates/manifold-adapter', 'crates/clipper-adapter']) {
    run('npm', ['ci', '--ignore-scripts', '--no-audit', '--no-fund'], {}, join(ROOT, folder));
  }
  module('solid-test-host', 'browser-test', { web: join(ROOT, 'target/solid-test-host/web') });
}

/** The exact worker's bridge in one file, as the application ships it. */
export const BRIDGE = join(ROOT, 'target/brep-worker/bridge.js');

/** Builds the module of the exact kernel's tests and the worker's bridge, and installs the kernel. */
export function buildExact(): void {
  run('npm', ['ci', '--ignore-scripts', '--no-audit', '--no-fund'], {}, join(ROOT, 'packages/brep-worker'));
  const bundler = require.resolve('esbuild/bin/esbuild', { paths: [ROOT] });
  run(process.execPath, [bundler, 'packages/brep-worker/src/index.js', '--bundle', '--format=esm', '--target=es2022', '--log-level=warning', `--outfile=${BRIDGE}`]);
  // What a user might pick: a kernel that was built again with a marker, a loader that cannot start, and one whose kernel lacks an operation.
  const folder = join(ROOT, 'target/brep-worker');
  const loader = join(ROOT, 'packages/brep-worker/node_modules/replicad-opencascadejs/dist/replicad_single.js');
  const renamed = run(process.execPath, [bundler, loader, '--minify-identifiers', '--format=esm', '--bundle', '--platform=node', '--log-level=error']);
  const wrapped = (change: string) => renamed.replace(/export\s*\{\s*([\w$]+) as default\s*,?/, (_, start) => `const changed = async (given) => { const kernel = await ${start}(given); ${change} return kernel; };\nexport { changed as default, `);
  rebuildMarked(folder);
  writeFileSync(join(folder, 'lacking.js'), wrapped('delete kernel.STEPControl_Writer;'));
  writeFileSync(join(folder, 'broken.js'), 'export default () => { throw new Error("it is no kernel"); };\n');
  module('cad-test-host', 'browser-test', { web: join(ROOT, 'target/cad-test-host/web') });
  buildExactApplication();
}

/** The folder of a kernel that was built again as a user could, which holds the reason in `missing.txt` where that failed. */
export const MARKED = join(ROOT, 'target/brep-worker/marked');

/** Builds the kernel from its source with a marker. Only the test that picks it needs it, so a machine that cannot build it fails that test alone. */
function rebuildMarked(folder: string): void {
  rmSync(MARKED, { recursive: true, force: true });
  mkdirSync(MARKED, { recursive: true });
  const wanted = process.env.PHOTO_TO_SOLID_ONLY;
  if (wanted && !wanted.endsWith('swap_kernel_module')) return;
  try {
    run(join(ROOT, 'scripts/rebuild_exact_module.sh'), ['--marker', 'marked by the user', MARKED], {}, folder);
  } catch (error) {
    writeFileSync(join(MARKED, 'missing.txt'), `scripts/rebuild_exact_module.sh gives no kernel: ${error instanceof Error ? error.message : String(error)}`);
  }
}

/** The test application with the exact kernel in its export stage. */
export const EXACT = join(ROOT, 'target/exact-test-host');

/** Where the package of the kernel lies once it is installed. */
export const KERNEL = join(ROOT, 'packages/brep-worker/node_modules/replicad-opencascadejs');

/** What the manifest pins of the kernel's files. */
export function pinned(): { path: string; sha256: string; bytes: number }[] {
  const { entries } = JSON.parse(readFileSync(join(ROOT, 'manifests/deps.json'), 'utf8')) as { entries: { name: string; files?: { path: string; sha256: string; bytes: number }[] }[] };
  const files = entries.find((entry) => entry.name === 'replicad-opencascadejs')?.files;
  if (files === undefined) throw new Error('the manifest pins no file of the exact kernel');
  return files;
}

/** Builds that application under the names that its pages load, and puts what its export stage loads beside it. */
function buildExactApplication(): void {
  module('exact-test-host', 'browser-test', { web: join(EXACT, 'web'), nodejs: join(EXACT, 'nodejs') }, undefined, 'web_test_host');
  writeFileSync(join(EXACT, 'web/variants.json'), '[]');
  const folder = join(EXACT, 'exact');
  mkdirSync(join(folder, 'kernel'), { recursive: true });
  const manifold = 'crates/manifold-adapter';
  run('npm', ['ci', '--ignore-scripts', '--no-audit', '--no-fund'], {}, join(ROOT, manifold));
  for (const name of ['manifold.js', 'manifold.wasm']) copyFileSync(join(ROOT, manifold, 'node_modules/manifold-3d', name), join(folder, name));
  copyFileSync(BRIDGE, join(folder, 'bridge.js'));
  const pin = (end: string) => {
    const file = pinned().find(({ path }) => path.endsWith(end));
    if (file === undefined) throw new Error(`the manifest pins no ${end}`);
    const name = file.path.replace('dist/', '');
    copyFileSync(join(KERNEL, file.path), join(folder, 'kernel', name));
    // The bridge lies in the folder of the application, and the browser resolves the address from there.
    return { url: `/exact/kernel/${name}`, sha256: file.sha256, bytes: file.bytes };
  };
  writeFileSync(join(folder, 'pins.json'), JSON.stringify({ module: pin('.wasm'), loader: pin('.js') }));
}

/** Where the module of the tests of measured reconstruction goes, with and without vectors. */
export const RECONSTRUCTION = join(ROOT, 'target/recon-test-host');

/** Builds the module of the tests of measured reconstruction. */
export function buildReconstruction(): void {
  module('recon-test-host', 'browser-test', { web: join(RECONSTRUCTION, 'scalar') });
  module('recon-test-host', 'browser-test', { web: join(RECONSTRUCTION, 'simd') }, SIMD);
}

/** Where the module of the tests of the custom models goes, and the solid kernel that it loads. */
export const CUSTOM = join(ROOT, 'target/custom-test-host/web');
export const MANIFOLD = join(ROOT, 'crates/manifold-adapter/node_modules/manifold-3d');

/** Builds the module of the tests of the custom models, with vectors, and installs the solid kernel. */
export function buildCustom(): void {
  run('npm', ['ci', '--ignore-scripts', '--no-audit', '--no-fund'], {}, join(ROOT, 'crates/manifold-adapter'));
  module('custom-test-host', 'browser-test', { web: CUSTOM }, SIMD);
}

/** Builds the module of the tests of weight downloads. */
export function buildDownloads(): void {
  module('fetch-test-host', 'browser-test', { web: join(ROOT, 'target/fetch-test-host/web') });
}

/** Builds the test application, with vectors too if a suite of compute kernels runs. */
function buildApplication(): void {
  const kernels = process.argv.some((argument) => argument.includes('compute-backend'));
  module('web-test-host', 'browser-test', { web: join(BUILT, 'web'), nodejs: join(BUILT, 'nodejs') });
  if (kernels) module('web-test-host', 'browser-test', { web: join(BUILT, 'simd') }, SIMD);
  writeFileSync(join(BUILT, 'web', 'variants.json'), JSON.stringify(kernels ? ['simd'] : []));
}

/** Runs once before all browsers of a Playwright suite, and builds only what the suite on the command line loads. */
export default function build(): void {
  if (process.argv.some((argument) => argument.includes('solid-kernels'))) buildKernels();
  else if (process.argv.some((argument) => argument.includes('brep-worker'))) buildExact();
  else if (process.argv.some((argument) => argument.includes('measured-recon'))) buildReconstruction();
  else if (process.argv.some((argument) => argument.includes('custom-models'))) buildCustom();
  else if (process.argv.some((argument) => argument.includes('registry-fetch'))) buildDownloads();
  else buildApplication();
}
