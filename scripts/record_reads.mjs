// Writes the path of every file that a Node program reads to the file that PHOTO_TO_SOLID_READS names, one to a line. `check_licences.py` loads it into the programs of a build through NODE_OPTIONS, to learn what a compiler of JavaScript put into its product.
// Files in the temporary folder are left out: the build made them from what it had read before.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { syncBuiltinESMExports } from 'node:module';
import { fileURLToPath } from 'node:url';

const log = process.env.PHOTO_TO_SOLID_READS;
const temporary = fs.realpathSync(os.tmpdir()) + path.sep;

function record(file) {
  if (typeof file === 'number') return;
  const name = fs.realpathSync(file instanceof URL ? fileURLToPath(file) : String(file));
  if (!name.startsWith(temporary)) fs.appendFileSync(log, `${name}\n`);
}

const { readFileSync, readFile, createReadStream } = fs;
const promised = fs.promises.readFile;
fs.readFileSync = (file, ...rest) => {
  const content = readFileSync(file, ...rest);
  record(file);
  return content;
};
fs.readFile = (file, ...rest) => {
  if (fs.existsSync(file)) record(file);
  return readFile(file, ...rest);
};
fs.createReadStream = (file, ...rest) => {
  if (fs.existsSync(file)) record(file);
  return createReadStream(file, ...rest);
};
fs.promises.readFile = async (file, ...rest) => {
  const content = await promised(file, ...rest);
  if (typeof file === 'string' || file instanceof URL) record(file);
  return content;
};
syncBuiltinESMExports();
