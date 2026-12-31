// What the fixtures of tests/parity/matrix.json ask of the page that every target shows, and how the files that it gives are judged. Each driver only knows how to work the page on its target.
const { readFileSync, readdirSync, statSync } = require('node:fs');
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
  // The object is measured from end to end as it is seen from the front, and gets that width.
  'signal-user-measurement': { mode: 'organic', format: 'stl', unscaled: true, measured: 80 },
  // The left half of the marker gets exact faces, and the rest is shaped from the photograph.
  'mode-hybrid': { mode: 'hybrid', format: 'stl', regions: [[0.3, 0.3], [0.5, 0.3], [0.5, 0.7], [0.3, 0.7]] },
  'capability-hybrid-reconstruction': { mode: 'hybrid', format: 'stl', regions: [[0.3, 0.3], [0.5, 0.3], [0.5, 0.7], [0.3, 0.7]] },
  'notice-hybrid-without-marked-region': { mode: 'hybrid', format: 'stl', stops: /Mark the regions of at least one photo/ },
  'route-single-image': { mode: 'organic', format: 'stl', says: [/^The shape was made by the route single-image\.$/] },
  // Without a scale nothing is exported, and the report leaves out what needs millimetres.
  'uncalibrated-input': { mode: 'organic', format: 'stl', unscaled: true, stops: /no settled scale/, says: [/^Thinnest wall: blocked \(uncalibrated\)\.$/] },
  'capability-printability-reporting': { mode: 'parametric', format: '3mf', says: [/^Thinnest wall: [\d.]+ mm, (pass|fail)\.$/, /^Unsupported overhang: [\d.]+% of the surface, (pass|fail)\.$/, /^Separate bodies: \d+, (pass|fail)\.$/, /^Angle at which it topples: [\d.]+ degrees, (pass|fail)\.$/, /^Share of the build volume: [\d.]+%, (pass|fail)\.$/] },
  // The same part passes one limit and fails the other, and the figure is the same.
  'custom-printer-thresholds': { mode: 'parametric', format: '3mf', limits: { wallMin: 1 }, says: [/^Thinnest wall: [\d.]+ mm, pass\.$/], against: { limits: { wallMin: 20 }, says: [/^Thinnest wall: [\d.]+ mm, fail\.$/] } },
  // A part without a stated depth waits for it, and says so.
  'state-awaiting-choice': { mode: 'parametric', format: '3mf', depth: null, stops: /^awaiting-choice\n.*depth/ },
  'notice-extrusion-depth-missing': { mode: 'parametric', format: '3mf', depth: null, stops: /^awaiting-choice\n.*depth/ },
  // The user stops the job, and then lets it run after all.
  'state-cancelled': { mode: 'organic', format: 'stl', cancel: true, stops: /^cancelled/, way: 'Try again' },
  // Nothing that the job has stored changes any more once it says that it is cancelled.
  'binding-cancellation': { mode: 'organic', format: 'stl', cancel: true, stops: /^cancelled/, still: true },
  'notice-override-inputs-missing': { mode: 'organic', format: 'stl', route: 'measured', stops: /The measured route needs at least \d+ photos, and 1 were accepted\./ },
  'notice-relief-set-too-small': { mode: 'organic', format: 'stl', route: 'relief', stops: /The relief route needs at least \d+ photos, and 1 were accepted\./ },
  'notice-job-finished': { mode: 'organic', format: 'stl', says: [/^Photograph 1 with the digest [0-9a-f]{64} was (conditioned|checked|unused)\.$/] },
  // The marker lies level with the face or lower, which one photograph cannot show.
  'notice-target-level-question': { mode: 'parametric', format: 'stl', level: false, open: true, says: [/Confirm that the printed target lies level with the part's face/] },
  'notice-photo-not-rectified': { mode: 'parametric', format: 'stl', unscaled: true, open: true, says: [/its shape is right only if the photo was taken squarely over the part and shows none of its side walls/] },
  'notice-hand-over-delivery': { mode: 'parametric', format: 'stl', says: [/handed over/] },
  // A corner of the photograph shows only the background, so an object that reaches there has another shape.
  'capability-click-guided-masking': { mode: 'organic', format: 'stl', marks: [[0.03, 0.03, true]], differs: { marks: [] } },
};
// How the content of each format begins or is laid out, so that a file of another kind is no pass.
const HOLDS = {
  '3mf': (file) => file.subarray(0, 4).toString('latin1') === 'PK\u0003\u0004',
  stl: (file) => file.length > 84 && file.length === 84 + 50 * file.readUInt32LE(80),
  step: (file) => file.subarray(0, 13).toString('latin1') === 'ISO-10303-21;' && file.includes('MANIFOLD_SOLID_BREP'),
};

/** The two ends of the widest row of an object in a picture, as shares of its sides. They lie a little inside, since a screen shows the picture smaller than it is. `red` gives the red of a place, and the corner shows the background. */
function widest(width, height, red) {
  const background = red(0, 0);
  let best = [0, 0, 0];
  for (let y = 0; y < height; y += 1) {
    let first = 0;
    let last = width - 1;
    while (first < last && red(first, y) === background) first += 1;
    while (last > first && red(last, y) === background) last -= 1;
    if (last - first > best[1] - best[0]) best = [first, last, y];
  }
  return [[(best[0] + 3) / width, (best[2] + 0.5) / height], [(best[1] - 2) / width, (best[2] + 0.5) / height]];
}

/** The same ends in the picture that the application wrote as a BMP file of 24 bits, whose lowest row comes first. */
function endsIn(file) {
  const [width, height] = [file.readUInt32LE(18), file.readUInt32LE(22)];
  const row = Math.ceil((width * 3) / 4) * 4;
  return widest(width, height, (x, y) => file[file.readUInt32LE(10) + (height - 1 - y) * row + x * 3 + 2]);
}

/** Runs in the page, and gives those ends in the picture that it shows. */
const ENDS = `(() => {
  const image = document.querySelector('#object img');
  const { naturalWidth: width, naturalHeight: height } = image;
  const canvas = Object.assign(document.createElement('canvas'), { width, height });
  const context = canvas.getContext('2d');
  context.drawImage(image, 0, 0);
  const { data } = context.getImageData(0, 0, width, height);
  return (${widest})(width, height, (x, y) => data[(y * width + x) * 4]);
})()`;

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

/** Runs what a fixture asks. `made(asked, side)` makes the file of one job in a fresh application, whose markers are said to have that side, and gives its name, its content, and what the page said, or the state that the page shows instead. `before` is the state in which the user chose the way that the fixture names. */
async function job(made, asked) {
  const small = await made(asked, 60);
  const stopped = asked.way ? small.before : small.state;
  if (asked.stops && !asked.stops.test(stopped ?? '')) return { passed: false, why: `the job ends with: ${stopped ?? 'a file'}` };
  const finishes = asked.way !== undefined || !(asked.stops || asked.open);
  if (finishes && small.state !== undefined) return { passed: false, why: small.state };
  if (asked.still && small.changed !== false) return { passed: false, why: 'what the job stored changes after it was cancelled' };
  if (finishes && (small.name !== `solid.${asked.format}` || !HOLDS[asked.format](small.file))) return { passed: false, why: `${small.name} is misnamed or no ${asked.format} file` };
  const silent = (said, wanted = []) => wanted.find((sentence) => !said.some((line) => sentence.test(line)));
  const missing = silent([...(small.state ?? '').split('\n'), ...(small.said ?? [])], asked.says);
  if (missing) return { passed: false, why: `nothing like ${missing} is among: ${[small.state, ...(small.said ?? [])].join(' ')}` };
  if (asked.measured) {
    const [width] = sides(small.file);
    if (Math.abs(width / asked.measured - 1) > 0.02) return { passed: false, why: `the object is ${width} mm wide, and was measured as ${asked.measured} mm` };
  }
  if (asked.against) {
    const other = await made({ ...asked, ...asked.against }, 60);
    const lacking = silent(other.said ?? [], asked.against.says);
    if (lacking) return { passed: false, why: `with ${JSON.stringify(asked.against.limits)} nothing like ${lacking} is among: ${(other.said ?? [other.state]).join(' ')}` };
  }
  if (asked.differs) {
    const other = await made({ ...asked, ...asked.differs }, 60);
    if (other.state !== undefined) return { passed: false, why: other.state };
    if (other.file.equals(small.file)) return { passed: false, why: 'the marks change nothing' };
  }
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

/** Runs each fixture and prints what `scripts/parity.py` reads. `own` holds the fixtures that a target runs in its own way. A fixture that has no script has failed, with that as its reason. */
async function report(identifiers, made, versions, own = {}) {
  const results = {};
  for (const identifier of identifiers) {
    if (identifier in own) results[identifier] = await own[identifier]().catch((error) => ({ passed: false, why: String(error) }));
    else if (!(identifier in JOBS)) results[identifier] = { passed: false, why: 'the driver has no script for this fixture' };
    else results[identifier] = await job(made, JOBS[identifier]).catch((error) => ({ passed: false, why: String(error) }));
  }
  process.stdout.write(`${JSON.stringify({ versions: versions(), values: {}, results })}\n`);
}

/** Judges the list of licences that a page shows, as `name: licence` and the texts of the first component, by the one of the bundle in `folder`. */
function licences(folder, names, texts) {
  const listed = JSON.parse(readFileSync(join(folder, 'photo-to-solid/licences.json'), 'utf8'));
  const wanted = listed.map(({ name, licence }) => (licence ? `${name}: ${licence}` : name));
  const lacking = wanted.filter((name) => !names.includes(name));
  if (listed.length === 0 || lacking.length > 0) return { passed: false, why: `the list of licences lacks ${lacking.join(', ') || 'every component'}` };
  const words = (text) => text.replace(/\s+/g, ' ').trim();
  const untold = Object.entries(listed[0].texts).filter(([, text]) => !words(texts).includes(words(text)));
  return untold.length === 0 ? { passed: true } : { passed: false, why: `${listed[0].name} is listed without its ${untold.map(([file]) => file).join(', ')}` };
}

/** Every file below a folder with its size and the time of its last change. */
function stored(folder) {
  return readdirSync(folder, { recursive: true, withFileTypes: true }).filter((item) => item.isFile()).map((item) => {
    const { size, mtimeMs } = statSync(join(item.parentPath, item.name));
    return `${join(item.parentPath, item.name)} ${size} ${mtimeMs}`;
  }).sort().join('\n');
}

// Longer than the time in which a cancelled stage must have seen the request, so that a late commit would show.
const QUIET = 10_000;

/** Whether what `look` gives changes within that time. */
async function changes(look) {
  const first = await look();
  if (!first) throw new Error('the job stored nothing');
  await new Promise((resolve) => setTimeout(resolve, QUIET));
  return first !== await look();
}

module.exports = { ENDS, PHOTOGRAPH, ROOT, changes, endsIn, job, licences, report, stored };
