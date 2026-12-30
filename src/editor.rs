//! Éditeur d'images intégré.
//!
//! L'image d'origine n'est jamais touchée en mémoire. Les annotations sont des objets posés
//! par-dessus, donc modifiables et annulables. L'écran et l'export utilisent le même dessin.
use crate::app::{App, Cmd};
use crate::gfx::*;
use crate::imaging::{self, Pixels};
use crate::panels::{Dialog, Of};
use crate::ui::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use windows::core::Result;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad, WICRect};

type Pt = (f32, f32);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tool {
    Select,
    Crop,
    Text,
    Pen,
    Arrow,
    Rect,
    Ellipse,
    Marker,
    Blur,
    Number,
}

const TOOLS: [(Tool, Ic, &str, u32, &str); 10] = [
    (Tool::Select, Ic::Cursor, "Sélection", 0x56, "V"),
    (Tool::Crop, Ic::Crop, "Recadrer", 0x43, "C"),
    (Tool::Text, Ic::Text, "Texte", 0x54, "T"),
    (Tool::Pen, Ic::Pen, "Dessin", 0x44, "D"),
    (Tool::Arrow, Ic::Arrow, "Flèche", 0x46, "F"),
    (Tool::Rect, Ic::Square, "Rectangle", 0x52, "R"),
    (Tool::Ellipse, Ic::Circle, "Cercle", 0x45, "E"),
    (Tool::Marker, Ic::Marker, "Surligneur", 0x53, "S"),
    (Tool::Blur, Ic::Blur, "Flou", 0x42, "B"),
    (Tool::Number, Ic::Number, "Numéro", 0x4E, "N"),
];

const COLORS: [u32; 11] =
    [0xFF3B4E, 0xFF8A1F, 0xFFD23F, 0x2ED573, 0x08C9E8, 0x4287FF, 0x8B2CF5, 0xFF5FC8, 0xFFFFFF, 0x8A94A8, 0x0B0F1A];

const FONTS: [&str; 6] = ["Segoe UI", "Arial", "Georgia", "Consolas", "Impact", "Comic Sans MS"];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Style {
    pub color: u32,
    pub width: u32,
    pub size: u32,
    pub font: usize,
    pub opacity: u32,
    pub blur: u32,
}

impl Style {
    fn of(t: Tool, k: f32) -> Style {
        // Les épaisseurs de départ suivent la taille de l'image, pour rester visibles sur une capture 4K.
        let z = |v: f32| (v * k).round().max(1.0) as u32;
        Style {
            color: if t == Tool::Marker { 0xFFD23F } else { 0xFF3B4E },
            width: z(5.0),
            size: z(if t == Tool::Number { 24.0 } else { 34.0 }),
            font: 0,
            opacity: if t == Tool::Marker { 40 } else { 100 },
            blur: z(24.0).max(16),
        }
    }
}

#[derive(Clone)]
pub struct Op {
    pub kind: Tool,
    pub a: Pt,
    pub b: Pt,
    pub pts: Vec<Pt>,
    pub text: String,
    pub n: u32,
    pub st: Style,
    /// Flou : petite grille de moyennes. Les pixels d'origine n'y sont plus, on ne peut pas revenir en arrière.
    pub grid: Option<Arc<Pixels>>,
}

type Px4 = (i32, i32, i32, i32); // gauche, haut, droite, bas (exclus)

#[derive(Clone)]
struct State {
    ops: Vec<Arc<Op>>,
    crop: Px4,
}

enum Drag {
    /// Bouton tenu sans rien à tirer : un appui ne compte qu'une fois.
    Hold,
    New,
    Pan(Pt, Pt),
    Move(Pt, Arc<Op>, bool),
    Grip(usize, Arc<Op>, bool),
    Crop(usize, Pt, R),
}

pub struct Editor {
    pub path: PathBuf,
    base: Option<Arc<Pixels>>,
    bmp: Option<ID2D1Bitmap>,
    failed: bool,
    st: State,
    undo: Vec<State>,
    redo: Vec<State>,
    tool: Tool,
    styles: [Style; 10],
    sel: Option<usize>,
    cur: Option<Op>,
    /// Texte en cours de frappe. L'indice désigne l'objet repris, s'il existait déjà.
    typing: Option<(Op, Input, Option<usize>)>,
    drag: Option<Drag>,
    crop_edit: Option<R>,
    zoom: f32,
    pan: Pt,
    t0: Instant,
    closing: Option<Instant>,
    pub saving: bool,
    /// Réglage en cours : un glissement de curseur ne compte que pour une seule annulation.
    tag: Option<(usize, u8)>,
    fonts: Vec<usize>,
    /// Couleur renvoyée par le sélecteur de Windows.
    pub picked: Option<u32>,
}

impl Editor {
    pub fn new(path: PathBuf) -> Editor {
        Editor {
            path,
            base: None,
            bmp: None,
            failed: false,
            st: State { ops: vec![], crop: (0, 0, 1, 1) },
            undo: vec![],
            redo: vec![],
            tool: Tool::Arrow,
            styles: TOOLS.map(|t| Style::of(t.0, 1.0)),
            sel: None,
            cur: None,
            typing: None,
            drag: None,
            crop_edit: None,
            zoom: 1.0,
            pan: (0.0, 0.0),
            t0: Instant::now(),
            closing: None,
            saving: false,
            tag: None,
            fonts: vec![],
            picked: None,
        }
    }

    pub fn set_base(&mut self, px: Option<Pixels>) {
        self.failed = px.is_none();
        if let Some(px) = px {
            let k = (px.w.max(px.h) as f32 / 1400.0).clamp(0.6, 3.0);
            self.styles = TOOLS.map(|t| Style::of(t.0, k));
            self.st.crop = (0, 0, px.w as i32, px.h as i32);
            self.base = Some(Arc::new(px));
        }
    }

    pub fn drop_target(&mut self) {
        self.bmp = None;
        self.drag = None;
        self.cur = None;
    }

    /// L'ouverture est finie : l'éditeur cache tout le reste.
    pub fn covers(&self) -> bool {
        self.closing.is_none() && self.t0.elapsed().as_millis() > 260
    }

    pub fn typing(&self) -> bool {
        self.typing.is_some()
    }

    pub fn dirty(&self) -> bool {
        !self.undo.is_empty() || self.typing.as_ref().is_some_and(|t| !t.1.text.is_empty())
    }

    pub fn color(&self) -> u32 {
        self.style().color
    }

    /// Tout ce qu'il faut pour fabriquer l'image finale hors de l'interface.
    pub fn job(&mut self) -> Option<Job> {
        self.commit_text();
        Some(Job { base: self.base.clone()?, ops: self.st.ops.clone(), crop: self.st.crop })
    }

    // ------------------------------------------------------------ historique

    fn snap(&mut self) {
        self.undo.push(self.st.clone());
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn step(&mut self, back: bool) {
        self.commit_text();
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        if let Some(s) = from.pop() {
            to.push(std::mem::replace(&mut self.st, s));
            self.sel = None;
            self.tag = None;
            self.crop_edit = None;
            if self.tool == Tool::Crop {
                self.start_crop();
            }
        }
    }

    // ------------------------------------------------------------ objets

    fn add(&mut self, o: Op) {
        self.snap();
        self.st.ops.push(Arc::new(o));
    }

    fn commit_text(&mut self) {
        let Some((mut o, t, at)) = self.typing.take() else { return };
        let empty = t.text.trim().is_empty();
        match at {
            Some(i) if empty => {
                self.snap();
                self.st.ops.remove(i);
            }
            Some(i) => {
                if self.st.ops[i].text != t.text || self.st.ops[i].st != o.st {
                    o.text = t.text;
                    self.snap();
                    self.st.ops[i] = Arc::new(o);
                }
            }
            None if !empty => {
                o.text = t.text;
                self.add(o);
            }
            None => {}
        }
    }

    fn set_tool(&mut self, t: Tool) {
        self.commit_text();
        self.tool = t;
        self.sel = None;
        self.crop_edit = None;
        if t == Tool::Crop {
            self.start_crop();
        }
    }

    fn start_crop(&mut self) {
        let c = self.st.crop;
        self.crop_edit = Some(r(c.0 as f32, c.1 as f32, (c.2 - c.0) as f32, (c.3 - c.1) as f32));
    }

    fn apply_crop(&mut self) {
        if let Some(c) = self.crop_edit.take() {
            let n = (c.x.round() as i32, c.y.round() as i32, c.right().round() as i32, c.bottom().round() as i32);
            if n != self.st.crop && n.2 > n.0 && n.3 > n.1 {
                self.snap();
                self.st.crop = n;
            }
        }
        self.zoom = 1.0;
        self.pan = (0.0, 0.0);
        self.tool = Tool::Select;
    }

    /// Outil dont les réglages sont affichés : celui de l'objet choisi, sinon l'outil actif.
    fn kind(&self) -> Tool {
        if let Some(t) = &self.typing {
            return t.0.kind;
        }
        self.sel.and_then(|i| self.st.ops.get(i)).map_or(self.tool, |o| o.kind)
    }

    fn style(&self) -> Style {
        if let Some(t) = &self.typing {
            return t.0.st;
        }
        match self.sel.and_then(|i| self.st.ops.get(i)) {
            Some(o) => o.st,
            None => self.styles[self.tool as usize],
        }
    }

    fn set_style(&mut self, prop: u8, s: Style) {
        self.styles[self.kind() as usize] = s;
        if let Some(t) = &mut self.typing {
            t.0.st = s;
        } else if let Some(i) = self.sel.filter(|i| *i < self.st.ops.len()) {
            if self.tag != Some((i, prop)) {
                self.snap();
                self.tag = Some((i, prop));
            }
            let mut o = (*self.st.ops[i]).clone();
            o.st = s;
            if o.kind == Tool::Blur {
                self.fill_grid(&mut o);
            }
            self.st.ops[i] = Arc::new(o);
        }
    }

    fn fill_grid(&self, o: &mut Op) {
        if let Some(b) = &self.base {
            o.grid = make_grid(b, o.rect(), o.st.blur).map(Arc::new);
        }
    }

    fn at(&self, f: &Fonts, m: Pt, tol: f32) -> Option<usize> {
        (0..self.st.ops.len()).rev().find(|&i| self.st.ops[i].hit(f, m, tol))
    }

    fn next_number(&self) -> u32 {
        self.st.ops.iter().filter(|o| o.kind == Tool::Number).map(|o| o.n).max().unwrap_or(0) + 1
    }
}

fn seg_dist(m: Pt, a: Pt, b: Pt) -> f32 {
    let (px, py, bx, by) = (m.0 - a.0, m.1 - a.1, b.0 - a.0, b.1 - a.1);
    let h = ((px * bx + py * by) / (bx * bx + by * by).max(1e-6)).clamp(0.0, 1.0);
    ((px - bx * h).powi(2) + (py - by * h).powi(2)).sqrt()
}

/// Arrondit un tracé à main levée : chaque point devient une courbe vers le milieu du suivant.
fn smooth(v: &[Pt]) -> Vec<Pt> {
    if v.len() < 3 {
        return v.to_vec();
    }
    let mid = |a: Pt, b: Pt| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let mut out = vec![v[0]];
    for w in v.windows(3) {
        let (a, c, b) = (mid(w[0], w[1]), w[1], mid(w[1], w[2]));
        for i in 1..=4 {
            let t = i as f32 / 4.0;
            let u = 1.0 - t;
            out.push((u * u * a.0 + 2.0 * u * t * c.0 + t * t * b.0, u * u * a.1 + 2.0 * u * t * c.1 + t * t * b.1));
        }
    }
    out.push(*v.last().unwrap());
    out
}

/// Moyenne de gros blocs, puis lissage. L'information fine disparaît vraiment.
fn make_grid(b: &Pixels, z: R, block: u32) -> Option<Pixels> {
    let (x0, y0) = ((z.x.round() as i64).max(0), (z.y.round() as i64).max(0));
    let (x1, y1) = ((z.right().round() as i64).min(b.w as i64), (z.bottom().round() as i64).min(b.h as i64));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let k = block.max(4) as i64;
    let (gw, gh) = (((x1 - x0 + k - 1) / k).max(1), ((y1 - y0 + k - 1) / k).max(1));
    let mut g = vec![0f32; (gw * gh * 4) as usize];
    for gy in 0..gh {
        // Blocs répartis sur toute la zone, sans reste au bord.
        let (ya, yb) = (y0 + gy * (y1 - y0) / gh, (y0 + (gy + 1) * (y1 - y0) / gh).max(y0 + gy * (y1 - y0) / gh + 1));
        for gx in 0..gw {
            let xa = x0 + gx * (x1 - x0) / gw;
            let xb = (x0 + (gx + 1) * (x1 - x0) / gw).max(xa + 1);
            let mut s = [0u64; 4];
            for y in ya..yb {
                let i = ((y * b.w as i64 + xa) * 4) as usize;
                for c in b.px[i..i + ((xb - xa) * 4) as usize].chunks_exact(4) {
                    (0..4).for_each(|q| s[q] += c[q] as u64);
                }
            }
            let n = ((yb - ya) * (xb - xa)) as f32;
            (0..4).for_each(|q| g[((gy * gw + gx) * 4) as usize + q] = s[q] as f32 / n);
        }
    }
    let mut px = vec![0u8; g.len()];
    for y in 0..gh {
        for x in 0..gw {
            let mut s = [0f32; 4];
            let mut n = 0.0;
            for (dy, dx, w) in [(0, 0, 4.0), (0, 1, 2.0), (0, -1, 2.0), (1, 0, 2.0), (-1, 0, 2.0), (1, 1, 1.0), (1, -1, 1.0), (-1, 1, 1.0), (-1, -1, 1.0)] {
                let (yy, xx) = (y + dy, x + dx);
                if (0..gh).contains(&yy) && (0..gw).contains(&xx) {
                    (0..4).for_each(|q| s[q] += w * g[((yy * gw + xx) * 4) as usize + q]);
                    n += w;
                }
            }
            (0..4).for_each(|q| px[((y * gw + x) * 4) as usize + q] = (s[q] / n + 0.5) as u8);
        }
    }
    Some(Pixels { w: gw as u32, h: gh as u32, px })
}

impl Op {
    fn new(kind: Tool, a: Pt, st: Style) -> Op {
        Op { kind, a, b: a, pts: vec![], text: String::new(), n: 0, st, grid: None }
    }

    /// Rectangle posé sur des pixels entiers.
    fn rect(&self) -> R {
        let (x0, y0) = (self.a.0.min(self.b.0).round(), self.a.1.min(self.b.1).round());
        let (x1, y1) = (self.a.0.max(self.b.0).round(), self.a.1.max(self.b.1).round());
        r(x0, y0, x1 - x0, y1 - y0)
    }

    fn radius(&self) -> f32 {
        self.st.size as f32 * 0.9
    }

    pub fn bounds(&self, f: &Fonts) -> R {
        let w = self.st.width as f32;
        match self.kind {
            Tool::Pen => {
                let (mut a, mut b) = (self.pts[0], self.pts[0]);
                for p in &self.pts {
                    a = (a.0.min(p.0), a.1.min(p.1));
                    b = (b.0.max(p.0), b.1.max(p.1));
                }
                r(a.0, a.1, b.0 - a.0, b.1 - a.1).grow(w / 2.0)
            }
            Tool::Arrow => self.rect().grow(w * 1.6),
            Tool::Text => {
                let m = f.free_measure(&self.text, self.st.size as f32, FONTS[self.st.font]);
                r(self.a.0, self.a.1, m.0.max(4.0), m.1)
            }
            Tool::Number => r(self.a.0, self.a.1, 0.0, 0.0).grow(self.radius()),
            _ => self.rect(),
        }
    }

    fn hit(&self, f: &Fonts, m: Pt, tol: f32) -> bool {
        let near = self.st.width as f32 / 2.0 + tol;
        match self.kind {
            Tool::Pen => self.pts.windows(2).any(|w| seg_dist(m, w[0], w[1]) <= near),
            Tool::Arrow => seg_dist(m, self.a, self.b) <= near * 1.3,
            _ => self.bounds(f).grow(tol).has(m),
        }
    }

    fn shift(&mut self, dx: f32, dy: f32) {
        let mv = |p: &mut Pt| *p = (p.0 + dx, p.1 + dy);
        mv(&mut self.a);
        mv(&mut self.b);
        self.pts.iter_mut().for_each(mv);
    }

    /// Poignées : deux bouts pour une flèche, quatre coins pour un cadre.
    fn grips(&self) -> Vec<Pt> {
        match self.kind {
            Tool::Arrow => vec![self.a, self.b],
            Tool::Rect | Tool::Ellipse | Tool::Marker | Tool::Blur => {
                let b = self.rect();
                vec![(b.x, b.y), (b.right(), b.y), (b.right(), b.bottom()), (b.x, b.bottom())]
            }
            _ => vec![],
        }
    }

    fn pull(&mut self, i: usize, m: Pt) {
        if self.kind == Tool::Arrow {
            if i == 0 {
                self.a = m;
            } else {
                self.b = m;
            }
            return;
        }
        // Le coin opposé reste fixe.
        let g = self.grips();
        self.a = g[(i + 2) % 4];
        self.b = m;
    }

    /// Sur l'image, les coins gardent leur rayon exact, quel que soit l'arrondi de l'interface.
    pub fn draw(&self, p: &mut P) {
        let round = p.round.replace(1.0);
        self.draw_exact(p);
        p.round.set(round);
    }

    fn draw_exact(&self, p: &mut P) {
        let c = rgba(self.st.color, self.st.opacity as f32 / 100.0);
        let w = self.st.width as f32;
        let b = self.rect();
        match self.kind {
            Tool::Pen => {
                if self.pts.len() == 1 || self.pts.iter().all(|q| *q == self.pts[0]) {
                    p.circle(self.pts[0], w / 2.0, None, c);
                } else {
                    p.poly_line(&smooth(&self.pts), w, c);
                }
            }
            Tool::Arrow => {
                let (dx, dy) = (self.b.0 - self.a.0, self.b.1 - self.a.1);
                let len = (dx * dx + dy * dy).sqrt();
                if len < 1.0 {
                    return;
                }
                let (ux, uy) = (dx / len, dy / len);
                let head = (w * 4.2 + 6.0).min(len * 0.8);
                let (hw, bw) = (head * 0.52, w / 2.0);
                let q = |along: f32, side: f32| (self.a.0 + ux * along - uy * side, self.a.1 + uy * along + ux * side);
                let n = len - head;
                // Un seul contour, avec un départ effilé.
                p.poly_fill(
                    &[q(0.0, -bw * 0.45), q(n + head * 0.1, -bw), q(n, -hw), q(len, 0.0), q(n, hw), q(n + head * 0.1, bw), q(0.0, bw * 0.45)],
                    c,
                );
            }
            Tool::Rect if b.w > 0.0 && b.h > 0.0 => p.stroke(b, (w * 1.2).min(b.w / 4.0).min(b.h / 4.0), w.min(b.w / 2.0).min(b.h / 2.0), c),
            Tool::Ellipse if b.w > 0.0 && b.h > 0.0 => p.ellipse(b, w.min(b.w / 2.0).min(b.h / 2.0), c),
            Tool::Marker => p.fill(b, 0.0, c),
            Tool::Blur => {
                if let Some(bmp) = self.grid.as_ref().and_then(|g| p.bitmap(g).ok()) {
                    p.image(&bmp, b, b, 0.0, 1.0);
                }
            }
            Tool::Text => p.free_text(&self.text, self.a.0, self.a.1, self.st.size as f32, FONTS[self.st.font], c),
            Tool::Number => {
                let q = self.radius();
                let v = self.st.color;
                let lum = 0.299 * (v >> 16 & 255) as f32 + 0.587 * (v >> 8 & 255) as f32 + 0.114 * (v & 255) as f32;
                let ink = if lum > 165.0 { rgba(0x0B0F1A, c.a) } else { rgba(0xFFFFFF, c.a) };
                p.circle(self.a, q, None, c);
                p.circle(self.a, q * 0.9, Some(q * 0.09), ink);
                let t = self.n.to_string();
                let size = q * if t.len() > 2 { 0.8 } else if t.len() > 1 { 1.0 } else { 1.2 };
                p.text(&t, r(self.a.0 - q, self.a.1 - q * 1.04, q * 2.0, q * 2.0), size, 700, Al::M, ink);
            }
            _ => {}
        }
    }
}

// ------------------------------------------------------------------ image finale

pub struct Job {
    base: Arc<Pixels>,
    ops: Vec<Arc<Op>>,
    crop: Px4,
}

impl Job {
    /// Assemble l'image à sa taille réelle, par carreaux : la mémoire reste limitée et il n'y a pas de taille maximale.
    pub fn render(&self) -> Result<Pixels> {
        const T: i32 = 2048;
        let c = self.crop;
        let (w, h) = (c.2 - c.0, c.3 - c.1);
        let row = |y: i32, x: i32, n: i32| {
            let i = ((y as usize) * self.base.w as usize + x as usize) * 4;
            i..i + n as usize * 4
        };
        let mut out = Vec::with_capacity(w as usize * h as usize * 4);
        for y in c.1..c.3 {
            out.extend_from_slice(&self.base.px[row(y, c.0, w)]);
        }
        if self.ops.is_empty() {
            return Ok(Pixels { w: w as u32, h: h as u32, px: out });
        }
        let fonts = Fonts::new()?;
        let wic = imaging::factory()?;
        let bounds: Vec<R> = self.ops.iter().map(|o| o.bounds(&fonts).grow(3.0)).collect();
        for ty in (0..h).step_by(T as usize) {
            for tx in (0..w).step_by(T as usize) {
                let (tw, th) = (T.min(w - tx), T.min(h - ty));
                let (ox, oy) = (c.0 + tx, c.1 + ty);
                let tile = r(ox as f32, oy as f32, tw as f32, th as f32);
                // Un carreau sans annotation garde ses pixels d'origine, octet pour octet.
                if !bounds.iter().any(|b| b.inter(&tile).w > 0.0 && b.inter(&tile).h > 0.0) {
                    continue;
                }
                unsafe {
                    let wb = wic.CreateBitmap(tw as u32, th as u32, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
                    let rt = fonts.d2d.CreateWicBitmapRenderTarget(
                        &wb,
                        &D2D1_RENDER_TARGET_PROPERTIES {
                            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                            dpiX: 96.0,
                            dpiY: 96.0,
                            ..Default::default()
                        },
                    )?;
                    rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                    let mut px = Vec::with_capacity((tw * th * 4) as usize);
                    for y in 0..th {
                        px.extend_from_slice(&self.base.px[row(oy + y, ox, tw)]);
                    }
                    let mut p = P::new(&Kit::new(rt.clone())?, &fonts);
                    let bmp = p.bitmap(&Pixels { w: tw as u32, h: th as u32, px })?;
                    rt.BeginDraw();
                    rt.Clear(Some(&rgba(0, 0.0)));
                    p.image_plain(&bmp, r(0.0, 0.0, tw as f32, th as f32), 1.0, true);
                    p.space(1.0, -ox as f32, -oy as f32);
                    for (o, b) in self.ops.iter().zip(&bounds) {
                        if b.inter(&tile).w > 0.0 && b.inter(&tile).h > 0.0 {
                            o.draw(&mut p);
                        }
                    }
                    p.space(1.0, 0.0, 0.0);
                    rt.EndDraw(None, None)?;
                    let mut buf = vec![0u8; (tw * th * 4) as usize];
                    let all = WICRect { X: 0, Y: 0, Width: tw, Height: th };
                    wb.CopyPixels(&all, tw as u32 * 4, &mut buf)?;
                    for (y, line) in buf.chunks_exact(tw as usize * 4).enumerate() {
                        let i = ((ty as usize + y) * w as usize + tx as usize) * 4;
                        out[i..i + line.len()].copy_from_slice(line);
                    }
                }
            }
        }
        Ok(Pixels { w: w as u32, h: h as u32, px: out })
    }
}

// ------------------------------------------------------------------ interface

const LEFT: f32 = 158.0;
const RIGHT: f32 = 228.0;
const TOP: f32 = 58.0;

impl App {
    pub fn close_editor(&mut self) {
        if let Some(e) = &mut self.editor {
            e.closing.get_or_insert(Instant::now());
        }
    }

    fn leave_editor(&mut self, ui: &mut Ui, e: &mut Editor) {
        if e.dirty() {
            self.ask(ui, Dialog::LeaveEditor);
        } else {
            e.closing = Some(Instant::now());
            ui.moving = true;
        }
    }

    pub fn editor(&mut self, ui: &mut Ui, p: &mut P, w: f32, h: f32) {
        let Some(mut e) = self.editor.take() else { return };
        let t = match e.closing {
            Some(c) => 1.0 - ui.since(c, 0.0, 170.0),
            None => ui.since(e.t0, 0.0, 230.0),
        };
        if e.closing.is_some() && t <= 0.0 {
            ui.moving = true;
            return;
        }
        ui.block(r(0.0, 0.0, w, h), id("ed-bg"));
        let free = self.dialog.is_none() && self.menu.is_none() && !e.saving && e.closing.is_none();
        if e.fonts.is_empty() {
            e.fonts = (0..FONTS.len()).filter(|&i| i == 0 || p.f.has_font(FONTS[i])).collect();
        }
        if let Some(c) = e.picked.take() {
            let s = Style { color: c, ..e.style() };
            e.set_style(9, s);
        }
        p.with(t, |p| {
            p.fill(r(0.0, 0.0, w, h), 0.0, bg());
            let area = r(LEFT, TOP, w - LEFT - RIGHT, h - TOP);
            self.canvas(ui, p, &mut e, area, free);
            self.ed_top(ui, p, &mut e, w, free);
            Self::ed_tools(ui, p, &mut e, h, free);
            self.ed_props(ui, p, &mut e, w, h);
        });
        self.editor = Some(e);
    }

    fn ed_keys(&mut self, ui: &mut Ui, e: &mut Editor) {
        if e.typing.is_some() {
            if ui.key(0x1B, 0) {
                e.commit_text();
            }
            return;
        }
        if ui.key(0x5A, 2) {
            e.step(true);
        }
        if ui.key(0x59, 2) || ui.key(0x5A, 6) {
            e.step(false);
        }
        if ui.key(0x53, 2) && e.dirty() {
            self.save_menu();
        }
        if ui.key(0x1B, 0) {
            if e.sel.take().is_none() {
                if e.tool == Tool::Crop {
                    e.set_tool(Tool::Select);
                } else {
                    self.leave_editor(ui, e);
                }
            }
        }
        if ui.key(0x2E, 0) || ui.key(0x08, 0) {
            if let Some(i) = e.sel.take() {
                e.snap();
                e.st.ops.remove(i);
            }
        }
        if ui.key(0x0D, 0) && e.tool == Tool::Crop && ui.focus == 0 {
            e.apply_crop();
        }
        if let Some(t) = TOOLS.iter().find(|t| ui.key(t.3, 0)) {
            e.set_tool(t.0);
        }
    }

    fn save_menu(&mut self) {
        let w = self.dips().0;
        self.open_menu((w - 146.0 - 236.0, 50.0), Of::SaveImage);
    }

    fn ed_top(&mut self, ui: &mut Ui, p: &mut P, e: &mut Editor, w: f32, free: bool) {
        p.fill(r(0.0, 0.0, w, TOP), 0.0, side());
        p.fill(r(0.0, TOP - 1.0, w, 1.0), 0.0, hair());
        if ui.icon_button(p, id("ed-x"), r(12.0, 10.0, 38.0, 38.0), Ic::Prev, fg(), true) && !e.saving {
            e.commit_text();
            self.leave_editor(ui, e);
        }
        let name = e.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let nw = (w - 640.0).max(120.0);
        p.text(&name, r(64.0, 9.0, nw, 22.0), 14.0, 600, Al::L, fg());
        let c = e.st.crop;
        p.text(&format!("{} × {} px", c.2 - c.0, c.3 - c.1), r(64.0, 29.0, nw, 18.0), 12.0, 400, Al::L, soft());

        let x = w - 146.0 - 146.0;
        let label = if e.saving { "En cours" } else { "Enregistrer" };
        let on = e.dirty() && !e.saving;
        p.with(if on { 1.0 } else { 0.45 }, |p| {
            if ui.button(p, id("ed-save"), r(x, 10.0, 140.0, 38.0), None, label, Btn::Main) && on {
                e.commit_text();
                self.save_menu();
            }
        });
        for (i, (ic, n)) in [(Ic::Undo, e.undo.len()), (Ic::Redo, e.redo.len())].into_iter().enumerate() {
            let b = r(x - 96.0 + i as f32 * 42.0, 10.0, 38.0, 38.0);
            p.with(if n > 0 { 1.0 } else { 0.35 }, |p| {
                if ui.icon_button(p, sub(id("ed-h"), i as u64), b, ic, fg(), false) && free {
                    e.step(i == 0);
                    ui.moving = true;
                }
            });
        }
    }

    fn ed_tools(ui: &mut Ui, p: &mut P, e: &mut Editor, h: f32, free: bool) {
        p.fill(r(0.0, TOP, LEFT, h - TOP), 0.0, side());
        p.fill(r(LEFT - 1.0, TOP, 1.0, h - TOP), 0.0, hair());
        let at = |i: usize| r(10.0, TOP + 12.0 + i as f32 * 42.0, LEFT - 20.0, 38.0);
        let y = ui.anim(id("ed-nav"), at(e.tool as usize).y, 170.0);
        let b = r(10.0, y, LEFT - 20.0, 38.0);
        p.fill(b, 10.0, card_hi());
        p.fill_brand(r(b.x, y + 9.0, 3.0, 20.0), 1.5);
        for (i, (t, ic, name, _, k)) in TOOLS.into_iter().enumerate() {
            let b = at(i);
            let me = sub(id("ed-t"), i as u64);
            let q = ui.zone(b, me, true);
            let hv = ui.anim(sub(me, 1), q.hover as u8 as f32, 120.0);
            let on = ui.anim(sub(me, 2), (e.tool == t) as u8 as f32, 150.0);
            p.fill(b, 10.0, veil(0.05 * hv * (1.0 - on)));
            let c = blend(soft(), fg(), hv.max(on));
            p.icon(ic, (b.x + 22.0, b.mid().1), 19.0, c);
            p.text(name, r(b.x + 42.0, b.y, 74.0, b.h - 1.0), 13.5, 600, Al::L, c);
            p.text(k, r(b.right() - 28.0, b.y, 18.0, b.h - 1.0), 11.0, 400, Al::Rt, fade(soft(), 0.8));
            if ui.focused(me) {
                p.stroke(b.grow(1.0), 11.0, 2.0, accent());
            }
            if q.clicked && free {
                e.set_tool(t);
            }
        }
    }

    fn ed_props(&mut self, ui: &mut Ui, p: &mut P, e: &mut Editor, w: f32, h: f32) {
        let x0 = w - RIGHT;
        p.fill(r(x0, TOP, RIGHT, h - TOP), 0.0, side());
        p.fill(r(x0, TOP, 1.0, h - TOP), 0.0, hair());
        let (x, pw) = (x0 + 20.0, RIGHT - 40.0);
        let mut y = TOP + 18.0;
        let kind = e.kind();
        let head = |p: &mut P, y: f32, s: &str| p.text(s, r(x, y, pw, 20.0), 13.0, 600, Al::L, fg());

        if kind == Tool::Crop {
            head(p, y, "Recadrer");
            y += 28.0;
            y += p.para("Tire les bords ou les coins, puis applique. Tu peux recadrer de nouveau plus tard sans rien perdre.", x, y, pw, 13.0, soft()) + 16.0;
            if let Some(c) = e.crop_edit {
                p.text(&format!("{} × {} px", c.w.round(), c.h.round()), r(x, y, pw, 24.0), 16.0, 600, Al::L, fg());
                y += 36.0;
            }
            if ui.button(p, id("crop-ok"), r(x, y, pw, 40.0), Some(Ic::Check), "Appliquer", Btn::Main) {
                e.apply_crop();
                ui.moving = true;
            }
            if let (Some(b), true) = (&e.base, ui.button(p, id("crop-all"), r(x, y + 50.0, pw, 38.0), None, "Image entière", Btn::Plain)) {
                e.crop_edit = Some(r(0.0, 0.0, b.w as f32, b.h as f32));
                ui.moving = true;
            }
            return;
        }
        if kind == Tool::Select {
            head(p, y, "Sélection");
            p.para("Clique sur un élément pour le déplacer, le redimensionner ou changer son style. Suppr l'enlève.", x, y + 28.0, pw, 13.0, soft());
            p.para("Molette pour zoomer. Espace et glisser pour se déplacer.", x, h - 70.0, pw, 12.5, soft());
            return;
        }

        let st = e.style();
        let (uses_w, uses_s) = (
            matches!(kind, Tool::Pen | Tool::Arrow | Tool::Rect | Tool::Ellipse),
            matches!(kind, Tool::Text | Tool::Number),
        );
        if kind == Tool::Blur {
            head(p, y, "Flou");
            y += 28.0;
            y += p.para("Encadre un pseudo, un mail ou un mot de passe. Plus l'intensité est haute, moins on peut deviner le texte.", x, y, pw, 13.0, soft()) + 18.0;
        } else {
            head(p, y, "Couleur");
            y += 28.0;
            for i in 0..12usize {
                let m = (x + 15.0 + (i % 6) as f32 * 31.6, y + 14.0 + (i / 6) as f32 * 34.0);
                let me = sub(id("ed-c"), i as u64);
                let q = ui.zone(r(m.0 - 15.0, m.1 - 15.0, 30.0, 30.0), me, true);
                let custom = i == COLORS.len();
                let known = COLORS.contains(&st.color);
                let v = if custom { st.color } else { COLORS[i] };
                let sel = if custom { !known } else { st.color == v };
                let hv = ui.anim(sub(me, 1), q.hover as u8 as f32, 110.0);
                let on = ui.anim(sub(me, 2), sel as u8 as f32, 140.0);
                if custom && known {
                    p.circle(m, 10.5 + hv, Some(1.5), soft());
                    p.icon(Ic::Plus, m, 13.0, blend(soft(), fg(), hv));
                } else {
                    p.circle(m, 10.5 + hv - 1.5 * on, None, rgb(v));
                    p.circle(m, 10.5 + hv - 1.5 * on, Some(1.0), veil(0.22));
                }
                p.with(on, |p| p.circle(m, 13.0, Some(2.0), fg()));
                if ui.focused(me) {
                    p.circle(m, 15.0, Some(2.0), accent());
                }
                if q.clicked {
                    if custom {
                        self.cmds.push(Cmd::PickColor);
                    } else {
                        e.set_style(0, Style { color: v, ..st });
                    }
                }
            }
            y += 84.0;
        }
        let mut slide = |ui: &mut Ui, p: &mut P, e: &mut Editor, k: u8, name: &str, unit: &str, v: u32, lo: u32, hi: u32| {
            p.text(name, r(x, y, pw, 20.0), 13.0, 600, Al::L, fg());
            p.text(&format!("{v} {unit}"), r(x, y, pw, 20.0), 13.0, 400, Al::Rt, soft());
            if let Some(n) = ui.slider(p, sub(id("ed-s"), k as u64), r(x, y + 24.0, pw, 20.0), v.clamp(lo, hi), lo, hi) {
                let mut s = e.style();
                match k {
                    1 => s.width = n,
                    2 => s.size = n,
                    3 => s.opacity = n,
                    _ => s.blur = n,
                }
                e.set_style(k, s);
            }
            y += 60.0;
        };
        if uses_w {
            slide(ui, p, e, 1, "Épaisseur", "px", st.width, 1, 40);
        }
        if uses_s {
            slide(ui, p, e, 2, "Taille", "px", st.size, 8, 160);
        }
        if kind == Tool::Blur {
            slide(ui, p, e, 4, "Intensité", "px", st.blur, 8, 80);
        } else {
            slide(ui, p, e, 3, "Opacité", "%", st.opacity, 10, 100);
        }
        if ui.active == 0 && ui.keys.is_empty() {
            e.tag = None;
        }
        if kind == Tool::Text {
            head(p, y, "Police");
            y += 26.0;
            for i in e.fonts.clone() {
                let me = sub(id("ed-f"), i as u64);
                let b = r(x - 8.0, y, pw + 16.0, 30.0);
                y += 32.0;
                let q = ui.zone(b, me, true);
                let hv = ui.anim(sub(me, 1), q.hover as u8 as f32, 110.0);
                let on = ui.anim(sub(me, 2), (st.font == i) as u8 as f32, 140.0);
                p.fill(b, 8.0, veil(0.06 * hv + 0.07 * on));
                p.fill_brand(r(b.x, b.y + 7.0, 3.0 * on, 16.0), 1.5);
                let fh = p.f.free_measure(FONTS[i], 14.0, FONTS[i]).1;
                p.free_text(FONTS[i], b.x + 12.0, b.y + (30.0 - fh) / 2.0, 14.0, FONTS[i], blend(soft(), fg(), hv.max(on)));
                if q.clicked {
                    e.set_style(5, Style { font: i, ..st });
                }
            }
        }
        if e.sel.is_some() && e.typing.is_none() && ui.button(p, id("ed-del"), r(x, h - 58.0, pw, 38.0), Some(Ic::Trash), "Supprimer", Btn::Plain) {
            if let Some(i) = e.sel.take() {
                e.snap();
                e.st.ops.remove(i);
            }
        }
    }

    // ------------------------------------------------------------ zone de dessin

    fn canvas(&mut self, ui: &mut Ui, p: &mut P, e: &mut Editor, area: R, free: bool) {
        p.fill(area, 0.0, well());
        let me = id("canvas");
        let q = ui.zone(area, me, false);
        if e.failed {
            p.text("Cette image est illisible ou a été déplacée.", area, 15.0, 400, Al::M, warn());
            if free && ui.key(0x1B, 0) {
                self.leave_editor(ui, e);
            }
            return;
        }
        let Some(base) = e.base.clone() else { return };
        if e.bmp.is_none() {
            let m = p.max_bitmap();
            e.bmp = if base.w > m || base.h > m {
                let k = m as f32 / base.w.max(base.h) as f32;
                p.bitmap(&imaging::preview(&base, (base.w as f32 * k) as u32, (base.h as f32 * k) as u32)).ok()
            } else {
                p.bitmap(&base).ok()
            };
        }

        let k = 96.0 / self.dpi;
        let src = if e.tool == Tool::Crop {
            r(0.0, 0.0, base.w as f32, base.h as f32)
        } else {
            let c = e.st.crop;
            r(c.0 as f32, c.1 as f32, (c.2 - c.0) as f32, (c.3 - c.1) as f32)
        };
        let fit = ((area.w - 56.0) / src.w).min((area.h - 56.0) / src.h).min(k);
        let mid = area.mid();
        if free && ui.wheel != 0.0 && area.has(ui.mouse) {
            let old = e.zoom;
            e.zoom = (e.zoom * 1.25f32.powf(ui.wheel)).clamp(1.0, (12.0 * k / fit).max(1.0));
            let f = e.zoom / old;
            let m = (ui.mouse.0 - mid.0, ui.mouse.1 - mid.1);
            e.pan = (m.0 - (m.0 - e.pan.0) * f, m.1 - (m.1 - e.pan.1) * f);
        }
        let s = fit * e.zoom;
        let (dw, dh) = (src.w * s, src.h * s);
        let (mx, my) = (((dw - area.w) / 2.0 + 40.0).max(0.0), ((dh - area.h) / 2.0 + 40.0).max(0.0));
        e.pan = if e.zoom <= 1.0 { (0.0, 0.0) } else { (e.pan.0.clamp(-mx, mx), e.pan.1.clamp(-my, my)) };
        // Position arrondie au pixel de l'écran : l'image reste nette.
        let snap = |v: f32| (v / k).round() * k;
        let (ox, oy) = (snap(mid.0 - dw / 2.0 + e.pan.0), snap(mid.1 - dh / 2.0 + e.pan.1));
        let to = |m: Pt| ((m.0 - ox) / s + src.x, (m.1 - oy) / s + src.y);
        let scr = |m: Pt| ((m.0 - src.x) * s + ox, (m.1 - src.y) * s + oy);

        if free {
            self.ed_keys(ui, e);
            Self::ed_mouse(ui, p, e, q, &to, s, area);
        }
        if e.closing.is_some() {
            ui.moving = true;
        }

        let dest = r(ox, oy, dw, dh);
        p.clip(area, |p| {
            p.shadow(dest, 2.0, 18.0, 0.5);
            p.gray_text(true);
            p.clip(dest, |p| {
                p.space(s, ox - src.x * s, oy - src.y * s);
                if let Some(b) = &e.bmp {
                    p.image_plain(b, r(0.0, 0.0, base.w as f32, base.h as f32), 1.0, s > 1.99 * k);
                }
                let hide = e.typing.as_ref().and_then(|t| t.2);
                for (i, o) in e.st.ops.iter().enumerate() {
                    if Some(i) != hide {
                        o.draw(p);
                    }
                }
                if let Some(o) = &e.cur {
                    o.draw(p);
                }
                if let Some((o, t, _)) = &e.typing {
                    let o = Op { text: t.text.clone(), ..o.clone() };
                    o.draw(p);
                }
                p.space(1.0, 0.0, 0.0);
            });
            p.gray_text(false);

            if let Some((o, t, _)) = &e.typing {
                // Cadre discret et curseur de saisie
                let (size, font) = (o.st.size as f32, FONTS[o.st.font]);
                let head: String = t.text.chars().take(t.at).collect();
                let line = head.rsplit('\n').next().unwrap_or("");
                let lh = p.f.free_measure("A", size, font).1;
                let cx = p.f.free_measure(line, size, font).0;
                let cy = head.matches('\n').count() as f32 * lh;
                let m = p.f.free_measure(if t.text.is_empty() { "A" } else { &t.text }, size, font);
                let (a, c) = (scr(o.a), scr((o.a.0 + cx, o.a.1 + cy)));
                p.stroke(r(a.0, a.1, m.0 * s, m.1 * s).grow(6.0), 6.0, 1.0, fade(accent(), 0.7));
                p.fill(r(c.0, c.1 + lh * s * 0.1, 2.0, lh * s * 0.8), 1.0, accent());
            }
            if let Some(o) = e.sel.and_then(|i| e.st.ops.get(i)).filter(|_| e.typing.is_none()) {
                let b = o.bounds(p.f);
                let (a, z) = (scr((b.x, b.y)), scr((b.right(), b.bottom())));
                if o.kind != Tool::Arrow {
                    p.stroke(r(a.0, a.1, z.0 - a.0, z.1 - a.1).grow(4.0), 5.0, 1.5, accent());
                }
                for g in o.grips() {
                    p.circle(scr(g), 6.0, None, white());
                    p.circle(scr(g), 6.0, Some(2.0), accent());
                }
            }
            if let Some(c) = e.crop_edit {
                let (a, z) = (scr((c.x, c.y)), scr((c.right(), c.bottom())));
                let b = r(a.0, a.1, z.0 - a.0, z.1 - a.1);
                let dark = rgba(0x050914, 0.62);
                p.fill(r(dest.x, dest.y, dest.w, b.y - dest.y), 0.0, dark);
                p.fill(r(dest.x, b.bottom(), dest.w, dest.bottom() - b.bottom()), 0.0, dark);
                p.fill(r(dest.x, b.y, b.x - dest.x, b.h), 0.0, dark);
                p.fill(r(b.right(), b.y, dest.right() - b.right(), b.h), 0.0, dark);
                for i in 1..3 {
                    let f = i as f32 / 3.0;
                    p.fill(r(b.x + b.w * f, b.y, 1.0, b.h), 0.0, rgba(0xFFFFFF, 0.22));
                    p.fill(r(b.x, b.y + b.h * f, b.w, 1.0), 0.0, rgba(0xFFFFFF, 0.22));
                }
                p.stroke_brand(b.grow(1.5), 0.0, 1.5);
                p.brackets(b.grow(2.0), 22.0f32.min(b.w / 3.0).min(b.h / 3.0), 4.5);
            }
        });
        if e.zoom > 1.0 {
            let b = r(area.x + 14.0, area.bottom() - 42.0, 66.0, 28.0);
            p.fill(b, 8.0, pill());
            p.text(&format!("{} %", (s / k * 100.0).round()), b, 12.5, 600, Al::M, fg());
        }
    }

    fn crop_grip(c: R, m: Pt, tol: f32) -> Option<usize> {
        let near = |a: f32, b: f32| (a - b).abs() <= tol;
        let (inx, iny) = (m.0 > c.x - tol && m.0 < c.right() + tol, m.1 > c.y - tol && m.1 < c.bottom() + tol);
        if !inx || !iny {
            return None;
        }
        // Bits : 1 gauche, 2 droite, 4 haut, 8 bas. 16 : tout le cadre.
        let mut g = 0;
        if near(m.0, c.x) {
            g |= 1
        } else if near(m.0, c.right()) {
            g |= 2
        }
        if near(m.1, c.y) {
            g |= 4
        } else if near(m.1, c.bottom()) {
            g |= 8
        }
        Some(if g == 0 { 16 } else { g })
    }

    fn ed_mouse(ui: &mut Ui, p: &P, e: &mut Editor, q: Resp, to: &dyn Fn(Pt) -> Pt, s: f32, area: R) {
        let m = to(ui.mouse);
        let tol = 7.0 / s;
        let shift = crate::sys::key_down(0x10);
        let space = crate::sys::key_down(0x20) && e.typing.is_none();
        let grab = ui.mid && area.has(ui.mouse) || q.down && space;
        // Forme en construction : carré, cercle parfait ou angle de 45 degrés avec Maj.
        let keep = |kind: Tool, a: Pt, b: Pt| {
            if !shift {
                return b;
            }
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            if kind == Tool::Arrow {
                let step = std::f32::consts::FRAC_PI_4;
                let (len, ang) = ((dx * dx + dy * dy).sqrt(), (dy.atan2(dx) / step).round() * step);
                (a.0 + len * ang.cos(), a.1 + len * ang.sin())
            } else {
                let d = dx.abs().max(dy.abs());
                (a.0 + d.copysign(dx), a.1 + d.copysign(dy))
            }
        };

        // Curseur de la souris
        if q.hover {
            let on_sel = e.sel.and_then(|i| e.st.ops.get(i)).is_some_and(|o| {
                o.grips().iter().any(|g| (g.0 - m.0).hypot(g.1 - m.1) < tol * 1.4) || o.hit(p.f, m, tol)
            });
            ui.cursor = match e.tool {
                _ if space || ui.mid => Cur::Move,
                Tool::Crop => match e.crop_edit.and_then(|c| Self::crop_grip(c, m, tol * 1.5)) {
                    Some(_) => Cur::Move,
                    None => Cur::Arrow,
                },
                Tool::Select if on_sel || e.at(p.f, m, tol).is_some() => Cur::Move,
                Tool::Select => Cur::Arrow,
                Tool::Text => Cur::Text,
                _ => Cur::Cross,
            };
        }

        // Saisie de texte
        if let Some(mut t) = e.typing.take() {
            t.1.feed(ui, HWND::default());
            e.typing = Some(t);
        }

        if grab && e.drag.is_none() {
            e.drag = Some(Drag::Pan(ui.mouse, e.pan));
        } else if q.down && e.drag.is_none() {
            let was_typing = e.typing.is_some();
            e.commit_text();
            e.drag = Some(Drag::Hold);
            if e.tool == Tool::Crop {
                if let Some(c) = e.crop_edit {
                    if let Some(g) = Self::crop_grip(c, m, tol * 1.5) {
                        e.drag = Some(Drag::Crop(g, m, c));
                    }
                }
            } else {
                // Un objet déjà choisi reste manipulable, quel que soit l'outil.
                let grip = e.sel.and_then(|i| e.st.ops.get(i)).and_then(|o| {
                    o.grips().iter().position(|g| (g.0 - m.0).hypot(g.1 - m.1) < tol * 1.6).map(|g| (g, o.clone()))
                });
                let hit = if e.tool == Tool::Select || e.tool == Tool::Text {
                    e.at(p.f, m, tol).filter(|&i| e.tool == Tool::Select || e.st.ops[i].kind == Tool::Text)
                } else {
                    e.sel.filter(|&i| e.st.ops.get(i).is_some_and(|o| o.hit(p.f, m, tol)))
                };
                if let Some((g, o)) = grip {
                    e.drag = Some(Drag::Grip(g, o, false));
                } else if let Some(i) = hit {
                    e.sel = Some(i);
                    e.drag = Some(Drag::Move(m, e.st.ops[i].clone(), false));
                } else {
                    e.sel = None;
                    let st = e.styles[e.tool as usize];
                    match e.tool {
                        Tool::Select => {}
                        Tool::Text => {
                            // Le clic qui termine un texte n'en commence pas un autre.
                            if !was_typing {
                                let lh = p.f.free_measure("A", st.size as f32, FONTS[st.font]).1;
                                let o = Op::new(Tool::Text, (m.0.round(), (m.1 - lh / 2.0).round()), st);
                                e.typing = Some((o, Input { multi: true, ..Default::default() }, None));
                                ui.focus = 0;
                            }
                        }
                        Tool::Number => {
                            let mut o = Op::new(Tool::Number, m, st);
                            o.n = e.next_number();
                            e.add(o);
                            // Prêt à être ajusté tant que le bouton est enfoncé.
                            let i = e.st.ops.len() - 1;
                            e.drag = Some(Drag::Move(m, e.st.ops[i].clone(), true));
                            e.sel = Some(i);
                        }
                        t => {
                            let mut o = Op::new(t, m, st);
                            if t == Tool::Pen {
                                o.pts.push(m);
                            }
                            e.cur = Some(o);
                            e.drag = Some(Drag::New);
                        }
                    }
                }
            }
            ui.moving = true;
        }

        // Double-clic sur un texte : on le reprend
        if q.double {
            if let Some(i) = e.at(p.f, m, tol).filter(|&i| e.st.ops[i].kind == Tool::Text) {
                let o = (*e.st.ops[i]).clone();
                let t = Input { multi: true, ..Input::of(&o.text) };
                e.typing = Some((o, t, Some(i)));
                e.sel = None;
                e.drag = None;
                return;
            }
        }

        let up = !q.down && !grab;
        match e.drag.take() {
            Some(Drag::Hold) if !up => e.drag = Some(Drag::Hold),
            Some(Drag::Pan(from, pan)) if !up => {
                e.pan = (pan.0 + ui.mouse.0 - from.0, pan.1 + ui.mouse.1 - from.1);
                e.drag = Some(Drag::Pan(from, pan));
            }
            Some(Drag::New) => {
                if let Some(mut o) = e.cur.take() {
                    if o.kind == Tool::Pen {
                        for t in ui.trail.iter().map(|t| to(*t)).chain([m]) {
                            let l = *o.pts.last().unwrap();
                            if (t.0 - l.0).hypot(t.1 - l.1) * s > 1.2 {
                                o.pts.push(t);
                            }
                        }
                    } else {
                        o.b = keep(o.kind, o.a, m);
                        if o.kind == Tool::Blur {
                            e.fill_grid(&mut o);
                        }
                    }
                    if up {
                        let d = (o.b.0 - o.a.0).hypot(o.b.1 - o.a.1) * s;
                        let z = o.rect();
                        let flat = o.kind != Tool::Arrow && (z.w < 1.0 || z.h < 1.0);
                        if o.kind == Tool::Pen || d > 4.0 && !flat {
                            let pen = o.kind == Tool::Pen;
                            e.add(o);
                            // Ajustable tout de suite, sauf un tracé libre que l'on enchaîne souvent.
                            e.sel = if pen { None } else { Some(e.st.ops.len() - 1) };
                        }
                    } else {
                        e.cur = Some(o);
                        e.drag = Some(Drag::New);
                    }
                }
            }
            Some(Drag::Move(from, o, mut moved)) => {
                let (dx, dy) = ((m.0 - from.0).round(), (m.1 - from.1).round());
                if let Some(i) = e.sel.filter(|i| *i < e.st.ops.len()) {
                    if !moved && (dx * s).hypot(dy * s) > 3.0 {
                        e.snap();
                        moved = true;
                    }
                    if moved {
                        let mut n = (*o).clone();
                        n.shift(dx, dy);
                        if n.kind == Tool::Blur {
                            e.fill_grid(&mut n);
                        }
                        e.st.ops[i] = Arc::new(n);
                    }
                }
                if !up {
                    e.drag = Some(Drag::Move(from, o, moved));
                }
            }
            Some(Drag::Grip(g, o, mut moved)) => {
                if let Some(i) = e.sel.filter(|i| *i < e.st.ops.len()) {
                    let mut n = (*o).clone();
                    let fixed = if n.kind == Tool::Arrow { n.grips()[1 - g] } else { n.grips()[(g + 2) % 4] };
                    n.pull(g, keep(n.kind, fixed, m));
                    let z = n.rect();
                    if n.kind == Tool::Arrow || z.w >= 1.0 && z.h >= 1.0 {
                        if !moved {
                            e.snap();
                            moved = true;
                        }
                        if n.kind == Tool::Blur {
                            e.fill_grid(&mut n);
                        }
                        e.st.ops[i] = Arc::new(n);
                    }
                }
                if !up {
                    e.drag = Some(Drag::Grip(g, o, moved));
                }
            }
            Some(Drag::Crop(g, from, c)) => {
                let (bw, bh) = e.base.as_ref().map_or((1.0, 1.0), |b| (b.w as f32, b.h as f32));
                let (dx, dy) = (m.0 - from.0, m.1 - from.1);
                let (mut x0, mut y0, mut x1, mut y1) = (c.x, c.y, c.right(), c.bottom());
                if g == 16 {
                    let (dx, dy) = (dx.clamp(-x0, bw - x1), dy.clamp(-y0, bh - y1));
                    (x0, x1, y0, y1) = (x0 + dx, x1 + dx, y0 + dy, y1 + dy);
                }
                if g & 1 != 0 {
                    x0 = (x0 + dx).clamp(0.0, x1 - 4.0);
                }
                if g & 2 != 0 {
                    x1 = (x1 + dx).clamp(x0 + 4.0, bw);
                }
                if g & 4 != 0 {
                    y0 = (y0 + dy).clamp(0.0, y1 - 4.0);
                }
                if g & 8 != 0 {
                    y1 = (y1 + dy).clamp(y0 + 4.0, bh);
                }
                let (x0, y0) = (x0.round(), y0.round());
                e.crop_edit = Some(r(x0, y0, x1.round() - x0, y1.round() - y0));
                if !up {
                    e.drag = Some(Drag::Crop(g, from, c));
                }
            }
            _ => {}
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn noise(w: u32, h: u32) -> Pixels {
        let mut s = 7u32;
        let px = (0..w * h)
            .flat_map(|_| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                [(s >> 24) as u8, (s >> 16) as u8, (s >> 8) as u8, 255]
            })
            .collect();
        Pixels { w, h, px }
    }

    #[test]
    fn blur_destroys_detail() {
        let b = noise(100, 60);
        let g = make_grid(&b, r(10.0, 10.0, 50.0, 30.0), 10).unwrap();
        assert_eq!((g.w, g.h), (5, 3));
        // Sur du bruit, il ne reste qu'un gris moyen.
        assert!(g.px.chunks_exact(4).all(|c| (60..200).contains(&c[0]) && c[3] == 255));
        assert!(make_grid(&b, r(200.0, 0.0, 10.0, 10.0), 10).is_none());
        assert!(make_grid(&b, r(-20.0, -20.0, 400.0, 400.0), 10).is_some());
    }

    #[test]
    fn undo_redo() {
        let mut e = Editor::new("a.png".into());
        e.set_base(Some(noise(50, 40)));
        assert!(!e.dirty());
        let mut o = Op::new(Tool::Rect, (1.0, 1.0), e.styles[5]);
        o.b = (20.0, 20.0);
        e.add(o);
        e.tool = Tool::Crop;
        e.crop_edit = Some(r(5.0, 5.0, 20.0, 10.0));
        e.apply_crop();
        assert_eq!(e.st.crop, (5, 5, 25, 15));
        e.step(true);
        assert_eq!((e.st.crop, e.st.ops.len()), ((0, 0, 50, 40), 1));
        e.step(true);
        assert!(e.st.ops.is_empty() && !e.dirty());
        e.step(false);
        e.step(false);
        assert_eq!((e.st.crop, e.st.ops.len()), ((5, 5, 25, 15), 1));
    }

    #[test]
    fn crop_only_keeps_exact_pixels() {
        let b = Arc::new(noise(64, 48));
        let out = Job { base: b.clone(), ops: vec![], crop: (7, 3, 60, 40) }.render().unwrap();
        assert_eq!((out.w, out.h), (53, 37));
        for y in 0..37usize {
            for x in 0..53usize {
                assert_eq!(out.px[(y * 53 + x) * 4..][..4], b.px[((y + 3) * 64 + x + 7) * 4..][..4]);
            }
        }
    }

    #[test]
    fn big_image_with_marks() {
        unsafe {
            use windows::Win32::System::Com::*;
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let b = Arc::new(noise(9000, 2600));
        let st = Style::of(Tool::Arrow, 3.0);
        let mut a = Op::new(Tool::Arrow, (300.0, 300.0), st);
        a.b = (8000.0, 1500.0);
        let mut f = Op::new(Tool::Blur, (100.0, 1800.0), st);
        f.b = (900.0, 2300.0);
        f.grid = make_grid(&b, f.rect(), 30).map(Arc::new);
        let t = Instant::now();
        let out = Job { base: b.clone(), ops: vec![Arc::new(a), Arc::new(f)], crop: (0, 0, 9000, 2600) }.render().unwrap();
        println!("rendu {:?}", t.elapsed());
        let same = |x: usize, y: usize| out.px[(y * 9000 + x) * 4..][..4] == b.px[(y * 9000 + x) * 4..][..4];
        // Loin des annotations, chaque pixel est intact, y compris dans les carreaux redessinés.
        assert!((0..9000).step_by(7).all(|x| same(x, 2500) && same(x, 60)));
        assert!((0..9000).step_by(7).filter(|&x| (100..900).contains(&x)).all(|x| !same(x, 2000)));
        let t = Instant::now();
        let png = imaging::encode_png(&out).unwrap();
        println!("png {:?} {} Mo", t.elapsed(), png.len() >> 20);
    }
}
