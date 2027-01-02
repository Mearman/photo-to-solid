// A registry of weights on this machine for the suites `fetch`, `web`, and `webmobile` of T-008. The first part of an address names how it answers, and the rest the weight. The checks are in crates/runtime-testkit/src/fetch_cases.rs.
//
// `node tests/browser/registry.mjs FOLDER` serves over HTTPS with the certificate `own.pem` and key `own.key` of FOLDER, and beside it a server with the certificate `other.pem`, for which nobody vouches. It prints both addresses, and one at which nobody listens, as a line of JSON.
import { readFileSync } from 'node:fs';
import { createServer as plainServer } from 'node:http';
import { createServer } from 'node:https';
import { createServer as socketServer } from 'node:net';
import { createHash } from 'node:crypto';
import { join } from 'node:path';

const CHUNK = 1 << 16;
const SIZE = 4 * CHUNK + 1000;
const PIECE = CHUNK / 4;
const OCTETS = 'application/octet-stream';
const sleep = (milliseconds) => new Promise((done) => setTimeout(done, milliseconds));

/** The bytes of a weight, which `fetch_cases::content` computes in the same way. */
function content(name) {
  let seed = 7;
  for (const byte of Buffer.from(name)) seed = (Math.imul(seed, 31) + byte) >>> 0;
  const bytes = Buffer.alloc(SIZE);
  for (let at = 0; at < SIZE; at += 1) bytes[at] = Math.imul((seed + at) >>> 0, 2_654_435_761) >>> 24;
  return bytes;
}

/** The addresses since the log was last read. */
let asked = [];

async function answer(request, response) {
  const path = new URL(request.url, 'https://localhost').pathname.slice(1);
  if (path === 'log') {
    const log = asked.join('\n');
    asked = [];
    response.writeHead(200, { 'Content-Type': 'text/plain', 'Cache-Control': 'no-store', 'Access-Control-Allow-Origin': '*' }).end(log);
    return;
  }
  asked.push(path);
  const slash = path.indexOf('/');
  const [behaviour, weight] = [path.slice(0, slash), decodeURIComponent(path.slice(slash + 1))];
  let bytes = content(weight);
  // Every answer may be cached for a year, so that nothing but the client keeps it out of a cache.
  const headers = { 'Cache-Control': 'public, max-age=31536000, immutable', 'Content-Type': OCTETS, 'Content-Length': SIZE, 'Access-Control-Allow-Origin': '*', 'Cross-Origin-Resource-Policy': 'cross-origin' };
  const paced = async (pause) => {
    for (let at = 0; at < bytes.length && !response.destroyed; at += PIECE) {
      response.write(bytes.subarray(at, at + PIECE));
      await sleep(pause);
    }
    response.end();
  };
  switch (behaviour) {
    case 'missing': case 'failing':
      response.writeHead(behaviour === 'missing' ? 404 : 503, headers).end(bytes);
      return;
    case 'silent':
      return;
    case 'stalled':
      response.writeHead(200, headers).write(bytes.subarray(0, 2 * CHUNK));
      return;
    case 'crawling':
      // A few bytes come often enough, and a chunk never in time.
      response.writeHead(200, headers);
      for (let at = 0; at < SIZE && !response.destroyed; at += 100) {
        response.write(bytes.subarray(at, at + 100));
        await sleep(100);
      }
      return;
    case 'steady':
      // Each chunk takes four pauses, well below its limit, and all of them together several times that limit.
      response.writeHead(200, headers);
      await paced(270);
      return;
    case 'portal':
      bytes = Buffer.from('<!doctype html><title>Sign in to this network</title>');
      response.writeHead(200, { ...headers, 'Content-Type': 'text/html; charset=utf-8', 'Content-Length': bytes.length }).end(bytes);
      return;
    case 'mistyped': headers['Content-Type'] = 'application/json'; break;
    case 'untyped': delete headers['Content-Type']; break;
    case 'cut':
      response.writeHead(200, headers).write(bytes.subarray(0, 3 * CHUNK));
      await sleep(50);
      response.destroy();
      return;
    case 'short':
      bytes = bytes.subarray(0, 3 * CHUNK);
      headers['Content-Length'] = bytes.length;
      break;
    case 'wrong-first': bytes[0] ^= 1; break;
    case 'wrong-last': bytes[SIZE - 1] ^= 1; break;
    case 'wrong-matching': {
      // Another payload whose own digest the registry vouches for.
      bytes = content('another');
      const digest = createHash('sha256').update(bytes).digest();
      Object.assign(headers, { 'Repr-Digest': `sha-256=:${digest.toString('base64')}:`, ETag: `"${digest.toString('hex')}"` });
      break;
    }
    case 'copied':
      // A cache between the client and the registry, which holds an old copy and gives it to everyone who does not refuse copies.
      if (!/no-cache|no-store/.test(request.headers['cache-control'] ?? '')) bytes = content('another');
      break;
    case 'foreign': delete headers['Access-Control-Allow-Origin']; break;
    case 'typed-octet-stream': case 'whole': break;
    case 'typed-octet-stream-parameter': headers['Content-Type'] = `${OCTETS}; charset=binary`; break;
    case 'typed-wasm': headers['Content-Type'] = 'application/wasm'; break;
    case 'typed-wasm-parameter': headers['Content-Type'] = 'application/wasm; a=b'; break;
    default: response.writeHead(400).end(`no behaviour ${behaviour}`); return;
  }
  response.writeHead(200, headers).end(bytes);
}

const listen = (server) => new Promise((done, failed) => {
  server.once('error', failed);
  server.listen(0, '127.0.0.1', () => done(server.address().port));
});

/** An address at which nobody listens. */
async function deserted() {
  const server = socketServer();
  const port = await listen(server);
  await new Promise((done) => server.close(done));
  return port;
}

/** Starts the registry. Without a folder of certificates it speaks plain HTTP, which a browser takes for secure on this machine alone. */
export async function serve(folder) {
  const handle = (request, response) => {
    answer(request, response).catch((error) => { console.error(error); response.destroy(); });
  };
  const pair = (name) => ({ cert: readFileSync(join(folder, `${name}.pem`)), key: readFileSync(join(folder, `${name}.key`)) });
  const servers = folder === undefined ? [plainServer(handle)] : [createServer(pair('own'), handle), createServer(pair('other'), handle)];
  const [own, other] = await Promise.all(servers.map(listen));
  const scheme = folder === undefined ? 'http' : 'https';
  return {
    registry: `${scheme}://localhost:${own}`,
    untrusted: other === undefined ? undefined : `https://localhost:${other}`,
    refused: `${scheme}://localhost:${await deserted()}`,
    ports: [own, other].filter((port) => port !== undefined),
    close() {
      for (const server of servers) {
        server.closeAllConnections();
        server.close();
      }
    },
  };
}

if (process.argv[1]?.endsWith('registry.mjs')) {
  const { close, ...addresses } = await serve(process.argv[2]);
  console.log(JSON.stringify(addresses));
  process.once('SIGTERM', () => { close(); process.exit(0); });
}
