// Serves the test application to browsers on this machine, and keeps what the harness hands from one page to another.
import { readFile } from 'node:fs/promises';
import { createServer, type IncomingMessage, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { extname, join } from 'node:path';
import { BUILT } from './build';

const TYPES: Record<string, string> = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json' };
// A page without these headers has no shared memory, on which a worker can block.
const ISOLATED = {
  'Cross-Origin-Opener-Policy': 'same-origin',
  'Cross-Origin-Embedder-Policy': 'require-corp',
  'Cross-Origin-Resource-Policy': 'same-origin',
  'Cache-Control': 'no-store',
};

async function body(request: IncomingMessage): Promise<Buffer> {
  const pieces: Buffer[] = [];
  for await (const piece of request) pieces.push(piece as Buffer);
  return Buffer.concat(pieces);
}

export class Site {
  /** The scenario of each application, by its number. */
  readonly scenarios = new Map<number, string>();
  /** The job bundle, which lies outside the store. */
  private bundle: Buffer[] = [];
  /** Where the files of the exact kernel come from: `Offline` closes the connection, and `Refusing` answers with an error. */
  kernel = 'Shipped';
  /** How many requests for a file of the exact kernel have come. */
  kernelRequests = 0;
  private server?: Server;

  /** Serves the application from the folder in which its module was built. */
  constructor(private readonly built = BUILT) {}

  async open(): Promise<number> {
    this.server = createServer((request, response) => {
      if (request.url?.startsWith('/exact/kernel/')) {
        this.kernelRequests += 1;
        if (this.kernel === 'Offline') {
          request.socket.destroy();
          return;
        }
        if (this.kernel === 'Refusing') {
          response.writeHead(503, ISOLATED).end();
          return;
        }
      }
      this.answer(request).then(
        ([type, content]) => response.writeHead(200, { ...ISOLATED, 'Content-Type': type }).end(content),
        (error: Error) => response.writeHead(404, ISOLATED).end(error.message),
      );
    });
    await new Promise<void>((done) => this.server?.listen(0, '127.0.0.1', done));
    return (this.server.address() as AddressInfo).port;
  }

  close(): void {
    this.server?.closeAllConnections();
    this.server?.close();
  }

  private async answer(request: IncomingMessage): Promise<[string, string | Buffer]> {
    const url = new URL(request.url ?? '/', 'http://localhost');
    if (url.pathname === '/bundle') return this.bundled(request, url);
    if (url.pathname.startsWith('/scenario/')) {
      return ['application/json', this.scenarios.get(Number(url.pathname.slice('/scenario/'.length))) ?? 'null'];
    }
    const name = url.pathname.slice(1);
    if (/^exact\/(kernel\/)?[\w.-]+$/.test(name)) return [TYPES[extname(name)] ?? 'application/octet-stream', await readFile(join(this.built, name))];
    // Only plain names of the two folders are served.
    if (!/^(built(-simd)?\/)?[\w.-]+$/.test(name)) throw new Error(`no file ${name}`);
    const [folder, file] = name.split('/');
    const path = file === undefined ? join(__dirname, 'host', name) : join(this.built, folder === 'built' ? 'web' : 'simd', file);
    return [TYPES[extname(path)] ?? 'application/octet-stream', await readFile(path)];
  }

  private async bundled(request: IncomingMessage, url: URL): Promise<[string, string | Buffer]> {
    if (request.method === 'DELETE') this.bundle = [];
    if (request.method === 'POST') this.bundle.push(await body(request));
    if (request.method !== 'GET') return ['text/plain', ''];
    const from = Number(url.searchParams.get('from'));
    const whole = Buffer.concat(this.bundle);
    this.bundle = [whole];
    return ['application/octet-stream', whole.subarray(from, from + Number(url.searchParams.get('length')))];
  }
}
