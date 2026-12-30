// The web application's transport: the page talks to the orchestrator's worker, and offers the calls that the desktop shell's page finds in Tauri.
const worker = new Worker(new URL('worker.js?role=app', import.meta.url), { type: 'module' });
const waiting = new Map();
let next = 0;

worker.onmessage = ({ data }) => {
  const call = waiting.get(data.id);
  if (call === undefined) return;
  waiting.delete(data.id);
  if (data.error === undefined) call.resolve(data.result);
  else call.reject(new Error(data.error));
};

const ask = (command, given) => new Promise((resolve, reject) => {
  next += 1;
  waiting.set(next, { resolve, reject });
  worker.postMessage({ id: next, command, given });
});

window.__TAURI__ = {
  core: {
    invoke: async (command, given) => {
      const result = await ask(command, given);
      if (command !== 'export') return result;
      const link = document.createElement('a');
      link.href = URL.createObjectURL(new Blob([result]));
      link.download = given.name;
      link.click();
      URL.revokeObjectURL(link.href);
      return given.name;
    },
  },
};
