// The suite `wasm` of T-007: the parametric compiler and the contour tracer in WebAssembly, held to the results of the native build.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { join } from 'node:path';
import { before } from 'node:test';
import { pathToFileURL } from 'node:url';
import { check } from '../scripts/reporters/node.mjs';

const ROOT = join(import.meta.dirname, '..');
const read = (path) => readFileSync(join(ROOT, path), 'utf8');
const run = (program, parameters, cwd = ROOT) =>
  execFileSync(program, parameters, { cwd, encoding: 'utf8', maxBuffer: 1 << 28, stdio: ['ignore', 'pipe', 'inherit'] });

const MANIFOLD = 'crates/manifold-adapter/node_modules/manifold-3d/manifold.js';
const CLIPPER = 'crates/clipper-adapter/node_modules/clipper2-wasm/dist/es/clipper2z.js';
let host;

before(() => {
  for (const folder of ['crates/manifold-adapter', 'crates/clipper-adapter']) run('npm', ['ci', '--ignore-scripts', '--no-audit', '--no-fund'], join(ROOT, folder));
  const messages = run('cargo', ['build', '--profile', 'browser-test', '--locked', '--message-format', 'json', '--target', 'wasm32-unknown-unknown', '--package', 'cad-test-host']);
  const modules = messages.split('\n').filter((line) => line.includes('cad_test_host.wasm'));
  const module = modules.flatMap((line) => JSON.parse(line).filenames).find((name) => name.endsWith('.wasm'));
  assert.ok(module, 'cargo built no module');
  const built = join(ROOT, 'target/cad-test-host/nodejs');
  run('wasm-bindgen', ['--target', 'nodejs', '--out-dir', built, module]);
  host = createRequire(import.meta.url)(join(built, 'cad_test_host.js'));
});

const module = async (path) => (await import(pathToFileURL(join(ROOT, path)))).default();

check('wasm::canonical_form', () => {
  const addresses = host.canonical(read('tests/fixtures/cad/equal_parts.json'));
  assert.ok(addresses.length > 1);
  for (const address of addresses) assert.equal(address, read('tests/fixtures/cad/canonical.txt').trim());
});

check('wasm::contour_bytes', () => {
  for (let run = 0; run < 3; run += 1) assert.equal(host.contour_digest(), read('tests/fixtures/cad/contour.txt').trim());
});

check('wasm::contour_offset', async () => host.contour_offset(await module(CLIPPER)));

check('wasm::cross_target_compile', async () => {
  const manifold = await module(MANIFOLD);
  manifold.setup();
  const tolerances = JSON.parse(read('configs/parity_tolerances.json'));
  const tolerance = tolerances.fields_and_meshes.values.surface_deviation_p95_max.value;
  host.cross_target(manifold, read('configs/limits.json'), tolerance, read('tests/fixtures/cad/compiled.json'));
});
