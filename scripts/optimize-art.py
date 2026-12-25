"""Deterministic lossless PNG optimizer and RGBA pixel-equivalence verifier.

Uses only the Python standard library. Every rewritten PNG is decoded back to
8-bit RGBA and asserted byte-for-byte identical to the input; the original bytes
are retained whenever re-encoding is not strictly smaller.
"""

import argparse
import base64
import json
import struct
import zlib
from pathlib import Path

PNG_SIG = b"\x89PNG\r\n\x1a\n"
ROOT = Path(__file__).resolve().parents[1]
ART_DIR = ROOT / "src" / "library" / "art"


def _paeth(a: int, b: int, c: int) -> int:
    p = a + b - c
    pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
    if pa <= pb and pa <= pc:
        return a
    return b if pb <= pc else c


def decode_png_rgba(raw: bytes) -> tuple[int, int, int, bytes]:
    if not raw.startswith(PNG_SIG):
        raise ValueError("Not a PNG image")
    pos = 8
    ihdr = plte = trns = None
    idats = bytearray()
    while pos + 8 <= len(raw):
        ln, ct = struct.unpack(">I4s", raw[pos : pos + 8])
        data = raw[pos + 8 : pos + 8 + ln]
        if ct == b"IHDR":
            ihdr = data
        elif ct == b"PLTE":
            plte = data
        elif ct == b"tRNS":
            trns = data
        elif ct == b"IDAT":
            idats.extend(data)
        pos += 12 + ln
    if ihdr is None:
        raise ValueError("Missing IHDR chunk")
    w, h, bitd, colort, comp, filt, inter = struct.unpack(">IIBBBBB", ihdr)
    if comp != 0 or filt != 0 or inter != 0:
        raise ValueError(f"Unsupported PNG encoding: comp={comp} filt={filt} inter={inter}")
    if colort == 3:
        if bitd not in (1, 2, 4, 8):
            raise ValueError(f"Unsupported indexed bit depth: {bitd}")
        row_bytes = (w * bitd + 7) // 8
        bpp = 1
    else:
        if bitd != 8:
            raise ValueError(f"Unsupported bit depth {bitd} for color type {colort}")
        bpp = {0: 1, 2: 3, 4: 2, 6: 4}[colort]
        row_bytes = w * bpp

    dec = zlib.decompress(bytes(idats))
    stride = 1 + row_bytes
    if len(dec) != h * stride:
        raise ValueError(f"Unexpected PNG scanline length: {len(dec)} != {h * stride}")

    raw_rows = bytearray(h * row_bytes)
    for y in range(h):
        ft = dec[y * stride]
        row = dec[y * stride + 1 : (y + 1) * stride]
        o = y * row_bytes
        po = (y - 1) * row_bytes
        for x in range(row_bytes):
            a = raw_rows[o + x - bpp] if x >= bpp else 0
            b = raw_rows[po + x] if y > 0 else 0
            c = raw_rows[po + x - bpp] if (y > 0 and x >= bpp) else 0
            v = row[x]
            if ft == 0:
                val = v
            elif ft == 1:
                val = (v + a) & 0xFF
            elif ft == 2:
                val = (v + b) & 0xFF
            elif ft == 3:
                val = (v + ((a + b) >> 1)) & 0xFF
            elif ft == 4:
                val = (v + _paeth(a, b, c)) & 0xFF
            else:
                raise ValueError(f"Unknown PNG filter {ft}")
            raw_rows[o + x] = val

    rgba = bytearray(w * h * 4)
    if colort == 6:
        rgba[:] = raw_rows
    elif colort == 2:
        # PNG stores each color-key sample in two bytes even for 8-bit data.
        transparent_rgb = (
            bytes(struct.unpack(">3H", trns)) if trns is not None else None
        )
        for i in range(w * h):
            rgb = raw_rows[3 * i : 3 * i + 3]
            rgba[4 * i : 4 * i + 3] = rgb
            rgba[4 * i + 3] = 0 if rgb == transparent_rgb else 255
    elif colort == 3:
        if plte is None:
            raise ValueError("Missing PLTE chunk")
        mask = (1 << bitd) - 1
        for y in range(h):
            o = y * row_bytes
            for x in range(w):
                if bitd == 8:
                    idx = raw_rows[o + x]
                else:
                    bit_pos = x * bitd
                    byte_val = raw_rows[o + (bit_pos >> 3)]
                    shift = 8 - bitd - (bit_pos & 7)
                    idx = (byte_val >> shift) & mask
                di = (y * w + x) * 4
                rgba[di : di + 3] = plte[3 * idx : 3 * idx + 3]
                rgba[di + 3] = trns[idx] if (trns and idx < len(trns)) else 255
    elif colort == 4:
        for i in range(w * h):
            g, a = raw_rows[2 * i], raw_rows[2 * i + 1]
            rgba[4 * i : 4 * i + 4] = bytes((g, g, g, a))
    elif colort == 0:
        transparent_gray = struct.unpack(">H", trns)[0] if trns is not None else None
        for i in range(w * h):
            g = raw_rows[i]
            rgba[4 * i : 4 * i + 4] = bytes(
                (g, g, g, 0 if g == transparent_gray else 255)
            )
    return w, h, colort, bytes(rgba)


def _chunk(ct: bytes, data: bytes) -> bytes:
    return (
        struct.pack(">I", len(data))
        + ct
        + data
        + struct.pack(">I", zlib.crc32(ct + data) & 0xFFFFFFFF)
    )


def _encode_png(
    rows: bytes,
    w: int,
    h: int,
    row_bytes: int,
    bpp: int,
    bitd: int,
    colort: int,
    extra: bytes = b"",
) -> bytes:
    ihdr = struct.pack(">IIBBBBB", w, h, bitd, colort, 0, 0, 0)
    best = None
    modes = (0, 1) if bitd < 8 else ("adaptive", 0, 1, 2, 4)
    for mode in modes:
        fb = bytearray()
        for y in range(h):
            o = y * row_bytes
            po = (y - 1) * row_bytes
            if mode != "adaptive":
                fm = mode
                fb.append(fm)
                for x in range(row_bytes):
                    cur = rows[o + x]
                    a = rows[o + x - bpp] if x >= bpp else 0
                    b = rows[po + x] if y > 0 else 0
                    c = rows[po + x - bpp] if (y > 0 and x >= bpp) else 0
                    if fm == 0:
                        fb.append(cur)
                    elif fm == 1:
                        fb.append((cur - a) & 0xFF)
                    elif fm == 2:
                        fb.append((cur - b) & 0xFF)
                    else:
                        fb.append((cur - _paeth(a, b, c)) & 0xFF)
            else:
                best_r = None
                best_s = 10**12
                for fm in (0, 1, 2, 3, 4):
                    rb = bytearray(1 + row_bytes)
                    rb[0] = fm
                    s = 0
                    for x in range(row_bytes):
                        cur = rows[o + x]
                        a = rows[o + x - bpp] if x >= bpp else 0
                        b = rows[po + x] if y > 0 else 0
                        c = rows[po + x - bpp] if (y > 0 and x >= bpp) else 0
                        if fm == 0:
                            d = cur
                        elif fm == 1:
                            d = (cur - a) & 0xFF
                        elif fm == 2:
                            d = (cur - b) & 0xFF
                        elif fm == 3:
                            d = (cur - ((a + b) >> 1)) & 0xFF
                        else:
                            d = (cur - _paeth(a, b, c)) & 0xFF
                        rb[1 + x] = d
                        s += d if d < 128 else 256 - d
                    if s < best_s:
                        best_s = s
                        best_r = rb
                fb.extend(best_r)
        comp = zlib.compress(bytes(fb), 9)
        png = PNG_SIG + _chunk(b"IHDR", ihdr) + extra + _chunk(b"IDAT", comp) + _chunk(b"IEND", b"")
        if best is None or len(png) < len(best):
            best = png
    return best


def _pack_indices(indices: list[int], w: int, h: int, bitd: int) -> tuple[bytes, int]:
    row_bytes = (w * bitd + 7) // 8
    out = bytearray(h * row_bytes)
    for y in range(h):
        ro = y * row_bytes
        for x in range(w):
            idx = indices[y * w + x]
            bit_pos = x * bitd
            shift = 8 - bitd - (bit_pos & 7)
            out[ro + (bit_pos >> 3)] |= idx << shift
    return bytes(out), row_bytes


def optimize_png_lossless(raw: bytes) -> bytes:
    w, h, _, rgba = decode_png_rgba(raw)
    colors = set()
    all_opaque = True
    all_gray = True
    for i in range(0, len(rgba), 4):
        r, g, b, a = rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]
        if a != 255:
            all_opaque = False
        if r != g or g != b:
            all_gray = False
        colors.add((r, g, b, a))

    candidates = [raw, _encode_png(rgba, w, h, w * 4, 4, 8, 6)]
    if all_opaque:
        rgb = bytearray(w * h * 3)
        for i in range(w * h):
            rgb[3 * i : 3 * i + 3] = rgba[4 * i : 4 * i + 3]
        candidates.append(_encode_png(bytes(rgb), w, h, w * 3, 3, 8, 2))
    if all_gray:
        if all_opaque:
            gray = bytes(rgba[4 * i] for i in range(w * h))
            candidates.append(_encode_png(gray, w, h, w, 1, 8, 0))
        else:
            ga = bytearray(w * h * 2)
            for i in range(w * h):
                ga[2 * i] = rgba[4 * i]
                ga[2 * i + 1] = rgba[4 * i + 3]
            candidates.append(_encode_png(bytes(ga), w, h, w * 2, 2, 8, 4))
    if len(colors) <= 256:
        pal = sorted(colors, key=lambda c: (c[3], c[0], c[1], c[2]))
        imap = {c: idx for idx, c in enumerate(pal)}
        plte = bytearray()
        trns = bytearray()
        for r, g, b, a in pal:
            plte.extend((r, g, b))
            trns.append(a)
        while trns and trns[-1] == 255:
            trns.pop()
        extra = _chunk(b"PLTE", bytes(plte)) + (_chunk(b"tRNS", bytes(trns)) if trns else b"")
        indices = [
            imap[(rgba[4 * i], rgba[4 * i + 1], rgba[4 * i + 2], rgba[4 * i + 3])]
            for i in range(w * h)
        ]
        if len(pal) <= 2:
            packed, rb = _pack_indices(indices, w, h, 1)
            candidates.append(_encode_png(packed, w, h, rb, 1, 1, 3, extra))
        elif len(pal) <= 4:
            packed, rb = _pack_indices(indices, w, h, 2)
            candidates.append(_encode_png(packed, w, h, rb, 1, 2, 3, extra))
        elif len(pal) <= 16:
            packed, rb = _pack_indices(indices, w, h, 4)
            candidates.append(_encode_png(packed, w, h, rb, 1, 4, 3, extra))
        candidates.append(_encode_png(bytes(indices), w, h, w, 1, 8, 3, extra))

    best = min(candidates, key=len)
    w2, h2, _, rgba2 = decode_png_rgba(best)
    if (w, h) != (w2, h2) or rgba != rgba2:
        raise AssertionError("RGBA pixel equivalence verification failed")
    return best


def optimize_art() -> None:
    for name in ("marks.json", "terminal.json"):
        path = ART_DIR / name
        orig_bytes = path.read_bytes()
        data = json.loads(orig_bytes)
        out = {}
        for key, b64 in data.items():
            raw = base64.b64decode(b64, validate=True)
            opt = optimize_png_lossless(raw)
            out[key] = base64.b64encode(opt).decode("ascii")
        # Keep marks.json compact (embedded directly inside GET /console HTML).
        new_bytes = (json.dumps(out, separators=(",", ":")) + "\n").encode("utf-8")
        path.write_bytes(new_bytes)
        print(f"{name}: {len(orig_bytes)} -> {len(new_bytes)} B ({len(new_bytes) - len(orig_bytes):+d} B)")


def optimize_icns(path: Path) -> None:
    data = path.read_bytes()
    if len(data) < 8 or data[:4] != b"icns":
        raise ValueError(f"Not an icns file: {path}")
    total_len = struct.unpack(">I", data[4:8])[0]
    if total_len != len(data):
        raise ValueError(f"icns header length mismatch: {total_len} != {len(data)}")
    pos = 8
    out = bytearray()
    count = 0
    while pos + 8 <= len(data):
        entry_type = data[pos : pos + 4]
        entry_len = struct.unpack(">I", data[pos + 4 : pos + 8])[0]
        if entry_len < 8 or pos + entry_len > len(data):
            raise ValueError(f"Corrupt icns entry {entry_type!r} at offset {pos}")
        payload = data[pos + 8 : pos + entry_len]
        if payload.startswith(PNG_SIG):
            payload = optimize_png_lossless(payload)
            count += 1
        out.extend(entry_type)
        out.extend(struct.pack(">I", 8 + len(payload)))
        out.extend(payload)
        pos += entry_len
    if pos != len(data):
        raise ValueError("Trailing bytes in icns file")
    result = b"icns" + struct.pack(">I", 8 + len(out)) + bytes(out)
    if len(result) < len(data):
        path.write_bytes(result)
    print(f"{path.name}: {len(data)} -> {min(len(data), len(result))} B ({count} PNG entries verified)")


def verify_art() -> None:
    index = json.loads((ART_DIR / "index.json").read_text())
    expected = set(index["names"])
    for name in ("marks.json", "terminal.json"):
        data = json.loads((ART_DIR / name).read_text())
        if set(data) != expected:
            raise AssertionError(f"{name} keys do not match index.json")
        for key, b64 in data.items():
            raw = base64.b64decode(b64, validate=True)
            w, h, _, _ = decode_png_rgba(raw)
            if name == "terminal.json" and (w, h) != (48, 48):
                raise AssertionError(f"{name}[{key}] expected 48x48, got {w}x{h}")
    print(f"Verified {len(expected)} marks and {len(expected)} terminal tiles.")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--art", action="store_true", help="Optimize src/library/art JSON bundles")
    parser.add_argument("--icns", type=Path, help="Optimize embedded PNG entries inside an .icns file")
    parser.add_argument("--verify", action="store_true", help="Verify bundled PNG artwork")
    args = parser.parse_args()
    if not (args.art or args.icns or args.verify):
        parser.error("specify at least one of --art, --icns, or --verify")
    if args.art:
        optimize_art()
    if args.icns is not None:
        optimize_icns(args.icns)
    if args.verify:
        verify_art()


if __name__ == "__main__":
    main()
