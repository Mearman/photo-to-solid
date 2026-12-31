// What the fixtures of tests/parity/matrix.json ask of the page that every target shows, and how the files that it gives are judged. Each driver only knows how to work the page on its target.
const { join } = require('node:path');

const ROOT = join(__dirname, '../..');
// A photograph of a printed marker, which gives the job its scale.
const PHOTOGRAPH = join(ROOT, 'tests/fixtures/marker/marker.png');
// The job that each fixture asks of the page.
const JOBS = {
  'capability-image-ingestion': { mode: 'parametric', format: '3mf' },
  'capability-parametric-reconstruction': { mode: 'parametric', format: '3mf' },
  'capability-printable-solid-export': { mode: 'parametric', format: '3mf' },
  'mode-parametric': { mode: 'parametric', format: '3mf' },
  'format-3mf': { mode: 'parametric', format: '3mf' },
  'format-stl': { mode: 'parametric', format: 'stl' },
  'state-completed': { mode: 'parametric', format: '3mf' },
  'mode-organic': { mode: 'organic', format: '3mf' },
  'capability-organic-reconstruction': { mode: 'organic', format: '3mf' },
  // One photograph is enough for the route of single images, and too few for a relief, which says so.
  'capability-manual-route-override': { mode: 'organic', format: '3mf', route: 'single-image', refused: ['relief', 'route needs at least'] },
  'format-step': { mode: 'parametric', format: 'step' },
  'capability-exact-boundary-representation-export': { mode: 'parametric', format: 'step' },
  'capability-explicit-scale-calibration': { mode: 'parametric', format: 'stl', scaled: true },
  'signal-printed-scale-target': { mode: 'parametric', format: 'stl', scaled: true },
  'printed-target-marker': { mode: 'parametric', format: 'stl', scaled: true },
};
// How the content of each format begins or is laid out, so that a file of another kind is no pass.
const HOLDS = {
  '3mf': (file) => file.subarray(0, 4).toString('latin1') === 'PK\u0003\u0004',
  stl: (file) => file.length > 84 && file.length === 84 + 50 * file.readUInt32LE(80),
  step: (file) => file.subarray(0, 13).toString('latin1') === 'ISO-10303-21;' && file.includes('MANIFOLD_SOLID_BREP'),
};

/** The width and height of a binary STL file's solid in millimetres. */
function sides(file) {
  const low = [Infinity, Infinity];
  const high = [-Infinity, -Infinity];
  for (let corner = 0; corner < file.readUInt32LE(80) * 3; corner += 1) {
    const at = 84 + 50 * Math.floor(corner / 3) + 12 + 12 * (corner % 3);
    for (const axis of [0, 1]) {
      const value = file.readFloatLE(at + 4 * axis);
      low[axis] = Math.min(low[axis], value);
      high[axis] = Math.max(high[axis], value);
    }
  }
  return high.map((value, axis) => value - low[axis]);
}

/** Runs what a fixture asks. `made(asked, side)` makes the file of one job in a fresh application, whose markers are said to have that side, and gives its name and content, or the state that the page shows instead. */
async function job(made, asked) {
  const small = await made(asked, 60);
  if (small.state !== undefined) return { passed: false, why: small.state };
  if (small.name !== `solid.${asked.format}` || !HOLDS[asked.format](small.file)) return { passed: false, why: `${small.name} is misnamed or no ${asked.format} file` };
  if (asked.refused) {
    const [route, words] = asked.refused;
    const other = await made({ ...asked, route }, 60);
    if (other.state === undefined || !other.state.includes(words)) return { passed: false, why: `the route ${route} gave ${other.state ?? 'a file'}` };
  }
  if (!asked.scaled) return { passed: true };
  // The same photograph of a marker said to be twice as large shows a part twice as large.
  const large = await made(asked, 120);
  if (large.state !== undefined) return { passed: false, why: large.state };
  const [before, after] = [sides(small.file), sides(large.file)];
  const right = before.every((side, axis) => side > 0 && Math.abs(after[axis] / side - 2) < 0.01);
  return right ? { passed: true } : { passed: false, why: `the sides are ${before} mm, and ${after} mm with a marker of twice the size` };
}

/** Runs each fixture and prints what `scripts/parity.py` reads. A fixture that has no script here has failed, with that as its reason. */
async function report(identifiers, made, versions) {
  const results = {};
  for (const identifier of identifiers) {
    if (!(identifier in JOBS)) results[identifier] = { passed: false, why: 'the driver has no script for this fixture' };
    else results[identifier] = await job(made, JOBS[identifier]).catch((error) => ({ passed: false, why: String(error) }));
  }
  process.stdout.write(`${JSON.stringify({ versions: versions(), values: {}, results })}\n`);
}

module.exports = { PHOTOGRAPH, ROOT, report };
