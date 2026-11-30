"""Blender scene of the bare unit, for the factory pack's renders. Runs inside bpy (render.py starts it).

    python scene.py <stl dir> <scene json> <out.png>

The geometry is calc.scad's (parts.scad's STLs) and the board's parts (board3d-parts.json); this file adds only
materials, lights, the camera and the scene's defects. One source: change the board, and the renders change.
"""

import json
import math
import sys
from pathlib import Path

import bpy
from mathutils import Vector

HERE = Path(__file__).resolve().parent
ENC = HERE.parents[1] / "enclosure"
B3D = json.loads((ENC / "board3d.json").read_text())
PARTS = json.loads((ENC / "board3d-parts.json").read_text())
_P = json.loads((HERE.parents[1] / "screen" / "panel.json").read_text())
TONES = _P["panels"][_P["calc"]]["tones"]  # the one source the site uses too: background = the pixels, edge = the glass round them
COPPER = json.loads((ENC / "board3d-copper.json").read_text())  # copper3d.py: tracks and vias of the outer layers
CU_BOX, CU_PPM = (-1.0, -8.0, 81.0, 111.0), 16  # the copper maps' extent (board frame, mm) and pixels per mm
Z_BB, Z_BT = 7.2, 8.4  # parts.scad's PACKZ (render.py checks them)


def hexrgb(h):
    h = h.lstrip("#")
    return tuple((int(h[i : i + 2], 16) / 255) ** 2.2 for i in (0, 2, 4)) + (1,)


def mat(name, color, rough=0.4, metal=0.0, trans=0.0, ior=1.45, emit=None):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    p = m.node_tree.nodes["Principled BSDF"]
    p.inputs["Base Color"].default_value = hexrgb(color)
    p.inputs["Roughness"].default_value = rough
    p.inputs["Metallic"].default_value = metal
    p.inputs["IOR"].default_value = ior
    if trans:
        p.inputs["Transmission Weight"].default_value = trans
    b = m.node_tree.nodes.new("ShaderNodeBevel")  # rounded edges in the shader: CAD meshes have knife edges
    b.inputs["Radius"].default_value = 0.12
    m.node_tree.links.new(b.outputs["Normal"], p.inputs["Normal"])
    if emit:
        p.inputs["Emission Color"].default_value = hexrgb(emit[0])
        p.inputs["Emission Strength"].default_value = emit[1]
    return m


M = {}


def copper_image(face):
    """The face's copper as an image over CU_BOX: red = copper (tracks, via rings), green = a via's hole."""
    import numpy as np
    x0, y0, x1, y1 = CU_BOX
    w, h = int((x1 - x0) * CU_PPM), int((y1 - y0) * CU_PPM)
    cu, hole = np.zeros((h, w), np.float32), np.zeros((h, w), np.float32)

    def stroke(a, xa, ya, xb, yb, r):  # a round-ended line of radius r mm, antialiased
        px = [(q - x0) * CU_PPM for q in (xa, xb)]
        py = [(q - y0) * CU_PPM for q in (ya, yb)]
        rp = r * CU_PPM
        i0, i1 = max(int(min(px) - rp - 1), 0), min(int(max(px) + rp + 2), w)
        j0, j1 = max(int(min(py) - rp - 1), 0), min(int(max(py) + rp + 2), h)
        if i0 >= i1 or j0 >= j1:
            return
        jj, ii = np.mgrid[j0:j1, i0:i1] + 0.5
        dx, dy = px[1] - px[0], py[1] - py[0]
        t = np.clip(((ii - px[0]) * dx + (jj - py[0]) * dy) / max(dx * dx + dy * dy, 1e-9), 0, 1)
        d = np.hypot(ii - px[0] - t * dx, jj - py[0] - t * dy)
        a[j0:j1, i0:i1] = np.maximum(a[j0:j1, i0:i1], np.clip(rp - d + 0.5, 0, 1))

    for xa, ya, xb, yb, tw in COPPER.get(face, []):
        stroke(cu, xa, ya, xb, yb, tw / 2)
    for x, y, d, dh in COPPER.get("vias", []):
        stroke(cu, x, y, x, y, d / 2)
        stroke(hole, x, y, x, y, dh / 2)
    img = bpy.data.images.new(f"copper_{face}", w, h, alpha=False, float_buffer=True)
    img.colorspace_settings.name = "Non-Color"
    px = np.zeros((h, w, 4), np.float32)
    px[..., 0], px[..., 1], px[..., 3] = cu, hole, 1
    img.pixels.foreach_set(px.ravel())  # Blender's rows run bottom-up, as y does
    return img


def mat_board():
    """The solder mask over copper: lighter and raised where a track runs under it, dark in a via's hole, and a slightly
    uneven roughness, as real mask is. Front and back maps from board3d-copper.json; the frame is the board's (mm)."""
    m = mat("board_mask", B3D["colors"]["board"], 0.35)
    nt, p = m.node_tree, m.node_tree.nodes["Principled BSDF"]
    L = nt.links.new
    tc, sep = nt.nodes.new("ShaderNodeTexCoord"), nt.nodes.new("ShaderNodeSeparateXYZ")
    L(tc.outputs["Object"], sep.inputs[0])
    x0, y0, x1, y1 = CU_BOX
    uv = nt.nodes.new("ShaderNodeCombineXYZ")
    for axis, lo, span in ((0, x0, x1 - x0), (1, y0, y1 - y0)):
        a = node(m, "ShaderNodeMath", **{})
        a.operation, a.inputs[1].default_value = "SUBTRACT", lo
        b = node(m, "ShaderNodeMath")
        b.operation, b.inputs[1].default_value = "DIVIDE", span
        L(sep.outputs[axis], a.inputs[0])
        L(a.outputs[0], b.inputs[0])
        L(b.outputs[0], uv.inputs[axis])
    faces = []
    for face in ("front", "back"):
        t = nt.nodes.new("ShaderNodeTexImage")
        t.image, t.interpolation, t.extension = copper_image(face), "Cubic", "CLIP"
        L(uv.outputs[0], t.inputs["Vector"])
        faces.append(nt.nodes.new("ShaderNodeSeparateColor"))
        L(t.outputs["Color"], faces[-1].inputs[0])
    geo, nz = nt.nodes.new("ShaderNodeNewGeometry"), nt.nodes.new("ShaderNodeSeparateXYZ")
    L(geo.outputs["Normal"], nz.inputs[0])
    up = node(m, "ShaderNodeMath")
    up.operation = "GREATER_THAN"
    L(nz.outputs[2], up.inputs[0])  # the front faces +z (z runs from the back)
    pick = []
    for ch in (0, 1):  # copper, hole
        mx = nt.nodes.new("ShaderNodeMix")
        L(up.outputs[0], mx.inputs["Factor"])
        L(faces[1].outputs[ch], mx.inputs["A"])
        L(faces[0].outputs[ch], mx.inputs["B"])
        pick.append(mx)
    light = nt.nodes.new("ShaderNodeMix")
    light.data_type = "RGBA"
    light.inputs["A"].default_value = hexrgb(B3D["colors"]["board"])
    light.inputs["B"].default_value = tuple(min(1, c * 1.45 + 0.02) for c in hexrgb(B3D["colors"]["board"])[:3]) + (1,)
    f = node(m, "ShaderNodeMath")
    f.operation, f.inputs[1].default_value = "MULTIPLY", 0.7
    L(pick[0].outputs["Result"], f.inputs[0])
    L(f.outputs[0], light.inputs["Factor"])
    dark = nt.nodes.new("ShaderNodeMix")
    dark.data_type = "RGBA"
    L(pick[1].outputs["Result"], dark.inputs["Factor"])
    L(light.outputs["Result"], dark.inputs["A"])
    dark.inputs["B"].default_value = (0.02, 0.02, 0.02, 1)
    L(dark.outputs["Result"], p.inputs["Base Color"])
    bump = nt.nodes.new("ShaderNodeBump")
    bump.inputs["Distance"].default_value = 0.035  # 1 oz copper under the mask, in mm
    L(pick[0].outputs["Result"], bump.inputs["Height"])
    bev = [n for n in nt.nodes if n.bl_idname == "ShaderNodeBevel"][0]
    L(bev.outputs["Normal"], bump.inputs["Normal"])
    L(bump.outputs["Normal"], p.inputs["Normal"])
    noise = nt.nodes.new("ShaderNodeTexNoise")
    noise.inputs["Scale"].default_value = 0.6
    rr = nt.nodes.new("ShaderNodeMapRange")
    rr.inputs["To Min"].default_value, rr.inputs["To Max"].default_value = 0.5, 0.62  # matte LPI mask: no haze at a low angle
    L(tc.outputs["Object"], noise.inputs["Vector"])
    L(noise.outputs["Fac"], rr.inputs["Value"])
    L(rr.outputs["Result"], p.inputs["Roughness"])
    return m


def materials():
    M["mask"] = mat("mask", B3D["colors"]["board"], 0.35)
    M["board_mask"] = mat_board()
    M["ink"] = mat("ink", "#E4E4DC", 0.6)  # silkscreen white is an off-white; pure white blows out
    M["gold"] = mat("gold", "#D4A94A", 0.25, 1.0)
    M["glass"] = mat("glass", TONES["edge"], 0.08, 0.0)  # the glass round the pixels (panel.json tones.edge)
    M["switch"] = mat("switch", "#141416", 0.5)
    M["brass"] = mat("brass", B3D["colors"]["actuator"], 0.3, 1.0)
    M["wheel"] = mat("wheel", B3D["colors"]["wheel"], 0.6)
    M["steel"] = mat("steel", "#C8C8CC", 0.25, 1.0)
    M["steel"].node_tree.nodes["Principled BSDF"].inputs["Anisotropic"].default_value = 0.6  # brushed shields and shells
    M["pouch"] = mat("pouch", "#C9CACD", 0.35, 0.8)
    M["speaker"] = mat("speaker", "#1B1B1E", 0.5)
    M["rubber"] = mat("rubber", "#2C2C2E", 0.8)
    M["red"] = mat("red", "#C01818", 0.45)
    M["black"] = mat("black", "#151515", 0.45)
    M["chip"] = mat("chip", "#1A1A1C", 0.45)
    M["cap"] = mat("cap", "#A08060", 0.5)
    M["res"] = mat("res", "#1E1E20", 0.5)
    M["dust"] = mat("dust", "#E8E2D0", 0.9)
    M["flux"] = mat("flux", "#C8902A", 0.1, 0.0, 0.6)
    M["smudge"] = mat("smudge", "#EDEDE6", 0.7)
    M["scratch"] = mat("scratch", "#7E837A", 0.85)  # a gouge scatters light: a grey line on the pale screen, seen without the ring
    M["desk"] = mat("desk", "#E9E6DF", 0.7)
    M["nylon"] = mat("nylon", "#EDE6D3", 0.55)
    M["dirt"] = mat("dirt", "#8C8478", 0.8)
    M["white_nylon"] = mat("white_nylon", "#F7F5EE", 0.5)


def load(stl_dir, name, m):
    bpy.ops.wm.stl_import(filepath=str(Path(stl_dir) / f"{name}.stl"))
    o = bpy.context.selected_objects[0]
    o.name = name
    o.data.materials.append(M[m])
    bpy.ops.object.shade_auto_smooth(angle=math.radians(35))
    return o


def box(name, x, y, z, w, l, h, m, turn=0):
    bpy.ops.mesh.primitive_cube_add(size=1, location=(x, y, z))
    o = bpy.context.object
    o.name = name
    o.scale = (w, l, h)
    o.rotation_euler[2] = math.radians(turn)
    o.data.materials.append(M[m])
    return o


def wire(name, pts, m, d=0.7):
    c = bpy.data.curves.new(name, "CURVE")
    c.dimensions = "3D"
    c.bevel_depth = d / 2
    c.bevel_resolution = 3
    s = c.splines.new("POLY")
    s.points.add(len(pts) - 1)
    for i, p in enumerate(pts):
        s.points[i].co = (*p, 1)
    o = bpy.data.objects.new(name, c)
    o.data.materials.append(M[m])
    bpy.context.collection.objects.link(o)
    return o


def leads(v):
    """calc.scad's leads(bare = true), rebuilt as curves so that a scene can move them (the 'wires' defect)."""
    cell, spk, plugs = B3D["cell"], B3D["speaker"], B3D["plugs"]
    zc = Z_BB - cell["t"] + cell["t"] / 2
    zs = Z_BB - spk["t"] + spk["t"] - 0.6
    zp = Z_BB - 0.5
    cw, sw = plugs["cell"]["wire"], plugs["speaker"]["wire"]
    way = v.get("wires", "path")
    lift = 1.2 if way == "loose" else 0.0
    for k in (-1, 1):
        m = "red" if k < 0 else "black"
        c = [[cell["x"] + cell["l"] / 2, cell["y"] + 12 + k * 0.8, zc - 0.6], [cw[2][0] + k * 0.8, cw[2][1], zc - lift],
             [cw[1][0] + k * 0.8, cw[1][1], zp - lift], [cw[0][0] + k * 0.8, cw[0][1], zp]]
        if way == "over":  # the fail: the cell's leads looped out past the foot, across the board's edge
            c = [c[0], [72 + k * 0.8, 58, zc - 1.5], [77 + k * 0.8, 63, zp - 2.5], [66, 66.5 + k * 0.6, zp - 1.5], c[3]]
        wire(f"cell_{m}", c, m)
        s = [[spk["x"] + spk["l"] / 2, spk["y"] + k * 1.2, zs], [sw[2][0], sw[2][1] + k * 0.8, zs - lift],
             [sw[1][0], sw[1][1] + k * 0.8, zp - lift], [sw[0][0], sw[0][1] + k * 0.8, zp]]
        wire(f"spk_{m}", s, m)


def board_parts():
    kinds = {"r": "res", "c": "cap", "u": "chip", "q": "chip", "d": "chip", "l": "chip", "y": "steel", "j": "steel", "sw": "chip"}
    for ref, kind, x, y, w, l, ht, _turn in PARTS["back"]:  # board3d.json's frame; the turn is in w and l already
        if kind == "pad":
            continue
        box(ref, x, y, Z_BB - ht / 2, w, l, ht, kinds.get(kind, "chip"))


# The two wire-to-board sockets on the back and their plugs (bom-catalog.json; sizes from the catalogue's description,
# the plugs' [E]): name, socket (across the pins, along the mating way, height), plug (across, length, height).
PLUGS = {"speaker": ("SH", (4.0, 4.32, 2.9), (3.0, 4.0, 2.3)), "cell": ("GH", (5.75, 4.25, 4.13), (4.3, 4.6, 3.3))}


def plugs(v):
    """Each socket where board3d.json puts it, opening toward its lead; its plug pushed home (or out, a defect)."""
    for name, (_kind, sock, plug) in PLUGS.items():
        at, wire = B3D["plugs"][name]["at"], B3D["plugs"][name]["wire"]
        d = Vector((wire[0][0] - at[0], wire[0][1] - at[1], 0)).normalized()
        turn = math.degrees(math.atan2(d.y, d.x)) + 90  # the socket's width runs across d
        c = Vector((at[0], at[1], 0))
        box(f"{name}_socket", c.x, c.y, Z_BB - sock[2] / 2, sock[0], sock[1], sock[2], "nylon", turn)
        out = v.get("unplugged", {}).get(name, 0.0)  # mm the plug stands out of its socket
        pc = c + d * (sock[1] / 2 - 0.4 + out)
        box(f"{name}_plug", pc.x, pc.y, Z_BB - plug[2] / 2 - 0.25, plug[0], plug[1], plug[2], "white_nylon", turn)


def defects(v):
    for d in v.get("dust", []):  # [x, y, r] on the screen's glass
        bpy.ops.mesh.primitive_uv_sphere_add(radius=d[2], location=(d[0], d[1], Z_BT + 1.3 + 1.64 + d[2] * 0.3))
        o = bpy.context.object
        o.scale[2] = 0.3
        o.data.materials.append(M["dust"])
    for d in v.get("scratch", []):  # [x0, y0, x1, y1, width]
        x0, y0, x1, y1, w = d
        ln = math.hypot(x1 - x0, y1 - y0)
        box("scratch", (x0 + x1) / 2, (y0 + y1) / 2, Z_BT + 1.3 + 1.64 + 0.005, ln, w, 0.01, "scratch",
            math.degrees(math.atan2(y1 - y0, x1 - x0)))
    for d in v.get("smudge", []):  # [x, y, r, "front"|"back"]: ink where no ink belongs
        z = Z_BT + 0.02 if d[3] == "front" else Z_BB - 0.02
        bpy.ops.mesh.primitive_cylinder_add(radius=d[2], depth=0.03, location=(d[0], d[1], z), vertices=24)
        o = bpy.context.object
        o.scale[0] = 1.6
        o.rotation_euler[2] = 0.6
        o.data.materials.append(M["smudge"])
    for d in v.get("spot", []):  # [x, y, r, "mask"|"ink"|"dirt"]: a pinhole (mask showing through ink), ink, or dirt
        bpy.ops.mesh.primitive_cylinder_add(radius=d[2], depth=0.02, location=(d[0], d[1], Z_BT + 0.045), vertices=20)
        o = bpy.context.object
        o.data.materials.append(M[{"mask": "mask", "ink": "smudge", "dirt": "dirt"}[d[3]]])
    for d in v.get("patch", []):  # [x, y, w, h, "mask"|"ink"|"dirt", turn]: a gap in a line, a filled counter, a stain
        box("patch", d[0], d[1], Z_BT + 0.045, d[2], d[3], 0.02, {"mask": "mask", "ink": "smudge", "dirt": "dirt"}[d[4]],
            d[5] if len(d) > 5 else 0)
    for d in v.get("flux", []):  # [x, y, r] on the back
        bpy.ops.mesh.primitive_uv_sphere_add(radius=d[2], location=(d[0], d[1], Z_BB))
        o = bpy.context.object
        o.scale[2] = 0.15
        o.data.materials.append(M["flux"])


def tilt_switch(objs, v):
    """The 'tilt' defect: one key switch, [index in board3d.json keys, degrees], tipped about its own x axis."""
    if "tilt" not in v:
        return
    i, deg = v["tilt"]
    k = B3D["keys"][i]
    for name in ("switch_body", "plunger"):
        o = objs[name]
        bpy.ops.object.select_all(action="DESELECT")
        o.select_set(True)
        bpy.context.view_layer.objects.active = o
        bpy.ops.mesh.separate(type="LOOSE")
        for p in bpy.context.selected_objects:
            c = sum((Vector(q) for q in p.bound_box), Vector()) / 8
            if abs(c.x - k["x"]) < 2.6 and abs(c.y - k["y"]) < 2.6:
                bpy.context.scene.cursor.location = (k["x"], k["y"] - 2.55, Z_BT)
                bpy.ops.object.select_all(action="DESELECT")
                p.select_set(True)
                bpy.context.view_layer.objects.active = p
                bpy.ops.object.origin_set(type="ORIGIN_CURSOR")
                p.rotation_euler[0] = math.radians(deg)


def nudge(v):
    """Move or turn one loose piece of a part, about its own centre ('nudge' = [[part, x, y, dx, dy, dz, axis, degrees]]):
    a wheel tipped, a USB-C port lifted, a key's button stuck down."""
    for name, x, y, dx, dy, dz, axis, deg in v.get("nudge", []):
        o = bpy.data.objects.get(name)
        if o is None:
            continue
        bpy.ops.object.select_all(action="DESELECT")
        o.select_set(True)
        bpy.context.view_layer.objects.active = o
        bpy.ops.mesh.separate(type="LOOSE")
        best = min(bpy.context.selected_objects,
                   key=lambda p: ((sum((Vector(q) for q in p.bound_box), Vector()) / 8).xy - Vector((x, y))).length)
        c = best.matrix_world @ (sum((Vector(q) for q in best.bound_box), Vector()) / 8)
        bpy.context.scene.cursor.location = c
        bpy.ops.object.select_all(action="DESELECT")
        best.select_set(True)
        bpy.context.view_layer.objects.active = best
        bpy.ops.object.origin_set(type="ORIGIN_CURSOR")
        best.location += Vector((dx, dy, dz))
        best.rotation_euler["xyz".index(axis)] += math.radians(deg)


def camera(v):
    c = v["camera"]
    cam = bpy.data.objects.new("cam", bpy.data.cameras.new("cam"))
    bpy.context.collection.objects.link(cam)
    cam.location = c["from"]
    fwd = (Vector(c["at"]) - Vector(c["from"])).normalized()
    up = Vector(c.get("up", (0, 1, 0) if abs(fwd.z) > 0.8 else (0, 0, 1)))  # the board's top stays up; side views stand
    right = fwd.cross(up).normalized()
    up = right.cross(fwd).normalized()
    from mathutils import Matrix
    cam.rotation_euler = Matrix((right, up, -fwd)).transposed().to_euler()
    if "roll" in c:
        cam.rotation_euler.rotate_axis("Z", math.radians(c["roll"]))
    cam.data.lens = c.get("lens", 85)
    cam.data.clip_start, cam.data.clip_end = 1, 5000
    # depth of field as a real macro lens at f/N (default f/22). The scene's units are mm but Blender reads them as m,
    # so the f-number Blender sees is N / 1000 (the same aperture in mm)
    cam.data.dof.use_dof = c.get("fstop", 0) > 0  # off unless a view asks: an inspection picture is sharp (the maintainer, 11-29)
    cam.data.dof.focus_distance = (Vector(c["at"]) - Vector(c["from"])).length
    cam.data.dof.aperture_fstop = max(c.get("fstop", 0), 0.1) / 1000
    bpy.context.scene.camera = cam


def node(m, kind, **inputs):
    n = m.node_tree.nodes.new(kind)
    for k, val in inputs.items():
        n.inputs[k].default_value = val
    return n


def link(m, a, b):
    m.node_tree.links.new(a, b)


def mat_cutting_mat():
    """A grounded ESD bench mat, as on the factory's benches: matte two-layer rubber in a muted green, with a faint 10 mm
    grid (the maintainer, 2026-11-29: an ESD mat, not a cutting mat). Scale comes from the printed scale card."""
    m = mat("cutmat", "#3B6A50", 0.92)
    p = m.node_tree.nodes["Principled BSDF"]
    tc = m.node_tree.nodes.new("ShaderNodeTexCoord")
    sep = m.node_tree.nodes.new("ShaderNodeSeparateXYZ")
    link(m, tc.outputs["Object"], sep.inputs[0])
    lines = []
    for axis in ("X", "Y"):
        for step, w in ((10, 0.25), (50, 0.5)):
            mod = node(m, "ShaderNodeMath")
            mod.operation = "PINGPONG"
            mod.inputs[1].default_value = step / 2
            link(m, sep.outputs[axis], mod.inputs[0])
            lt = node(m, "ShaderNodeMath")
            lt.operation = "LESS_THAN"
            lt.inputs[1].default_value = w / 2
            link(m, mod.outputs[0], lt.inputs[0])
            lines.append(lt)
    acc = lines[0]
    for l in lines[1:]:
        mx = node(m, "ShaderNodeMath")
        mx.operation = "MAXIMUM"
        link(m, acc.outputs[0], mx.inputs[0])
        link(m, l.outputs[0], mx.inputs[1])
        acc = mx
    mix = m.node_tree.nodes.new("ShaderNodeMix")
    mix.data_type = "RGBA"
    mix.inputs[6].default_value = hexrgb("#3B6A50")
    mix.inputs[7].default_value = hexrgb("#557F66")  # the grid only a shade lighter: printed on rubber, not a cutting mat's ink
    link(m, acc.outputs[0], mix.inputs[0])
    link(m, mix.outputs[2], p.inputs["Base Color"])
    return m


def mat_bamboo():
    """A bamboo desk: laminated strips about 22 mm wide, each a little different, with a fine grain along them."""
    m = mat("bamboo", "#D2B07E", 0.45)
    p = m.node_tree.nodes["Principled BSDF"]
    tc = m.node_tree.nodes.new("ShaderNodeTexCoord")
    brick = node(m, "ShaderNodeTexBrick", Scale=1.0, **{"Mortar Size": 0.004, "Brick Width": 380.0, "Row Height": 22.0, "Bias": 0.0})
    brick.offset = 0.37
    brick.inputs["Color1"].default_value = hexrgb("#D8B886")
    brick.inputs["Color2"].default_value = hexrgb("#C29A62")
    brick.inputs["Mortar"].default_value = hexrgb("#A47A45")
    link(m, tc.outputs["Object"], brick.inputs["Vector"])
    wave = node(m, "ShaderNodeTexWave", Scale=0.035, Distortion=6.0, Detail=6.0)
    wave.wave_type = "BANDS"
    wave.bands_direction = "Y"
    link(m, tc.outputs["Object"], wave.inputs["Vector"])
    mix = m.node_tree.nodes.new("ShaderNodeMix")
    mix.data_type = "RGBA"
    mix.blend_type = "MULTIPLY"
    mix.inputs[0].default_value = 0.22
    link(m, brick.outputs["Color"], mix.inputs[6])
    link(m, wave.outputs["Color"], mix.inputs[7])
    link(m, mix.outputs[2], p.inputs["Base Color"])
    return m


def environment(v):
    """Desk, mat, unit (the maintainer, 2026-11-29). The unit lies on its feet for a front view, face down for a back view."""
    if v.get("void"):
        return
    back = v["camera"]["from"][2] < 0
    z = Z_BT + 1.3 + 1.64 + 0.05 if back else Z_BB - 5.8  # the screen's glass, or the feet's tips, on the mat
    s = -1 if back else 1
    bpy.ops.mesh.primitive_cube_add(size=1, location=(40, 52, z - s * 1.0))
    mt = bpy.context.object
    mt.scale = (600, 450, 2)  # a bench mat, wider than the frame
    mt.rotation_euler[2] = math.radians(90 - 3)
    bpy.ops.object.transform_apply(location=False, rotation=False, scale=True)  # mm in the shaders' object space
    mt.data.materials.append(mat_cutting_mat())
    a = math.radians(90 - 3)  # the mat's grounding snap, a 10 mm steel stud near its far corner, with its cord
    sx, sy = 40 + 270 * math.cos(a) - 200 * math.sin(a), 52 + 270 * math.sin(a) + 200 * math.cos(a)
    bpy.ops.mesh.primitive_cylinder_add(radius=5, depth=3, location=(sx, sy, z + s * 1.5))
    bpy.context.object.data.materials.append(M["steel"])
    bpy.ops.mesh.primitive_cube_add(size=1, location=(40, 52, z - s * 2.0 - s * 15))
    dk = bpy.context.object
    dk.scale = (1400, 900, 30)
    dk.rotation_euler[2] = math.radians(8)
    bpy.ops.object.transform_apply(location=False, rotation=False, scale=True)
    dk.data.materials.append(mat_bamboo())


TOTE = {"grey": "#3A3B3E", "green": "#2F8A3E", "yellow": "#E0B21C", "red": "#C2261E"}


def totes(v):
    """ESD totes on the desk around the mat (factory-test.md §25.9): a stock tote in its colour, slotted dividers, boards
    standing on edge, and a label on the front. Front views only: they stand on the desk."""
    if not v.get("totes") or v["camera"]["from"][2] < 0:
        return
    desk = Z_BB - 5.8 - 2.0  # the bamboo's top (environment())
    for i, tt in enumerate(v["totes"]):
        x, y = tt["at"]
        L, W, H, w = tt.get("size", [300, 200, 120]) + [3]
        m = f"tote_{tt['color']}"
        if m not in M:
            M[m] = mat(m, TOTE[tt["color"]], 0.55)
        z0 = desk
        box(f"tote{i}_floor", x, y, z0 + w / 2, L, W, w, m)
        for sy in (-1, 1):
            box(f"tote{i}_wy{sy}", x, y + sy * (W - w) / 2, z0 + H / 2, L, w, H, m)
        for sx in (-1, 1):
            box(f"tote{i}_wx{sx}", x + sx * (L - w) / 2, y, z0 + H / 2, w, W, H, m)
        pitch, n = 15, int((L - 2 * w) // 15)
        if "divider" not in M:
            M["divider"] = mat("divider", "#202022", 0.7)
        for k in range(1, n):
            box(f"tote{i}_d{k}", x - L / 2 + w + k * pitch, y, z0 + w + 45, 2, W - 2 * w, 90, "divider")
        for k in range(tt.get("boards", 0)):
            sx = x - L / 2 + w + (k + 1.5) * pitch + 2
            box(f"tote{i}_b{k}", sx, y, z0 + w + 109.3 / 2, 1.2, 80, 109.3, "mask")
        # the label on the front wall: a white card with the word in the tote's colour
        lx, ly, lz = x, y - W / 2 - 0.6, z0 + H * 0.55
        box(f"tote{i}_label", lx, ly, lz, 130, 0.6, 60, "ink")
        cu = bpy.data.curves.new(f"tote{i}_txt", "FONT")
        cu.body = tt.get("label", "")
        cu.align_x, cu.align_y, cu.size = "CENTER", "CENTER", 34
        o = bpy.data.objects.new(f"tote{i}_txt", cu)
        bpy.context.collection.objects.link(o)
        o.location = (lx, ly - 0.7, lz)
        o.rotation_euler = (math.radians(90), 0, 0)
        o.data.materials.append(M[m] if tt["color"] != "grey" else M["divider"])


def lights(v):
    w = bpy.context.scene.world = bpy.data.worlds.new("w")
    w.use_nodes = True
    bg = w.node_tree.nodes["Background"]
    bg.inputs["Color"].default_value = (0.9, 0.9, 0.92, 1)
    bg.inputs["Strength"].default_value = 0.35
    hdr = Path(bpy.utils.system_resource("DATAFILES", path="studiolights/world")) / "studio.exr"  # ships with Blender
    if hdr.exists():
        env = w.node_tree.nodes.new("ShaderNodeTexEnvironment")
        env.image = bpy.data.images.load(str(hdr))
        w.node_tree.links.new(env.outputs["Color"], bg.inputs["Color"])
        bg.inputs["Strength"].default_value = 0.3
    sz = 1 if v["camera"]["from"][2] >= 0 else -1  # lights over the face the camera sees, fixed in the room
    for at, e in (((-240, 420, sz * 560), 2.4e6), ((460, -160, sz * 480), 1.0e6)):  # twice as far: soft, not washed out (the maintainer, 11-29)
        l = bpy.data.objects.new("l", bpy.data.lights.new("l", "AREA"))
        l.data.energy = e
        l.data.size = 300
        bpy.context.collection.objects.link(l)
        l.location = Vector(at)
        l.rotation_euler = (Vector((40, 55, 4)) - l.location).to_track_quat("-Z", "Y").to_euler()
    # a rim light low behind the board, opposite the camera: edges, solder fillets and the wheels catch it
    cam = Vector(v["camera"]["from"])
    rim = Vector((40 - (cam.x - 40) * 0.8, 55 - (cam.y - 55) * 0.8, sz * 60))
    l = bpy.data.objects.new("rim", bpy.data.lights.new("rim", "AREA"))
    l.data.energy, l.data.size = 2.5e5, 60
    bpy.context.collection.objects.link(l)
    l.location = rim
    l.rotation_euler = (Vector((40, 55, 4)) - rim).to_track_quat("-Z", "Y").to_euler()


def main(stl_dir, scene_json, out):
    v = json.loads(scene_json)
    bpy.ops.wm.read_factory_settings(use_empty=True)
    materials()
    objs = {}
    for name, m in (("board", "board_mask"), ("ink_front", "ink"), ("ink_back", "ink"), ("ring", "gold"), ("panel", "glass"),
                    ("switch_body", "switch"), ("plunger", "brass"), ("wheels", "wheel"), ("wheel_body", "steel"),
                    ("usb", "steel"), ("cell", "pouch"), ("speaker", "speaker"), ("feet", "rubber")):
        objs[name] = load(stl_dir, name, m)
    p = B3D["panel"]  # the active area: a darker window in the glass
    box("window", p["x"] + p["win_dx"], p["y"] + p["win_dy"], Z_BT + 1.3 + 1.64 + 0.002, p["win_w"], p["win_h"], 0.004, "glass")
    bpy.data.objects["window"].data.materials[0] = mat("win", TONES["background"], 0.15)  # the pixels (panel.json tones.background)
    board_parts()
    leads(v)
    plugs(v)
    tilt_switch(objs, v)
    nudge(v)
    defects(v)
    for name, (dx, dy, dz, rz) in v.get("move", {}).items():  # explode a part for a step, or misplace it for a defect
        for o in [o for o in bpy.data.objects if o.name == name or o.name.startswith(name + "_")]:
            c = sum((Vector(q) for q in o.bound_box), Vector()) / 8
            o.location = o.matrix_world @ c
            o.data.transform(__import__("mathutils").Matrix.Translation(-c)) if hasattr(o.data, "transform") else None
            o.location += Vector((dx, dy, dz))
            o.rotation_euler[2] += math.radians(rz)
    for name, (px, py, pz, axis, deg) in v.get("hinge", {}).items():  # a part lifted on one edge (plug first, then lay down)
        for o in [o for o in bpy.data.objects if o.name == name]:
            bpy.context.scene.cursor.location = (px, py, pz)
            bpy.ops.object.select_all(action="DESELECT")
            o.select_set(True)
            bpy.context.view_layer.objects.active = o
            bpy.ops.object.origin_set(type="ORIGIN_CURSOR")
            o.rotation_euler["xyz".index(axis)] += math.radians(deg)
    for name in v.get("hide", []):
        for o in [o for o in bpy.data.objects if o.name == name or o.name.startswith(name + "_")]:
            o.hide_render = True
    camera(v)
    environment(v)
    totes(v)
    lights(v)
    s = bpy.context.scene
    eevee = __import__("os").environ.get("PACK_ENGINE") == "eevee"  # the quick preview (the maintainer signs off first)
    s.render.engine = "BLENDER_EEVEE" if eevee else "CYCLES"
    if eevee:
        s.eevee.taa_render_samples = 16
        s.render.resolution_percentage = 50  # 900 px: enough to judge framing, defects and light
        s.eevee.use_raytracing = True
    dev = __import__("os").environ.get("PACK_DEVICE", "OPTIX")  # a build machine's RTX 3080 (the maintainer, 2026-11-29); CPU elsewhere
    if not eevee and dev != "CPU":
        prefs = bpy.context.preferences.addons["cycles"].preferences
        for kind in (dev, "CUDA"):
            try:
                prefs.compute_device_type = kind
                prefs.get_devices()
                gpus = [d for d in prefs.devices if d.type == kind]
            except TypeError:
                gpus = []
            if gpus:
                for d in prefs.devices:
                    d.use = d.type == kind
                s.cycles.device = "GPU"
                s.cycles.denoiser = "OPTIX" if kind == "OPTIX" else "OPENIMAGEDENOISE"
                break
        else:
            sys.exit(f"scene.py: PACK_DEVICE={dev} but Blender sees no {dev} or CUDA device (set PACK_DEVICE=CPU)")
    s.cycles.samples = int(__import__("os").environ.get("PACK_SAMPLES", v.get("samples", 96)))
    s.cycles.use_adaptive_sampling = True
    s.cycles.max_bounces = 8
    s.cycles.use_denoising = True
    s.cycles.adaptive_threshold = 0.005  # finer than the default 0.01: the mask's small highlights stay clean
    s.render.resolution_x, s.render.resolution_y = v.get("size", [1800, 1290])  # 150 mm wide at 300 dpi
    s.render.image_settings.file_format = "JPEG"
    s.render.image_settings.quality = 88
    s.view_settings.view_transform = "AgX"
    s.view_settings.exposure = float(__import__("os").environ.get("PACK_EXPOSURE", v["camera"].get("exposure", v.get("exposure", -1.0))))  # stops; -1 keeps
    # the white ink, the silver screen (panel.json) and the gold tops off the top of the curve (the maintainer, 11-29: washed out)
    s.render.filepath = out
    bpy.ops.render.render(write_still=True)
    callouts(v, out)


def callouts(v, out):
    """A ring round each place to look (scenes.toml 'mark' = [[x, y, z, r mm]]): red on a defect, amber on an acceptable."""
    marks = v.get("mark", [])
    if not marks:
        return
    from bpy_extras.object_utils import world_to_camera_view
    from PIL import Image, ImageDraw
    s = bpy.context.scene
    im = Image.open(out).convert("RGB")
    w, h = im.size
    d = ImageDraw.Draw(im)
    col = (215, 25, 25) if v.get("grade") == "defect" else (230, 150, 0)
    cam = s.camera
    for x, y, z, r in marks:
        c = world_to_camera_view(s, cam, Vector((x, y, z)))
        e = world_to_camera_view(s, cam, Vector((x + r, y, z)))
        cx, cy = c.x * w, (1 - c.y) * h
        rad = max(abs(e.x - c.x) * w, w * 0.03)
        t = max(3, int(w / 260))
        d.ellipse([cx - rad, cy - rad, cx + rad, cy + rad], outline=col, width=t)
    im.save(out, quality=90)


if __name__ == "__main__":
    a = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else sys.argv[1:]
    main(*a[:3])
