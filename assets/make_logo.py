"""Logo WinBackup : tuile bleue, disque blanc entouré de deux flèches circulaires (sauvegarde / restauration).

Régénérer : python assets/make_logo.py assets/logo.ico aperçu.png  (Pillow requis)
Écrit aussi logo.png (256 px, affiché dans le README) à côté de l'icône.
"""
import math
import sys
from PIL import Image, ImageDraw

out_ico, out_preview = sys.argv[1], sys.argv[2]
S = 1024
img = Image.new("RGBA", (S, S), (0, 0, 0, 0))

# Tuile : dégradé vertical bleu (accent de l'interface), coins arrondis
grad = Image.new("RGBA", (S, S))
top, bottom = (104, 164, 255), (38, 96, 226)
gd = ImageDraw.Draw(grad)
for y in range(S):
    t = y / (S - 1)
    gd.line([(0, y), (S, y)], fill=tuple(round(a + (b - a) * t) for a, b in zip(top, bottom)) + (255,))
mask = Image.new("L", (S, S), 0)
ImageDraw.Draw(mask).rounded_rectangle([24, 24, S - 24, S - 24], radius=230, fill=255)
img.paste(grad, (0, 0), mask)

d = ImageDraw.Draw(img)
white = (255, 255, 255, 255)
cx = cy = S // 2
r, w = 296, 74

def pt(a, rad):
    a = math.radians(a)
    return (cx + rad * math.cos(a), cy + rad * math.sin(a))

def arrow(start, end):
    # Arc dans le sens horaire (angles PIL : 0 = 3 h, sens des aiguilles d'une montre)
    d.arc([cx - r - w / 2, cy - r - w / 2, cx + r + w / 2, cy + r + w / 2], start, end, fill=white, width=w)
    a = math.radians(end)
    tx, ty = -math.sin(a), math.cos(a)  # tangente (sens horaire)
    nx, ny = math.cos(a), math.sin(a)  # normale
    bx, by = pt(end, r)
    head, half = 112, 98
    d.polygon(
        [(bx + tx * head, by + ty * head), (bx + nx * half, by + ny * half), (bx - nx * half, by - ny * half)],
        fill=white,
    )

arrow(205, 322)
arrow(25, 142)

# Disque dur au centre
dw, dh = 300, 176
box = [cx - dw / 2, cy - dh / 2, cx + dw / 2, cy + dh / 2]
d.rounded_rectangle(box, radius=40, fill=white)
d.line([box[0] + 34, cy + 18, box[2] - 34, cy + 18], fill=(38, 96, 226, 255), width=14)
for i, x in enumerate((box[2] - 70, box[2] - 118)):
    d.ellipse([x - 17, cy - 48, x + 17, cy - 14], fill=(52, 190, 120, 255) if i == 0 else (38, 96, 226, 255))

base = img.resize((256, 256), Image.LANCZOS)
base.save(out_ico.rsplit(".", 1)[0] + ".png")
base.save(out_ico, format="ICO", sizes=[(256, 256), (64, 64), (48, 48), (32, 32), (24, 24), (16, 16)])

# Aperçu : 256 px et petites tailles sur fond clair et sombre
prev = Image.new("RGBA", (256 + 3 * 80, 300), (240, 240, 240, 255))
prev.paste(base, (0, 22), base)
x = 270
for sz in (48, 32, 16):
    small = img.resize((sz, sz), Image.LANCZOS)
    prev.paste(small, (x, 40), small)
    dark = Image.new("RGBA", (sz + 16, sz + 16), (32, 32, 36, 255))
    dark.paste(small, (8, 8), small)
    prev.paste(dark, (x - 8, 150))
    x += 80
prev.save(out_preview)
