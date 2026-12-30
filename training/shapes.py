"""Meshes, cameras, and what a camera sees of a mesh, computed with Warp on a GPU or a processor.

A camera looks along the third axis of its frame, whose first axis runs to the right and whose second runs down, as in the measured route. A rotation has the axes of the camera as its rows.
"""

from __future__ import annotations

from pathlib import Path
from typing import Any

import numpy as np
import warp as wp

wp.config.log_level = wp.LOG_WARNING
wp.init()
Array = np.ndarray[Any, Any]



def read_stl(content: bytes) -> tuple[Array, Array]:
    """The corners and triangles of a binary STL, with equal corners joined."""
    count = int(np.frombuffer(content, "<u4", 1, 80)[0])
    record = np.dtype([("normal", "<f4", 3), ("corners", "<f4", (3, 3)), ("rest", "<u2")])
    corners = np.frombuffer(content, record, count, 84)["corners"].reshape(-1, 3)
    places, index = np.unique(corners, axis=0, return_inverse=True)
    faces = index.reshape(-1, 3)
    return places.astype(np.float32), faces[(faces[:, 0] != faces[:, 1]) & (faces[:, 1] != faces[:, 2]) & (faces[:, 2] != faces[:, 0])].astype(np.int32)


def load(path: Path) -> tuple[Array, Array]:
    return read_stl(path.read_bytes())


def mesh(places: Array, faces: Array, winding: bool = False) -> wp.Mesh:
    return wp.Mesh(points=wp.array(places, dtype=wp.vec3), indices=wp.array(faces.reshape(-1), dtype=wp.int32), support_winding_number=winding)


@wp.kernel
def _look(own: wp.uint64, turns: wp.array(dtype=wp.mat33), moves: wp.array(dtype=wp.vec3), focals: wp.array(dtype=wp.float32), side: wp.int32, normals: wp.array(dtype=wp.vec3, ndim=3), depths: wp.array(dtype=wp.float32, ndim=3)) -> None:
    view, line, column = wp.tid()
    half = 0.5 * wp.float32(side)
    ray = wp.normalize(wp.vec3((wp.float32(column) + 0.5 - half) / focals[view], (wp.float32(line) + 0.5 - half) / focals[view], 1.0))
    back = wp.transpose(turns[view])
    origin = back @ (-moves[view])
    found = wp.mesh_query_ray(own, origin, back @ ray, 1.0e6)
    if found.result:
        normal = turns[view] @ found.normal
        if wp.dot(normal, ray) > 0.0:
            normal = -normal
        normals[view, line, column] = normal
        depths[view, line, column] = found.t * ray[2]


def look(own: wp.Mesh, turns: Array, moves: Array, focals: Array, side: int) -> tuple[Array, Array]:
    """For each camera the normals in its frame and the depths of what it sees, both 0 where it sees nothing. Its principal point is the middle of the square image."""
    views = len(turns)
    normals = wp.zeros((views, side, side), dtype=wp.vec3)
    depths = wp.zeros((views, side, side), dtype=wp.float32)
    given = [own.id, wp.array(turns.astype(np.float32), dtype=wp.mat33), wp.array(moves.astype(np.float32), dtype=wp.vec3), wp.array(focals.astype(np.float32), dtype=wp.float32), side]
    wp.launch(_look, dim=(views, side, side), inputs=given, outputs=[normals, depths])
    return normals.numpy(), depths.numpy()


@wp.kernel
def _strike(own: wp.uint64, turns: wp.array(dtype=wp.mat33), moves: wp.array(dtype=wp.vec3), focals: wp.array(dtype=wp.float32), side: wp.int32, faces: wp.array(dtype=wp.int32, ndim=3), shares: wp.array(dtype=wp.vec2, ndim=3)) -> None:
    view, line, column = wp.tid()
    half = 0.5 * wp.float32(side)
    ray = wp.normalize(wp.vec3((wp.float32(column) + 0.5 - half) / focals[view], (wp.float32(line) + 0.5 - half) / focals[view], 1.0))
    back = wp.transpose(turns[view])
    found = wp.mesh_query_ray(own, back @ (-moves[view]), back @ ray, 1.0e6)
    faces[view, line, column] = wp.where(found.result, found.face, -1)
    shares[view, line, column] = wp.vec2(found.u, found.v)


def struck(own: wp.Mesh, turns: Array, moves: Array, focals: Array, side: int) -> tuple[Array, Array]:
    """For each camera the triangle that each pixel sees, or -1, and the shares of the triangle's first two corners in the place that it sees."""
    views = len(turns)
    faces = wp.zeros((views, side, side), dtype=wp.int32)
    shares = wp.zeros((views, side, side), dtype=wp.vec2)
    given = [own.id, wp.array(turns.astype(np.float32), dtype=wp.mat33), wp.array(moves.astype(np.float32), dtype=wp.vec3), wp.array(focals.astype(np.float32), dtype=wp.float32), side]
    wp.launch(_strike, dim=(views, side, side), inputs=given, outputs=[faces, shares])
    return faces.numpy(), shares.numpy()


@wp.kernel
def _near(own: wp.uint64, places: wp.array(dtype=wp.vec3), signed: wp.bool, found: wp.array(dtype=wp.float32), feet: wp.array(dtype=wp.vec3)) -> None:
    at = wp.tid()
    if signed:
        query = wp.mesh_query_point_sign_winding_number(own, places[at], 1.0e6)
    else:
        query = wp.mesh_query_point_no_sign(own, places[at], 1.0e6)
    foot = wp.mesh_eval_position(own, query.face, query.u, query.v)
    away = wp.length(foot - places[at])
    found[at] = wp.where(signed, query.sign * away, away)
    feet[at] = foot


def distances(own: wp.Mesh, places: Array, signed: bool = False) -> tuple[Array, Array]:
    """The distance of each place from the surface, negative inside where it is signed, and the nearest point there."""
    found = wp.zeros(len(places), dtype=wp.float32)
    feet = wp.zeros(len(places), dtype=wp.vec3)
    wp.launch(_near, dim=len(places), inputs=[own.id, wp.array(places.astype(np.float32), dtype=wp.vec3), signed], outputs=[found, feet])
    return found.numpy(), feet.numpy()


def sampled(places: Array, faces: Array, count: int, random: np.random.Generator) -> Array:
    """Places spread evenly over a surface."""
    corners = places[faces]
    areas = np.linalg.norm(np.cross(corners[:, 1] - corners[:, 0], corners[:, 2] - corners[:, 0]), axis=1)
    chosen = random.choice(len(faces), count, p=areas / areas.sum())
    one, two = np.sqrt(random.random((count, 1))), random.random((count, 1))
    own = corners[chosen]
    return (1 - one) * own[:, 0] + one * (1 - two) * own[:, 1] + one * two * own[:, 2]


def looking(azimuth: Array, height: Array, roll: Array) -> Array:
    """The rotations of cameras that look at the origin from these angles in radians, with the third axis of the object upwards."""
    towards = np.stack([np.cos(height) * np.cos(azimuth), np.cos(height) * np.sin(azimuth), np.sin(height)], -1)
    into = -towards
    right = np.stack([-np.sin(azimuth), np.cos(azimuth), np.zeros_like(azimuth)], -1)
    down = np.cross(into, right)
    cosine, sine = np.cos(roll)[..., None], np.sin(roll)[..., None]
    return np.stack([cosine * right + sine * down, cosine * down - sine * right, into], -2)
