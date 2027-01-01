// The page that the desktop shell and the web application share. It only hands the user's choices to the application and shows what comes back (A-025).
const application = window.__TAURI__.core;

const element = (id) => document.getElementById(id);
const show = (text) => { element('status').textContent = text; };

const numberOf = (id) => (element(id).value === '' ? null : Number(element(id).value));
let marks = [];
let regions = new Map();
let rectangle = [];
let lengths = [];
let ends = [];

/** The place of a click on an image as shares of its sides, and a dot there. */
function clicked(view, image, { offsetX, offsetY }, kind) {
  const place = [offsetX / image.clientWidth, offsetY / image.clientHeight].map((share) => Math.min(Math.max(share, 0), 1));
  const dot = document.createElement('i');
  dot.className = kind;
  dot.style.left = `${place[0] * 100}%`;
  dot.style.top = `${place[1] * 100}%`;
  view.append(dot);
  return place;
}

// The sides of the object that a photograph can show, by the names that the application reads.
const SIDES = [['', 'no side in particular'], ['front', 'the front'], ['back', 'the back'], ['left', 'the left side'], ['right', 'the right side'], ['above', 'the top, with the front at the bottom'], ['below', 'the underside, with the front at the top']];

function forget() {
  marks = [];
  regions = new Map();
  rectangle = [];
  lengths = [];
}

/** The marked rectangle as the application reads it, or null where none was marked. */
function markedRectangle() {
  if (rectangle.length === 0) return null;
  const [{ photo }] = rectangle;
  if (rectangle.length !== 4 || rectangle.some((corner) => corner.photo !== photo) || numberOf('ratio') === null) throw new Error('Mark the four corners of the rectangle on one photograph, and enter the ratio of its sides.');
  return { photo, corners: rectangle.map(({ place }) => place), sideRatio: numberOf('ratio') };
}

/** The marked length, or null. The first click on a photograph is one end, and the second click the other. */
function markedLength() {
  if (lengths.length === 0) return null;
  const photos = [...new Set(lengths.map(({ photo }) => photo))];
  const [first, second] = photos.map((photo) => lengths.filter((spot) => spot.photo === photo));
  if (photos.length !== 2 || first.length !== 2 || second.length !== 2 || numberOf('marked') === null) throw new Error('Mark both ends of the length on two photographs, and enter it.');
  return { millimetres: numberOf('marked'), ends: [[first[0], second[0]], [first[1], second[1]]] };
}

/** Shows each photograph, on which a click marks the object or the background. */
element('photos').addEventListener('change', () => {
  forget();
  const views = [...element('photos').files].map((file, photo) => {
    const view = document.createElement('div');
    const image = document.createElement('img');
    view.className = 'view';
    image.alt = file.name;
    const side = document.createElement('select');
    side.append(...SIDES.map(([value, words]) => new Option(words, value)));
    const seen = Object.assign(document.createElement('label'), { textContent: `Photograph ${photo + 1} shows ` });
    seen.append(side);
    image.src = URL.createObjectURL(file);
    image.addEventListener('load', () => URL.revokeObjectURL(image.src), { once: true });
    image.addEventListener('click', (event) => {
      const kind = document.querySelector('input[name=mark]:checked').value;
      const place = clicked(view, image, event, kind);
      if (kind === 'region') regions.set(photo, [...(regions.get(photo) ?? []), place]);
      else if (kind === 'rectangle') rectangle.push({ photo, place });
      else if (kind === 'length') lengths.push({ photo, place });
      else marks.push({ photo, place, foreground: kind === 'object' });
    });
    view.append(image);
    const shown = document.createElement('div');
    shown.append(view, seen);
    return shown;
  });
  element('views').replaceChildren(...views);
  element('marking').hidden = views.length === 0;
});

element('unmark').addEventListener('click', () => {
  forget();
  for (const dot of element('views').querySelectorAll('i')) dot.remove();
});

let made = '';

/** Runs a job through `work` and shows how it then stands. Meanwhile the form takes no input, and the user can cancel. */
async function run(work) {
  clear();
  show('Working.');
  element('job').inert = true;
  element('cancel').hidden = false;
  try {
    report(await work());
  } catch (reason) {
    show(String(reason));
  } finally {
    element('job').inert = false;
    element('cancel').hidden = true;
  }
}

element('cancel').addEventListener('click', () => application.invoke('cancel', {}).catch((reason) => show(String(reason))));

function clear() {
  element('export').hidden = true;
  element('said').replaceChildren();
  element('ways').replaceChildren();
  element('measuring').hidden = true;
}

/** Shows how a job stands, and a button for each thing that the user can do about it. */
function report(job) {
  clear();
  made = job.format;
  show([job.state, job.diagnostic].filter(Boolean).join('\n'));
  element('said').replaceChildren(...job.said.map((sentence) => Object.assign(document.createElement('li'), { textContent: sentence })));
  element('ways').replaceChildren(...job.ways.map(({ action, words, file }) => {
    const button = Object.assign(document.createElement('button'), { type: 'button', textContent: words });
    button.addEventListener('click', () => {
      if (file !== null) {
        application.invoke('save', { action, name: file }).then(show, (reason) => show(String(reason)));
        return;
      }
      run(() => application.invoke('take', { action }));
    });
    return button;
  }));
  element('export').hidden = job.state !== 'completed';
  if (job.measurable) showObject().catch((reason) => show(String(reason)));
}

/** Shows the solid from the chosen side, to pick the ends of a length on it. */
async function showObject() {
  ends = [];
  const picture = await application.invoke('object', { view: Number(element('side').value) });
  const image = document.createElement('img');
  image.alt = 'The object';
  image.src = URL.createObjectURL(new Blob([Uint8Array.from(picture)], { type: 'image/bmp' }));
  image.addEventListener('load', () => URL.revokeObjectURL(image.src), { once: true });
  image.addEventListener('click', (event) => {
    if (ends.length === 2) return;
    ends.push(clicked(element('object'), image, event, 'region'));
  });
  element('object').replaceChildren(image);
  element('measuring').hidden = false;
}

element('side').addEventListener('change', () => showObject().catch((reason) => show(String(reason))));

element('measure').addEventListener('click', () => {
  if (ends.length < 2 || numberOf('length') === null) {
    show('Click on both ends of the length, and enter it.');
    return;
  }
  const given = { view: Number(element('side').value), places: ends, millimetres: numberOf('length') };
  run(() => application.invoke('measure', given));
});

element('job').addEventListener('submit', (event) => {
  event.preventDefault();
  const printer = Object.fromEntries(['wallMin', 'overhangMax', 'bodiesMax', 'toppleMin'].map((id) => [id, numberOf(id)]));
  const timeLimits = Object.fromEntries(['heartbeat', 'stage', 'exactExport'].map((id) => [id, numberOf(id)]));
  const sides = [...element('views').querySelectorAll('select')].flatMap(({ value }, photo) => (value ? [{ photo, side: value }] : []));
  const choices = { mode: element('mode').value, route: element('route').value || null, format: element('format').value, depth: numberOf('depth'), markerSide: numberOf('marker'), markerLevel: element('level').checked, marks, regions: [...regions].map(([photo, corners]) => ({ photo, corners })), sides, timeLimits, printer, component: element('component').value || null };
  run(async () => {
    Object.assign(choices, { rectangle: markedRectangle(), length: markedLength() });
    const photos = await Promise.all([...element('photos').files].map(async (file) => ({ name: file.name, file: [...new Uint8Array(await file.arrayBuffer())] })));
    return application.invoke('submit', { photos, choices });
  });
});

let offered = [];
const chosen = () => offered.find(({ id }) => id === element('component').value);
const offerDownload = () => { element('download').hidden = chosen()?.stored !== false; };

/** Lists the neural components that this device can hold. A shell that ships none lists none. */
async function listComponents() {
  offered = await application.invoke('components', {});
  const picked = element('component').value;
  const own = offered.map(({ id, stored }) => new Option(stored ? id : `${id} (needs a download)`, id));
  element('component').replaceChildren(element('component').options[0], ...own);
  element('component').value = picked;
  element('components').hidden = offered.length === 0;
  // Each weight whose download failed, by its identifier, which only the user asks for again (A-118).
  element('retries').replaceChildren(...offered.flatMap(({ failed }) => failed).map((weight) => {
    const button = Object.assign(document.createElement('button'), { type: 'button', textContent: `Try the download of ${weight} again` });
    button.addEventListener('click', () => fetched(weight, 'retry', { weight }));
    return button;
  }));
  offerDownload();
}

/** Lets the application fetch what the user asked for, and shows the components as they then stand. */
async function fetched(name, command, given) {
  show(`Downloading ${name}.`);
  try {
    await application.invoke(command, given);
    await listComponents();
    show(`${name} is on this device.`);
  } catch (reason) {
    await listComponents();
    show(String(reason));
  }
}

element('component').addEventListener('change', offerDownload);

element('download').addEventListener('click', () => {
  const { id } = chosen();
  fetched(id, 'download', { id });
});

listComponents().catch((reason) => show(String(reason)));

element('export').addEventListener('click', async () => {
  try {
    show(await application.invoke('export', { name: `solid.${made}` }));
  } catch (reason) {
    show(String(reason));
  }
});

element('storage').addEventListener('click', () => run(() => application.invoke('take', { action: 'storage' })));

element('brought').addEventListener('change', () => {
  const [file] = element('brought').files;
  if (file !== undefined) run(async () => application.invoke('bring', { file: [...new Uint8Array(await file.arrayBuffer())] }));
});

// A job that an earlier run left is shown as it stands.
application.invoke('standing', {}).then((job) => {
  if (job === null || element('status').textContent !== '') return;
  report(job);
}, (reason) => show(String(reason)));

/** Lists every component of the application with its licence, whose texts open below its name (A-044). */
element('licences').addEventListener('click', async () => {
  try {
    const listed = JSON.parse(await application.invoke('licences', {}));
    element('notices').replaceChildren(...listed.map(({ name, licence, texts }) => {
      const component = document.createElement('details');
      const own = Object.entries(texts).flatMap(([file, text]) => [Object.assign(document.createElement('h2'), { textContent: file }), Object.assign(document.createElement('pre'), { textContent: text })]);
      component.append(Object.assign(document.createElement('summary'), { textContent: licence ? `${name}: ${licence}` : name }), ...own);
      return component;
    }));
  } catch (reason) {
    show(String(reason));
  }
});
