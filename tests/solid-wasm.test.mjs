// The suite `wasm` of T-006: the solid engine and its kernels in WebAssembly, held to the results of the native build.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { join } from 'node:path';
import { before } from 'node:test';
import { pathToFileURL } from 'node:url';
import { check } from '../scripts/reporters/node.mjs';

const ROOT = join(import.meta.dirname, '..');
const read = (path) => readFileSync(join(ROOT, path), 'utf8');
const json = (path) => JSON.parse(read(path));
const run = (program, parameters, cwd = ROOT) =>
  execFileSync(program, parameters, { cwd, encoding: 'utf8', maxBuffer: 1 << 28, stdio: ['ignore', 'pipe', 'inherit'] });

/** Each kernel's crate, the package that its lockfile pins, and the files that ship. */
const KERNELS = {
  'crates/manifold-adapter': { entry: 'manifold-3d', version: '4.0.0', files: ['manifold.js', 'manifold.wasm'] },
  'crates/clipper-adapter': { entry: 'clipper2-wasm', version: '0.4.0', files: ['dist/es/clipper2z.js', 'dist/es/clipper2z.wasm'] },
};
const installed = (folder, file) => join(ROOT, folder, 'node_modules', KERNELS[folder].entry, file);

const limits = read('configs/limits.json');
const tolerance = json('configs/parity_tolerances.json').fields_and_meshes.values.surface_deviation_p95_max.value;
let engine;

before(() => {
  for (const folder of Object.keys(KERNELS)) run('npm', ['ci', '--ignore-scripts', '--no-audit', '--no-fund'], join(ROOT, folder));
  const messages = run('cargo', ['build', '--profile', 'browser-test', '--locked', '--message-format', 'json', '--target', 'wasm32-unknown-unknown', '--package', 'solid-test-host']);
  const modules = messages.split('\n').filter((line) => line.includes('solid_test_host.wasm'));
  const module = modules.flatMap((line) => JSON.parse(line).filenames).find((name) => name.endsWith('.wasm'));
  assert.ok(module, 'cargo built no module');
  const built = join(ROOT, 'target/solid-test-host/nodejs');
  run('wasm-bindgen', ['--target', 'nodejs', '--out-dir', built, module]);
  engine = createRequire(import.meta.url)(join(built, 'solid_test_host.js'));
});

async function kernel(folder) {
  const { default: instantiate } = await import(pathToFileURL(installed(folder, KERNELS[folder].files[0])));
  const module = await instantiate();
  // Only `manifold-3d` has a second step, which prepares its classes.
  module.setup?.();
  return module;
}

check('wasm::gate_predicates', () => engine.gate_predicates(limits, read('tests/fixtures/solid/verdicts.json')));

check('wasm::exact_predicates', () => engine.exact_predicates());

check('wasm::booleans', async () => {
  engine.booleans(await kernel('crates/manifold-adapter'), limits, tolerance, read('tests/fixtures/solid/booleans.json'));
});

check('wasm::kernel_payload', () => {
  const entries = new Map(json('manifests/deps.json').entries.map((entry) => [entry.name, entry]));
  let payload = 0;
  for (const [folder, { entry, version, files }] of Object.entries(KERNELS)) {
    const locked = json(`${folder}/package-lock.json`).packages[`node_modules/${entry}`];
    assert.equal(locked.version, version);
    assert.equal(json(`${folder}/package.json`).dependencies[entry], version);
    const pinned = entries.get(entry);
    assert.equal(pinned.version, version);
    assert.deepEqual(pinned.files.map((file) => file.path).sort(), [...files].sort());
    for (const { path, sha256, bytes } of pinned.files) {
      const content = readFileSync(installed(folder, path));
      assert.equal(createHash('sha256').update(content).digest('hex'), sha256, path);
      assert.equal(content.length, bytes, path);
      if (path.endsWith('.wasm')) payload += content.length;
    }
  }
  const most = JSON.parse(limits).kernel_payload_max.value;
  assert.ok(payload > 0 && payload <= most, `the modules have ${payload} bytes, and ${most} are allowed`);
});

check('wasm::offsets', async () => {
  const statement = engine.offsets(await kernel('crates/clipper-adapter'));
  console.log(`report: ${statement}, on wasm32-unknown-unknown`);
  assert.match(statement, /^clipper2-rust 2\.0\.4 (passes|fails) /);
});

check('wasm::self_intersection_exhaustive', () => {
  const pairs = engine.self_intersection(limits);
  console.log(`pairs of the densest fixture: ${pairs}`);
  assert.equal(pairs, json('tests/fixtures/solid/pairs.json').densest_fixture);
});

check('wasm::wall_sampling', () => engine.wall_sampling(limits));

check('wasm::repair_methods', () => engine.repair_methods(limits, tolerance, read('tests/fixtures/solid/surfaces.json')));

check('wasm::serialise_identical', () => engine.serialise_identical(read('tests/fixtures/solid/serialised.json')));
