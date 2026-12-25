// Builds the WebAssembly module that the browser suites run, once for pages and once for Node, where the harness runs.
import { execFileSync } from 'node:child_process';
import { join } from 'node:path';

export const ROOT = join(__dirname, '../..');
export const BUILT = join(ROOT, 'target/web-test-host');

export default function build(): void {
  const run = (program: string, parameters: string[]): string =>
    execFileSync(program, parameters, { cwd: ROOT, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] });
  const target = ['--target', 'wasm32-unknown-unknown', '--package', 'web-test-host'];
  const messages = run('cargo', ['build', '--profile', 'browser-test', '--locked', '--message-format', 'json', ...target]);
  const modules = messages.split('\n').filter((line) => line.includes('web_test_host.wasm'));
  const module = modules.flatMap((line) => JSON.parse(line).filenames as string[]).find((name) => name.endsWith('.wasm'));
  if (module === undefined) throw new Error('cargo built no module');
  for (const kind of ['web', 'nodejs']) {
    run('wasm-bindgen', ['--target', kind, '--out-dir', join(BUILT, kind), module]);
  }
}
