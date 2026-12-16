"""Draws assets/tapesplice.ico: two pieces of film meeting at a slanted red cut (same drawing as make_icon in gui.rs)."""
import os, struct, zlib

INK, TAPE, TABLE, WELL, RED = (25, 26, 24), (241, 241, 236), (189, 191, 186), (166, 169, 163), (196, 48, 28)

def colour(x, y):  # on a 64 x 64 sheet
    cut = 32 + (32 - y) * 0.2
    if min(x, y, 64 - x, 64 - y) < 3: return INK
    if 7 <= y < 57 and abs(x - cut) <= 2.3: return RED
    if 8 <= x < 56 and 15 <= y < 49:
        if x < 10 or x >= 54 or y < 17 or y >= 47: return INK
        return TABLE if x < cut else WELL
    return TAPE

def draw(n, s=6):
    rows = []
    for j in range(n):
        row = []
        for i in range(n):
            c = [colour((i + (a + .5) / s) * 64 / n, (j + (b + .5) / s) * 64 / n) for a in range(s) for b in range(s)]
            row.append(tuple(round(sum(v[k] for v in c) / len(c)) for k in range(3)))
        rows.append(row)
    return rows

def png(rows):
    n = len(rows)
    chunk = lambda t, d: struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d))
    raw = b''.join(b'\0' + bytes(v for p in r for v in (*p, 255)) for r in rows)
    return b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', n, n, 8, 6, 0, 0, 0)) + chunk(b'IDAT', zlib.compress(raw, 9)) + chunk(b'IEND', b'')

def bmp(rows):
    n = len(rows)
    px = b''.join(bytes((p[2], p[1], p[0], 255)) for r in reversed(rows) for p in r)
    mask = b'\0' * (((n + 31) // 32) * 4 * n)
    return struct.pack('<IiiHHIIiiII', 40, n, 2 * n, 1, 32, 0, len(px) + len(mask), 0, 0, 0, 0) + px + mask

images = [(n, png(draw(n)) if n == 256 else bmp(draw(n))) for n in (16, 24, 32, 48, 256)]
head, body, at = struct.pack('<HHH', 0, 1, len(images)), b'', 6 + 16 * len(images)
for n, d in images:
    head += struct.pack('<BBBBHHII', n % 256, n % 256, 0, 0, 1, 32, len(d), at + len(body))
    body += d
out = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', 'assets', 'tapesplice.ico')
open(out, 'wb').write(head + body)
