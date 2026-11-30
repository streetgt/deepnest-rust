"""Draws the app icon: three parts nested tightly on a dark sheet.

Run `python make_icon.py` (needs Pillow) to regenerate icon.png and icon.ico.
"""
from pathlib import Path

from PIL import Image, ImageDraw

S = 1024  # drawn large, then scaled down for smooth edges
img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
d = ImageDraw.Draw(img)

# the sheet
d.rounded_rectangle((32, 32, S - 32, S - 32), radius=200, fill="#16202b")

# an L-shaped part, a round part tucked into its corner, and a triangle closing the gap
d.polygon([(168, 168), (856, 168), (856, 372), (372, 372), (372, 856), (168, 856)], fill="#2dd4bf")
d.ellipse((424, 424, 644, 644), fill="#fbbf24")
d.polygon([(856, 440), (856, 856), (440, 856)], fill="#fb7185")

here = Path(__file__).parent
img.resize((256, 256), Image.LANCZOS).save(here / "icon.png")
img.save(here / "icon.ico", sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
