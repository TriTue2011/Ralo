#!/usr/bin/env python3
"""Dựng AppIcon.icns từ ICON-RALO-1024.png bằng Python thuần (không dùng iconutil).

Định dạng ICNS: 4-byte magic "icns", 4-byte tổng kích thước (big-endian),
sau đó là các khối: 4-byte type, 4-byte kích thước khối (gồm 8 byte header), dữ liệu PNG.

Các khối PNG được hỗ trợ:
  ic07  128×128
  ic08  256×256
  ic09  512×512
  ic10  1024×1024
  ic11  16×16   @2x (32×32 PNG)
  ic12  32×32   @2x (64×64 PNG)
  ic13  128×128 @2x (256×256 PNG) — alias ic08 lặp lại theo cách khác
  ic14  256×256 @2x (512×512 PNG) — alias ic09

Để đơn giản: resize từ PNG 1024 xuống các kích thước cần thiết bằng thư viện
standard (zlib + struct), tạo PNG minified, ghi vào ICNS.
"""
import io
import struct
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SRC = ROOT / "ICON-RALO-1024.png"
DST_PNG = ROOT / "deploy" / "macos" / "AppIcon.png"
DST_ICNS = ROOT / "deploy" / "macos" / "AppIcon.icns"


# ---------------------------------------------------------------------------
# Minimal PNG reader (chỉ đọc IHDR, IDAT, không dùng Pillow)
# ---------------------------------------------------------------------------

def read_png(path: Path) -> tuple[int, int, bytes]:
    """Đọc PNG, trả về (width, height, raw_rgba_bytes)."""
    data = path.read_bytes()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "Không phải PNG hợp lệ"

    pos = 8
    width = height = 0
    bit_depth = color_type = 0
    idat_chunks = []

    while pos < len(data):
        length = struct.unpack(">I", data[pos:pos+4])[0]
        chunk_type = data[pos+4:pos+8]
        chunk_data = data[pos+8:pos+8+length]
        pos += 12 + length

        if chunk_type == b"IHDR":
            width, height = struct.unpack(">II", chunk_data[:8])
            bit_depth = chunk_data[8]
            color_type = chunk_data[9]
        elif chunk_type == b"IDAT":
            idat_chunks.append(chunk_data)
        elif chunk_type == b"IEND":
            break

    assert width > 0 and height > 0, "PNG không có IHDR"
    assert bit_depth == 8, f"Chỉ hỗ trợ bit_depth=8, có {bit_depth}"

    # Giải nén IDAT
    raw = zlib.decompress(b"".join(idat_chunks))

    # Chuyển sang RGBA
    if color_type == 2:   # RGB
        channels = 3
    elif color_type == 6:  # RGBA
        channels = 4
    elif color_type == 0:  # Grayscale
        channels = 1
    else:
        raise ValueError(f"color_type={color_type} chưa hỗ trợ")

    stride = width * channels + 1  # +1 cho filter byte
    assert len(raw) == stride * height, f"IDAT size mismatch: {len(raw)} vs {stride*height}"

    # Áp dụng PNG filter để thu hồi dữ liệu gốc
    rgba = bytearray(width * height * 4)
    prev_row = bytes(width * channels)

    for y in range(height):
        row_start = y * stride
        filter_type = raw[row_start]
        row = bytearray(raw[row_start+1:row_start+1+width*channels])

        if filter_type == 0:  # None
            pass
        elif filter_type == 1:  # Sub
            for x in range(channels, len(row)):
                row[x] = (row[x] + row[x - channels]) & 0xFF
        elif filter_type == 2:  # Up
            for x in range(len(row)):
                row[x] = (row[x] + prev_row[x]) & 0xFF
        elif filter_type == 3:  # Average
            for x in range(len(row)):
                a = row[x - channels] if x >= channels else 0
                b = prev_row[x]
                row[x] = (row[x] + (a + b) // 2) & 0xFF
        elif filter_type == 4:  # Paeth
            for x in range(len(row)):
                a = row[x - channels] if x >= channels else 0
                b = prev_row[x]
                c = prev_row[x - channels] if x >= channels else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pr = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
                row[x] = (row[x] + pr) & 0xFF
        else:
            raise ValueError(f"Filter không hỗ trợ: {filter_type}")

        prev_row = bytes(row)

        for x in range(width):
            dst = (y * width + x) * 4
            if channels == 4:
                rgba[dst:dst+4] = row[x*4:x*4+4]
            elif channels == 3:
                rgba[dst:dst+3] = row[x*3:x*3+3]
                rgba[dst+3] = 255
            elif channels == 1:
                v = row[x]
                rgba[dst:dst+4] = bytes([v, v, v, 255])

    return width, height, bytes(rgba)


# ---------------------------------------------------------------------------
# Minimal PNG writer
# ---------------------------------------------------------------------------

def _png_chunk(chunk_type: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(chunk_type + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + chunk_type + data + struct.pack(">I", crc)


def write_png(width: int, height: int, rgba: bytes) -> bytes:
    """Tạo PNG RGBA từ raw bytes."""
    assert len(rgba) == width * height * 4

    # Lọc từng hàng (dùng filter None = 0)
    raw_rows = []
    for y in range(height):
        raw_rows.append(b"\x00" + rgba[y*width*4:(y+1)*width*4])
    compressed = zlib.compress(b"".join(raw_rows), 9)

    out = b"\x89PNG\r\n\x1a\n"
    out += _png_chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
    out += _png_chunk(b"IDAT", compressed)
    out += _png_chunk(b"IEND", b"")
    return out


# ---------------------------------------------------------------------------
# Resize RGBA (Lanczos-like bilinear — đủ chất lượng cho icon)
# ---------------------------------------------------------------------------

def resize_rgba(src_w: int, src_h: int, rgba: bytes, dst_w: int, dst_h: int) -> bytes:
    """Resize bilinear đơn giản."""
    src = memoryview(bytearray(rgba))
    dst = bytearray(dst_w * dst_h * 4)

    x_ratio = src_w / dst_w
    y_ratio = src_h / dst_h

    for dy in range(dst_h):
        for dx in range(dst_w):
            sx = dx * x_ratio
            sy = dy * y_ratio
            x0, y0 = int(sx), int(sy)
            x1 = min(x0 + 1, src_w - 1)
            y1 = min(y0 + 1, src_h - 1)
            fx, fy = sx - x0, sy - y0

            def px(x, y):
                off = (y * src_w + x) * 4
                return src[off:off+4]

            p00 = px(x0, y0)
            p10 = px(x1, y0)
            p01 = px(x0, y1)
            p11 = px(x1, y1)

            di = (dy * dst_w + dx) * 4
            for c in range(4):
                v = (p00[c] * (1-fx) * (1-fy)
                     + p10[c] * fx * (1-fy)
                     + p01[c] * (1-fx) * fy
                     + p11[c] * fx * fy)
                dst[di+c] = int(v + 0.5)

    return bytes(dst)


# ---------------------------------------------------------------------------
# Tạo ICNS
# ---------------------------------------------------------------------------

ICON_SIZES = [
    # (ostype, size_px)
    (b"ic07", 128),
    (b"ic08", 256),
    (b"ic09", 512),
    (b"ic10", 1024),
    (b"ic11", 32),    # 16@2x
    (b"ic12", 64),    # 32@2x
    (b"ic13", 256),   # 128@2x — same as ic08 but kept per Apple spec
    (b"ic14", 512),   # 256@2x — same as ic09
]


def build_icns(src_path: Path, dst_path: Path) -> None:
    print(f"Đọc: {src_path}")
    w, h, rgba = read_png(src_path)
    print(f"  Kích thước nguồn: {w}×{h}")
    assert w >= 512 and h >= 512, f"PNG nguồn quá nhỏ: {w}×{h}"

    chunks = []
    seen_sizes = set()
    for ostype, size in ICON_SIZES:
        if size in seen_sizes:
            # Tái dùng PNG đã tạo
            png_data = seen_pngs[size]
        else:
            if size == w and size == h:
                resized = rgba
            else:
                resized = resize_rgba(w, h, rgba, size, size)
            png_data = write_png(size, size, resized)
            seen_sizes.add(size)
            if not hasattr(build_icns, "_cache"):
                build_icns._cache = {}
            build_icns._cache[size] = png_data  # noqa
        chunks.append((ostype, png_data))
        print(f"  Khối {ostype.decode()} {size}×{size}: {len(png_data)} bytes")

    # Ghép ICNS
    body = b""
    for ostype, png_data in chunks:
        chunk_len = 8 + len(png_data)
        body += ostype + struct.pack(">I", chunk_len) + png_data

    total = 8 + len(body)
    icns = b"icns" + struct.pack(">I", total) + body
    dst_path.write_bytes(icns)
    print(f"Đã ghi: {dst_path} ({total} bytes)")


# Keep track of sized PNGs to reuse
seen_pngs: dict[int, bytes] = {}


def build_icns_v2(src_path: Path, dst_path: Path) -> None:
    """Phiên bản có cache PNG theo kích thước."""
    print(f"Đọc: {src_path}")
    w, h, rgba = read_png(src_path)
    print(f"  Kích thước nguồn: {w}×{h}")
    assert w >= 512 and h >= 512, f"PNG nguồn quá nhỏ: {w}×{h}"

    global seen_pngs
    seen_pngs = {}
    chunks = []

    for ostype, size in ICON_SIZES:
        if size not in seen_pngs:
            if size == w and size == h:
                resized = rgba
            else:
                resized = resize_rgba(w, h, rgba, size, size)
            seen_pngs[size] = write_png(size, size, resized)

        png_data = seen_pngs[size]
        chunks.append((ostype, png_data))
        print(f"  Khối {ostype.decode()} {size}×{size}: {len(png_data)} bytes")

    body = b""
    for ostype, png_data in chunks:
        chunk_len = 8 + len(png_data)
        body += ostype + struct.pack(">I", chunk_len) + png_data

    total = 8 + len(body)
    icns = b"icns" + struct.pack(">I", total) + body
    dst_path.write_bytes(icns)
    print(f"Đã ghi: {dst_path} ({total} bytes, {len(chunks)} khối)")


if __name__ == "__main__":
    # Sao chép PNG 1024 → AppIcon.png
    src_w, src_h, src_rgba = read_png(SRC)
    png_1024 = write_png(src_w, src_h, src_rgba)
    DST_PNG.write_bytes(png_1024)
    print(f"Đã ghi: {DST_PNG} ({len(png_1024)} bytes)")

    # Dựng ICNS
    build_icns_v2(SRC, DST_ICNS)
    print("DONE")
