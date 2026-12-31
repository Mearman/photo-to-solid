// The page that the desktop shell and the web application share. It only hands the user's choices to the application and shows what comes back (A-025).
const application = window.__TAURI__.core;

const element = (id) => document.getElementById(id);
const show = (text) => { element('status').textContent = text; };

const numberOf = (id) => (element(id).value === '' ? null : Number(element(id).value));
let marks = [];
let regions = new Map();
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

/** Shows each photograph, on which a click marks the object or the background. */
element('photos').addEventListener('change', () => {
  marks = [];
  regions = new Map();
  const views = [...element('photos').files].map((file, photo) => {
    const view = document.createElement('div');
    const image = document.createElement('img');
    view.className = 'view';
    image.alt = file.name;
    image.src = URL.createObjectURL(file);
    image.addEventListener('load', () => URL.revokeObjectURL(image.src), { once: true });
    image.addEventListener('click', (event) => {
      const kind = document.querySelector('input[name=mark]:checked').value;
      const place = clicked(view, image, event, kind);
      if (kind === 'region') regions.set(photo, [...(regions.get(photo) ?? []), place]);
      else marks.push({ photo, place, foreground: kind === 'object' });
    });
    view.append(image);
    return view;
  });
  element('views').replaceChildren(...views);
  element('marking').hidden = views.length === 0;
});

element('unmark').addEventListener('click', () => {
  marks = [];
  regions = new Map();
  for (const dot of element('views').querySelectorAll('i')) dot.remove();
});

let made = element('format').value;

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
  show([job.state, job.diagnostic].filter(Boolean).join('\n'));
  element('said').replaceChildren(...job.said.map((sentence) => Object.assign(document.createElement('li'), { textContent: sentence })));
  element('ways').replaceChildren(...job.ways.map(({ action, words }) => {
    const button = Object.assign(document.createElement('button'), { type: 'button', textContent: words });
    button.addEventListener('click', () => {
      if (action === 'export-stl') made = 'stl';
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
  made = element('format').value;
  const printer = Object.fromEntries(['wallMin', 'overhangMax', 'bodiesMax', 'toppleMin'].map((id) => [id, numberOf(id)]));
  const choices = { mode: element('mode').value, route: element('route').value || null, format: made, depth: numberOf('depth'), markerSide: numberOf('marker'), markerLevel: element('level').checked, marks, regions: [...regions].map(([photo, corners]) => ({ photo, corners })), printer, component: element('component').value || null };
  run(async () => {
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
  const own = offered.map(({ id, stored }) => new Option(stored ? id : `${id} (needs a download)`, id));
  element('component').replaceChildren(element('component').options[0], ...own);
  element('components').hidden = offered.length === 0;
  offerDownload();
}

element('component').addEventListener('change', offerDownload);

element('download').addEventListener('click', async () => {
  const { id } = chosen();
  show(`Downloading ${id}.`);
  try {
    await application.invoke('download', { id });
    await listComponents();
    show(`${id} is on this device.`);
  } catch (reason) {
    show(String(reason));
  }
});

listComponents().catch((reason) => show(String(reason)));

element('export').addEventListener('click', async () => {
  try {
    show(await application.invoke('export', { name: `solid.${made}` }));
  } catch (reason) {
    show(String(reason));
  }
});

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
