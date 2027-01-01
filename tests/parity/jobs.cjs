// What the fixtures of tests/parity/matrix.json ask of the page that every target shows, and how the files that it gives are judged. Each driver only knows how to work the page on its target.
const { execFileSync } = require('node:child_process');
const { mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } = require('node:fs');
const { tmpdir } = require('node:os');
const { join } = require('node:path');
const { crc32, deflateSync } = require('node:zlib');
const { randomBytes } = require('node:crypto');

const ROOT = join(__dirname, '../..');
// A photograph of a printed marker, which gives the job its scale.
const PHOTOGRAPH = join(ROOT, 'tests/fixtures/marker/marker.png');
const MARKER = { files: [PHOTOGRAPH], sides: [], outlines: [] };
// What the user reads of a relief, a few photographs, and those that measuring takes.
const RELIEF = { photos: 'relief', mode: 'organic', format: 'stl', route: 'relief', unscaled: true, ways: ['Take relief shape 1'], measured: 80 };
const GENERATED = 'Make it from a few photographs, and let the application invent what they do not show';
const TWICE = 'Try again, and allow twice as much time';
// Thirty photographs are registered and densely matched in a browser, which takes most of the half hour that a driver otherwise waits.
const SLOW = { within: 5_400_000 };
/** A shape of one of the sets that `parity_photographs` renders, measured at the end. */
const shaped = (photos, route, more = {}) => ({ photos, mode: 'organic', format: 'stl', unscaled: true, measured: 80, says: [new RegExp(`^The shape was made by the route ${route}\\.$`)], ...(photos === 'dense' ? SLOW : {}), ...more });
// What a store of this size takes, and what it does not: one file is larger by itself, and the pixels of the other are.
const ROOM = 12 * 2 ** 20;
const EVICTED = { mode: 'parametric', format: 'stl', loses: 'files', again: /^artefact-evicted\n.*missing or unreadable/ };
const EXHAUSTED = { photos: 'heavy', mode: 'organic', format: 'stl', unscaled: true, refuses: 'space', stops: /^storage-exhausted\n/, open: true, also: [{ photos: 'large' }] };
// What only the test build does, with the faults of `application::trial::Trial`.
const UNEXPORTED = { mode: 'parametric', format: 'step', gives: 'stl', trial: { exact: 'refuse' }, stops: /^awaiting-choice\n.*the test wants no solid.*a mesh in its place would have no STEP file/, ways: ['Save a mesh in place of the exact file'] };
// Reconstruction completes no work, so the job is stopped once it has been silent for as long as it may be.
const STALLED = { mode: 'organic', format: 'stl', unscaled: true, trial: { reconstructionStalls: true }, times: { heartbeat: 10 }, stops: /^timed-out\n/ };
const HALTED = { mode: 'organic', format: 'stl', trial: { reconstructionExhausts: true }, stops: /^halted\n.*needs about \d+ bytes of memory/, open: true };
// Both ends of a length on two photographs of a few that look from almost one place, which stop before any object is built.
const SPOTS = [[0, [0.4, 0.5]], [0, [0.6, 0.5]], [1, [0.4, 0.5]], [1, [0.6, 0.5]]];
// Two far corners of the markers of `conflict`, far enough apart to be measured, as shares of each of its photographs, which `parity_photographs` fixes.
const CORNERS = [[0, [0.0443, 0.5276]], [0, [0.9231, 0.4743]], [1, [0.5303, 0.2772]], [1, [0.4418, 0.9274]]];
const MARKED = { photos: 'narrow', mode: 'organic', format: 'stl', unscaled: true, open: true };
// A photograph with much after its image, which is more than the storage of `write` takes for one file.
const REFUSED = { photos: 'heavy', mode: 'organic', format: 'stl', refuses: 'write', stops: /^storage-error\n.*: /, open: true };
// The five stages in their order, and the note of each boundary in the application's log.
const STAGES = ['ingestion-and-masking', 'camera-and-scale-calibration', 'geometry-reconstruction', 'solidifying-and-printability', 'export'];
const LAUNCHED = /^launch (\d+) with \d+ bytes for ([\w-]+)(?: to (\w+))? /;
const LEFT_OUT = { mode: 'organic', format: 'step', gives: '3mf', says: [/the STEP file is left out.*exact/] };
// The baseline jobs, whose photographs have 12 megapixels. Each runs with the least memory that the project names for the target: the test build gives a stage no more than that at a time, and on Linux the whole application gets no more, either.
const BENCHMARK = JSON.parse(readFileSync(join(ROOT, 'configs/benchmark.json'), 'utf8'));
const LIMITS = JSON.parse(readFileSync(join(ROOT, 'configs/limits.json'), 'utf8'));
/** One of them. `within` is how many milliseconds a driver waits for it. */
const baseline = (photos, more) => ({ photos: `baseline/${photos}`, format: 'stl', unscaled: true, within: 5_400_000, trial: {}, bounded: true, ...more });
// One extrusion with a blend on every edge but one that its outline sweeps. The trace of a 12-megapixel photograph cuts each square corner with a step of one pixel of its mask, about 0.8 mm here, and a blend of a twentieth of the depth fits on both ends of such a step.
const BLENDS = Array.from({ length: BENCHMARK.baseline['exact-export'].declared_features - 1 }, (_, at) => (at % 2 === 0 ? { fillet: 0.05 } : { chamfer: 0.05 }));
// The component of the test build, whose first weight the registry of that build refuses and whose second it serves with other bytes.
const LACKING = { mode: 'organic', format: 'stl', unscaled: true, component: 'triposr', trial: { weights: ['refuse', 'corrupt'] }, stops: /^missing-weights\n.*trial\/first@int8.*trial\/second@int8/ };
const FAILED_DOWNLOADS = [/trial\/first@int8: .*status 503/, /trial\/second@int8: .*not that of the weight/];
// The job that each fixture asks of the page.
const JOBS = {
  'baseline-organic-single': baseline('single', { mode: 'organic', measured: 80, says: [/^The shape was made by the route single-image\.$/] }),
  'baseline-organic-small-set': baseline('small-set', { mode: 'organic', measured: 80, says: [/^The shape was made by the route sparse-view\.$/] }),
  'baseline-organic-dense': baseline('dense', { mode: 'organic', measured: 80, says: [/^The shape was made by the route measured\.$/] }),
  'baseline-organic-relief': baseline('relief', { mode: 'organic', route: 'relief', ways: ['Take relief shape 1'], measured: 80 }),
  // The marker of `toothed` fills most of its photograph, so a side of 60 mm would put the camera so near that a part 5 mm deep showed its side walls, which is refused.
  'baseline-parametric-single-view': baseline('toothed', { mode: 'parametric', unscaled: false, side: 120 }),
  'baseline-parametric-multi-view': baseline('sides', { mode: 'parametric', depth: null, measured: 60 }),
  'baseline-hybrid-single-view': baseline('face', { mode: 'hybrid', outlined: 1, measured: 60 }),
  'baseline-hybrid-multi-view': baseline('topped', { mode: 'hybrid', outlined: 4, depth: null, measured: 60 }),
  'baseline-exact-export': baseline('toothed', { mode: 'parametric', format: 'step', unscaled: false, side: 120, trial: { further: BLENDS }, rounded: BLENDS.filter((blend) => 'fillet' in blend).length }),
  'capability-image-ingestion': { mode: 'parametric', format: '3mf' },
  'capability-parametric-reconstruction': { mode: 'parametric', format: '3mf' },
  'capability-printable-solid-export': { mode: 'parametric', format: '3mf' },
  'mode-parametric': { mode: 'parametric', format: '3mf' },
  'format-3mf': { mode: 'parametric', format: '3mf' },
  'format-stl': { mode: 'parametric', format: 'stl' },
  'state-missing-weights': LACKING,
  'notice-weights-missing': { ...LACKING, download: true },
  'notice-weight-download-failed': { ...LACKING, download: true },
  'state-completed': { mode: 'parametric', format: '3mf' },
  'mode-organic': { mode: 'organic', format: '3mf' },
  'capability-organic-reconstruction': { mode: 'organic', format: '3mf' },
  // The surface of the field comes out damaged, so the gate refuses it: a lost face is repaired, and a loose one far off is beyond what repair may move.
  'capability-solidifying-repair': { mode: 'organic', format: '3mf', trial: { damaged: 'hole' } },
  'notice-repair-beyond-deviation': { mode: 'organic', format: '3mf', trial: { damaged: 'fin' }, stops: /Repair would move the surface too far/ },
  // One photograph is enough for the route of single images, and too few for a relief, which says so.
  'capability-manual-route-override': { mode: 'organic', format: '3mf', route: 'single-image', refused: ['relief', 'route needs at least'] },
  'format-step': { mode: 'parametric', format: 'step' },
  'capability-exact-boundary-representation-export': { mode: 'parametric', format: 'step' },
  'capability-explicit-scale-calibration': { mode: 'parametric', format: 'stl', scaled: true },
  'signal-printed-scale-target': { mode: 'parametric', format: 'stl', scaled: true },
  'printed-target-marker': { mode: 'parametric', format: 'stl', scaled: true },
  // The object is measured from end to end as it is seen from the front, and gets that width.
  'signal-user-measurement': { mode: 'organic', format: 'stl', unscaled: true, measured: 80 },
  'printed-target-square': { photos: 'square', mode: 'parametric', format: 'stl', scaled: true },
  'capability-relief-reconstruction': { ...RELIEF, says: [/^The shape was made by the route relief, as you chose\.$/] },
  'route-relief': { ...RELIEF, says: [/^The shape was made by the route relief, as you chose\.$/] },
  'notice-relief-finished': { ...RELIEF, says: [/undercuts, side walls, and the back were not recovered/] },
  // The job waits until the user has chosen, and says what the shapes assume.
  'notice-relief-shape-choice': { ...RELIEF, stops: /^awaiting-choice\n.*equally strong light/ },
  'notice-relief-stack-flat': { ...RELIEF, photos: 'flat', ways: undefined, measured: undefined, stops: /The relief is flat or curves in one direction only.*Take photos from several sides/, also: [{ photos: 'one-way' }] },
  'notice-relief-stack-unfit': { ...RELIEF, photos: 'unequal', ways: undefined, measured: undefined, stops: /Take them again with equally strong lights at differing heights/, also: [{ photos: 'ring' }] },
  'route-sparse-view': shaped('few', 'sparse-view'),
  'route-measured': shaped('dense', 'measured'),
  'notice-silhouette-carving': shaped('wide', 'sparse-view', { says: [/^Hollows that no outline shows stay filled, unless a depth sensor saw them\.$/] }),
  // The last photograph shows another object, and one from the side contradicts what was invented.
  'notice-secondary-view-mismatch': shaped('stray', 'sparse-view', { says: [/than the solid would|overlap by only/, /could not be found/] }),
  // The photographs look from almost one place, and in the other set nothing can be recognised.
  'notice-dense-registration-insufficient': shaped('narrow', 'sparse-view', { stops: /^awaiting-choice\n.*(degrees apart|measuring needs \d+)/, ways: [GENERATED], also: [{ photos: 'plain', stops: /^awaiting-choice\n.*too little of the same places/ }] }),
  'multi-view-parametric': { photos: 'sides', mode: 'parametric', format: 'stl', unscaled: true, depth: null, measured: 60 },
  'multi-view-hybrid': { photos: 'topped', outlined: 4, mode: 'hybrid', format: 'stl', unscaled: true, depth: null, measured: 60 },
  'notice-hybrid-with-one-marked-view': { photos: 'topped', outlined: 1, mode: 'hybrid', format: 'stl', unscaled: true, open: true, says: [/^Only one photo carries a marking, so an offset of the part along its line of sight cannot be checked\.$/] },
  'notice-exact-export-without-exact-surfaces': { ...LEFT_OUT, also: [{ ...RELIEF, format: 'step', gives: '3mf', says: LEFT_OUT.says }, { mode: 'hybrid', regions: [[0.3, 0.3], [0.5, 0.3], [0.5, 0.7], [0.3, 0.7]], open: true, says: [/exact/] }] },
  'notice-signal-condition-refused': { photos: 'faint', mode: 'organic', format: 'stl', stops: /contrast.*(measure|again)/ },
  // The two printed markers give the photographs their cameras, the measurement is between two of their corners, and the object is never built.
  'notice-measurement-provisional': { photos: 'conflict', mode: 'organic', format: 'stl', open: true, trial: { reconstructionExhausts: true }, marked: { millimetres: 218.9, spots: CORNERS }, stops: /the scale is provisional until the object is built/ },
  // No decoder gets the memory of a photograph: one alone is rejected, and of several those after the first are kept, since its decoder may still hold what they lack.
  'notice-image-rejected-for-resources': { photos: 'large', mode: 'organic', format: 'stl', unscaled: true, open: true, trial: { memory: 100_000 }, stops: /refused an allocation of \d+ bytes/ },
  'notice-image-needs-restart': { photos: 'few', mode: 'organic', format: 'stl', unscaled: true, open: true, trial: { memory: 100_000 }, stops: /restart the application, and the image is decoded/ },
  // The user fetches the neural component, whose weight then exhausts memory, and the weight-free one takes its place.
  'notice-weight-gives-way-to-weight-free': { mode: 'organic', format: 'stl', unscaled: true, open: true, component: 'triposr', trial: { weights: ['serve', 'serve'], weightExhausts: true }, fetches: true, says: [/^triposr needed more memory than this device has free/] },
  'notice-signal-invalid': { mode: 'organic', format: 'stl', side: 0, stops: /the target has no declared size: enter the side/, also: [{ ...MARKED, side: undefined, marked: { millimetres: 0, spots: SPOTS }, stops: /the length is not above zero: enter it in millimetres/ }] },
  'notice-signals-conflict': { photos: 'conflict', mode: 'organic', format: 'stl', stops: /two signals of the scale disagree by \d+%/ },
  'notice-focal-length-unfit': { photos: 'frontal', mode: 'organic', format: 'stl', stops: /take one that shows it larger, and at a slant of about 45 degrees/ },
  // A part that is said to be this deep would show its side walls.
  'notice-side-wall-shift': { mode: 'parametric', format: 'stl', depth: 150, stops: /The photo shows side walls of the part.*from farther away/ },
  'notice-batch-without-valid-image': { photos: 'broken', mode: 'organic', format: 'stl', unscaled: true, stops: /^failed\n(?=.*broken-00)(?=.*broken-01)/s },
  'state-failed': { mode: 'hybrid', format: 'stl', stops: /^failed\n/ },
  'state-artefact-evicted': EVICTED,
  'notice-artefact-evicted': EVICTED,
  'state-storage-exhausted': EXHAUSTED,
  'notice-storage-exhausted': { ...EXHAUSTED, ways: ['Free storage'], ends: /^storage-exhausted\n|^no job yet/ },
  // The place that takes the finished file refuses it.
  'notice-delivery-failed': { mode: 'organic', format: 'stl', refuses: 'delivery', stops: /The file could not be (saved|handed over).*: |nothing was saved in .*Documents: /, open: true },
  'state-storage-error': REFUSED,
  'notice-storage-error': REFUSED,
  'state-halted': HALTED,
  'notice-clean-halt': HALTED,
  'notice-exact-export-failed': UNEXPORTED,
  // A blend keeps its name, and a mesh does not hold its surface.
  'notice-faceted-features': { mode: 'parametric', format: 'stl', trial: { further: [{ fillet: 0.2 }, { chamfer: 0.2 }] }, says: [/^A mesh of the part only approximates the curved surfaces of: .*fillet 1, chamfer 2/] },
  // No edge of the part has room for so large a radius.
  'notice-parametric-compile-failed': { mode: 'parametric', format: 'stl', trial: { further: [{ fillet: 100 }] }, stops: /^failed\n.*fillet 1/ },
  // The photographs of the damaged job are asked for again.
  'notice-manifests-unreadable': { mode: 'parametric', format: 'stl', loses: 'records', again: /^no job yet\nThe record of your last job is damaged.*Choose its photographs again/ },
  // Only a running job can be cancelled.
  'state-running': { mode: 'organic', format: 'stl', cancel: true, stops: /^cancelled/ },
  'state-timed-out': STALLED,
  'notice-stage-timed-out': { ...STALLED, ways: [TWICE], open: true },
  // The job is deleted only after a second question.
  'notice-reclaim-list-opened': { mode: 'organic', format: 'stl', ways: ['Free storage', 'Delete this job with its photographs and files', 'Delete it for good'], offers: [/^Delete this job with its photographs and files: [\d.]+ MB, of which nothing else needs [\d.]+ MB$/], open: true, ends: /^no job yet/ },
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
  'state-cancelled': { mode: 'organic', format: 'stl', cancel: true, stops: /^cancelled/, ways: ['Try again'] },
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
  // Each route has a log of its own, and the exact kernel runs for the first.
  'stage-export': { mode: 'parametric', format: 'step', logged: true, also: [{ format: '3mf' }] },
  'stage-ingestion-and-masking': { mode: 'organic', format: 'stl', logged: true },
  'stage-camera-and-scale-calibration': shaped('dense', 'measured', { logged: true }),
  'stage-geometry-reconstruction': shaped('few', 'sparse-view', { logged: true }),
  'stage-solidifying-and-printability': { ...RELIEF, logged: true },
  'capability-click-guided-masking': { mode: 'organic', format: 'stl', marks: [[0.03, 0.03, true]], differs: { marks: [] } },
};
// How the content of each format begins or is laid out, so that a file of another kind is no pass.
const HOLDS = {
  '3mf': (file) => file.subarray(0, 4).toString('latin1') === 'PK\u0003\u0004',
  stl: (file) => file.length > 84 && file.length === 84 + 50 * file.readUInt32LE(80),
  step: (file) => file.subarray(0, 13).toString('latin1') === 'ISO-10303-21;' && file.includes('MANIFOLD_SOLID_BREP'),
};

/** The two ends of the widest row of an object in a picture, as shares of its sides, and the share of the row between them. They lie a little inside, since a screen shows the picture smaller than it is. `red` gives the red of a place, and the corner shows the background. */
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
  const [left, right, row] = [best[0] + 3, best[1] - 2, (best[2] + 0.5) / height];
  // The places are the middles of pixels, and the object reaches from the edge of the first to the edge of the last.
  return { ends: [[(left + 0.5) / width, row], [(right + 0.5) / width, row]], share: (right - left) / (best[1] + 1 - best[0]) };
}

/** The same in the picture that the application wrote as a BMP file of 24 bits, whose lowest row comes first. */
function endsIn(file) {
  const [width, height] = [file.readUInt32LE(18), file.readUInt32LE(22)];
  const row = Math.ceil((width * 3) / 4) * 4;
  return widest(width, height, (x, y) => file[file.readUInt32LE(10) + (height - 1 - y) * row + x * 3 + 2]);
}

/** Runs in the page, and gives the same for the picture that it shows. */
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

// The picture in which the ends are picked, as `crates/application/src/object.rs` draws it.
const DRAWN = Object.fromEntries(['SIDE', 'FILLED', 'AWAY'].map((name) => {
  const found = new RegExp(`^const ${name}: \\w+ = ([\\d.]+);`, 'm').exec(readFileSync(join(ROOT, 'crates/application/src/object.rs'), 'utf8'));
  if (!found) throw new Error(`object.rs no longer says ${name}`);
  return [name, Number(found[1])];
}));

/** The distance in millimetres between the places of a binary STL file's solid that show at two places of the picture from the front, which looks along the second axis with the third upwards. Ends that a user picks need not lie at one depth, so no side of the solid's box says how far they are apart. */
function apart(file, ends) {
  const corners = Array.from({ length: file.readUInt32LE(80) * 3 }, (_, corner) => {
    const at = 84 + 50 * Math.floor(corner / 3) + 12 + 12 * (corner % 3);
    return [0, 1, 2].map((axis) => file.readFloatLE(at + 4 * axis));
  });
  const low = [0, 1, 2].map((axis) => corners.reduce((least, corner) => Math.min(least, corner[axis]), Infinity));
  const high = [0, 1, 2].map((axis) => corners.reduce((most, corner) => Math.max(most, corner[axis]), -Infinity));
  const size = high.map((value, axis) => value - low[axis]);
  const middle = high.map((value, axis) => (value + low[axis]) / 2);
  const diagonal = Math.hypot(...size);
  const away = DRAWN.AWAY * diagonal;
  const focal = (DRAWN.FILLED * DRAWN.SIDE * (DRAWN.AWAY - 0.5) * diagonal) / Math.max(size[0], size[2]);
  // Right, down and into the picture.
  const local = corners.map(([x, y, z]) => [x - middle[0], middle[2] - z, y - middle[1] + away]);
  const half = DRAWN.SIDE / 2;
  const points = ends.map((place) => {
    const [u, v] = place.map((share) => (Math.floor(share * DRAWN.SIDE) + 0.5 - half) / focal);
    let depth = Infinity;
    for (let first = 0; first < local.length; first += 3) {
      // Where the ray of the pixel, which reaches `depth` at (u depth, v depth, depth), meets the triangle.
      const flat = local.slice(first, first + 3).map(([x, y, z]) => [x / z - u, y / z - v, z]);
      const [a, b, c] = flat;
      const shares = [[b, c], [c, a], [a, b]].map(([p, q]) => p[0] * q[1] - p[1] * q[0]);
      const whole = shares[0] + shares[1] + shares[2];
      if (whole === 0 || shares.some((share) => share / whole < 0)) continue;
      depth = Math.min(depth, whole / (shares[0] / a[2] + shares[1] / b[2] + shares[2] / c[2]));
    }
    if (!Number.isFinite(depth)) throw new Error(`no solid shows at ${place.join(', ')} of the picture from the front`);
    return [...place.map((share) => ((share * DRAWN.SIDE - half) * depth) / focal), depth];
  });
  return Math.hypot(...points[0].map((value, axis) => value - points[1][axis]));
}

/** What is wrong with the log of a job that has its file: the five stages must stand in it in their order, but for the fourth where the exact kernel builds the part itself (`A-012`), each in a boundary of its own that ended before the next one began. Every heavy stage and the exact export need one of the target's kind, and a printable export may run in a thread. */
function astray(log, kind, format) {
  const stages = log.flatMap((line, at) => {
    const [, id, stage, written] = LAUNCHED.exec(line) ?? [];
    return stage === undefined || stage === 'image-decoding' ? [] : [{ at, id, stage, written }];
  });
  const run = STAGES.filter((stage) => !(format === 'step' && stage === 'solidifying-and-printability'));
  const first = run.map((stage) => stages.findIndex((launch) => launch.stage === stage));
  if (first.some((at, stage) => at < 0 || at < (first[stage - 1] ?? 0))) return `the stages are not ${run.join(', ')} in their order, but: ${stages.map(({ stage }) => stage).join(', ')}`;
  for (const [number, { at, id, stage, written }] of stages.entries()) {
    const kinds = stage === 'export' && written !== 'step' ? [kind, 'thread'] : [kind];
    const said = (word) => log.findIndex((line) => kinds.some((own) => line.startsWith(`boundary ${id} ${word} ${own}`)));
    const [started, ended] = [said('started'), said('ended')];
    const next = stages[number + 1]?.at ?? log.length;
    if (!(at < started && started < ended && ended < next)) return `${stage} has no ${kind} of its own that ended before the next stage began: ${log.join('; ')}`;
  }
  const exact = stages.filter(({ written }) => written === 'step').length;
  return (exact > 0) === (format === 'step') ? undefined : `${exact} boundaries ran the exact kernel for a file in the format ${format}`;
}

/** A PNG file of a dark square on grey, so that masking finds an object and the job goes on to store what it makes of the photograph. */
function squared(width, height) {
  const chunk = (name, content) => {
    const named = Buffer.concat([Buffer.from(name), content]);
    const [length, sum] = [Buffer.alloc(4), Buffer.alloc(4)];
    length.writeUInt32BE(content.length);
    sum.writeUInt32BE(crc32(named));
    return Buffer.concat([length, named, sum]);
  };
  const header = Buffer.from([0, 0, 0, 0, 0, 0, 0, 0, 8, 0, 0, 0, 0]);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  // Each row begins with the number of its filter, which is none.
  const rows = Buffer.alloc((width + 1) * height, 128);
  for (let row = 0; row < height; row += 1) {
    rows[row * (width + 1)] = 0;
    // The middle third of each side.
    if (row >= height / 3 && row < (2 * height) / 3) rows.fill(40, row * (width + 1) + 1 + Math.ceil(width / 3), row * (width + 1) + 1 + Math.floor((2 * width) / 3));
  }
  return Buffer.concat([Buffer.from('\x89PNG\r\n\x1a\n', 'latin1'), chunk('IHDR', header), chunk('IDAT', deflateSync(rows)), chunk('IEND', Buffer.alloc(0))]);
}

let rendered;
let large;

/** Renders sets of photographs into a folder that lasts as long as this process. */
function sets(...which) {
  const folder = mkdtempSync(join(tmpdir(), 'photographs-'));
  process.once('exit', () => rmSync(folder, { recursive: true, force: true }));
  execFileSync('cargo', ['run', '--quiet', '--release', '--locked', '-p', 'recon-testkit', '--bin', 'parity_photographs', '--', folder, ...which], { cwd: ROOT, stdio: ['ignore', 2, 2] });
  const listed = JSON.parse(readFileSync(join(folder, 'sets.json'), 'utf8'));
  return { folder, rendered: Object.fromEntries(Object.entries(listed).map(([key, { files, sides, regions }]) => [key, { files: files.map((file) => join(folder, file)), sides, outlines: regions }])) };
}

/** What makes a file as `made` does, with the least memory of this kind of device for a job that is to be bounded. */
const bounded = (device, made) => (asked, side) => {
  if (!asked.bounded) return made(asked, side);
  const { limit, times } = BENCHMARK.minimum_memory[device];
  const memory = LIMITS[limit].value * times;
  return made({ ...asked, trial: { ...asked.trial, memory }, memory }, side);
};

/** The photographs of a set by its name: their files, the sides that they show, and the outlines of the regions that are to have exact faces. */
function photographs(name) {
  if (name === undefined) return MARKER;
  if (name.startsWith('baseline/')) {
    large ??= sets('baseline').rendered;
    return large[name.slice('baseline/'.length)];
  }
  if (rendered === undefined) {
    const made = sets();
    const { folder } = made;
    ({ rendered } = made);
    // One file ends early, and the other is no image.
    const broken = ['broken-00.png', 'broken-01.png'].map((file) => join(folder, file));
    writeFileSync(broken[0], readFileSync(PHOTOGRAPH).subarray(0, 2000));
    writeFileSync(broken[1], 'This is no image.');
    const [heavy, large] = ['heavy.png', 'large.png'].map((file) => join(folder, file));
    // Bytes that repeat nowhere, since a store that holds equal chunks once would keep a run of zeros in next to no room.
    writeFileSync(heavy, Buffer.concat([readFileSync(PHOTOGRAPH), randomBytes(2 * ROOM)]));
    writeFileSync(large, squared(4000, 3000));
    for (const [name, file] of [['heavy', heavy], ['large', large]]) rendered[name] = { files: [file], sides: [], outlines: [] };
    rendered.broken = { files: broken, sides: [], outlines: [] };
  }
  return rendered[name];
}

/** What a driver does for a job. `corners` holds the photograph and the place of each corner of a region. */
function given(asked) {
  const { files, sides, outlines } = photographs(asked.photos);
  const drawn = [...(asked.regions ? [asked.regions] : []), ...outlines.slice(0, asked.outlined ?? 0)];
  return { ...asked, unscaled: asked.unscaled ?? false, within: asked.within ?? 1_800_000, files, sides, corners: drawn.flatMap((region, photo) => region.map((place) => [photo, place])) };
}

/** Runs what a fixture asks, and then each further job that differs from it as `also` says. */
async function job(made, asked, kind) {
  for (const more of [{}, ...(asked.also ?? [])]) {
    const result = await single((own, side) => made(given(own), side), { ...asked, ...more }, kind);
    if (!result.passed) return result;
  }
  return { passed: true };
}

// One fixture for every route, and one for an exact file.
const ROUTES = ['route-single-image', 'route-relief', 'route-sparse-view', 'route-measured', 'mode-parametric', 'multi-view-parametric', 'multi-view-hybrid', 'format-step'];

/** Runs the job of every route, and names those that fail. */
async function everyRoute(made, kind) {
  const failed = [];
  for (const identifier of ROUTES) {
    const { passed, why } = await job(made, JOBS[identifier], kind).catch((error) => ({ passed: false, why: String(error) }));
    if (!passed) failed.push(`${identifier}: ${why}`);
  }
  return failed.length === 0 ? { passed: true } : { passed: false, why: failed.join('; ') };
}

/** Runs one job. `made(asked, side)` makes the file of one job in a fresh application, whose markers are said to have that side, and gives its name, its content, and what the page said, or the state that the page shows instead. `before` is the state in which the user chose the first of the ways that the fixture names, `offered` the words of each, and `log` what the application noted of its boundaries, which are of this kind. A fixture may say with `refuses` that storage takes no write or has too little space, and with `loses` that the finished job's files or its records are gone, after which `again` is what the application shows when it is opened again. */
async function single(made, asked, kind) {
  const small = await made(asked, asked.side ?? 60);
  const stopped = asked.ways ? small.before : small.state;
  if (asked.stops && !asked.stops.test(stopped ?? '')) return { passed: false, why: `the job ends with: ${stopped ?? 'a file'}` };
  if (asked.ends && !asked.ends.test(small.state ?? '')) return { passed: false, why: `the job ends with: ${small.state ?? 'a file'}` };
  if (asked.again && !asked.again.test(small.again ?? '')) return { passed: false, why: `the application opened again shows: ${small.again}` };
  const finishes = !asked.open && (asked.ways !== undefined || !asked.stops);
  if (finishes && small.state !== undefined) return { passed: false, why: small.state };
  if (asked.still && small.changed !== false) return { passed: false, why: 'what the job stored changes after it was cancelled' };
  const format = asked.gives ?? asked.format;
  if (finishes && (small.name !== `solid.${format}` || !HOLDS[format](small.file))) return { passed: false, why: `${small.name} is misnamed or no ${format} file` };
  const silent = (said, wanted = []) => wanted.find((sentence) => !said.some((line) => sentence.test(line)));
  const missing = silent([...(small.state ?? '').split('\n'), ...(small.said ?? [])], asked.says) ?? silent(small.offered ?? [], asked.offers);
  if (missing) return { passed: false, why: `nothing like ${missing} is among: ${[small.state, ...(small.said ?? []), ...(small.offered ?? [])].join(' ')}` };
  if (asked.download) {
    const unnamed = silent([small.downloaded ?? ''], FAILED_DOWNLOADS);
    if (unnamed) return { passed: false, why: `the failed download shows nothing like ${unnamed}: ${small.downloaded}` };
    const unoffered = ['first', 'second'].filter((weight) => !small.retries.some((words) => words.toLowerCase().includes(`trial/${weight}@int8`)));
    if (unoffered.length > 0) return { passed: false, why: `opened again, the application offers no retry of ${unoffered}: ${small.retries}` };
    // One request for each weight that the user asked for, and none of the application's own, also after it was opened again (A-118).
    if (small.requests.some((count) => count !== 2)) return { passed: false, why: `the registry was asked ${small.requests.join(' and then ')} times for two weights` };
  }
  if (asked.rounded) {
    // Each rounded edge has a face of its own on the surface of a cylinder.
    const faces = small.file.toString('latin1').match(/CYLINDRICAL_SURFACE\s*\(/g)?.length ?? 0;
    if (faces !== asked.rounded) return { passed: false, why: `the file has ${faces} rounded edges, and the part ${asked.rounded}` };
  }
  if (asked.logged) {
    const wrong = astray(small.log, kind, asked.format);
    if (wrong) return { passed: false, why: wrong };
  }
  // Only an STL file's solid is read here, and a job that gives another format is measured to be given a scale.
  if (asked.measured && format === 'stl') {
    const { ends, share } = small.picked;
    const [length, typed] = [apart(small.file, ends), asked.measured * share];
    if (Math.abs(length / typed - 1) > 0.02) return { passed: false, why: `the picked places are ${length} mm apart, and were measured as ${typed} mm; the solid's sides are ${sides(small.file).join(' and ')} mm` };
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

/** Runs each fixture and prints what `scripts/parity.py` reads. `kind` is what the target runs a stage in: a worker, a process, or a thread. `own` holds the fixtures that a target runs in its own way, and `abreast` is how many run at a time. A fixture that has no script has failed, with that as its reason. */
async function report(identifiers, made, kind, versions, own = {}, abreast = 1) {
  const results = {};
  const run = async (identifier) => {
    if (identifier in own) return own[identifier]();
    if (identifier in JOBS) return job(made, JOBS[identifier], kind);
    return { passed: false, why: 'the driver has no script for this fixture' };
  };
  const waiting = [...identifiers];
  const work = async () => {
    for (let identifier = waiting.shift(); identifier !== undefined; identifier = waiting.shift()) {
      // A fixture can wait many minutes for a state, and the report comes only at the end, so standard error says which one runs.
      process.stderr.write(`parity: ${identifier} runs\n`);
      const begun = Date.now();
      results[identifier] = await run(identifier).catch((error) => ({ passed: false, why: String(error) }));
      const { passed, why = '' } = results[identifier];
      process.stderr.write(`parity: ${identifier} after ${Math.round((Date.now() - begun) / 1000)} s ${passed ? 'passed' : `failed: ${String(why).replace(/\s+/g, ' ').slice(0, 4000)}`}\n`);
    }
  };
  await Promise.all(Array.from({ length: abreast }, work));
  process.stdout.write(`${JSON.stringify({ versions: versions(), values: {}, results })}\n`);
}

/** Judges the list of licences that a page shows, as `name: licence` and the texts of the first component, by the one of the bundle in `folder`. */
function licences(folder, names, texts) {
  const listed = JSON.parse(readFileSync(join(folder, 'willeme/licences.json'), 'utf8'));
  const wanted = listed.map(({ name, licence }) => (licence ? `${name}: ${licence}` : name));
  const lacking = wanted.filter((name) => !names.includes(name));
  if (listed.length === 0 || lacking.length > 0) return { passed: false, why: `the list of licences lacks ${lacking.join(', ') || 'every component'}` };
  const words = (text) => text.replace(/\s+/g, ' ').trim();
  const untold = Object.entries(listed[0].texts).filter(([, text]) => !words(texts).includes(words(text)));
  return untold.length === 0 ? { passed: true } : { passed: false, why: `${listed[0].name} is listed without its ${untold.map(([file]) => file).join(', ')}` };
}

/** A program that runs `command` with whatever it is given, where the system gives all its processes together no more than `memory` bytes, and what takes the limit away again once they have ended. Only Linux limits a tree of processes that way. */
let groups = 0;
function confined(memory, command) {
  if (memory === undefined || process.platform !== 'linux') return { program: command, release: () => {} };
  const group = `/sys/fs/cgroup/parity-${process.pid}-${groups += 1}`;
  execFileSync('sudo', ['-n', 'sh', '-c', `mkdir ${group} && echo ${memory} > ${group}/memory.max && echo 0 > ${group}/memory.swap.max`]);
  const program = join(mkdtempSync(join(tmpdir(), 'confined-')), 'program');
  writeFileSync(program, `#!/bin/sh\necho $$ | sudo -n tee ${group}/cgroup.procs > /dev/null\nexec '${command}' "$@"\n`, { mode: 0o755 });
  const release = () => {
    // A program that has ended leaves the group a moment later.
    execFileSync('sudo', ['-n', 'sh', '-c', `for turn in $(seq 100); do rmdir ${group} 2> /dev/null && exit; sleep 0.1; done; rmdir ${group}`], { stdio: ['ignore', 2, 2] });
    rmSync(join(program, '..'), { recursive: true, force: true });
  };
  return { program, release };
}

/** Whether one of these fixtures needs the test build, by the faults that its job names. */
const faulted = (identifiers) => identifiers.some((identifier) => JOBS[identifier]?.trial !== undefined);

/** The folder of the test build for a target, which only a fixture that names faults needs. */
let faulty;
function faults(target) {
  faulty ??= execFileSync('python3', [join(ROOT, 'scripts/build_faulty.py'), target], { cwd: ROOT, encoding: 'utf8', stdio: ['ignore', 'pipe', 2] }).trim().split('\n').pop();
  return faulty;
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

module.exports = { bounded, ENDS, ROOM, ROOT, changes, confined, endsIn, everyRoute, faulted, faults, given, job, licences, report, stored };
