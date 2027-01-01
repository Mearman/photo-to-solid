"""Recognise what a solid is, whatever operation made it: a prism, or a profile that was turned once round an axis.

A shell, a sweep, a loft, or a taper has no operation of its own in the representation (`A-010`), and often makes a solid that an extrusion or a revolution makes too, such as the pocket that a shell takes out of a box. A solid of any other kind is not recognised.
"""

from __future__ import annotations

import math
from typing import Any, Callable

import cadquery as cq
from OCP.BRepAdaptor import BRepAdaptor_Surface

from parts import Extrusion, Feature, Loop, Point, Revolution, add, cross, dot, unit

# How far a direction or a volume may be from that of the recognised solid, as a share.
CLOSE = 1e-6
SAME = 1e-4
LoopOf = Callable[[Any], Loop]


def point(own: Any) -> Point:
    return (own.x, own.y, own.z)


def along(one: Point, two: Point) -> bool:
    return abs(abs(dot(one, two)) - 1) < CLOSE


def prism(solid: Any, loop_of: LoopOf) -> Extrusion | None:
    """The extrusion that makes the solid, or None."""
    faces = solid.Faces()
    flat = [(face, unit(point(face.normalAt()))) for face in faces if face.geomType() == "PLANE"]
    volume = solid.Volume()
    for at, (low, way) in enumerate(flat):
        for high, other in flat[at + 1 :]:
            if dot(way, other) > -1 + CLOSE or abs(low.Area() - high.Area()) > SAME * low.Area():
                continue
            depth = abs(dot(add(point(high.Center()), point(low.Center()), -1.0), way))
            if abs(low.Area() * depth - volume) > SAME * volume:
                continue
            # The outward normal of the lower face points away from the solid.
            direction = (-way[0], -way[1], -way[2])
            walls = [face for face in faces if face is not low and face is not high]
            if all(face.geomType() in ("PLANE", "CYLINDER") and stands(face, direction) for face in walls):
                return Extrusion("union", tuple(loop_of(wire) for wire in (low.outerWire(), *low.innerWires())), direction, depth)
    return None


def stands(face: Any, direction: Point) -> bool:
    """Whether a wall runs along a direction."""
    if face.geomType() == "PLANE":
        return abs(dot(unit(point(face.normalAt())), direction)) < CLOSE
    axis = BRepAdaptor_Surface(face.wrapped).Cylinder().Axis().Direction()
    return along((axis.X(), axis.Y(), axis.Z()), direction)


def turned(solid: Any, loop_of: LoopOf) -> Revolution | None:
    """The whole turn that makes the solid, or None."""
    readers = {"CYLINDER": "Cylinder", "CONE": "Cone", "SPHERE": "Sphere", "TORUS": "Torus"}
    faces = solid.Faces()
    kinds = {face.geomType() for face in faces}
    if kinds - {"PLANE", *readers} or not kinds & set(readers):
        return None
    axes = []
    for face in faces:
        if face.geomType() in ("CYLINDER", "CONE", "TORUS"):
            own = getattr(BRepAdaptor_Surface(face.wrapped), readers[face.geomType()])().Axis()
            axes.append(((own.Location().X(), own.Location().Y(), own.Location().Z()), unit((own.Direction().X(), own.Direction().Y(), own.Direction().Z()))))
    if not axes:
        return None
    origin, axis = axes[0]
    for place, way in axes[1:]:
        if not along(way, axis) or math.hypot(*cross(add(place, origin, -1.0), axis)) > CLOSE * (1 + math.hypot(*place)):
            return None
    for face in faces:
        if face.geomType() == "PLANE" and not along(unit(point(face.normalAt())), axis):
            return None
    # Half a plane through the axis cuts the profile out of the solid.
    box = solid.BoundingBox()
    size = 2 * box.DiagonalLength + math.hypot(*add(origin, point(box.center), -1.0))
    side = unit(cross(axis, (0.0, 0.0, 1.0) if abs(axis[2]) < 0.9 else (1.0, 0.0, 0.0)))
    corners = [add(origin, axis, -size), add(add(origin, axis, -size), side, size), add(add(origin, axis, size), side, size), add(origin, axis, size)]
    half = cq.Face.makeFromWires(cq.Wire.makePolygon([cq.Vector(corner) for corner in corners], close=True))
    cut = half.intersect(solid).Faces()
    if len(cut) != 1:
        return None
    profile = cut[0]
    loops = tuple(loop_of(wire) for wire in (profile.outerWire(), *profile.innerWires()))
    away = dot(add(point(profile.Center()), origin, -1.0), side)
    if abs(2 * math.pi * away * profile.Area() - solid.Volume()) > SAME * solid.Volume():
        return None
    return Revolution("union", loops, unit(cross(axis, side)), origin, axis, 360.0)


def features_of(shape: Any, loop_of: LoopOf) -> tuple[Feature, ...] | None:
    """One feature for each solid of a shape, or None if one is not recognised."""
    found: list[Feature] = []
    for solid in shape.Solids():
        if not solid.isValid() or solid.Volume() <= 0:
            return None
        own = prism(solid, loop_of) or turned(solid, loop_of)
        if own is None:
            return None
        found.append(own)
    return tuple(found) or None


