"""Rebuild the installer icons from Soft orbit on macOS with librsvg and iconutil."""
from pathlib import Path
import struct
import subprocess
import tempfile

ART = Path(__file__).resolve().parent


def png(svg, size):
    return subprocess.check_output(['rsvg-convert', '-w', str(size)], input=svg.encode())


def framed(view_box, content):
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{view_box}">{content}</svg>'


def tile_svg():
    mark = (ART / 'record.svg').read_text()
    return framed('-8 -8 80 80', '<rect x="-8" y="-8" width="80" height="80" rx="17" fill="#f2eee6"/>'
                  + mark.replace('<svg ', '<svg width="64" height="64" ', 1))


def render():
    tile = tile_svg()
    (ART.parent / 'soft-orbit.png').write_bytes(png(tile, 48))
    with tempfile.TemporaryDirectory() as work:
        icons = Path(work) / 'record.iconset'
        icons.mkdir()
        mac = framed('-10 -10 100 100', tile.replace('<svg ', '<svg width="80" height="80" ', 1))
        for size in (16, 32, 128, 256, 512):
            for scale, suffix in ((1, ''), (2, '@2x')):
                (icons / f'icon_{size}x{size}{suffix}.png').write_bytes(png(mac, size * scale))
        subprocess.run(['iconutil', '-c', 'icns', str(icons), '-o', str(ART / 'record.icns')], check=True)

    # ICO stores the 256 px dimensions as zero. Each directory entry points to a PNG.
    sizes = (16, 20, 24, 32, 40, 48, 64, 128, 256)
    directory = bytearray(struct.pack('<HHH', 0, 1, len(sizes)))
    offset = 6 + 16 * len(sizes)
    images = bytearray()
    for size in sizes:
        data = png(tile, size)
        directory.extend(struct.pack('<BBBBHHII', size % 256, size % 256, 0, 0, 1, 32,
                                     len(data), offset + len(images)))
        images.extend(data)
    (ART / 'record.ico').write_bytes(directory + images)


if __name__ == '__main__':
    render()
