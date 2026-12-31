// The page that the desktop shell and the web application share. It only hands the user's choices to the application and shows what comes back (A-025).
const application = window.__TAURI__.core;

const element = (id) => document.getElementById(id);
const show = (text) => { element('status').textContent = text; };

element('job').addEventListener('submit', async (event) => {
  event.preventDefault();
  element('export').hidden = true;
  show('Working.');
  const photos = await Promise.all([...element('photos').files].map(async (file) => ({ name: file.name, file: [...new Uint8Array(await file.arrayBuffer())] })));
  const depth = element('depth').value;
  const marker = element('marker').value;
  const level = element('level').checked;
  try {
    const job = await application.invoke('submit', { photos, choices: { mode: element('mode').value, route: element('route').value || null, format: element('format').value, depth: depth === '' ? null : Number(depth), markerSide: marker === '' ? null : Number(marker), markerLevel: level } });
    show([job.state, job.diagnostic].filter(Boolean).join('\n'));
    element('export').hidden = job.state !== 'completed';
  } catch (reason) {
    show(String(reason));
  }
});

element('export').addEventListener('click', async () => {
  try {
    show(`Saved as ${await application.invoke('export', { name: `solid.${element('format').value}` })}`);
  } catch (reason) {
    show(String(reason));
  }
});
