"""Fabrique decor.png, le fond de l'installateur. À relancer seulement pour changer le décor."""
import cairocffi as c, numpy as np
from PIL import Image, ImageFilter
W, H, TOP, LEFT, FOOT, S = 1000, 624, 47, 297, 538, 2
sf = c.ImageSurface(c.FORMAT_ARGB32, W * S, H * S); x = c.Context(sf); x.scale(S, S)
def col(h, a=1): return ((h >> 16) / 255, (h >> 8 & 255) / 255, (h & 255) / 255, a)
def lin(p, q, *st):
    g = c.LinearGradient(*p, *q)
    for i, s in enumerate(st): g.add_color_stop_rgba(i / (len(st) - 1), *col(*s))
    return g
def rad(m, r, *st):
    g = c.RadialGradient(*m, 0, *m, r)
    for i, s in enumerate(st): g.add_color_stop_rgba(i / (len(st) - 1), *col(*s))
    return g
def rect(a, src): x.rectangle(*a); x.set_source(src); x.fill()
def wave(start, curve, close, src, edge=None, w=1.2):
    x.move_to(*start); x.curve_to(*curve)
    for p in close: x.line_to(*p)
    x.close_path(); x.set_source(src); x.fill()
    if edge: x.move_to(*start); x.curve_to(*curve); x.set_line_width(w); x.set_source(edge); x.stroke()
rect((0, 0, W, H), lin((0, H), (W, 0), (0x070512,), (0x05060F,), (0x081028,)))
rect((LEFT, TOP, W - LEFT, FOOT - TOP), rad((W, TOP + 40), 420, (0x14306E, .55), (0x0A1A44, .25), (0x05060F, 0)))
rect((LEFT, TOP, W - LEFT, FOOT - TOP), rad((W, FOOT), 420, (0x0B4F8C, .75), (0x0A2A62, .3), (0x05060F, 0)))
# panneau de gauche
x.save(); x.rectangle(0, TOP, LEFT, FOOT - TOP); x.clip()
rect((0, TOP, LEFT, FOOT), lin((0, TOP), (LEFT, FOOT), (0x130830,), (0x070818,), (0x0A1C48,)))
rect((0, TOP, LEFT, FOOT), rad((0, TOP), 200, (0x6A1BE0, .55), (0x3A1390, .2), (0x130830, 0)))
wave((128, TOP), (112, TOP + 40, 60, TOP + 66, 0, TOP + 82), [(0, TOP)], lin((0, TOP), (90, TOP + 74), (0x7A1FF0, .85), (0x35108A, .25)), lin((0, TOP + 80), (128, TOP), (0x9A4CFF, .55), (0x9A4CFF, .05)))
wave((LEFT, 300), (LEFT - 20, 420, 210, 470, 120, 500), [(120, FOOT), (LEFT, FOOT)], lin((LEFT, FOOT), (190, 400), (0x1C5BE0, .55), (0x112A78, .0)), lin((LEFT, 380), (150, 490), (0x3B7BFF, .35), (0x3B7BFF, 0)))
wave((0, 459), (72, 464, 150, 490, 212, FOOT + 6), [(0, FOOT + 6)], lin((0, 455), (150, FOOT + 24), (0x5A12D0, .95), (0x24106E, .9), (0x0C0B30, .95)))
x.restore()
glow = c.ImageSurface(c.FORMAT_ARGB32, W * S, H * S); g = c.Context(glow); g.scale(S, S); g.rectangle(0, TOP, LEFT, FOOT - TOP); g.clip()
g.move_to(0, 459); g.curve_to(72, 464, 150, 490, 212, FOOT + 6); g.set_line_width(5); g.set_source(lin((0, 459), (212, FOOT), (0x9A3DFF, .9), (0x2F7BFF, .9))); g.stroke()
a = np.frombuffer(bytes(glow.get_data()), 'uint8').reshape(H * S, W * S, 4)
b = Image.fromarray(a.copy(), 'RGBA').filter(ImageFilter.GaussianBlur(9 * S / 2)).tobytes()
sh = c.ImageSurface(c.FORMAT_ARGB32, W * S, H * S, bytearray(b)); x.save(); x.rectangle(0, TOP, LEFT, FOOT - TOP); x.clip(); x.scale(1 / S, 1 / S); x.set_source_surface(sh); x.paint(); x.scale(S, S)
x.move_to(0, 459); x.curve_to(72, 464, 150, 490, 212, FOOT + 6); x.set_line_width(1.8); x.set_source(lin((0, 459), (212, FOOT), (0xB05CFF,), (0x7A6BFF,), (0x3B8BFF,))); x.stroke(); x.restore()
# vagues de droite
x.save(); x.rectangle(LEFT, TOP, W - LEFT, FOOT - TOP); x.clip()
wave((W, 62), (972, 108, 936, 122, 870, 150), [(870, 215), (W, 215)], lin((W, 80), (888, 180), (0x1E4FD0, .30), (0x15307E, 0)), lin((W, 62), (880, 146), (0x3B6BFF, .35), (0x3B6BFF, 0)))
wave((W, 132), (958, 146, 926, 172, 902, 212), [(902, 300), (W, 300)], lin((W, 140), (915, 262), (0x1B6BF0, .42), (0x0C1F55, 0)), lin((W, 132), (902, 212), (0x3B8DFF, .75), (0x3B8DFF, .02)))
wave((W, 456), (936, 466, 862, 490, 806, FOOT + 4), [(W, FOOT + 4)], lin((W, FOOT), (858, 474), (0x07B4E6, .95), (0x0F5FC0, .55), (0x0D2A6A, .12)), lin((W, 456), (806, FOOT), (0x35A8FF, .65), (0x35A8FF, .05)))
x.restore()
# titre, bas de fenêtre, filets
rect((0, 0, W, TOP), lin((0, 0), (W, 0), (0x0A0618,), (0x05060F,), (0x070C1E,)))
rect((0, FOOT, W, H - FOOT), lin((0, 0), (W, 0), (0x0D0720,), (0x080A1A,), (0x0A1B36,)))
rect((0, FOOT, W, H - FOOT), rad((0, H), 320, (0x3B0F86, .45), (0x0D0720, 0)))
rect((W - 360, FOOT, 360, H - FOOT), rad((W, H), 330, (0x0B5A8C, .55), (0x0A1B36, 0)))
rect((0, TOP, W, 1), lin((0, 0), (W, 0), (0x8A5CFF, .30), (0x5B7BFF, .30)))
rect((0, FOOT, W, 1), lin((0, 0), (W, 0), (0x8A5CFF, .32), (0x3B9BFF, .32)))
rect((LEFT, TOP, 1, FOOT - TOP), lin((0, 0), (W, 0), (0x6E8BFF, .2), (0x6E8BFF, .2)))
rect((342, 199, 584, 1), lin((342, 0), (926, 0), (0x8C7BFF, .6), (0x5B8CFF, 0)))
im = np.frombuffer(bytes(sf.get_data()), 'uint8').reshape(H * S, W * S, 4)[..., [2, 1, 0]]
Image.fromarray(im.copy()).save('decor.png', optimize=True)
