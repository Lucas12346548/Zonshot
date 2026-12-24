// Un dessin élémentaire. Inclus dans gfx.rs, qui sert aussi à l'installateur.
//
// La fenêtre ne redessine que ce qui change : chaque image est d'abord une liste de dessins, comparée à la liste
// précédente. Seules les zones différentes sont refaites. Rien n'a changé : rien n'est dessiné.

type Pt2 = (f32, f32);

enum Ink {
    /// Rectangle arrondi. Épaisseur 0 : plein.
    Box(D2D1_ROUNDED_RECT, f32, C),
    /// Le même, aux couleurs du thème, le dégradé étendu sur le rectangle donné.
    Brand(D2D1_ROUNDED_RECT, f32, R, f32),
    Shade(D2D1_ROUNDED_RECT, R, [C; 3], f32),
    Line(Pt2, Pt2, f32, C),
    BrandLine(Pt2, Pt2, f32, R, f32),
    Oval(Pt2, Pt2, f32, C),
    /// Forme fermée et pleine, ou ligne si l'épaisseur n'est pas nulle.
    Poly(Box<[Pt2]>, f32, C),
    /// Texte, coupé à la taille donnée.
    Text(IDWriteTextLayout, Pt2, Option<Pt2>, C),
    Image(ID2D1Bitmap, R, f32, bool, u32),
    Photo(ID2D1Bitmap, R, D2D1_ROUNDED_RECT, f32),
    Clip(R),
    Unclip,
    Space(f32, f32, f32),
    Gray(bool),
}

fn v2(p: Pt2) -> Vector2 {
    Vector2 { X: p.0, Y: p.1 }
}

fn path(f: &Fonts, v: &[Pt2], closed: bool) -> Result<ID2D1PathGeometry> {
    unsafe {
        let g = f.d2d.CreatePathGeometry()?;
        let s = g.Open()?;
        let pts: Vec<Vector2> = v.iter().map(|p| v2(*p)).collect();
        s.BeginFigure(pts[0], if closed { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW });
        s.AddLines(&pts[1..]);
        s.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
        s.Close()?;
        Ok(g)
    }
}

impl Ink {
    fn draw(&self, rt: &ID2D1RenderTarget, kit: &Kit, f: &Fonts) {
        let solid = |c: &C| {
            unsafe { kit.solid.SetColor(c) };
            &kit.solid
        };
        unsafe {
            match self {
                Ink::Box(b, w, c) if *w > 0.0 => rt.DrawRoundedRectangle(b, solid(c), *w, None),
                Ink::Box(b, _, c) if b.radiusX <= 0.0 => rt.FillRectangle(&b.rect, solid(c)),
                Ink::Box(b, _, c) => rt.FillRoundedRectangle(b, solid(c)),
                Ink::Brand(b, w, on, a) if *w > 0.0 => rt.DrawRoundedRectangle(b, kit.grad_on(*on, *a), *w, None),
                Ink::Brand(b, _, on, a) => rt.FillRoundedRectangle(b, kit.grad_on(*on, *a)),
                Ink::Shade(b, on, c, a) => {
                    if let Ok(g) = Kit::linear(rt, *c) {
                        stretch(&g, *on, *a);
                        rt.FillRoundedRectangle(b, &g);
                    }
                }
                Ink::Line(a, b, w, c) => rt.DrawLine(v2(*a), v2(*b), solid(c), *w, &f.round),
                Ink::BrandLine(a, b, w, on, o) => rt.DrawLine(v2(*a), v2(*b), kit.grad_on(*on, *o), *w, &f.round),
                Ink::Oval(m, q, w, c) => {
                    let e = D2D1_ELLIPSE { point: v2(*m), radiusX: q.0, radiusY: q.1 };
                    if *w > 0.0 {
                        rt.DrawEllipse(&e, solid(c), *w, None)
                    } else {
                        rt.FillEllipse(&e, solid(c))
                    }
                }
                Ink::Poly(v, w, c) => {
                    if let Ok(g) = path(f, v, *w <= 0.0) {
                        if *w > 0.0 {
                            rt.DrawGeometry(&g, solid(c), *w, &f.round)
                        } else {
                            rt.FillGeometry(&g, solid(c), None)
                        }
                    }
                }
                Ink::Text(l, at, cut, c) => {
                    rt.DrawTextLayout(v2(*at), l, solid(c), if cut.is_some() { D2D1_DRAW_TEXT_OPTIONS_CLIP } else { D2D1_DRAW_TEXT_OPTIONS_NONE })
                }
                Ink::Image(b, at, a, sharp, _) => {
                    let m = if *sharp { D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR } else { D2D1_BITMAP_INTERPOLATION_MODE_LINEAR };
                    rt.DrawBitmap(b, Some(&at.d2d()), *a, m, None)
                }
                Ink::Photo(b, at, v, a) => {
                    let s = b.GetSize();
                    if s.width < 1.0 || s.height < 1.0 {
                        return;
                    }
                    let props = D2D1_BRUSH_PROPERTIES {
                        opacity: *a,
                        transform: Matrix3x2 { M11: at.w / s.width, M12: 0.0, M21: 0.0, M22: at.h / s.height, M31: at.x, M32: at.y },
                    };
                    let bp = D2D1_BITMAP_BRUSH_PROPERTIES {
                        extendModeX: D2D1_EXTEND_MODE_CLAMP,
                        extendModeY: D2D1_EXTEND_MODE_CLAMP,
                        interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    };
                    if let Ok(br) = rt.CreateBitmapBrush(b, Some(&bp), Some(&props)) {
                        rt.FillRoundedRectangle(v, &br);
                    }
                }
                Ink::Clip(b) => rt.PushAxisAlignedClip(&b.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE),
                Ink::Unclip => rt.PopAxisAlignedClip(),
                Ink::Space(s, dx, dy) => rt.SetTransform(&Matrix3x2 { M11: *s, M12: 0.0, M21: 0.0, M22: *s, M31: *dx, M32: *dy }),
                Ink::Gray(on) => rt.SetTextAntialiasMode(if *on { D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE } else { D2D1_TEXT_ANTIALIAS_MODE_DEFAULT }),
            }
        }
    }

    /// Place occupée, un peu large, et empreinte de tout ce qui compte. `None` : un réglage, pas un dessin.
    fn mark(&self, h: &mut Mark) -> Option<R> {
        let rr = |b: &D2D1_ROUNDED_RECT| r(b.rect.left, b.rect.top, b.rect.right - b.rect.left, b.rect.bottom - b.rect.top);
        Some(match self {
            Ink::Box(b, w, c) => {
                h.put(&[1.0, b.radiusX, *w]).rect(rr(b)).color(*c);
                rr(b).grow(w / 2.0)
            }
            Ink::Brand(b, w, on, a) => {
                h.put(&[2.0, b.radiusX, *w, *a]).rect(rr(b)).rect(*on);
                rr(b).grow(w / 2.0)
            }
            Ink::Shade(b, on, c, a) => {
                h.put(&[3.0, b.radiusX, *a]).rect(rr(b)).rect(*on);
                c.iter().for_each(|c| {
                    h.color(*c);
                });
                rr(b)
            }
            Ink::Line(a, b, w, c) => {
                h.put(&[4.0, a.0, a.1, b.0, b.1, *w]).color(*c);
                around(&[*a, *b]).grow(*w)
            }
            Ink::BrandLine(a, b, w, on, o) => {
                h.put(&[5.0, a.0, a.1, b.0, b.1, *w, *o]).rect(*on);
                around(&[*a, *b]).grow(*w)
            }
            Ink::Oval(m, q, w, c) => {
                h.put(&[6.0, m.0, m.1, q.0, q.1, *w]).color(*c);
                r(m.0 - q.0, m.1 - q.1, 2.0 * q.0, 2.0 * q.1).grow(w / 2.0)
            }
            Ink::Poly(v, w, c) => {
                h.put(&[7.0, *w, v.len() as f32]).color(*c);
                v.iter().for_each(|p| {
                    h.put(&[p.0, p.1]);
                });
                around(v).grow(*w)
            }
            Ink::Text(l, at, cut, c) => {
                h.put(&[8.0, at.0, at.1]).color(*c).ptr(l.as_raw());
                match cut {
                    Some(s) => r(at.0, at.1, s.0, s.1),
                    None => {
                        let mut m = DWRITE_TEXT_METRICS::default();
                        let mut o = DWRITE_OVERHANG_METRICS::default();
                        unsafe {
                            let _ = l.GetMetrics(&mut m);
                            if let Ok(v) = l.GetOverhangMetrics() {
                                o = v;
                            }
                        }
                        // Débordement réel des lettres, compté à partir de la boîte du texte.
                        let (x, y) = (at.0 - o.left.max(0.0), at.1 - o.top.max(0.0));
                        let (x1, y1) = (at.0 + m.layoutWidth + o.right.max(0.0), at.1 + m.layoutHeight + o.bottom.max(0.0));
                        r(x, y, x1 - x, y1 - y).grow(2.0)
                    }
                }
            }
            Ink::Image(b, at, a, sharp, turn) => {
                h.put(&[9.0, *a, *sharp as u8 as f32]).rect(*at).ptr(b.as_raw()).int(*turn as u64);
                *at
            }
            Ink::Photo(b, at, v, a) => {
                h.put(&[10.0, *a, v.radiusX]).rect(*at).rect(rr(v)).ptr(b.as_raw());
                rr(v)
            }
            Ink::Clip(_) | Ink::Unclip | Ink::Space(..) | Ink::Gray(_) => return None,
        })
    }
}

fn around(v: &[Pt2]) -> R {
    let (mut a, mut b) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
    for p in v {
        a = (a.0.min(p.0), a.1.min(p.1));
        b = (b.0.max(p.0), b.1.max(p.1));
    }
    r(a.0, a.1, b.0 - a.0, b.1 - a.1)
}

/// Empreinte rapide d'un dessin.
struct Mark(u64);

impl Mark {
    fn int(&mut self, v: u64) -> &mut Mark {
        self.0 = (self.0.rotate_left(23) ^ v).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 ^= self.0 >> 29;
        self
    }
    fn put(&mut self, v: &[f32]) -> &mut Mark {
        for f in v {
            self.int(f.to_bits() as u64);
        }
        self
    }
    fn rect(&mut self, b: R) -> &mut Mark {
        self.put(&[b.x, b.y, b.w, b.h])
    }
    fn color(&mut self, c: C) -> &mut Mark {
        self.put(&[c.r, c.g, c.b, c.a])
    }
    fn ptr(&mut self, p: *mut c_void) -> &mut Mark {
        self.int(p as u64)
    }
}

struct Item {
    ink: Ink,
    /// Place à l'écran, déjà coupée. Largeur nulle : invisible, ou simple réglage.
    at: R,
    /// 0 pour un réglage.
    mark: u64,
}

/// Les dessins de l'image en cours et de la précédente. Garder la précédente empêche aussi qu'une image libérée
/// et une nouvelle au même endroit de la mémoire soient confondues.
#[derive(Default)]
pub struct Tape {
    now: RefCell<Vec<Item>>,
    old: Vec<Item>,
    clips: RefCell<Vec<R>>,
    space: Cell<Option<(f32, f32, f32)>>,
    gray: Cell<bool>,
    /// L'image affichée est connue : on peut n'en refaire qu'une partie.
    known: bool,
}

const ALL: R = R { x: -1e6, y: -1e6, w: 2e6, h: 2e6 };

impl Tape {
    /// La prochaine image sera dessinée en entier.
    pub fn reset(&mut self) {
        self.known = false;
        self.old = Vec::new();
    }

    fn add(&self, ink: Ink) {
        let (s, dx, dy) = self.space.get().unwrap_or((1.0, 0.0, 0.0));
        let out = |b: R| r(b.x * s + dx, b.y * s + dy, b.w * s, b.h * s);
        let mut clips = self.clips.borrow_mut();
        let clip = clips.last().copied().unwrap_or(ALL);
        let mut m = Mark(1);
        let (mut at, mut mark) = (R::default(), 0);
        if let Some(b) = ink.mark(&mut m) {
            m.rect(clip).put(&[s, dx, dy, self.gray.get() as u8 as f32]);
            // Un pixel de marge pour les bords adoucis.
            at = out(b).grow(1.0).inter(&clip);
            if at.w <= 0.0 || at.h <= 0.0 {
                return;
            }
            mark = m.0.max(1);
        }
        match &ink {
            Ink::Clip(b) => clips.push(out(*b).inter(&clip)),
            Ink::Unclip => {
                clips.pop();
            }
            Ink::Space(s, dx, dy) => self.space.set(Some((*s, *dx, *dy))),
            Ink::Gray(on) => self.gray.set(*on),
            _ => {}
        }
        self.now.borrow_mut().push(Item { ink, at, mark });
    }

    /// Zones qui diffèrent de l'image précédente, en pixels entiers.
    fn dirty(&self, now: &[Item], k: f32, all: R) -> Vec<R> {
        if !self.known {
            return vec![all];
        }
        let mut v: Vec<R> = Vec::new();
        let mut add = |i: &Item| {
            if i.mark == 0 {
                return;
            }
            let (x, y) = ((i.at.x * k).floor() - 1.0, (i.at.y * k).floor() - 1.0);
            let (x1, y1) = ((i.at.right() * k).ceil() + 1.0, (i.at.bottom() * k).ceil() + 1.0);
            let mut b = r(x, y, x1 - x, y1 - y).inter(&all);
            if b.w <= 0.0 || b.h <= 0.0 {
                return;
            }
            // Deux zones proches n'en font qu'une.
            while let Some(j) = v.iter().position(|o| {
                let u = o.union(&b);
                u.w * u.h <= (o.w * o.h + b.w * b.h) * 1.25
            }) {
                b = b.union(&v.swap_remove(j));
            }
            if v.len() >= 6 {
                b = v.drain(..).fold(b, |a, o| a.union(&o));
            }
            v.push(b);
        };
        let old = &self.old;
        let mut at = 0;
        for n in now.iter().filter(|n| n.mark != 0) {
            // Le même dessin, un peu plus loin dans l'ancienne liste : ce qui a été sauté a disparu.
            match old[at..].iter().take(400).position(|o| o.mark == n.mark) {
                Some(j) => {
                    old[at..at + j].iter().for_each(&mut add);
                    at += j + 1;
                }
                None => add(n),
            }
        }
        old[at..].iter().for_each(&mut add);
        if v.iter().map(|b| b.w * b.h).sum::<f32>() > all.w * all.h * 0.7 {
            return vec![all];
        }
        v
    }

    /// Dessine ce qui a changé. `false` si rien n'a changé.
    pub fn play(&mut self, rt: &ID2D1HwndRenderTarget, kit: &Kit, f: &Fonts, back: C) -> Result<bool> {
        let now = std::mem::take(self.now.get_mut());
        self.clips.get_mut().clear();
        self.space.set(None);
        self.gray.set(false);
        let base = &kit.rt;
        let (size, mut dpi, mut dy) = (unsafe { rt.GetPixelSize() }, 96.0, 96.0);
        unsafe { rt.GetDpi(&mut dpi, &mut dy) };
        let k = dpi / 96.0;
        let zones = self.dirty(&now, k, r(0.0, 0.0, size.width as f32, size.height as f32));
        let mut done = Ok(());
        if !zones.is_empty() {
            unsafe {
                rt.BeginDraw();
                for z in &zones {
                    let z = r(z.x / k, z.y / k, z.w / k, z.h / k);
                    base.SetTransform(&Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: 0.0, M32: 0.0 });
                    base.PushAxisAlignedClip(&z.d2d(), D2D1_ANTIALIAS_MODE_ALIASED);
                    base.Clear(Some(&back));
                    for i in &now {
                        let on = i.at.inter(&z);
                        if i.mark == 0 || on.w > 0.0 && on.h > 0.0 {
                            i.ink.draw(base, kit, f);
                        }
                    }
                    base.PopAxisAlignedClip();
                }
                done = rt.EndDraw(None, None);
                // Fenêtre cachée : Windows peut ignorer le dessin.
                self.known = done.is_ok() && rt.CheckWindowState() != D2D1_WINDOW_STATE_OCCLUDED;
            }
        }
        // La liste précédente rend sa place à la suivante.
        let mut spare = std::mem::replace(&mut self.old, now);
        spare.clear();
        *self.now.get_mut() = spare;
        done.map(|_| !zones.is_empty())
    }
}
