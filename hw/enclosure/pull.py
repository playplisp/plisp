"""Both SH shells slide straight out of a two-part mould (calc.md, "Straight out of the mould").

    uv run --frozen --project hw python hw/enclosure/pull.py            # the gate: calc.scad's shells and keys
    uv run --frozen --project hw python hw/enclosure/pull.py a.stl ...  # any STL, pulled along z

In every column along the pull a part must be one solid run. A gap between two runs is caught: the steel that
fills it cannot leave. And every face of the two shells leans at least MIN_DRAFT from the pull (the keys' draft is
mould.py's, which renders them as moulded, without the inlays): a face parallel to it scrapes the steel all the way out.
"""

import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / "tools" / "hw"))
from gate import find_tool  # noqa: E402

STEP = 0.2
MIN_DRAFT = 1.0      # degrees
SLIVER = 0.03        # mm along the pull: the edge of a thin slice that calc.scad hulls, not a face


def load(path):
    b = Path(path).read_bytes()
    n = int.from_bytes(b[80:84], "little")
    if len(b) == 84 + 50 * n:
        return np.frombuffer(b[84:], np.dtype([("n", "<3f4"), ("v", "<9f4"), ("a", "<u2")]))["v"].reshape(-1, 3, 3).astype(float)
    rows = [line.split()[1:] for line in b.decode().splitlines() if line.strip().startswith("vertex")]
    return np.array(rows, float).reshape(-1, 3, 3)


def caught(path):
    """(columns, caught columns as [x, y, z0, z1], columns that the mesh does not close)."""
    off, hits = np.array([0.0371, 0.0513]), {}   # off the model's round numbers, so no column is on an edge
    for a, b, c in load(path):
        d = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])
        if abs(d) < 1e-9:
            continue
        lo = np.ceil((np.minimum(np.minimum(a, b), c)[:2] - off) / STEP).astype(int)
        hi = np.floor((np.maximum(np.maximum(a, b), c)[:2] - off) / STEP).astype(int)
        if (hi < lo).any():
            continue
        i, j = np.meshgrid(np.arange(lo[0], hi[0] + 1), np.arange(lo[1], hi[1] + 1), indexing="ij")
        x, y = i * STEP + off[0], j * STEP + off[1]
        u = ((x - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (y - a[1])) / d
        v = ((b[0] - a[0]) * (y - a[1]) - (x - a[0]) * (b[1] - a[1])) / d
        z = a[2] + u * (b[2] - a[2]) + v * (c[2] - a[2])
        for p in np.argwhere((u >= 0) & (v >= 0) & (u + v <= 1)):
            q = tuple(p)
            hits.setdefault((i[q], j[q]), []).append(z[q])
    bad, odd = [], 0
    for (i, j), z in hits.items():
        z.sort()
        odd += len(z) % 2
        bad += [(i * STEP + off[0], j * STEP + off[1], z[k], z[k + 1]) for k in range(1, len(z) - 1, 2) if z[k + 1] - z[k] > 0.02]
    return len(hits), bad, odd


def undrafted(path):
    """The faces that lean less than MIN_DRAFT from the pull: (area, x, y, z) each, the biggest first."""
    t = load(path)
    n = np.cross(t[:, 1] - t[:, 0], t[:, 2] - t[:, 0])
    size = np.linalg.norm(n, axis=1)
    steep = (size > 1e-9) & (np.abs(n[:, 2]) < size * np.sin(np.radians(MIN_DRAFT - 0.02))) & (np.ptp(t[:, :, 2], axis=1) > SLIVER)
    return sorted(((a / 2, *c) for a, c in zip(size[steep], t[steep].mean(axis=1))), reverse=True)


def report(name, path, draft=True) -> bool:
    n, bad, odd = caught(path)
    flat = undrafted(path) if draft else []
    ok = n > 0 and not bad and odd == 0 and not flat
    if draft:
        print(f"{name}: {len(flat)} faces, {sum(f[0] for f in flat):.1f} mm2, lean less than {MIN_DRAFT} degree")
        for a, x, y, z in flat[:12]:
            print(f"  {a:.2f} mm2 at x {x:.1f} y {y:.1f} z {z:.2f}")
    print(f"{name}: {n} columns, {len(bad)} caught, {odd} not closed")
    for x, y, z0, z1 in bad[:: max(1, len(bad) // 10)]:
        print(f"  caught at x {x:.1f} y {y:.1f}, z {z0:.2f} to {z1:.2f}")
    return ok


def main() -> int:
    if sys.argv[1:]:
        return 0 if all([report(f, f) for f in sys.argv[1:]]) else 1
    ok = True
    with tempfile.TemporaryDirectory() as tmp:
        for part in ("top", "bottom", "keys"):
            out = Path(tmp) / f"{part}.stl"
            cmd = [str(find_tool("openscad")), "-D", 'unit="SH"', "-D", f'part="{part}"', "-o", str(out), str(HERE / "calc.scad")]
            subprocess.run(cmd, check=True, capture_output=True)
            ok &= report(part, out, draft=part != "keys")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
