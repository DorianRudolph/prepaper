"""Demo figures for prepaper's seed data: an SVG chart and two PNG heatmaps.

Usage: python3 -I src/seed/figures/make_figures.py src/seed/figures
Only the standard library: PNGs are written with zlib and CRC-32 by hand.
"""
import math
import random
import struct
import sys
import zlib

OUT = sys.argv[1]


# ---------------------------------------------------------------- PNG writer
def write_png(path, width, height, pixel):
    """pixel(x, y) -> (r, g, b); 8-bit RGB, no metadata chunks, grey frame."""
    rows = []
    for y in range(height):
        row = bytearray([0])  # filter: none
        for x in range(width):
            edge = x == 0 or y == 0 or x == width - 1 or y == height - 1
            row.extend((150, 150, 150) if edge else pixel(x, y))
        rows.append(bytes(row))
    raw = b"".join(rows)

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(raw, 9))
    png += chunk(b"IEND", b"")
    with open(path, "wb") as f:
        f.write(png)
    return len(png)


def lerp_colors(stops, v):
    v = min(max(v, 0.0), 1.0) * (len(stops) - 1)
    i = min(int(v), len(stops) - 2)
    f = v - i
    a, b = stops[i], stops[i + 1]
    return tuple(round(a[k] + (b[k] - a[k]) * f) for k in range(3))


# White to dark blue (sequential) and blue-white-red (diverging).
SEQ = [(255, 255, 255), (198, 219, 239), (107, 174, 214), (33, 113, 181), (8, 48, 107)]
DIV = [(33, 102, 172), (146, 197, 222), (247, 247, 247), (244, 165, 130), (178, 24, 43)]


# ------------------------------------------- lazy random walk on {0,1}^n
# Each step picks a coordinate uniformly and sets it to a uniform bit. After
# t steps the touched coordinates are uniform and the others still 0, so the
# Hamming weight is Binomial(k, 1/2) given k touched coordinates.
def walk(n, samples):
    """Distance to stationarity and weight distribution at the sample times."""
    binom = [[math.comb(k, w) / 2**k for w in range(k + 1)] for k in range(n + 1)]
    stationary = binom[n]
    touched = [1.0] + [0.0] * n  # distribution of the number of touched coordinates
    out = {}
    wanted = set(samples)
    t = 0
    while True:
        if t in wanted:
            weight = [0.0] * (n + 1)
            for k, pk in enumerate(touched):
                if pk > 1e-15:
                    for w, b in enumerate(binom[k]):
                        weight[w] += pk * b
            tv = 0.5 * sum(abs(weight[w] - stationary[w]) for w in range(n + 1))
            out[t] = (tv, weight)
        if t >= max(samples):
            return out
        nxt = [0.0] * (n + 1)
        for k, pk in enumerate(touched):
            if pk:
                nxt[k] += pk * k / n
                if k < n:
                    nxt[k + 1] += pk * (n - k) / n
        touched = nxt
        t += 1


def cutoff_svg():
    W, H = 480, 300
    left, right, top, bottom = 56, 20, 16, 52
    pw, ph = W - left - right, H - top - bottom
    X = lambda u: left + u * pw
    Y = lambda d: top + (1 - d) * ph
    styles = [(16, "#9ecae1", ""), (64, "#4292c6", ' stroke-dasharray="6 3"'), (256, "#08306b", "")]
    parts = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" width="{W}" height="{H}" font-family="serif" font-size="14">',
        f'<rect x="0" y="0" width="{W}" height="{H}" fill="#fff"/>',
        f'<line x1="{X(0.5):.1f}" y1="{top}" x2="{X(0.5):.1f}" y2="{top + ph}" stroke="#bbb" stroke-dasharray="3 3"/>',
        f'<g stroke="#333" stroke-width="1"><line x1="{left}" y1="{top + ph}" x2="{left + pw}" y2="{top + ph}"/>'
        f'<line x1="{left}" y1="{top}" x2="{left}" y2="{top + ph}"/></g>',
    ]
    ticks = []
    for u in (0, 0.25, 0.5, 0.75, 1):
        ticks.append(f'<line x1="{X(u):.1f}" y1="{top + ph}" x2="{X(u):.1f}" y2="{top + ph + 5}" stroke="#333"/>')
        ticks.append(f'<text x="{X(u):.1f}" y="{top + ph + 20}" text-anchor="middle" fill="#222">{u:g}</text>')
    for d in (0, 0.5, 1):
        ticks.append(f'<line x1="{left - 5}" y1="{Y(d):.1f}" x2="{left}" y2="{Y(d):.1f}" stroke="#333"/>')
        ticks.append(f'<text x="{left - 9}" y="{Y(d) + 5:.1f}" text-anchor="end" fill="#222">{d:g}</text>')
    parts += ticks
    parts.append(
        f'<text x="{left + pw / 2:.1f}" y="{H - 10}" text-anchor="middle" fill="#222">'
        f'<tspan font-style="italic">t</tspan> / (<tspan font-style="italic">n</tspan> ln <tspan font-style="italic">n</tspan>)</text>'
    )
    parts.append(
        f'<text x="16" y="{top + ph / 2:.1f}" text-anchor="middle" fill="#222" transform="rotate(-90 16 {top + ph / 2:.1f})">'
        f'<tspan font-style="italic">d</tspan>(<tspan font-style="italic">t</tspan>)</text>'
    )
    for i, (n, color, dash) in enumerate(styles):
        tmax = n * math.log(n)
        samples = sorted({round(tmax * j / 160) for j in range(161)})
        res = walk(n, samples)
        pts = " ".join(f"{X(t / tmax):.1f},{Y(res[t][0]):.1f}" for t in samples)
        parts.append(f'<polyline points="{pts}" fill="none" stroke="{color}" stroke-width="2"{dash}/>')
        ly = top + 18 + 20 * i
        lx = left + pw - 110
        parts.append(f'<line x1="{lx}" y1="{ly - 5}" x2="{lx + 28}" y2="{ly - 5}" stroke="{color}" stroke-width="2"{dash}/>')
        parts.append(f'<text x="{lx + 36}" y="{ly}" fill="#222"><tspan font-style="italic">n</tspan> = {n}</text>')
    parts.append("</svg>")
    path = f"{OUT}/cutoff.svg"
    with open(path, "w") as f:
        f.write("\n".join(parts) + "\n")
    print(path)


def hamming_png():
    n = 256
    tmax = n * math.log(n)
    cols = 240
    samples = [round(tmax * j / (cols - 1)) for j in range(cols)]
    res = walk(n, sorted(set(samples)))
    # Scale each column to its own maximum so the spreading is visible.
    columns = []
    for t in samples:
        weight = res[t][1]
        m = max(weight)
        columns.append([math.sqrt(p / m) for p in weight])
    sx, sy = 2, 1
    width, height = cols * sx, (n + 1) * sy
    size = write_png(
        f"{OUT}/hamming-weight.png",
        width,
        height,
        lambda x, y: lerp_colors(SEQ, columns[x // sx][n - y // sy]),
    )
    print(f"{OUT}/hamming-weight.png", width, height, size)


# --------------------------------------- 6-qubit ring graph state, estimated
def density_png():
    q = 6
    dim = 2**q
    edges = [(i, (i + 1) % q) for i in range(q)]

    def sign(x):
        s = sum(((x >> a) & 1) * ((x >> b) & 1) for a, b in edges)
        return -1 if s % 2 else 1

    amp = [sign(x) / math.sqrt(dim) for x in range(dim)]
    rng = random.Random(20261207)
    p = 0.06  # depolarising noise
    noise = [[0.0] * dim for _ in range(dim)]
    for i in range(dim):
        for j in range(i, dim):
            e = rng.gauss(0, 0.0007)
            noise[i][j] = noise[j][i] = e
    rho = [[(1 - p) * amp[i] * amp[j] + (p / dim if i == j else 0) + noise[i][j] for j in range(dim)] for i in range(dim)]
    vmax = 1.1 / dim
    cell = 8
    size = write_png(
        f"{OUT}/density-matrix.png",
        dim * cell,
        dim * cell,
        lambda x, y: lerp_colors(DIV, 0.5 + 0.5 * rho[y // cell][x // cell] / vmax),
    )
    print(f"{OUT}/density-matrix.png", dim * cell, dim * cell, size)


cutoff_svg()
hamming_png()
density_png()
