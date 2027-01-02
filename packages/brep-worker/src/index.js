// What the exact worker offers to `crates/brep-web`: one call that loads the kernel, and the solids that it builds.
import { setOC } from 'replicad';
import { digest, load, pick } from './loader.js';
import { NEEDED, Solid } from './solid.js';

export { pick };

/** The version of the messages that `solid.js` understands, as `BRIDGE` of `crates/cad-ir` gives it. */
const BRIDGE = { major: 1, minor: 0 };

/** Loads the kernel and gives its identity as text, with the reason why a picked kernel was refused if one was, a function that starts a solid, and one that says how many bytes the kernel's memory has, which never shrinks. */
export async function open(pins) {
  const { kernel, files, picked, refused } = await load(pins, (started) => NEEDED.filter((name) => started[name] === undefined));
  setOC(kernel);
  const identity = {
    kernel: 'replicad',
    // A rebuilt kernel may carry a marker of its own, which every export reports.
    version: `replicad 1.2.2 with replicad-opencascadejs ${picked ? 'picked by the user' : '1.2.1'}${kernel.photoToSolidMarker ? ` ${kernel.photoToSolidMarker}` : ''}`,
    bridge: BRIDGE,
    digest: await digest(files.module),
    payload: files.module.byteLength + files.loader.byteLength,
    boundary: 'worker',
    refused,
  };
  return { identity: JSON.stringify(identity), solid: () => new Solid(), memory: () => kernel.wasmMemory.buffer.byteLength };
}
