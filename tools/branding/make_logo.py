"""Draws the ZEngine logo: SVG sources, PNG renders and the editor/player .ico files.

usage: python tools/branding/make_logo.py . [contact-sheet.png]
"""
import sys
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(sys.argv[1])
OUT = ROOT / "assets" / "branding"
OUT.mkdir(parents=True, exist_ok=True)

S = 1024  # design units
TILE = (64, 64, 960, 960)
RADIUS = 216
TILE_TOP, TILE_BOTTOM = (0x2B, 0x30, 0x3F), (0x12, 0x14, 0x1A)
Z_A, Z_B = (0x22, 0xD3, 0xEE), (0xA8, 0x55, 0xF7)  # cyan -> violet

# The "Z": two bars and a diagonal, slanted for a sense of speed.
SKEW = 0.16
_z = [(262, 252), (790, 252), (790, 386), (468, 638), (790, 638), (790, 772),
      (234, 772), (234, 638), (556, 386), (262, 386)]
Z = [(x - SKEW * (y - 512), y) for x, y in _z]
# Play badge for the player icon (bottom right).
BADGE_C, BADGE_R = (790, 790), 196
PLAY = [(742, 702), (742, 878), (888, 790)]


def lerp(a, b, t):
    return tuple(round(a[i] + (b[i] - a[i]) * t) for i in range(3))


def gradient(size, c0, c1, diagonal):
    """size x size image with a linear gradient (diagonal: top-left -> bottom-right, else top -> bottom)."""
    small = 256
    g = Image.new("RGB", (small, small))
    px = g.load()
    for y in range(small):
        for x in range(small):
            t = min(1.0, max(0.0, ((x + y) / (2 * (small - 1)) - 0.22) / 0.56)) if diagonal else y / (small - 1)
            px[x, y] = lerp(c0, c1, t)
    return g.resize((size, size), Image.BICUBIC)


def render(px, badge=False, tile=True):
    """RGBA logo at px x px, supersampled."""
    ss = max(4, 4096 // px) if px < 1024 else 4
    n = px * ss
    k = n / S
    img = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    if tile:
        m = Image.new("L", (n, n), 0)
        ImageDraw.Draw(m).rounded_rectangle([v * k for v in TILE], RADIUS * k, fill=255)
        img.paste(gradient(n, TILE_TOP, TILE_BOTTOM, False), (0, 0), m)
        # Hairline highlight along the top edge of the tile.
        hl = Image.new("L", (n, n), 0)
        ImageDraw.Draw(hl).rounded_rectangle([v * k for v in TILE], RADIUS * k, outline=40, width=max(1, round(6 * k)))
        img.paste(Image.new("RGBA", (n, n), (255, 255, 255, 255)), (0, 0), hl)
    zm = Image.new("L", (n, n), 0)
    ImageDraw.Draw(zm).polygon([(x * k, y * k) for x, y in Z], fill=255)
    if badge:
        # Cut a ring around the badge out of the Z so the badge reads at 16 px.
        ImageDraw.Draw(zm).ellipse([(BADGE_C[0] - BADGE_R - 34) * k, (BADGE_C[1] - BADGE_R - 34) * k,
                                    (BADGE_C[0] + BADGE_R + 34) * k, (BADGE_C[1] + BADGE_R + 34) * k], fill=0)
    img.paste(gradient(n, Z_A, Z_B, True), (0, 0), zm)
    if badge:
        bm = Image.new("L", (n, n), 0)
        ImageDraw.Draw(bm).ellipse([(BADGE_C[0] - BADGE_R) * k, (BADGE_C[1] - BADGE_R) * k,
                                    (BADGE_C[0] + BADGE_R) * k, (BADGE_C[1] + BADGE_R) * k], fill=255)
        img.paste(Image.new("RGBA", (n, n), (0x22, 0xC5, 0x5E, 255)), (0, 0), bm)
        pm = Image.new("L", (n, n), 0)
        ImageDraw.Draw(pm).polygon([(x * k, y * k) for x, y in PLAY], fill=255)
        img.paste(Image.new("RGBA", (n, n), (255, 255, 255, 255)), (0, 0), pm)
    return img.resize((px, px), Image.LANCZOS)


def svg(badge=False):
    pts = " ".join(f"{x:.1f},{y:.1f}" for x, y in Z)
    hx = lambda c: "#%02X%02X%02X" % c
    x0, y0, x1, y1 = TILE
    out = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {S} {S}" width="{S}" height="{S}">',
        "  <defs>",
        f'    <linearGradient id="tile" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{hx(TILE_TOP)}"/><stop offset="1" stop-color="{hx(TILE_BOTTOM)}"/></linearGradient>',
        f'    <linearGradient id="z" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="{hx(Z_A)}"/><stop offset="1" stop-color="{hx(Z_B)}"/></linearGradient>',
    ]
    if badge:
        out.append('    <mask id="cut"><rect width="1024" height="1024" fill="#fff"/>'
                   f'<circle cx="{BADGE_C[0]}" cy="{BADGE_C[1]}" r="{BADGE_R + 34}" fill="#000"/></mask>')
    out += [
        "  </defs>",
        f'  <rect x="{x0}" y="{y0}" width="{x1 - x0}" height="{y1 - y0}" rx="{RADIUS}" fill="url(#tile)"/>',
        f'  <rect x="{x0}" y="{y0}" width="{x1 - x0}" height="{y1 - y0}" rx="{RADIUS}" fill="none" stroke="#fff" stroke-opacity="0.16" stroke-width="6"/>',
        f'  <polygon points="{pts}" fill="url(#z)"' + (' mask="url(#cut)"' if badge else "") + "/>",
    ]
    if badge:
        play = " ".join(f"{x},{y}" for x, y in PLAY)
        out += [f'  <circle cx="{BADGE_C[0]}" cy="{BADGE_C[1]}" r="{BADGE_R}" fill="#22C55E"/>',
                f'  <polygon points="{play}" fill="#fff"/>']
    out.append("</svg>\n")
    return "\n".join(out)


def wordmark():
    """Horizontal lockup: the mark plus "ZEngine" (dark text, transparent background)."""
    h = 256
    mark = render(h)
    font = ImageFont.truetype("C:/Windows/Fonts/seguisb.ttf", 150)
    w = h + 40 + round(font.getlength("ZEngine")) + 24
    img = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    img.paste(mark, (0, 0), mark)
    d = ImageDraw.Draw(img)
    d.text((h + 40, h // 2), "Z", font=font, fill=(0x7C, 0x8C, 0xF8, 255), anchor="lm")
    d.text((h + 40 + font.getlength("Z"), h // 2), "Engine", font=font, fill=(0x1F, 0x23, 0x2E, 255), anchor="lm")
    return img


(OUT / "zengine-logo.svg").write_text(svg(), encoding="utf-8", newline="\n")
(OUT / "zengine-player.svg").write_text(svg(badge=True), encoding="utf-8", newline="\n")
render(1024).save(OUT / "zengine-logo.png")
render(512, badge=True).save(OUT / "zengine-player.png")
wordmark().save(OUT / "zengine-wordmark.png")

SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
for name, badge in [("zengine-editor.ico", False), ("zengine-player.ico", True)]:
    imgs = [render(s, badge=badge) for s in SIZES]
    imgs[-1].save(OUT / name, format="ICO", sizes=[(s, s) for s in SIZES], append_images=imgs[:-1])

# Contact sheet for review (not part of the repo).
sheet = Image.new("RGBA", (1200, 420), (245, 245, 245, 255))
sheet.paste(render(256), (20, 20))
sheet.paste(render(256, badge=True), (300, 20))
x = 580
for s in [16, 24, 32, 48, 64]:
    for i, b in enumerate([False, True]):
        im = render(s, badge=b)
        sheet.paste(im, (x, 40 + i * 90), im)
    x += s + 20
dark = Image.new("RGBA", (300, 120), (32, 32, 32, 255))
for i, s in enumerate([16, 32, 48]):
    dark.paste(render(s), (10 + i * 70, 10), render(s))
    dark.paste(render(s, badge=True), (10 + i * 70, 64), render(s, badge=True))
sheet.paste(dark, (880, 20))
wm = wordmark()
sheet.paste(wm.resize((wm.width * 120 // 256, 120)), (20, 290), wm.resize((wm.width * 120 // 256, 120)))
sheet.save(Path(sys.argv[2]) if len(sys.argv) > 2 else OUT / "_sheet.png")
print("ok")
