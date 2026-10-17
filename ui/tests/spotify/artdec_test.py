"""Host test of the overlay diskos-artdec Spotify modes (spotify64 / spotify300) on generated fixtures, and a
byte-for-byte regression of the local-music `art` and `saver` modes against the pinned base decoder.
Usage: artdec_test.py <overlay-binary> <base-binary> <private-empty-dir>. Synthetic images only; no network."""
import io
import os
import struct
import subprocess
import sys

from PIL import Image

OVERLAY, BASE, WORK = sys.argv[1], sys.argv[2], sys.argv[3]
checks = failures = 0


def check(cond, what):
    global checks, failures
    checks += 1
    if not cond:
        failures += 1
        print('FAIL', what)


def image(side_w, side_h, fmt, progressive=False, mode='RGB', quad=True):
    im = Image.new(mode, (side_w, side_h), (20, 60, 220) + ((255,) if mode == 'RGBA' else ()))
    if quad:   # top-left quadrant red: catches flips and rotations
        for y in range(side_h // 2):
            for x in range(side_w // 2):
                im.putpixel((x, y), (230, 30, 30) + ((255,) if mode == 'RGBA' else ()))
    out = io.BytesIO()
    if fmt == 'JPEG':
        im.save(out, 'JPEG', quality=92, progressive=progressive)
    else:
        im.save(out, fmt)
    return out.getvalue()


n = 0


def run(binary, mode, data, symlink=False, preexisting=False):
    """returns (exit, outdir files, BMP bytes or None)"""
    global n
    n += 1
    case = os.path.join(WORK, 'case%d' % n)
    os.mkdir(case, 0o700)
    src = os.path.join(case, 'in')
    with open(src, 'wb') as f:
        f.write(data)
    if symlink:
        os.symlink(src, os.path.join(case, 'link'))
        src = os.path.join(case, 'link')
    out = os.path.join(case, 'out')
    os.mkdir(out, 0o700)
    if preexisting:
        open(os.path.join(out, 's.bmp'), 'wb').close()
    code = subprocess.run([binary, mode, src, out], timeout=30).returncode
    files = sorted(os.listdir(out))
    raw = None
    if 's.bmp' in files and not preexisting:
        with open(os.path.join(out, 's.bmp'), 'rb') as f:
            raw = f.read()
    return code, files, raw


def bmp_ok(raw, side):
    stride = (side * 3 + 3) & ~3
    if raw is None or len(raw) != 54 + stride * side or raw[:2] != b'BM':
        return False
    size, _, off, hdr, w, h, planes, bpp, comp = struct.unpack('<IIIIiiHHI', raw[2:34])
    return size == len(raw) and off == 54 and hdr == 40 and w == side and h == side and planes == 1 and bpp == 24 and comp == 0


def pixel(raw, side, x, y):   # top-down (x, y) -> (r, g, b)
    stride = (side * 3 + 3) & ~3
    p = 54 + (side - 1 - y) * stride + x * 3
    return raw[p + 2], raw[p + 1], raw[p]


def near(a, b, tol=40):
    return all(abs(i - j) <= tol for i, j in zip(a, b))


for side, out in ((64, 42), (300, 148)):
    mode = 'spotify%d' % side
    for name, data in (('baseline JPEG', image(side, side, 'JPEG')),
                       ('progressive JPEG', image(side, side, 'JPEG', progressive=True)),
                       ('PNG', image(side, side, 'PNG')),
                       ('RGBA PNG', image(side, side, 'PNG', mode='RGBA'))):
        code, files, raw = run(OVERLAY, mode, data)
        check(code == 0 and files == ['s.bmp'] and bmp_ok(raw, out), '%s %s -> one %d px BMP (exit %d, %s)' % (mode, name, out, code, files))
        if raw and bmp_ok(raw, out):
            check(near(pixel(raw, out, 2, 2), (230, 30, 30)) and near(pixel(raw, out, out - 3, out - 3), (20, 60, 220)),
                  '%s %s orientation and colour kept (no flip, crop or blur)' % (mode, name))
    other = 300 if side == 64 else 64
    cap = 32768 if side == 64 else 98304
    refusals = (
        ('other exact size', image(other, other, 'JPEG'), 5),
        ('one pixel wider', image(side + 1, side, 'JPEG'), 5),
        ('non-square PNG', image(side, side + 1, 'PNG'), 5),
        ('GIF', image(side, side, 'GIF'), 4),
        ('BMP', image(side, side, 'BMP'), 4 if side == 64 else 6),   # 300 px BMP is over the 96 KiB cap first
        ('PNG cut before IEND', image(side, side, 'PNG')[:-12], 5),
        ('JPEG with trailing bytes', image(side, side, 'JPEG') + b'xx', 5),
        ('over the compressed cap', image(side, side, 'JPEG') + b'\0' * cap, 6),
        ('empty', b'', 5),
        ('truncated JPEG', image(side, side, 'JPEG')[:200], 5),
    )
    for name, data, want in refusals:
        code, files, _ = run(OVERLAY, mode, data)
        check(code == want and files == [], '%s %s refused with %d, nothing written (exit %d, %s)' % (mode, name, want, code, files))
    code, files, _ = run(OVERLAY, mode, image(side, side, 'JPEG'), symlink=True)
    check(code == 7 and files == [], '%s symlinked input refused' % mode)
    code, files, _ = run(OVERLAY, mode, image(side, side, 'JPEG'), preexisting=True)
    check(code == 7, '%s never overwrites an existing output' % mode)

# spotify360: the same 300 px input, decoded up to 360 px for the full-circle Now Playing; nothing else accepted
for name, data in (('baseline JPEG', image(300, 300, 'JPEG')), ('PNG', image(300, 300, 'PNG'))):
    code, files, raw = run(OVERLAY, 'spotify360', data)
    check(code == 0 and files == ['s.bmp'] and bmp_ok(raw, 360), 'spotify360 %s -> one 360 px BMP (exit %d, %s)' % (name, code, files))
    if raw and bmp_ok(raw, 360):
        check(near(pixel(raw, 360, 4, 4), (230, 30, 30)) and near(pixel(raw, 360, 355, 355), (20, 60, 220))
              and near(pixel(raw, 360, 90, 90), (230, 30, 30)) and near(pixel(raw, 360, 270, 270), (20, 60, 220)),
              'spotify360 %s orientation and colour kept, quadrants in place' % name)
for name, data, want in (('64 px input', image(64, 64, 'JPEG'), 5), ('360 px input', image(360, 360, 'PNG'), 5),
                         ('over the compressed cap', image(300, 300, 'JPEG') + b'\0' * 98304, 6)):
    code, files, _ = run(OVERLAY, 'spotify360', data)
    check(code == want and files == [], 'spotify360 %s refused with %d, nothing written (exit %d)' % (name, want, code))

# the Spotify modes never read tags: an MP3 with an embedded cover is not an image here
id3 = b'ID3\x03\x00\x00\x00\x00\x00\x10' + b'\0' * 16 + image(64, 64, 'JPEG')
code, files, _ = run(OVERLAY, 'spotify64', id3)
check(code == 4 and files == [], 'tagged audio is not accepted by a Spotify mode')
check(subprocess.run([OVERLAY, 'spotify64', 'x']).returncode == 2, 'usage')

# local-music modes: byte-identical output to the pinned base decoder
for name, data in (('JPEG cover', image(500, 400, 'JPEG')), ('PNG cover', image(320, 320, 'PNG', mode='RGBA'))):
    for mode in ('art', 'saver'):
        outs = []
        for binary in (OVERLAY, BASE):
            n += 1
            case = os.path.join(WORK, 'reg%d' % n)
            os.mkdir(case, 0o700)
            src = os.path.join(case, 'in')
            with open(src, 'wb') as f:
                f.write(data)
            dest = os.path.join(case, 'out')
            if mode == 'art':
                os.mkdir(dest, 0o700)
            code = subprocess.run([binary, mode, src, dest], timeout=60).returncode
            blobs = []
            if mode == 'art':
                for f in ('c.bmp', 't.bmp', 'b.bmp'):
                    with open(os.path.join(dest, f), 'rb') as h:
                        blobs.append(h.read())
            else:
                with open(dest, 'rb') as h:
                    blobs.append(h.read())
            outs.append((code, blobs))
        check(outs[0][0] == 0 and outs[0] == outs[1], 'local %s mode on %s identical to the base decoder' % (mode, name))

print('artdec checks %d, failures %d. %s' % (checks, failures, 'FAIL' if failures else 'PASS'))
sys.exit(1 if failures else 0)
