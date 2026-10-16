#!/usr/bin/env python3
"""Convert host-test frames (PPM) to PNG and build a contact sheet.
usage: scripts/render-ui.py FRAMES_DIR OUT_DIR [glob ...]   e.g. scripts/render-ui.py build/ui-tests/frames build/ui-png '1-N*' '1-Q*'"""
import sys
from pathlib import Path
from PIL import Image, ImageDraw
src, out = Path(sys.argv[1]), Path(sys.argv[2])
globs = sys.argv[3:] or ['1-*']
out.mkdir(parents=True, exist_ok=True)
paths = sorted({p for g in globs for p in src.glob(g + '.ppm')})
tiles = []
for p in paths:
    im = Image.open(p).convert('RGB')
    im.save(out / (p.stem + '.png'))
    tiles.append((p.stem, im))
if tiles:
    cols = min(4, len(tiles)); rows = (len(tiles) + cols - 1) // cols
    sheet = Image.new('RGB', (cols * 370, rows * 390), (40, 40, 40)); d = ImageDraw.Draw(sheet)
    for i, (name, im) in enumerate(tiles):
        x, y = (i % cols) * 370 + 5, (i // cols) * 390 + 5
        sheet.paste(im, (x, y)); d.text((x, y + 362), name, fill=(220, 220, 220))
    sheet.save(out / 'contact.png')
print(len(tiles), 'frames ->', out)
