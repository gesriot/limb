#!/usr/bin/env python3
"""Generate the original CC0 Alderbrook palette and small meshes as a tiny GLB."""

import json
import math
from pathlib import Path
import struct

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "examples/village/assets/models/palette.glb"

# Linear RGB; names and order match the material enum in support/village.rs.
COLORS = [
    ("Meadow", (0.13, 0.255, 0.082)),
    ("Limestone", (0.53, 0.43, 0.31)),
    ("Oak", (0.23, 0.112, 0.045)),
    ("Plaster", (0.77, 0.61, 0.38)),
    ("Terracotta", (0.46, 0.105, 0.052)),
    ("Slate", (0.095, 0.155, 0.19)),
    ("River", (0.035, 0.28, 0.32)),
    ("Brass", (0.88, 0.52, 0.08)),
    ("Linen", (0.73, 0.64, 0.44)),
    ("Alder", (0.18, 0.40, 0.16)),
    ("Light leaves", (0.34, 0.51, 0.132)),
    ("Painted teal", (0.035, 0.33, 0.26)),
    ("Lantern glass", (0.76, 0.34, 0.073)),
    ("Hay", (0.58, 0.36, 0.09)),
]


def flat(faces):
    """Vertices, normals and indices of convex faces, each with its own normal."""
    vertices, normals, triangles = [], [], []
    for face in faces:
        a, b, c = face[:3]
        u = [q - p for p, q in zip(a, b)]
        v = [q - p for p, q in zip(a, c)]
        normal = (u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0])
        length = math.sqrt(sum(i * i for i in normal))
        first = len(vertices)
        vertices += face
        normals += [tuple(i / length for i in normal)] * len(face)
        for k in range(1, len(face) - 1):
            triangles += [first, first + k, first + k + 1]
    return vertices, normals, triangles


def ring(radius, y, sides=14):
    turns = [2 * math.pi * k / sides for k in range(sides)]
    return [(radius * math.sin(turn), y, radius * math.cos(turn)) for turn in turns]


def band(lower, upper):
    """The faces between two rings, seen from outside."""
    count = len(lower)
    return [[lower[k], lower[(k + 1) % count], upper[(k + 1) % count], upper[k]]
            for k in range(count)]


def barrel():
    """Staves and hoops around Y, 0.9 m high."""
    profile = [(0.24, -0.45), (0.295, -0.22), (0.31, 0.0), (0.295, 0.22), (0.24, 0.45)]
    rings = [ring(*point) for point in profile]
    staves = [face for pair in zip(rings, rings[1:]) for face in band(*pair)]
    staves += [rings[-1], rings[0][::-1]]
    hoops = []
    for (r0, y0), (r1, y1) in [((0.262, -0.38), (0.278, -0.32)), ((0.309, -0.14), (0.312, -0.08)),
                               ((0.312, 0.08), (0.309, 0.14)), ((0.278, 0.32), (0.262, 0.38))]:
        inner, outer = [ring(r0 - 0.03, y0), ring(r1 - 0.03, y1)], [ring(r0, y0), ring(r1, y1)]
        hoops += band(*outer) + band(inner[0], outer[0]) + band(outer[1], inner[1])
    return staves, hoops


def boat():
    """An open rowing boat along Z, 2.8 m long; the still water is at y = 0."""
    # From the stern to the bow: z, half the beam, keel, height of the side.
    stations = [(-1.4, 0.42, -0.12, 0.34), (-0.9, 0.56, -0.22, 0.30), (0.0, 0.62, -0.25, 0.27),
                (0.7, 0.50, -0.22, 0.31), (1.15, 0.26, -0.13, 0.37), (1.4, 0.03, 0.06, 0.43)]
    floor, board = 0.07, 0.045
    skin, lining, rims = [], [], []
    for z, half, keel, top in stations:
        chine, low = half * 0.78, keel + (top - keel) * 0.3
        skin.append([(-half, top, z), (-chine, low, z), (0, keel, z), (chine, low, z),
                     (half, top, z)])
        near = max(half - board, 0.01)
        bottom = min(max(floor, keel + board), top)
        lining.append([(-near, top, z), (-near * 0.86, bottom, z), (near * 0.86, bottom, z),
                       (near, top, z)])
    hull = []
    for a, b in zip(skin, skin[1:]):
        hull += [[a[k], a[k + 1], b[k + 1], b[k]] for k in range(4)]
    hull += [skin[0][::-1], skin[-1]]
    inside = []
    for a, b in zip(lining, lining[1:]):
        inside += [[a[k], b[k], b[k + 1], a[k + 1]] for k in range(3)]
    inside += [lining[0], lining[-1][::-1]]
    for (a, b), (c, d) in zip(zip(skin, skin[1:]), zip(lining, lining[1:])):
        rims += [[a[0], b[0], d[0], c[0]], [c[3], d[3], b[4], a[4]]]
    return hull, inside + rims


def make_palette():
    binary = bytearray()
    views = []
    accessors = []

    def data(values, symbol, component_type, kind, target, extrema=None):
        binary.extend(b"\0" * (-len(binary) % 4))
        payload = struct.pack(f"<{len(values)}{symbol}", *values)
        views.append({"buffer": 0, "byteOffset": len(binary),
                      "byteLength": len(payload), "target": target})
        binary.extend(payload)
        accessors.append({"bufferView": len(views) - 1, "componentType": component_type,
                          "count": len(values) // (3 if kind == "VEC3" else 1), "type": kind})
        if extrema:
            accessors[-1].update(zip(("min", "max"), extrema))
        return len(accessors) - 1

    def mesh(vertices, normals, triangles):
        lower = list(map(min, zip(*vertices)))
        upper = list(map(max, zip(*vertices)))
        return {
            "attributes": {
                "POSITION": data([i for v in vertices for i in v], "f", 5126, "VEC3", 34962,
                                 (lower, upper)),
                "NORMAL": data([i for n in normals for i in n], "f", 5126, "VEC3", 34962),
            },
            "indices": data(triangles, "H", 5123, "SCALAR", 34963),
        }

    swatch = mesh([(0, 0, 0), (1, 0, 0), (0, 1, 0)], [(0, 0, 1)] * 3, [0, 1, 2])
    gable = mesh(
        [(-0.5, 0, 0.5), (0.5, 0, 0.5), (0, 1, 0.5),
         (-0.5, 0, -0.5), (0, 1, -0.5), (0.5, 0, -0.5)],
        [(0, 0, 1)] * 3 + [(0, 0, -1)] * 3,
        list(range(6)),
    )

    staves, hoops = [mesh(*flat(faces)) for faces in barrel()]
    hull, lining = [mesh(*flat(faces)) for faces in boat()]

    def material(name, rgb):
        result = {
            "name": name,
            "pbrMetallicRoughness": {
                "baseColorFactor": [*rgb, 1],
                "metallicFactor": 0.48 if name == "Brass" else 0,
                "roughnessFactor": 0.36 if name in ("Brass", "River") else 0.83,
            },
        }

        if name == "Lantern glass":
            result["emissiveFactor"] = [1, 0.61, 0.27]
            result["extensions"] = {"KHR_materials_emissive_strength": {"emissiveStrength": 2.5}}
        return result

    doc = {
        "asset": {"version": "2.0", "generator": "Alderbrook CC0 palette and meshes"},
        "extensionsUsed": ["KHR_materials_emissive_strength"],
        "scene": 0,
        "scenes": [{"nodes": [0, 1]}],
        "nodes": [{"mesh": 0}, {"mesh": 1}],
        "meshes": [
            {"name": "Palette swatches", "primitives": [
                {**swatch, "material": i} for i in range(len(COLORS))
            ]},
            {"name": "Gable", "primitives": [{**gable, "material": 3}]},
            {"name": "Barrel", "primitives": [
                {**staves, "material": 2}, {**hoops, "material": 5},
            ]},
            {"name": "Boat", "primitives": [
                {**hull, "material": 4}, {**lining, "material": 2},
            ]},
        ],
        "materials": [material(name, rgb) for name, rgb in COLORS],
        "buffers": [{"byteLength": len(binary)}],
        "bufferViews": views,
        "accessors": accessors,
    }
    manifest = json.dumps(doc, separators=(",", ":"), ensure_ascii=True).encode()
    manifest += b" " * (-len(manifest) % 4)
    binary += b"\0" * (-len(binary) % 4)
    size = 12 + 8 + len(manifest) + 8 + len(binary)
    return (
        struct.pack("<4sII", b"glTF", 2, size)
        + struct.pack("<I4s", len(manifest), b"JSON")
        + manifest
        + struct.pack("<I4s", len(binary), b"BIN\0")
        + binary
    )


if __name__ == "__main__":
    OUT.write_bytes(make_palette())
