// The page that the desktop shell and the web application share. It only hands the user's choices to the application and shows what comes back (A-025).
const application = window.__TAURI__.core;

const element = (id) => document.getElementById(id);
const show = (text) => { element('status').textContent = text; };

const numberOf = (id) => (element(id).value === '' ? null : Number(element(id).value));
let marks = [];

/** Shows each photograph, on which a click marks the object or the background. */
element('photos').addEventListener('change', () => {
  marks = [];
  const views = [...element('photos').files].map((file, photo) => {
    const view = document.createElement('div');
    const image = document.createElement('img');
    view.className = 'view';
    image.alt = file.name;
    image.src = URL.createObjectURL(file);
    image.addEventListener('load', () => URL.revokeObjectURL(image.src), { once: true });
    image.addEventListener('click', ({ offsetX, offsetY }) => {
      const foreground = document.querySelector('input[name=mark]:checked').value === 'object';
      const place = [offsetX / image.clientWidth, offsetY / image.clientHeight].map((share) => Math.min(Math.max(share, 0), 1));
      marks.push({ photo, place, foreground });
      const dot = document.createElement('i');
      dot.classList.toggle('background', !foreground);
      dot.style.left = `${place[0] * 100}%`;
      dot.style.top = `${place[1] * 100}%`;
      view.append(dot);
    });
    view.append(image);
    return view;
  });
  element('views').replaceChildren(...views);
  element('marking').hidden = views.length === 0;
});

element('unmark').addEventListener('click', () => {
  marks = [];
  for (const dot of element('views').querySelectorAll('i')) dot.remove();
});

let made = element('format').value;

function clear() {
  element('export').hidden = true;
  element('said').replaceChildren();
  element('ways').replaceChildren();
}

/** Shows how a job stands, and a button for each thing that the user can do about it. */
function report(job) {
  clear();
  show([job.state, job.diagnostic].filter(Boolean).join('\n'));
  element('said').replaceChildren(...job.said.map((sentence) => Object.assign(document.createElement('li'), { textContent: sentence })));
  element('ways').replaceChildren(...job.ways.map(({ action, words }) => {
    const button = Object.assign(document.createElement('button'), { type: 'button', textContent: words });
    button.addEventListener('click', async () => {
      clear();
      show('Working.');
      try {
        if (action === 'export-stl') made = 'stl';
        report(await application.invoke('take', { action }));
      } catch (reason) {
        show(String(reason));
      }
    });
    return button;
  }));
  element('export').hidden = job.state !== 'completed';
}

element('job').addEventListener('submit', async (event) => {
  event.preventDefault();
  clear();
  made = element('format').value;
  show('Working.');
  const photos = await Promise.all([...element('photos').files].map(async (file) => ({ name: file.name, file: [...new Uint8Array(await file.arrayBuffer())] })));
  const printer = Object.fromEntries(['wallMin', 'overhangMax', 'bodiesMax', 'toppleMin'].map((id) => [id, numberOf(id)]));
  try {
    const job = await application.invoke('submit', { photos, choices: { mode: element('mode').value, route: element('route').value || null, format: element('format').value, depth: numberOf('depth'), markerSide: numberOf('marker'), markerLevel: element('level').checked, marks, printer, component: element('component').value || null } });
    report(job);
  } catch (reason) {
    show(String(reason));
  }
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
    show(`Saved as ${await application.invoke('export', { name: `solid.${made}` })}`);
  } catch (reason) {
    show(String(reason));
  }
});
