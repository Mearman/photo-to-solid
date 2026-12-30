"""Read a CadQuery program as data and record the features that it builds.

Nothing here runs a program's text. The interpreter walks its syntax tree and knows a short list of statements, functions, and CadQuery calls, so a program can reach neither files nor modules. CadQuery computes the geometry that selectors need, and each call that changes the solid is recorded as features in global coordinates, from which `parts.py` makes the representation of `A-010`.
"""

from __future__ import annotations

import ast
import inspect
import math
import operator
from dataclasses import dataclass, field, replace
from typing import Any, Callable, Iterable

import cadquery as cq
from cadquery import selectors

import recognising
from parts import Blend, Circle, Extrusion, Feature, Loop, Path, Point, Revolution, add, moved

# The most statements and expressions that one program may take.
STEPS_MAX = 20_000
# How closely the ends of neighbouring curves meet, in the units of the program.
REACH = 1e-6


class Unsupported(Exception):
    """An operation that the representation cannot express, or that this reader does not know."""


class Unread(Unsupported):
    """A construct of Python or CadQuery that this reader does not know, whether or not the representation could hold what it makes."""


class Broken(Exception):
    """A program that is wrong by itself."""


def triple(vector: Any) -> Point:
    own = vector if isinstance(vector, cq.Vector) else cq.Vector(vector)
    return (own.x, own.y, own.z)


def near(one: Point, two: Point) -> bool:
    return math.dist(one, two) < REACH * (1 + math.hypot(*one))


def loop_of(wire: cq.Wire) -> Loop:
    """The curves of a closed wire in order."""
    edges = list(wire.Edges())
    strange = {edge.geomType() for edge in edges} - {"LINE", "CIRCLE"}
    if strange:
        raise Unsupported("curve " + ",".join(sorted(strange)))
    if len(edges) == 1 and edges[0].geomType() == "CIRCLE":
        return Circle(triple(edges[0].arcCenter()), edges[0].radius())
    spans = []
    for edge in edges:
        inner = (triple(edge.positionAt(0.5)),) if edge.geomType() == "CIRCLE" else ()
        spans.append((triple(edge.positionAt(0.0)), inner, triple(edge.positionAt(1.0))))
    start, inner, end = spans.pop(0)
    curves = [(*inner, end)]
    while spans:
        for at, (first, inner, last) in enumerate(spans):
            if near(first, end) or near(last, end):
                end = last if near(first, end) else first
                curves.append((*inner, end))
                spans.pop(at)
                break
        else:
            raise Unsupported("open wire")
    if not near(start, end):
        raise Unsupported("open wire")
    curves[-1] = (*curves[-1][:-1], start)
    return Path(start, tuple(curves))


def recognised(shape: Any) -> tuple[Feature, ...] | None:
    """The features that make a shape, whatever operation made it here, or None."""
    try:
        return recognising.features_of(shape, loop_of)
    except (Unsupported, ValueError, RuntimeError):
        return None


def as_boolean(features: tuple[Feature, ...], boolean: str) -> tuple[Feature, ...]:
    return tuple(own if isinstance(own, Blend) else replace(own, boolean=boolean) for own in features)


def faces_of(plane: cq.Workplane) -> list[tuple[Loop, ...]]:
    """The profiles that a workplane would sweep, which stay pending."""
    pending = list(plane.ctx.pendingWires), list(plane.ctx.pendingEdges)
    faces = plane._getFaces()
    plane.ctx.pendingWires, plane.ctx.pendingEdges = pending
    return [tuple(loop_of(wire) for wire in (face.outerWire(), *face.innerWires())) for face in faces]


# The calls that change no solid, which CadQuery answers itself.
KEEP = {
    "faces", "edges", "vertices", "wires", "workplane", "center", "moveTo", "move", "lineTo", "line", "hLine", "vLine", "hLineTo", "vLineTo", "polarLine", "polarLineTo", "threePointArc", "sagittaArc", "radiusArc",
    "tangentArcPoint", "close", "rect", "circle", "polygon", "polyline", "slot2D", "pushPoints", "rarray", "polarArray", "tag", "end", "first", "last", "item", "workplaneFromTagged", "transformed", "mirrorX",
    "mirrorY", "offset2D", "copyWorkplane", "wire", "consolidateWires", "toPending", "spline", "ellipse", "ellipseArc", "solids", "shells", "clean", "ancestors", "siblings",
}


@dataclass
class Held:
    """A shape that a program took from the stack, with the features of the solid that it belongs to."""

    shape: Any
    features: tuple[Feature, ...]


@dataclass
class Tracer:
    """A workplane, and the features of the solid in its chain."""

    real: cq.Workplane
    features: tuple[Feature, ...] = ()

    def call(self, name: str, given: list[Any], named: dict[str, Any]) -> Any:
        own = getattr(self, "do_" + name, None)
        if own is not None:
            return own(*given, **named)
        if name in KEEP:
            return Tracer(getattr(self.real, name)(*map(plain, given), **{key: plain(value) for key, value in named.items()}), self.features)
        if name in SWEEPS:
            return self.made_by(name, given, named)
        if name == "size":
            return self.real.size()
        if name == "val":
            return Held(self.real.val(), self.features)
        if name == "vals":
            return [Held(shape, self.features) for shape in self.real.vals()]
        raise Unsupported(name)

    def made_by(self, name: str, given: list[Any], named: dict[str, Any]) -> Tracer:
        """An operation that the representation lacks, whose solid it may hold all the same."""
        method = getattr(self.real, name)
        bound = inspect.signature(method).bind(*map(plain, given), **{key: plain(value) for key, value in named.items()})
        pending = list(self.real.ctx.pendingWires), list(self.real.ctx.pendingEdges)
        before = self.real.findSolid() if self.features else None
        cuts = name == "cutBlind" or bound.arguments.get("combine") in ("cut", "s")
        if not cuts and "combine" in inspect.signature(method).parameters:
            alone = dict(bound.arguments)
            alone["combine"] = False
            made = recognised(method(**alone).val())
            self.real.ctx.pendingWires, self.real.ctx.pendingEdges = pending
            if made is not None:
                return self.swept(method(*bound.args, **bound.kwargs), list(made), bound.arguments.get("combine", True))
        real = method(*bound.args, **bound.kwargs)
        return self.changed(real, before, name)

    def changed(self, real: Any, before: Any, name: str) -> Tracer:
        """The chain after an operation, told by what it took from the solid or added to it."""
        after = real.findSolid()
        if before is not None:
            lost, gained = before.cut(after), after.cut(before)
            small = 1e-9 * before.Volume()
            if gained.Volume() <= small:
                taken_away = recognised(lost.clean())
                if taken_away is not None:
                    return Tracer(real, self.features + as_boolean(taken_away, "difference"))
            elif lost.Volume() <= small:
                added = recognised(gained.clean())
                if added is not None:
                    return Tracer(real, self.features + added)
            else:
                # A shell that grows outwards leaves none of the solid that it was made of.
                whole, inner = recognised(after.fuse(before).clean()), recognised(before)
                if whole is not None and inner is not None and before.intersect(after).Volume() <= 1e-6 * before.Volume():
                    return Tracer(real, whole + as_boolean(inner, "difference"))
        alone = recognised(after)
        if alone is None:
            raise Unsupported(name)
        return Tracer(real, alone)

    def do_shell(self, thickness: float, kind: str = "arc") -> Tracer:
        return self.changed(self.real.shell(thickness, kind), self.real.findSolid(), "shell")

    def do_split(self, *given: Any, **named: Any) -> Tracer:
        if given and isinstance(given[0], (Tracer, Held)):
            return self.changed(self.real.split(plain(given[0])), self.real.findSolid(), "split")
        kept = [*given, *[named.get(name, False) for name in ("keepTop", "keepBottom")[len(given) :]]]
        real = self.real.split(*kept)
        if all(kept):
            return Tracer(real, self.features)
        # What is kept is what the solid shares with a block that ends in the plane.
        plane, size = self.real.plane, 2 * self.real.findSolid().BoundingBox().DiagonalLength
        size += plane.origin.Length + self.real.findSolid().Center().Length
        way = triple(plane.zDir if kept[0] else plane.zDir * -1)
        origin, side, up = triple(plane.origin), triple(plane.xDir), triple(plane.yDir)
        corners = [add(add(origin, side, x * size), up, y * size) for x, y in ((-1, -1), (1, -1), (1, 1), (-1, 1))]
        block = Extrusion("intersection", (Path(corners[0], tuple((corner,) for corner in (*corners[1:], corners[0]))),), way, size)
        return Tracer(real, (*self.features, block))

    def do_combineSolids(self, otherCQToCombine: Any = None) -> Tracer:
        return self.do_combine() if otherCQToCombine is None else self.do_union(otherCQToCombine)

    def do_sketch(self) -> Drawn:
        return Drawn(self.real.sketch(), self)

    def do_placeSketch(self, *sketches: Any) -> Tracer:
        return Tracer(self.real.placeSketch(*map(plain, sketches)), self.features)

    def swept(self, real: Any, made: list[Feature], combine: Any) -> Tracer:
        """The chain after an operation that gives solids."""
        modes = {True: "union", "a": "union", "cut": "difference", "s": "difference"}
        if combine is False:
            return Tracer(real, tuple(made))
        if combine not in modes:
            raise Unsupported(f"combine {combine}")
        boolean = modes[combine]
        if boolean == "difference" and not self.features:
            raise Broken("nothing to cut")
        return Tracer(real, self.features + tuple(replace(one, boolean=boolean) for one in made))

    def do_extrude(self, until: Any, combine: Any = True, clean: bool = True, both: bool = False, taper: Any = None) -> Tracer:
        if not isinstance(until, (int, float)) or taper:
            return self.made_by("extrude", [until], {"combine": combine, "clean": clean, "both": both, "taper": taper})
        made = self.prisms(faces_of(self.real), float(until), both)
        return self.swept(self.real.extrude(until, combine=combine, clean=clean, both=both), made, combine)

    def prisms(self, faces: list[tuple[Loop, ...]], depth: float, both: bool) -> list[Feature]:
        way = triple(self.real.plane.zDir)
        if depth < 0:
            way, depth = (-way[0], -way[1], -way[2]), -depth
        made: list[Feature] = [Extrusion("union", loops, way, depth * (2 if both else 1)) for loops in faces]
        return [moved(own, lambda point: add(point, way, -depth)) for own in made] if both else made

    def do_cutBlind(self, until: Any, clean: bool = True, both: bool = False, taper: Any = None) -> Tracer:
        if not isinstance(until, (int, float)) or taper:
            return self.made_by("cutBlind", [until], {"clean": clean, "both": both, "taper": taper})
        made = self.prisms(faces_of(self.real), float(until), both)
        return self.swept(self.real.cutBlind(until, clean=clean, both=both), made, "cut")

    def do_cutThruAll(self, clean: bool = True, taper: Any = 0) -> Tracer:
        if taper:
            raise Unsupported("taper")
        made = self.prisms(faces_of(self.real), self.real.largestDimension(), True)
        return self.swept(self.real.cutThruAll(clean=clean), made, "cut")

    def points(self) -> list[Point]:
        """The places of the stack."""
        placed = self.real.eachpoint(lambda location: cq.Vertex.makeVertex(0, 0, 0).moved(location), False)
        return [triple(one.Center()) for one in placed.vals()]

    def down(self) -> Point:
        return triple(self.real.plane.zDir * -1)

    def bore(self, at: Point, diameter: float, depth: float) -> Feature:
        return Extrusion("difference", (Circle(at, diameter / 2),), self.down(), depth)

    def do_hole(self, diameter: float, depth: Any = None, clean: bool = True) -> Tracer:
        reach = depth if depth is not None else self.real.largestDimension()
        made = [self.bore(at, diameter, reach) for at in self.points()]
        return self.swept(self.real.hole(diameter, depth, clean), made, "cut")

    def do_cboreHole(self, diameter: float, cboreDiameter: float, cboreDepth: float, depth: Any = None, clean: bool = True) -> Tracer:
        reach = depth if depth is not None else self.real.largestDimension()
        made = [own for at in self.points() for own in (self.bore(at, cboreDiameter, cboreDepth), self.bore(at, diameter, reach))]
        return self.swept(self.real.cboreHole(diameter, cboreDiameter, cboreDepth, depth, clean), made, "cut")

    def do_cskHole(self, diameter: float, cskDiameter: float, cskAngle: float, depth: Any = None, clean: bool = True) -> Tracer:
        reach = depth if depth is not None else self.real.largestDimension()
        radius = cskDiameter / 2
        high = radius / math.tan(math.radians(cskAngle / 2))
        side, down = triple(self.real.plane.xDir), self.down()
        normal = triple(cq.Vector(side).cross(cq.Vector(down)))
        made: list[Feature] = []
        for at in self.points():
            cone = Path(at, ((add(at, side, radius),), (add(at, down, high),), (at,)))
            made += [self.bore(at, diameter, reach), Revolution("difference", (cone,), normal, at, down, 360.0)]
        return self.swept(self.real.cskHole(diameter, cskDiameter, cskAngle, depth, clean), made, "cut")

    def primitives(self, name: str, given: tuple[Any, ...], named: dict[str, Any], combine: Any, clean: bool) -> tuple[Any, list[Point]]:
        """The chain with a primitive, and the middle of each one that was made."""
        method = getattr(self.real, name)
        alone = method(*given, **named, combine=False, clean=clean).vals()
        return method(*given, **named, combine=combine, clean=clean), [triple(one.Center()) for one in alone]

    def do_box(self, length: float, width: float, height: float, centered: Any = True, combine: Any = True, clean: bool = True) -> Tracer:
        real, middles = self.primitives("box", (length, width, height), {"centered": centered}, combine, clean)
        plane = self.real.plane
        side, up, way = triple(plane.xDir), triple(plane.yDir), triple(plane.zDir)
        made: list[Feature] = []
        for middle in middles:
            low = add(middle, way, -height / 2)
            corners = [add(add(low, side, x * length / 2), up, y * width / 2) for x, y in ((-1, -1), (1, -1), (1, 1), (-1, 1))]
            made.append(Extrusion("union", (Path(corners[0], tuple((corner,) for corner in (*corners[1:], corners[0]))),), way, height))
        return self.swept(real, made, combine)

    def do_cylinder(self, height: float, radius: float, direct: Any = cq.Vector(0, 0, 1), angle: float = 360, centered: Any = True, combine: Any = True, clean: bool = True) -> Tracer:
        if angle != 360:
            raise Unsupported("part of a cylinder")
        real, middles = self.primitives("cylinder", (height, radius), {"direct": cq.Vector(direct), "centered": centered}, combine, clean)
        plane = self.real.plane
        way = triple(plane.toWorldCoords(cq.Vector(direct).normalized()) - plane.origin)
        made: list[Feature] = [Extrusion("union", (Circle(add(middle, way, -height / 2), radius),), way, height) for middle in middles]
        return self.swept(real, made, combine)

    def do_sphere(self, radius: float, combine: Any = True, clean: bool = True, **named: Any) -> Tracer:
        if named:
            raise Unsupported("part of a sphere")
        real, middles = self.primitives("sphere", (radius,), {}, combine, clean)
        side, way = triple(self.real.plane.xDir), triple(self.real.plane.zDir)
        normal = triple(cq.Vector(side).cross(cq.Vector(way)))
        made: list[Feature] = []
        for middle in middles:
            low, high = add(middle, way, -radius), add(middle, way, radius)
            made.append(Revolution("union", (Path(low, ((add(middle, side, radius), high), (low,))),), normal, middle, way, 360.0))
        return self.swept(real, made, combine)

    def do_revolve(self, angleDegrees: float = 360.0, axisStart: Any = None, axisEnd: Any = None, combine: Any = True, clean: bool = True) -> Tracer:
        faces = faces_of(self.real)
        plane = self.real.plane
        real = self.real.revolve(angleDegrees, axisStart, axisEnd, combine, clean)
        # The axis that CadQuery takes where the program names none.
        start = cq.Vector(axisStart) if axisStart is not None else cq.Vector(0, 0, 0)
        if axisEnd is not None:
            end = cq.Vector(axisEnd)
        elif start.y != 0:
            end = cq.Vector(0, start.y, 0) if start.x else cq.Vector(1, start.y, 0)
        else:
            end = cq.Vector(start.x, 1, 0)
        origin = plane.toWorldCoords(start)
        axis = triple((plane.toWorldCoords(end) - origin).normalized())
        made: list[Feature] = [Revolution("union", loops, triple(plane.zDir), triple(origin), axis, float(angleDegrees)) for loops in faces]
        return self.swept(real, made, combine)

    def blend(self, kind: str, size: float) -> Tracer:
        faces = self.real.findSolid().Faces()

        def seam(edge: Any) -> bool:
            # The line at which a round face meets itself is no edge of the part, and CadQuery leaves it as it is.
            return sum(any(own.isSame(edge) for own in face.Edges()) for face in faces) < 2

        points = tuple(triple(edge.positionAt(0.5)) for edge in self.real.edges().vals() if not seam(edge))
        if not points or not self.features:
            raise Broken("no edge to change")
        return Tracer(getattr(self.real, kind)(size), (*self.features, Blend(kind, points, float(size))))

    def do_fillet(self, radius: float) -> Tracer:
        return self.blend("fillet", radius)

    def do_chamfer(self, length: float, length2: Any = None) -> Tracer:
        if length2 is not None and length2 != length:
            return self.changed(self.real.chamfer(length, length2), self.real.findSolid(), "chamfer with two lengths")
        return self.blend("chamfer", length)

    def other(self, given: Any) -> tuple[Any, tuple[Feature, ...]]:
        if isinstance(given, Held) and given.features and given.shape.ShapeType() in ("Solid", "Compound"):
            return given.shape, given.features
        if not isinstance(given, Tracer) or not given.features:
            raise Unsupported("Boolean with something that is no recorded solid")
        return given.real, given.features

    def do_union(self, toUnion: Any = None, clean: bool = True, glue: bool = False, tol: Any = None) -> Tracer:
        if toUnion is None:
            return self
        real, features = self.other(toUnion)
        # The other solid may have grown out of this one, whose features then stand there already.
        grown = features[: len(self.features)] == self.features
        return Tracer(self.real.union(real, clean=clean, glue=glue, tol=tol), features if grown else self.features + features)

    def do_add(self, obj: Any) -> Tracer:
        if isinstance(obj, (Tracer, Held)) and not obj.features:
            return Tracer(self.real.add(plain(obj)), self.features)
        real, features = self.other(obj)
        return Tracer(self.real.add(real), self.features + features)

    def do_filter(self, f: Callable[[Any], Any]) -> Tracer:
        return Tracer(self.real.filter(lambda shape: bool(f(Held(shape, ())))), self.features)

    def do_sort(self, key: Callable[[Any], Any]) -> Tracer:
        return Tracer(self.real.sort(lambda shape: key(Held(shape, ()))), self.features)

    def do_newObject(self, objlist: Any) -> Tracer:
        shapes = [plain(own) for own in objlist]
        if shapes and all(isinstance(own, (cq.Wire, cq.Edge, cq.Face, cq.Vertex, cq.Vector)) for own in shapes):
            return Tracer(self.real.newObject(shapes), self.features)
        if len(objlist) != 1 or not isinstance(objlist[0], Held) or not objlist[0].features or objlist[0].shape.ShapeType() not in ("Solid", "Compound"):
            raise Unsupported("newObject")
        return Tracer(self.real.newObject([objlist[0].shape]), objlist[0].features)

    def do_findSolid(self, searchStack: bool = True, searchParents: bool = True) -> Held:
        return Held(self.real.findSolid(searchStack, searchParents), self.features)

    def do_combine(self, clean: bool = True, glue: bool = False, tol: Any = None) -> Tracer:
        return Tracer(self.real.combine(clean, glue, tol), self.features)

    def do_cut(self, toCut: Any, clean: bool = True, tol: Any = None) -> Tracer:
        real, features = self.other(toCut)
        cut = self.real.cut(real, clean=clean, tol=tol)
        try:
            return Tracer(cut, self.features + tuple(taken(features, "difference")))
        except Unsupported as reason:
            whole = recognised(solid_of(real))
            if whole is not None:
                return Tracer(cut, self.features + as_boolean(whole, "difference"))
            return self.changed(cut, self.real.findSolid(), str(reason))

    def do_intersect(self, toIntersect: Any, clean: bool = True, tol: Any = None) -> Tracer:
        real, features = self.other(toIntersect)
        shared = self.real.intersect(real, clean=clean, tol=tol)
        try:
            whole = tuple(taken(features, "intersection"))
        except Unsupported:
            whole = ()
        if len(whole) != 1:
            whole = as_boolean(recognised(solid_of(real)) or (), "intersection")
        if len(whole) != 1:
            return self.changed(shared, None, "intersection with a solid of several features")
        return Tracer(shared, self.features + whole)

    def rigid(self, real: Any, place: Callable[[Point], Point]) -> Tracer:
        return Tracer(real, tuple(moved(feature, place) for feature in self.features))

    def do_translate(self, vec: Any) -> Tracer:
        by = triple(vec)
        return self.rigid(self.real.translate(vec), lambda point: add(point, by))

    def do_rotate(self, axisStartPoint: Any, axisEndPoint: Any, angleDegrees: float) -> Tracer:
        start = cq.Vector(axisStartPoint)
        axis = (cq.Vector(axisEndPoint) - start).normalized()
        cosine, sine = math.cos(math.radians(angleDegrees)), math.sin(math.radians(angleDegrees))

        def place(point: Point) -> Point:
            own = cq.Vector(point) - start
            return triple(start + own * cosine + axis.cross(own) * sine + axis * (axis.dot(own) * (1 - cosine)))

        return self.rigid(self.real.rotate(axisStartPoint, axisEndPoint, angleDegrees), place)

    def do_rotateAboutCenter(self, axisEndPoint: Any, angleDegrees: float) -> Tracer:
        centre = self.real.val().Center()
        return self.do_rotate(centre, centre + cq.Vector(axisEndPoint), angleDegrees)

    def do_mirror(self, mirrorPlane: Any = "XY", basePointVector: Any = None, union: bool = False) -> Tracer:
        if not isinstance(mirrorPlane, str):
            raise Unsupported("mirror at a face")
        across = {"XY": 2, "YX": 2, "XZ": 1, "ZX": 1, "YZ": 0, "ZY": 0}[mirrorPlane]
        base = triple(basePointVector)[across] if basePointVector is not None else 0.0

        def flip(point: Point) -> Point:
            own = [2 * base - part if axis == across else part for axis, part in enumerate(point)]
            return (own[0], own[1], own[2])

        real = self.real.mirror(mirrorPlane, basePointVector if basePointVector is not None else (0, 0, 0), union)
        mirrored = self.rigid(real, flip)
        return Tracer(real, self.features + mirrored.features) if union else mirrored


def solid_of(own: Any) -> Any:
    return own.findSolid() if isinstance(own, cq.Workplane) else own


# The operations that sweep a profile in ways of their own.
SWEEPS = {"sweep", "loft", "twistExtrude"}
# What a program may do with a sketch.
DRAWING = {
    "rect", "circle", "trapezoid", "slot", "regularPolygon", "polygon", "push", "reset", "vertices", "edges", "faces", "wires", "fillet", "chamfer", "segment", "arc", "close", "assemble", "hull", "offset", "clean", "rarray",
    "parray", "select", "tag", "moved", "copy", "distribute", "ellipse", "delete", "face", "constrain", "solve",
}


@dataclass
class Drawn:
    """A sketch, and the workplane that it was begun on."""

    real: Any
    parent: Tracer | None

    def call(self, name: str, given: list[Any], named: dict[str, Any]) -> Any:
        if name == "finalize" and self.parent is not None:
            return Tracer(self.real.finalize(), self.parent.features)
        if name not in DRAWING:
            raise Unread("sketch " + name)
        return Drawn(getattr(self.real, name)(*map(plain, given), **{key: plain(value) for key, value in named.items()}), self.parent)


@dataclass(frozen=True)
class Kind:
    """A class of shapes of CadQuery."""

    name: str

    def call(self, name: str, given: list[Any], named: dict[str, Any]) -> Held:
        if not name.startswith(("make", "extrudeLinear", "revolve", "sweep", "assemble", "combine")):
            raise Unread(f"cq.{self.name}.{name}")
        shape = getattr(getattr(cq, self.name), name)(*map(plain, given), **{key: plain(value) for key, value in named.items()})
        return held(shape, f"cq.{self.name}.{name}")


def held(shape: Any, name: str) -> Held:
    """A shape that no chain made. A solid is told by what it is."""
    if shape.ShapeType() not in ("Solid", "Compound"):
        return Held(shape, ())
    features = recognised(shape)
    if features is None:
        raise Unsupported(name)
    return Held(shape, features)


KINDS = {"Solid", "Wire", "Edge", "Face", "Compound", "Vertex", "Shell"}
# What a shape can do itself, by the name of the same operation of a workplane.
MOVES = {"translate": "translate", "rotate": "rotate", "cut": "cut", "fuse": "union", "intersect": "intersect", "mirror": "mirror"}


def own_operation(own: Held, name: str) -> Callable[..., Held]:
    def run(*given: Any, **named: Any) -> Held:
        if not own.features:
            return Held(getattr(own.shape, name)(*map(plain, given), **{key: plain(value) for key, value in named.items()}), ())
        found = Tracer(cq.Workplane(obj=own.shape), own.features).call(MOVES[name], list(given), named)
        return Held(found.real.val(), found.features)

    return run


def taken(features: tuple[Feature, ...], boolean: str) -> list[Feature]:
    """The features by which another solid loses this one, or is left with it. A solid that has cuts itself is no list of them, unless they are holes in its profile."""
    whole: list[Feature] = []
    for feature in features:
        if isinstance(feature, Blend):
            raise Unsupported("Boolean with a rounded solid")
        if feature.boolean == "union":
            whole.append(replace(feature, boolean=boolean))
            continue
        inner = hole_in(whole[0], feature) if len(whole) == 1 and feature.boolean == "difference" else None
        if inner is None:
            raise Unsupported("Boolean with a solid that has cuts")
        whole[0] = inner
    return whole


def hole_in(body: Feature, cut: Feature) -> Feature | None:
    """The body with a cut that passes through it as a hole of its profile, or None."""
    if not isinstance(body, Extrusion) or not isinstance(cut, Extrusion):
        return None
    along = sum(one * two for one, two in zip(body.direction, cut.direction))
    if abs(abs(along) - 1) > 1e-9 or len(cut.loops) != 1:
        return None

    def height(loops: tuple[Loop, ...]) -> float:
        first = loops[0].centre if isinstance(loops[0], Circle) else loops[0].start
        return sum(one * two for one, two in zip(first, body.direction))

    base, start = height(body.loops), height(cut.loops)
    ends = sorted((start, start + along * cut.depth))
    if ends[0] > base + REACH or ends[1] < base + body.depth - REACH:
        return None
    lowered = moved(cut, lambda point: add(point, body.direction, base - start))
    return replace(body, loops=(*body.loops, *lowered.loops)) if isinstance(lowered, Extrusion) else None


def plain(value: Any) -> Any:
    """What CadQuery gets for a value of the interpreter."""
    if isinstance(value, Tracer):
        return value.real
    if isinstance(value, Held):
        return value.shape
    if isinstance(value, Drawn):
        return value.real
    if isinstance(value, Kind):
        return getattr(cq, value.name)
    if isinstance(value, (list, tuple)):
        return type(value)(plain(one) for one in value)
    if callable(value):
        raise Unread("a function as an argument")
    return value


def counted_range(*given: int) -> range:
    found = range(*given)
    if len(found) > STEPS_MAX:
        raise Unread("long range")
    return found


def is_instance(own: Any, kinds: Any) -> bool:
    listed = kinds if isinstance(kinds, tuple) else (kinds,)
    if all(isinstance(kind, (Kind, type)) for kind in listed):
        return isinstance(plain(own) if not callable(own) else own, tuple(plain(kind) if isinstance(kind, Kind) else kind for kind in listed))
    raise Unread("isinstance")


BINARY: dict[type, Callable[[Any, Any], Any]] = {
    ast.Add: operator.add, ast.Sub: operator.sub, ast.Mult: operator.mul, ast.Div: operator.truediv, ast.FloorDiv: operator.floordiv, ast.Mod: operator.mod, ast.Eq: operator.eq, ast.NotEq: operator.ne,
    ast.Lt: operator.lt, ast.LtE: operator.le, ast.Gt: operator.gt, ast.GtE: operator.ge, ast.In: lambda one, two: one in two, ast.NotIn: lambda one, two: one not in two, ast.Is: operator.is_, ast.IsNot: operator.is_not,
}
SOLIDS: dict[type, str] = {ast.Add: "union", ast.Sub: "cut", ast.Mult: "intersect"}
UNARY: dict[type, Callable[[Any], Any]] = {ast.USub: operator.neg, ast.UAdd: operator.pos, ast.Not: operator.not_}
FUNCTIONS: dict[str, Any] = {
    "len": len, "min": min, "max": max, "abs": abs, "round": round, "float": float, "int": int, "sum": sum, "enumerate": enumerate, "zip": zip, "list": list, "tuple": tuple, "sorted": sorted, "reversed": reversed,
    "bool": bool, "str": str, "dict": dict, "set": set, "any": any, "all": all, "print": lambda *_, **__: None, "show_object": lambda *_, **__: None, "divmod": divmod, "range": counted_range, "isinstance": is_instance,
}
# The attributes of numbers, lists, and shapes that a program may read.
READ = {
    "append", "extend", "items", "keys", "values", "get", "insert", "pop", "x", "y", "z", "toTuple", "Center", "BoundingBox", "xmin", "xmax", "ymin", "ymax", "zmin", "zmax", "xlen", "ylen", "zlen", "Volume", "Area",
    "isValid", "geomType", "startPoint", "endPoint", "radius", "normalAt", "dot", "cross", "normalized", "add", "sub", "multiply", "Length", "lower", "upper", "positionAt", "tangentAt", "ShapeType",
}
# Where the operations stand that a program adds to the workplane.
ADDED = "<added operations>"


# The selectors that a program may name instead of writing them as text.
SELECTORS = {
    "NearestToPointSelector", "BoxSelector", "ParallelDirSelector", "DirectionSelector", "PerpendicularDirSelector", "TypeSelector", "DirectionMinMaxSelector", "RadiusNthSelector", "CenterNthSelector", "DirectionNthSelector",
    "LengthNthSelector", "AreaNthSelector", "StringSyntaxSelector",
}


@dataclass
class Made:
    """A class of the program."""

    # Its functions, each with whether it is a property or static, and its other names.
    functions: dict[str, tuple[Any, str]]
    fields: dict[str, Any]
    # The names that a data class takes in order.
    listed: list[str]


@dataclass
class Instance:
    """An object of the program: names with values, and the functions of its class."""

    kind: Made | None
    values: dict[str, Any]

    def get(self, name: str) -> Any:
        if name in self.values:
            return self.values[name]
        if self.kind is not None and name in self.kind.functions:
            function, form = self.kind.functions[name]
            if form == "property":
                return function(self)
            return function if form == "staticmethod" else lambda *given, **named: function(self, *given, **named)
        if self.kind is not None and name in self.kind.fields:
            return self.kind.fields[name]
        raise Broken("no attribute " + name)


def built(kind: Made, given: tuple[Any, ...], named: dict[str, Any]) -> Instance:
    own = Instance(kind, {})
    if "__init__" in kind.functions:
        kind.functions["__init__"][0](own, *given, **named)
    else:
        own.values = {**dict(zip(kind.listed, given)), **named}
        if "__post_init__" in kind.functions:
            kind.functions["__post_init__"][0](own)
    return own


def copied(value: Any) -> Any:
    """A copy of what a program may change. Solids and numbers never change."""
    if isinstance(value, Instance):
        return Instance(value.kind, {name: copied(own) for name, own in value.values.items()})
    if isinstance(value, dict):
        return {name: copied(own) for name, own in value.items()}
    return type(value)(copied(own) for own in value) if isinstance(value, (list, tuple, set)) else value


class Returned(Exception):
    def __init__(self, value: Any) -> None:
        super().__init__()
        self.value = value


class Leave(Exception):
    pass


class Skip(Exception):
    pass


@dataclass
class Interpreter:
    names: dict[str, Any] = field(default_factory=dict)
    steps: list[int] = field(default_factory=lambda: [0])

    def count(self) -> None:
        self.steps[0] += 1
        if self.steps[0] > STEPS_MAX:
            raise Unread("too many steps")

    def block(self, body: list[ast.stmt]) -> None:
        for statement in body:
            self.count()
            method = getattr(self, "run_" + type(statement).__name__, None)
            if method is None:
                raise Unread("statement " + type(statement).__name__)
            method(statement)

    def run_Import(self, node: ast.Import) -> None:
        for alias in node.names:
            if alias.name not in ("cadquery", "math", "copy", "types", "typing"):
                raise Unread("import " + alias.name)
            self.names[alias.asname or alias.name] = alias.name

    def run_ImportFrom(self, node: ast.ImportFrom) -> None:
        for alias in node.names:
            own = alias.asname or alias.name
            if node.module == "math" and not alias.name.startswith("_") and hasattr(math, alias.name):
                self.names[own] = getattr(math, alias.name)
            elif node.module == "cadquery" and alias.name == "exporters":
                self.names[own] = "exporters"
            elif node.module == "cadquery" and alias.name == "Workplane":
                self.names[own] = self.workplane
            elif node.module == "cadquery" and alias.name == "selectors":
                self.names[own] = "cadquery"
            elif node.module == "cadquery" and alias.name in ("Vector", "Plane"):
                self.names[own] = getattr(cq, alias.name)
            elif node.module == "cadquery" and alias.name in KINDS:
                self.names[own] = Kind(alias.name)
            elif node.module == "cadquery.selectors" and alias.name in SELECTORS:
                self.names[own] = getattr(selectors, alias.name)
            elif node.module == "types" and alias.name == "SimpleNamespace":
                self.names[own] = lambda **named: Instance(None, dict(named))
            elif node.module == "copy" and alias.name in ("copy", "deepcopy"):
                self.names[own] = copied
            elif node.module == "dataclasses" and alias.name in ("dataclass", "field"):
                self.names[own] = "dataclasses." + alias.name
            elif node.module in ("typing", "__future__"):
                self.names[own] = None
            else:
                raise Unread(f"import {node.module}.{alias.name}")

    def run_Expr(self, node: ast.Expr) -> None:
        self.value(node.value)

    def run_Pass(self, _: ast.Pass) -> None:
        pass

    def run_Assert(self, _: ast.Assert) -> None:
        pass

    def bind(self, target: ast.expr, value: Any) -> None:
        if isinstance(target, ast.Name):
            self.names[target.id] = value
        elif isinstance(target, (ast.Tuple, ast.List)):
            values = list(value)
            if len(values) != len(target.elts):
                raise Broken("unequal assignment")
            for one, own in zip(target.elts, values):
                self.bind(one, own)
        elif isinstance(target, ast.Subscript):
            self.value(target.value)[self.value(target.slice)] = value
        elif isinstance(target, ast.Attribute) and ast.unparse(target.value).endswith("Workplane"):
            self.names.setdefault(ADDED, {})[target.attr] = value
        elif isinstance(target, ast.Attribute) and isinstance(self.value(target.value), Instance):
            self.value(target.value).values[target.attr] = value
        else:
            raise Unread("assignment to " + type(target).__name__)

    def run_Assign(self, node: ast.Assign) -> None:
        value = self.value(node.value)
        for target in node.targets:
            self.bind(target, value)

    def run_AnnAssign(self, node: ast.AnnAssign) -> None:
        if node.value is not None:
            self.bind(node.target, self.value(node.value))

    def run_AugAssign(self, node: ast.AugAssign) -> None:
        self.bind(node.target, self.binary(type(node.op), self.value(node.target), self.value(node.value)))

    def run_If(self, node: ast.If) -> None:
        main = ast.unparse(node.test) == "__name__ == '__main__'"
        self.block(node.body if main or self.value(node.test) else node.orelse)

    def run_For(self, node: ast.For) -> None:
        for value in self.value(node.iter):
            self.count()
            self.bind(node.target, value)
            try:
                self.block(node.body)
            except Leave:
                return
            except Skip:
                continue
        self.block(node.orelse)

    def run_While(self, node: ast.While) -> None:
        while self.value(node.test):
            self.count()
            try:
                self.block(node.body)
            except Leave:
                return
            except Skip:
                continue

    def run_Break(self, _: ast.Break) -> None:
        raise Leave

    def run_Continue(self, _: ast.Continue) -> None:
        raise Skip

    def run_Return(self, node: ast.Return) -> None:
        raise Returned(self.value(node.value) if node.value is not None else None)

    def run_Try(self, node: ast.Try) -> None:
        # What a handler would hide is a failed operation, and a part without it is another part.
        self.block([*node.body, *node.orelse, *node.finalbody])

    def run_ClassDef(self, node: ast.ClassDef) -> None:
        if node.bases and ast.unparse(node.bases[0]) != "object":
            raise Unread("class with a base")
        kind = Made({}, {}, [])
        for statement in node.body:
            if isinstance(statement, ast.FunctionDef):
                forms = [ast.unparse(own) for own in statement.decorator_list]
                if len(forms) > 1 or (forms and forms[0] not in ("property", "staticmethod")):
                    raise Unread("decorator " + forms[0])
                kind.functions[statement.name] = (self.function(statement), forms[0] if forms else "")
            elif isinstance(statement, ast.AnnAssign) and isinstance(statement.target, ast.Name):
                kind.listed.append(statement.target.id)
                if statement.value is not None:
                    kind.fields[statement.target.id] = self.value(statement.value)
            elif isinstance(statement, ast.Assign) and isinstance(statement.targets[0], ast.Name):
                kind.fields[statement.targets[0].id] = self.value(statement.value)
            elif not isinstance(statement, (ast.Pass, ast.Expr)):
                raise Unread("class with " + type(statement).__name__)
        self.names[node.name] = lambda *given, **named: built(kind, given, named)

    def run_FunctionDef(self, node: ast.FunctionDef) -> None:
        if node.decorator_list:
            raise Unread("decorator")
        self.names[node.name] = self.function(node)

    def function(self, node: ast.FunctionDef) -> Callable[..., Any]:
        # The added operations are one table for the whole program, wherever one is added.
        self.names.setdefault(ADDED, {})
        listed = [own.arg for own in node.args.args]
        rest = [self.value(default) for default in node.args.defaults]
        standing = dict(zip(listed[len(listed) - len(rest) :], rest))
        standing |= {own.arg: self.value(default) for own, default in zip(node.args.kwonlyargs, node.args.kw_defaults) if default is not None}

        def run(*given: Any, **named: Any) -> Any:
            # The names of the program are looked up when the function runs, since a later statement may define them.
            known = {own.arg for own in (*node.args.args, *node.args.kwonlyargs)}
            extra: dict[str, Any] = {}
            if node.args.vararg:
                extra[node.args.vararg.arg] = tuple(given[len(listed) :])
            if node.args.kwarg:
                extra[node.args.kwarg.arg] = {name: value for name, value in named.items() if name not in known}
            own_names = {name: value for name, value in named.items() if name in known}
            inner = Interpreter({**self.names, **standing, **dict(zip(listed, given)), **own_names, **extra}, self.steps)
            try:
                inner.block(node.body)
            except Returned as end:
                return end.value
            return None

        return run

    def binary(self, kind: type, one: Any, two: Any) -> Any:
        if kind is ast.Pow:
            if not isinstance(one, (int, float)) or not isinstance(two, (int, float)) or abs(two) > 64:
                raise Unread("power")
            return one**two
        if isinstance(one, Tracer) and kind in SOLIDS:
            return one.call(SOLIDS[kind], [two], {})
        if kind not in BINARY:
            raise Unread("operator " + kind.__name__)
        if kind is ast.Mult and any(isinstance(own, (str, list, tuple)) for own in (one, two)) and any(isinstance(own, int) and own > STEPS_MAX for own in (one, two)):
            raise Unread("long repetition")
        return BINARY[kind](one, two)

    def workplane(self, *given: Any, **named: Any) -> Tracer:
        held = [own for own in (*given, *named.values()) if isinstance(own, (Tracer, Held))]
        if held and (len(held) > 1 or not held[0].features):
            raise Unread("workplane from an object")
        if held:
            return Tracer(cq.Workplane(*map(plain, given), **{key: plain(value) for key, value in named.items()}), held[0].features)
        return Tracer(cq.Workplane(*map(plain, given), **{key: plain(value) for key, value in named.items()}))

    def value(self, node: ast.expr) -> Any:
        self.count()
        method = getattr(self, "get_" + type(node).__name__, None)
        if method is None:
            raise Unread("expression " + type(node).__name__)
        return method(node)

    def get_Constant(self, node: ast.Constant) -> Any:
        return node.value

    def get_Name(self, node: ast.Name) -> Any:
        if node.id in self.names:
            return self.names[node.id]
        if node.id in FUNCTIONS:
            return FUNCTIONS[node.id]
        raise Unread("name " + node.id)

    def get_Lambda(self, node: ast.Lambda) -> Any:
        listed = [own.arg for own in node.args.args]
        return lambda *given: Interpreter({**self.names, **dict(zip(listed, given))}, self.steps).value(node.body)

    def get_Tuple(self, node: ast.Tuple) -> Any:
        return tuple(self.items(node.elts))

    def get_List(self, node: ast.List) -> Any:
        return list(self.items(node.elts))

    def get_Set(self, node: ast.Set) -> Any:
        return set(self.items(node.elts))

    def items(self, nodes: list[ast.expr]) -> Iterable[Any]:
        for node in nodes:
            if isinstance(node, ast.Starred):
                yield from self.value(node.value)
            else:
                yield self.value(node)

    def get_Dict(self, node: ast.Dict) -> Any:
        return {self.value(key): self.value(value) for key, value in zip(node.keys, node.values) if key is not None}

    def get_JoinedStr(self, _: ast.JoinedStr) -> Any:
        # Only names of files and messages are put together, and neither is used.
        return ""

    def get_BinOp(self, node: ast.BinOp) -> Any:
        return self.binary(type(node.op), self.value(node.left), self.value(node.right))

    def get_UnaryOp(self, node: ast.UnaryOp) -> Any:
        if type(node.op) not in UNARY:
            raise Unread("operator " + type(node.op).__name__)
        return UNARY[type(node.op)](self.value(node.operand))

    def get_BoolOp(self, node: ast.BoolOp) -> Any:
        found: Any = None
        for one in node.values:
            found = self.value(one)
            if bool(found) != isinstance(node.op, ast.And):
                break
        return found

    def get_Compare(self, node: ast.Compare) -> Any:
        left = self.value(node.left)
        for kind, right in zip(node.ops, node.comparators):
            own = self.value(right)
            if not BINARY[type(kind)](left, own):
                return False
            left = own
        return True

    def get_IfExp(self, node: ast.IfExp) -> Any:
        return self.value(node.body if self.value(node.test) else node.orelse)

    def get_Slice(self, node: ast.Slice) -> Any:
        return slice(*(self.value(part) if part is not None else None for part in (node.lower, node.upper, node.step)))

    def get_Subscript(self, node: ast.Subscript) -> Any:
        return self.value(node.value)[self.value(node.slice)]

    def listed(self, node: ast.ListComp | ast.GeneratorExp | ast.DictComp) -> list[Any]:
        found: list[Any] = []
        inner = Interpreter(dict(self.names), self.steps)

        def walk(rest: list[ast.comprehension]) -> None:
            if not rest:
                found.append((inner.value(node.key), inner.value(node.value)) if isinstance(node, ast.DictComp) else inner.value(node.elt))
                return
            for value in inner.value(rest[0].iter):
                inner.bind(rest[0].target, value)
                if all(inner.value(test) for test in rest[0].ifs):
                    walk(rest[1:])

        walk(node.generators)
        return found

    def get_ListComp(self, node: ast.ListComp) -> Any:
        return self.listed(node)

    def get_GeneratorExp(self, node: ast.GeneratorExp) -> Any:
        return self.listed(node)

    def get_DictComp(self, node: ast.DictComp) -> Any:
        return dict(self.listed(node))

    def get_Attribute(self, node: ast.Attribute) -> Any:
        own, name = self.value(node.value), node.attr
        if isinstance(own, str) and own == "math":
            if name.startswith("_") or not hasattr(math, name):
                raise Broken("math." + name)
            return getattr(math, name)
        if isinstance(own, str) and own == "cadquery":
            known: dict[str, Any] = {"Workplane": self.workplane, "Vector": cq.Vector, "Plane": cq.Plane, "exporters": "exporters", "selectors": "cadquery"}
            known |= {selector: getattr(selectors, selector) for selector in SELECTORS}
            known |= {kind: Kind(kind) for kind in KINDS} | {"Sketch": lambda: Drawn(cq.Sketch(), None), "Location": cq.Location}
            if name not in known:
                raise Unread("cq." + name)
            return known[name]
        if isinstance(own, str) and own == "exporters":
            return lambda *_, **__: None
        if isinstance(own, str) and own == "copy" and name in ("copy", "deepcopy"):
            return copied
        if isinstance(own, str) and own == "types" and name == "SimpleNamespace":
            return lambda **named: Instance(None, dict(named))
        if isinstance(own, Instance):
            return own.get(name)
        if isinstance(own, (Drawn, Kind)):
            return lambda *given, **named: own.call(name, list(given), named)
        if isinstance(own, Held):
            if name in MOVES:
                return own_operation(own, name)
            if name not in READ:
                raise Unread("attribute " + name)
            return getattr(own.shape, name)
        if isinstance(own, Tracer):
            if name == "plane":
                return own.real.plane
            if name == "objects":
                return [Held(shape, own.features) for shape in own.real.objects]
            added = self.names.get(ADDED, {}).get(name)
            if added is not None:
                return lambda *given, **named: added(own, *given, **named)
            return lambda *given, **named: own.call(name, list(given), named)
        if name in READ or (own is cq.Plane and name in ("XY", "XZ", "YZ", "named")):
            return getattr(own, name)
        raise Unread("attribute " + name)

    def get_Call(self, node: ast.Call) -> Any:
        function = self.value(node.func)
        if not callable(function):
            raise Broken("call of something that is no function")
        named: dict[str, Any] = {}
        for keyword in node.keywords:
            value = self.value(keyword.value)
            named |= value if keyword.arg is None else {keyword.arg: value}
        return function(*self.items(node.args), **named)


def read(text: str) -> Tracer:
    """The part that a program leaves in `result`, or else in the last name that it gave a solid."""
    interpreter = Interpreter()
    interpreter.block(ast.parse(text).body)
    names = interpreter.names
    for name in ("result", *reversed(list(names))):
        found = names.get(name)
        if isinstance(found, Tracer) and found.features:
            return found
    raise Broken("the program leaves no solid")
