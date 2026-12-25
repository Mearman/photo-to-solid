// Runs the functions of store.js in a worker, where a browser gives synchronous handles.
import * as store from './store.js';

onmessage = async ({ data: { id, call, parameters } }) => {
  try {
    postMessage({ id, value: await store[call](...parameters) });
  } catch (error) {
    postMessage({ id, error: `${call}: ${error?.name} ${error?.message}` });
  }
};
postMessage({ ready: true });
