// The bridge between the messages of `crates/cad-ir` (its module `exact`) and `replicad`. It only converts: every decision about a part is made in Rust.
import {
  assembleWire, basicFaceExtrusion, cast, getOC, importSTEP, iterTopo, makeCircle, makeFace, makeLine, makeThreePointArc, measureArea, measureVolume, revolution,
} from 'replicad';

/** The parts of the library that the bridge and `replicad` call for it. A kernel without one of them cannot take the shipped one's place. */
export const NEEDED = [
  'BRepAdaptor_Curve',
  'BRepAdaptor_Surface',
  'BRepAlgoAPI_Common',
  'BRepAlgoAPI_Cut',
  'BRepAlgoAPI_Fuse',
  'BRepBndLib',
  'BRepCheck_Analyzer',
  'BRepFilletAPI_MakeChamfer',
  'BRepFilletAPI_MakeFillet',
  'BRepLib',
  'BRepMesh_IncrementalMesh',
  'BRepPrimAPI_MakePrism',
  'BRepPrimAPI_MakeRevol',
  'BRep_Tool',
  'Bnd_Box',
  'ChFi3d_FilletShape',
  'GeomAbs_CurveType',
  'GeomAbs_SurfaceType',
  'STEPControl_Reader',
  'STEPControl_Writer',
];

const list = (point) => [point.X(), point.Y(), point.Z()];

const minus = (a, b) => a.map((part, axis) => part - b[axis]);
const middle = (a, b) => a.map((part, axis) => (part + b[axis]) / 2);

/** Runs `use` on what `make` gives and frees it afterwards. */
function using(made, use) {
  try {
    return use(made);
  } finally {
    made.delete();
  }
}

/** What the library threw, in words. */
function reason(error) {
  if (error instanceof Error) return error.message;
  const described = getOC().getExceptionMessage?.(error);
  return Array.isArray(described) ? described.filter(Boolean).join(': ') : String(error);
}

function edgeOf(trace) {
  if (trace.line) return makeLine(...trace.line);
  if (trace.arc) return makeThreePointArc(...trace.arc);
  return makeCircle(trace.circle.radius, trace.circle.centre, trace.circle.axis);
}

function swept({ loops, motion }) {
  const [outer, ...holes] = loops.map((loop) => assembleWire(loop.map(edgeOf)));
  const face = makeFace(outer, holes);
  if (motion.straight) {
    const vector = new (face.center.constructor)(motion.straight);
    return basicFaceExtrusion(face, vector);
  }
  const { origin, axis, degrees } = motion.round;
  return revolution(face, origin, axis, degrees);
}

function surfaceOf(face) {
  const { GeomAbs_SurfaceType: kinds } = getOC();
  const adaptor = new (getOC().BRepAdaptor_Surface)(face.wrapped, false);
  const axisOf = (shape) => {
    const position = shape.Position();
    return { at: list(position.Location()), along: list(position.Direction()) };
  };
  return using(adaptor, () => {
    switch (adaptor.GetType()) {
      case kinds.GeomAbs_Plane: {
        const { at, along } = axisOf(adaptor.Plane());
        return { plane: { point: at, normal: along } };
      }
      case kinds.GeomAbs_Cylinder: {
        const cylinder = adaptor.Cylinder();
        const { at, along } = axisOf(cylinder);
        return { cylinder: { point: at, axis: along, radius: cylinder.Radius() } };
      }
      case kinds.GeomAbs_Cone: {
        // This kernel does not bind the class of a cone. Two rings of it, a unit apart along its side, tell where it has no radius and how it opens.
        const rings = [0, 1].map((height) => {
          const [near, far] = [0, Math.PI].map((round) => list(adaptor.Value(round, height)));
          const centre = middle(near, far);
          return { centre, arm: minus(near, centre) };
        });
        const longer = rings.map(({ arm }) => arm).sort((one, other) => Math.hypot(...other) - Math.hypot(...one))[0];
        const [low, high] = rings.map(({ arm }) => arm.reduce((sum, part, axis) => sum + part * longer[axis], 0) / Math.hypot(...longer));
        const rise = minus(rings[1].centre, rings[0].centre);
        const [cosine, sine] = [Math.hypot(...rise), high - low];
        const tip = rings[0].centre.map((part, axis) => part - (rise[axis] * low) / sine);
        return { cone: { tip, axis: rise.map((part) => (part / cosine) * Math.sign(sine)), half: [cosine, Math.abs(sine)] } };
      }
      case kinds.GeomAbs_Sphere: {
        const sphere = adaptor.Sphere();
        return { sphere: { centre: axisOf(sphere).at, radius: sphere.Radius() } };
      }
      case kinds.GeomAbs_Torus: {
        // The class of a torus is not bound either, so its measures come from four points of it: the outermost on either side, the innermost, and the uppermost beside the first.
        const at = (round, across) => list(adaptor.Value(round, across));
        const [first, opposite, inner, upper] = [at(0, 0), at(Math.PI, 0), at(0, Math.PI), at(0, Math.PI / 2)];
        const centre = middle(first, opposite);
        const ring = middle(first, inner);
        const up = minus(upper, ring);
        const minor = Math.hypot(...up);
        return { torus: { centre, axis: up.map((part) => part / minor), major: Math.hypot(...minus(ring, centre)), minor } };
      }
      default:
        return 'other';
    }
  });
}

function boundsOf(shape) {
  const oc = getOC();
  return using(new oc.Bnd_Box(), (box) => {
    // The optimal bounds hold the surface itself and neither its poles nor its tolerance.
    oc.BRepBndLib.AddOptimal(shape.wrapped, box, false, false);
    return [list(box.CornerMin()), list(box.CornerMax())];
  });
}

const facesOf = (shape) => shape.faces.map((face) => ({ surface: surfaceOf(face), bounds: boundsOf(face), area: measureArea(face) }));

function toleranceOf(shape) {
  const { BRep_Tool } = getOC();
  let most = 0;
  for (const kind of ['face', 'edge', 'vertex']) {
    for (const part of iterTopo(shape.wrapped, kind)) most = Math.max(most, BRep_Tool.Tolerance(part));
  }
  return most;
}

function courseOf(edge) {
  const { GeomAbs_CurveType: kinds, BRepAdaptor_Curve } = getOC();
  return using(new BRepAdaptor_Curve(edge.wrapped), (curve) => {
    const [first, last] = [curve.FirstParameter(), curve.LastParameter()];
    const at = (share) => list(curve.Value(first + (last - first) * share));
    if (curve.GetType() === kinds.GeomAbs_Line) return { line: { from: at(0), to: at(1) } };
    if (curve.GetType() === kinds.GeomAbs_Circle) {
      const position = curve.Circle().Axis();
      const degrees = Math.min(360, ((last - first) * 180) / Math.PI);
      return { arc: { from: at(0), centre: list(position.Location()), axis: list(position.Direction()), degrees } };
    }
    return { points: Array.from({ length: 65 }, (_, index) => at(index / 64)) };
  });
}

/** One solid under construction. Every method throws an `Error` with the library's own reason. */
export class Solid {
  #shape = null;

  #told(act) {
    try {
      return act();
    } catch (error) {
      throw new Error(reason(error));
    }
  }

  #edges() {
    const edges = this.#shape.edges;
    const beside = edges.map(() => []);
    this.#shape.faces.forEach((face) => {
      for (const edge of face.edges) {
        const number = edges.findIndex((other) => other.isSame(edge));
        if (!beside[number].some((other) => other.isSame(face))) beside[number].push(face);
      }
    });
    return edges.map((edge, number) => ({ edge, number, faces: beside[number] }));
  }

  apply(text) {
    const operation = JSON.parse(text);
    return this.#told(() => {
      if (operation.sweep) {
        const made = swept(operation.sweep);
        const before = this.#shape;
        const join = { union: 'fuse', difference: 'cut', intersection: 'intersect' }[operation.sweep.boolean];
        this.#shape = before === null ? made : before[join](made);
        return;
      }
      const oc = getOC();
      const { edges, radius, distance } = operation.fillet ?? operation.chamfer;
      const builder = operation.fillet
        ? new oc.BRepFilletAPI_MakeFillet(this.#shape.wrapped, oc.ChFi3d_FilletShape.ChFi3d_Rational)
        : new oc.BRepFilletAPI_MakeChamfer(this.#shape.wrapped);
      using(builder, () => {
        const all = this.#shape.edges;
        // An edge that goes on smoothly from an earlier one is already part of its contour.
        for (const number of edges) if (builder.Contour(all[number].wrapped) === 0) builder.Add(radius ?? distance, all[number].wrapped);
        builder.Build(new oc.Message_ProgressRange());
        if (!builder.IsDone()) throw new Error(`the library could not ${operation.fillet ? 'round' : 'bevel'} the edges`);
        this.#shape = cast(builder.Shape());
        // A chamfer states a rough tolerance for its corners. This measures how far the parts really are from each other.
        oc.BRepLib.UpdateTolerances(this.#shape.wrapped, true);
      });
    });
  }

  edges() {
    return this.#told(() => {
      const between = this.#edges().filter(({ faces }) => faces.length === 2);
      return JSON.stringify(between.map(({ edge, number, faces }) => {
        const middle = edge.pointAt(0.5).toTuple();
        return { edge: { number, shape: courseOf(edge) }, normals: faces.map((face) => face.normalAt(middle).toTuple()) };
      }));
    });
  }

  describe() {
    return this.#told(() => {
      const { BRepCheck_Analyzer } = getOC();
      const shape = this.#shape;
      const solids = shape.solids.length;
      const valid = solids > 0 && using(new BRepCheck_Analyzer(shape.wrapped, true, false, true), (check) => check.IsValid());
      const volume = solids > 0 ? measureVolume(shape) : 0;
      return JSON.stringify({ valid, tolerance: toleranceOf(shape), volume, faces: facesOf(shape) });
    });
  }

  tessellate(chord, degrees) {
    return this.#told(() => {
      const { BRepMesh_IncrementalMesh } = getOC();
      const angle = (degrees * Math.PI) / 180;
      new BRepMesh_IncrementalMesh(this.#shape.wrapped, chord, false, angle, false).delete();
      const [positions, triangles, owners] = [[], [], []];
      this.#shape.faces.forEach((face, number) => {
        const piece = face.triangulation(positions.length / 3);
        if (piece === null) throw new Error(`the face ${number} has no triangles`);
        for (const part of piece.vertices) positions.push(part);
        for (const corner of piece.trianglesIndexes) triangles.push(corner);
        for (let at = 0; at < piece.trianglesIndexes.length; at += 3) owners.push(number);
      });
      return { positions: Float64Array.from(positions), triangles: Uint32Array.from(triangles), faces: Uint32Array.from(owners) };
    });
  }

  async write() {
    try {
      return new Uint8Array(await this.#shape.blobSTEP().arrayBuffer());
    } catch (error) {
      throw new Error(reason(error));
    }
  }

  async read(bytes) {
    try {
      const shape = await importSTEP(new Blob([bytes]));
      return JSON.stringify(facesOf(shape));
    } catch (error) {
      throw new Error(reason(error));
    }
  }

  close() {
    this.#shape?.delete();
    this.#shape = null;
  }
}
