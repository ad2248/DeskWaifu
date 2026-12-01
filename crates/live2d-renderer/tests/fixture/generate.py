#!/usr/bin/env python3
"""Generate DeskWaifu's synthetic Live2D renderer test model with Python's standard library."""

import json
from pathlib import Path
from struct import pack
from zlib import compress, crc32


ROOT = Path(__file__).resolve().parent
HEAD = (240, 88, 48, 255)
BODY = (36, 180, 210, 192)
MOUTH = (44, 22, 46, 255)


def array(kind, *values):
    return pack(f"<{len(values)}{kind}", *values)


def ids(*values):
    return b"".join(value.encode("ascii").ljust(64, b"\0") for value in values)


def rect(left, top, right, bottom, dx=0.0):
    return (left + dx, top, right + dx, top, right + dx, bottom, left + dx, bottom)


def write_moc():
    """Write MOC3 v3.0 object counts, canvas and columnar object fields."""
    vertices = []
    for offset in (-0.32, 0.0, 0.32):
        vertices.extend(rect(-0.45, -0.7, 0.45, -0.15, offset))
    vertices.extend(rect(-0.48, 0.15, 0.48, 0.73))
    # ParamAngleX is the fast axis of the two-dimensional mouth forms.
    for width, height in ((0.11, 0.035), (0.18, 0.36)):
        for offset in (-0.32, 0.0, 0.32):
            vertices.extend(rect(-width, -0.27 - height / 2, width, -0.27 + height / 2, offset))

    blocks = []

    def block(count, *fields):
        blocks.append((count, fields))

    def empty(fields):
        block(0, *([b""] * fields))

    u32 = lambda *values: array("I", *values)
    i32 = lambda *values: array("i", *values)
    f32 = lambda *values: array("f", *values)

    # Part: id, map set, form range, visibility, parent.
    block(1, u32(0, 0), ids("PartBody"), u32(0), u32(0), u32(1), u32(1), u32(1), i32(-1))
    empty(9)  # Deformer
    empty(6)  # WarpDeformer
    empty(4)  # RotDeformer
    block(  # ArtMesh
        3, u32(0, 0, 0, 0, 0, 0), *([bytes(24)] * 3), ids("HeadMesh", "BodyMesh", "MouthMesh"),
        u32(1, 0, 2),             # ParamMapSet
        u32(0, 3, 4), u32(3, 1, 6),  # ArtMeshForm ranges
        u32(1, 1, 1), u32(1, 1, 1),
        i32(-1, 0, -1), i32(-1, -1, -1),
        u32(0, 0, 0), bytes([4, 4, 4]),  # Texture index, double-sided rendering
        u32(4, 4, 4), u32(0, 8, 16),    # Vertex count and UV buffer offsets
        u32(0, 6, 12), u32(6, 6, 6),    # Index ranges
        u32(0, 0, 0), u32(0, 0, 1),    # MouthMesh clips against HeadMesh
    )
    block(  # Param
        2, u32(0, 0, 0, 0), ids("ParamAngleX", "ParamMouthOpenY"),
        f32(30.0, 1.0), f32(-30.0, 0.0), f32(0.0, 0.0), u32(0, 0), u32(3, 3),
        u32(0, 1), u32(1, 1),
    )
    block(1, f32(100.0))  # PartForm
    empty(2)  # WarpForm
    empty(7)  # RotForm
    block(  # ArtMeshForm: opacity, depth and vertex offsets
        10, f32(*([1.0] * 10)), f32(300, 300, 300, 200, 400, 400, 400, 400, 400, 400),
        u32(*range(0, len(vertices), 8)),
    )
    block(len(vertices), f32(*vertices))  # VertexCoord components
    block(2, u32(0, 1))  # ParamMapRef
    block(3, u32(0, 0, 0), u32(0, 1, 2))  # ParamMapSet
    block(2, u32(0, 3), u32(3, 2))  # ParamMap
    block(5, f32(-30, 0, 30, 0, 1))  # Keypoint
    uv = [component for u in (1 / 6, 1 / 2, 5 / 6) for _ in range(4) for component in (u, 0.5)]
    block(len(uv), f32(*uv))  # TexCoord components
    indices = (0, 1, 2, 2, 3, 0) * 3
    block(len(indices), array("H", *indices))  # VertexIndex
    block(1, u32(0))  # ArtMeshRef for MouthMesh's mask
    block(2, u32(0, 3), u32(3, 1), u32(3, 1), f32(400, 200), f32(100, 200))  # DrawGroup
    block(4, u32(1, 0, 0, 0), u32(0, 0, 2, 1), i32(1, -1, -1, -1))  # DrawItem
    empty(9)  # Glue
    empty(2)  # GlueCoord
    empty(1)  # GlueForm

    assert len(blocks) == 23
    sections = [u32(*(count for count, _ in blocks)), f32(1, 0, 0, 2, 2)]
    sections.extend(field for _, fields in blocks for field in fields)
    assert len(sections) == 101
    start = 64 + 4 * len(sections)
    offsets = []
    payload = bytearray()
    for section in sections:
        payload.extend(bytes((-(start + len(payload))) % 4))
        offsets.append(start + len(payload))
        payload.extend(section)
    (ROOT / "fixture.moc3").write_bytes(b"MOC3" + u32(1) + bytes(56) + u32(*offsets) + payload)


def write_png():
    def chunk(kind, data):
        return pack(">I", len(data)) + kind + data + pack(">I", crc32(kind + data))

    row = b"\0" + b"".join(bytes(color) * 4 for color in (HEAD, BODY, MOUTH))
    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", pack(">IIBBBBB", 12, 4, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", compress(row * 4, level=9))
        + chunk(b"IEND", b"")
    )
    (ROOT / "atlas.png").write_bytes(png)


def write_json(path, data):
    path = ROOT / path
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")


def main():
    write_moc()
    write_png()
    smile = "expressions/smile.exp3.json"
    frown = "expressions/frown.exp3.json"
    tap = "motions/tap.motion3.json"
    write_json("fixture.model3.json", {
        "Version": 3,
        "FileReferences": {
            "Moc": "fixture.moc3",
            "Textures": ["atlas.png"],
            "Expressions": [{"Name": "Smile", "File": smile}, {"Name": "Frown", "File": frown}],
            "Motions": {"TapBody": [{"File": tap}]},
        },
        "Groups": [{"Target": "Parameter", "Name": "LipSync", "Ids": ["ParamMouthOpenY"]}],
        "HitAreas": [{"Id": "HeadMesh", "Name": "Head"}, {"Id": "BodyMesh", "Name": "Body"}],
    })
    write_json(smile, {
        "Type": "Live2D Expression", "FadeInTime": 0.0, "FadeOutTime": 0.0,
        "Parameters": [{"Id": "ParamMouthOpenY", "Value": 1.0, "Blend": "Overwrite"}],
    })
    write_json(frown, {
        "Type": "Live2D Expression", "FadeInTime": 0.0, "FadeOutTime": 0.0,
        "Parameters": [{"Id": "ParamAngleX", "Value": -18.0, "Blend": "Add"}],
    })
    write_json(tap, {
        "Version": 3,
        "Meta": {
            "Duration": 1.0, "Loop": False, "Fps": 30.0, "AreBeziersRestricted": True,
            "FadeInTime": 0.0, "FadeOutTime": 0.0, "CurveCount": 1, "TotalSegmentCount": 2,
            "TotalPointCount": 3, "UserDataCount": 0, "TotalUserDataSize": 0,
        },
        "Curves": [{"Target": "Parameter", "Id": "ParamAngleX", "Segments": [0, 0, 0, 0.25, 20, 0, 1, 20]}],
    })


if __name__ == "__main__":
    main()
