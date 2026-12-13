#!/usr/bin/env python3
"""Turn the showcase frames into the README images.

usage: scripts/readme-shots.py [FRAMES_DIR] [OUT_DIR]
       defaults: build/ui-tests/showcase/frames  docs/images

Make the frames first:  make -C ui/tests/spotify showcase OUT=$PWD/build/ui-tests
Each frame is the real UI code drawing 360x360 with invented names and drawn covers (ui/tests/spotify/showcase.c).
The glass is PHYSICALLY CIRCULAR: only the inscribed circle is kept, inside a plain dark ring. The ring is a frame for
the picture, not a drawing of the player. Backgrounds are transparent so the images sit on light and dark pages."""
import sys
from pathlib import Path
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
SRC = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / 'build/ui-tests/showcase/frames'
OUT = Path(sys.argv[2]) if len(sys.argv) > 2 else ROOT / 'docs/images'
GLASS, RING, PAD, SS = 360, 14, 6, 4          # glass px, ring width, outer margin, supersampling
SIDE = GLASS + 2 * (RING + PAD)
HERO = ['home', 'now', 'liked', 'lyrics']
SINGLES = ['keyboard', 'album', 'now-square', 'pair']


def disc(name):
    """One screen: the glass circle of the frame inside a dark ring, antialiased, on transparency."""
    frame = Image.open(SRC / f'1-{name}.ppm').convert('RGB')
    big = SIDE * SS
    ring = Image.new('RGBA', (big, big), (0, 0, 0, 0))
    d = ImageDraw.Draw(ring)
    c, outer = big / 2, (GLASS / 2 + RING) * SS

    def circle(radius, fill):
        d.ellipse((c - radius, c - radius, c + radius, c + radius), fill=fill)
    circle(outer, (58, 58, 62, 255))               # a thin lighter lip, so the ring reads on a dark page
    circle(outer - 1.5 * SS, (24, 24, 26, 255))    # the ring
    circle((GLASS / 2 + 1) * SS, (0, 0, 0, 255))   # black under the glass edge
    out = ring.resize((SIDE, SIDE), Image.LANCZOS)
    mask = Image.new('L', (GLASS * SS, GLASS * SS), 0)
    ImageDraw.Draw(mask).ellipse((SS, SS, GLASS * SS - SS, GLASS * SS - SS), fill=255)   # 1 px inside the glass rim
    out.paste(frame, (RING + PAD, RING + PAD), mask.resize((GLASS, GLASS), Image.LANCZOS))
    return out


OUT.mkdir(parents=True, exist_ok=True)
tiles = {name: disc(name) for name in dict.fromkeys(HERO + SINGLES)}
for name in SINGLES:
    tiles[name].save(OUT / f'{name}.png', optimize=True)
gap = 12
hero = Image.new('RGBA', (len(HERO) * SIDE + (len(HERO) - 1) * gap, SIDE), (0, 0, 0, 0))
for i, name in enumerate(HERO):
    hero.paste(tiles[name], (i * (SIDE + gap), 0))
hero.save(OUT / 'hero.png', optimize=True)
print(len(SINGLES) + 1, 'images ->', OUT)
