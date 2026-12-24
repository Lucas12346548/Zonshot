//! Capture : l'écran est figé, assombri, puis découpé au pixel près.
//!
//! Tout est dessiné en mémoire et seules les zones modifiées sont recopiées à l'écran.
use crate::imaging::Pixels;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub struct Opts {
    pub dim: u32,
    pub loupe: bool,
    pub guides: bool,
    pub hint: &'static str,
}

pub const HINT: &str = "Clique et glisse pour capturer. Échap pour annuler.";

static BUSY: AtomicBool = AtomicBool::new(false);
pub fn busy() -> bool {
    BUSY.load(Ordering::Relaxed)
}

pub struct Dib {
    pub dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    px: *mut u32,
    w: i32,
    h: i32,
}

impl Dib {
    pub fn new(screen: HDC, w: i32, h: i32) -> Option<Dib> {
        unsafe {
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(screen), &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let dc = CreateCompatibleDC(Some(screen));
            let old = SelectObject(dc, bmp.into());
            Some(Dib { dc, bmp, old, px: bits as *mut u32, w, h })
        }
    }
    /// Toute l'image, de haut en bas.
    pub fn pixels(&self) -> &[u32] {
        unsafe { std::slice::from_raw_parts(self.px, self.w as usize * self.h as usize) }
    }

    /// Une partie de ligne. Les limites sont vérifiées : jamais d'accès hors de l'image.
    fn row(&self, y: i32, x0: i32, x1: i32) -> &[Cell<u32>] {
        assert!(y >= 0 && y < self.h && x0 >= 0 && x1 <= self.w && x0 <= x1);
        let i = y as usize * self.w as usize + x0 as usize;
        unsafe { std::slice::from_raw_parts(self.px.add(i) as *const Cell<u32>, (x1 - x0) as usize) }
    }
}

impl Dib {
    /// Rend la mémoire tout de suite. Sans effet la deuxième fois.
    fn free(&mut self) {
        if self.dc.is_invalid() {
            return;
        }
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
        self.dc = HDC::default();
        self.w = 0;
        self.h = 0;
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        self.free();
    }
}

type Rc = (i32, i32, i32, i32); // gauche, haut, droite, bas (exclus)

fn clip(a: Rc, b: Rc) -> Option<Rc> {
    let r = (a.0.max(b.0), a.1.max(b.1), a.2.min(b.2), a.3.min(b.3));
    (r.0 < r.2 && r.1 < r.3).then_some(r)
}

struct Ov {
    orig: Dib,
    back: Dib,
    org: (i32, i32),
    opts: Opts,
    cur: (i32, i32),
    anchor: Option<(i32, i32)>,
    drawn: Vec<Rc>,
    mon: Rc, // écran sous le curseur, en coordonnées de la fenêtre
    k: f32,  // échelle de cet écran
    font: HFONT,
    font_k: f32,
    result: Option<Rc>,
    done: bool,
}

/// Dégradé du thème, lu pour chaque point du cadre : de simples entiers, sans verrou.
static TINT: [AtomicU32; 3] = [AtomicU32::new(0x8B2CF5), AtomicU32::new(0x4287FF), AtomicU32::new(0x08C9E8)];

/// Prend les couleurs choisies dans Apparence.
pub fn tint(cfg: &crate::config::Config) {
    let p = crate::look::overlay(cfg.theme, cfg.accent, cfg.custom);
    for (t, c) in TINT.iter().zip(p.grad) {
        let v = |x: f32| (x * 255.0).round() as u32;
        t.store(v(c.r) << 16 | v(c.g) << 8 | v(c.b), Ordering::Relaxed);
    }
    crate::look::set_palette(p);
}

pub fn brand(t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0) * 2.0;
    let c = |i: usize| {
        let v = TINT[i].load(Ordering::Relaxed);
        [(v >> 16) as f32, (v >> 8 & 255) as f32, (v & 255) as f32]
    };
    let (a, b, f) = if t < 1.0 { (c(0), c(1), t) } else { (c(1), c(2), t - 1.0) };
    [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f]
}

fn mix(p: &Cell<u32>, c: [f32; 3], a: f32) {
    if a <= 0.0 {
        return;
    }
    let a = a.min(1.0);
    let d = p.get();
    let ch = |s: u32, v: f32| ((((d >> s) & 255) as f32) * (1.0 - a) + v * a + 0.5) as u32;
    p.set(ch(16, c[0]) << 16 | ch(8, c[1]) << 8 | ch(0, c[2]));
}

/// Distance signée à un rectangle arrondi.
fn sd_rr(x: f32, y: f32, r: (f32, f32, f32, f32), rad: f32) -> f32 {
    let (cx, cy) = ((r.0 + r.2) / 2.0, (r.1 + r.3) / 2.0);
    let qx = (x - cx).abs() - (r.2 - r.0) / 2.0 + rad;
    let qy = (y - cy).abs() - (r.3 - r.1) / 2.0 + rad;
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - rad
}

fn sd_seg(x: f32, y: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (px, py, bx, by) = (x - a.0, y - a.1, b.0 - a.0, b.1 - a.1);
    let h = ((px * bx + py * by) / (bx * bx + by * by).max(1e-3)).clamp(0.0, 1.0);
    ((px - bx * h).powi(2) + (py - by * h).powi(2)).sqrt()
}

impl Ov {
    fn full(&self) -> Rc {
        (0, 0, self.back.w, self.back.h)
    }

    fn px(&self, v: f32) -> i32 {
        (v * self.k).round() as i32
    }

    /// Sélection en pixels réels. Le pixel sous le curseur est inclus, sinon le bord de l'écran serait inaccessible.
    fn sel(&self) -> Option<Rc> {
        let a = self.anchor?;
        let c = self.cur;
        Some((a.0.min(c.0), a.1.min(c.1), a.0.max(c.0) + 1, a.1.max(c.1) + 1))
    }

    fn track_monitor(&mut self) {
        unsafe {
            let p = POINT { x: self.cur.0 + self.org.0, y: self.cur.1 + self.org.1 };
            let m = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(m, &mut mi).as_bool() {
                let r = mi.rcMonitor;
                self.mon = (r.left - self.org.0, r.top - self.org.1, r.right - self.org.0, r.bottom - self.org.1);
            }
            let (mut dx, mut dy) = (96, 96);
            let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            self.k = dx as f32 / 96.0;
        }
        if self.font_k != self.k {
            unsafe {
                if !self.font.is_invalid() {
                    let _ = DeleteObject(self.font.into());
                }
                self.font = CreateFontW(
                    -self.px(13.0), 0, 0, 0, 600, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Segoe UI"),
                );
            }
            self.font_k = self.k;
        }
    }

    fn text_size(&self, s: &str) -> (i32, i32) {
        unsafe {
            let old = SelectObject(self.back.dc, self.font.into());
            let v: Vec<u16> = s.encode_utf16().collect();
            let mut z = SIZE::default();
            let _ = GetTextExtentPoint32W(self.back.dc, &v, &mut z);
            SelectObject(self.back.dc, old);
            (z.cx, z.cy)
        }
    }

    /// Étiquettes à afficher : texte et position.
    fn labels(&self) -> Vec<(String, Rc)> {
        let m = self.mon;
        let mut v = Vec::new();
        if let Some(s) = self.sel() {
            let t = format!("{} × {} px", s.2 - s.0, s.3 - s.1);
            let (tw, th) = self.text_size(&t);
            let (w, h) = (tw + self.px(20.0), th + self.px(8.0));
            let gap = self.px(10.0);
            let x = s.0.clamp(m.0 + gap, (m.2 - w - gap).max(m.0 + gap));
            let y = if s.1 - h - gap >= m.1 {
                s.1 - h - gap
            } else if s.3 + gap + h <= m.3 {
                s.3 + gap
            } else {
                s.1 + gap
            };
            v.push((t, (x, y, x + w, y + h)));
        } else {
            let t = self.opts.hint.to_string();
            let (tw, th) = self.text_size(&t);
            let (w, h) = (tw + self.px(32.0), th + self.px(16.0));
            let x = (m.0 + m.2 - w) / 2;
            let y = m.1 + self.px(36.0);
            v.push((t, (x, y, x + w, y + h)));
        }
        v
    }

    fn loupe(&self) -> Option<Rc> {
        if !self.opts.loupe {
            return None;
        }
        let s = self.px(8.0) * 15;
        let g = self.px(22.0);
        let (mut x, mut y) = (self.cur.0 + g, self.cur.1 + g);
        if x + s + 4 > self.mon.2 {
            x = self.cur.0 - g - s;
        }
        if y + s + 4 > self.mon.3 {
            y = self.cur.1 - g - s;
        }
        Some((x, y, x + s, y + s))
    }

    /// Zones occupées par tout ce qui bouge, bordures comprises.
    fn areas(&self) -> Vec<Rc> {
        let grow = |r: Rc, n: i32| (r.0 - n, r.1 - n, r.2 + n, r.3 + n);
        let mut v = Vec::new();
        if let Some(s) = self.sel() {
            v.push(grow(s, self.px(6.0) + 2));
        }
        v.extend(self.labels().into_iter().map(|l| grow(l.1, 2)));
        v.extend(self.loupe().map(|r| grow(r, 3)));
        if self.opts.guides && self.anchor.is_none() {
            v.push((self.mon.0, self.cur.1, self.mon.2, self.cur.1 + 1));
            v.push((self.cur.0, self.mon.1, self.cur.0 + 1, self.mon.3));
        }
        v.into_iter().filter_map(|r| clip(r, self.full())).collect()
    }

    fn compose(&self, d: Rc) {
        let keep = 256 - self.opts.dim * 256 / 100;
        let shade = |c: u32| {
            let rb = (((c & 0xFF00FF) * keep) >> 8) & 0xFF00FF;
            let g = (((c & 0x00FF00) * keep) >> 8) & 0x00FF00;
            rb | g
        };
        let sel = self.sel();
        unsafe {
            let _ = GdiFlush();
        }
        for y in d.1..d.3 {
            let src = self.orig.row(y, d.0, d.2);
            let dst = self.back.row(y, d.0, d.2);
            let inside = sel.and_then(|s| clip(s, (d.0, y, d.2, y + 1)));
            match inside {
                Some(i) => {
                    let (a, b) = ((i.0 - d.0) as usize, (i.2 - d.0) as usize);
                    for x in (0..a).chain(b..dst.len()) {
                        dst[x].set(shade(src[x].get()));
                    }
                    dst[a..b].iter().zip(&src[a..b]).for_each(|(o, s)| o.set(s.get()));
                }
                None => dst.iter().zip(src).for_each(|(o, s)| o.set(shade(s.get()))),
            }
        }
        if self.opts.guides && self.anchor.is_none() {
            for g in [
                (self.mon.0, self.cur.1, self.mon.2, self.cur.1 + 1),
                (self.cur.0, self.mon.1, self.cur.0 + 1, self.mon.3),
            ] {
                self.paint(d, g, |x, y| {
                    let t = if g.3 - g.1 == 1 { (x - g.0 as f32) / (g.2 - g.0) as f32 } else { (y - g.1 as f32) / (g.3 - g.1) as f32 };
                    (brand(t), 0.75)
                });
            }
        }
        if let Some(s) = sel {
            self.frame(d, s);
        }
        if let Some(l) = self.loupe() {
            self.draw_loupe(d, l);
        }
        for (t, r) in self.labels() {
            self.label(d, &t, r);
        }
    }

    /// Applique une fonction couleur + opacité à chaque pixel de `r` visible dans `d`.
    fn paint(&self, d: Rc, r: Rc, f: impl Fn(f32, f32) -> ([f32; 3], f32)) {
        if let Some(c) = clip(clip(d, r).unwrap_or((0, 0, 0, 0)), self.full()) {
            for y in c.1..c.3 {
                for (i, p) in self.back.row(y, c.0, c.2).iter().enumerate() {
                    let (col, a) = f((c.0 + i as i32) as f32 + 0.5, y as f32 + 0.5);
                    mix(p, col, a);
                }
            }
        }
    }

    /// Cadre violet et cyan, avec les coins du logo. Dessiné à l'extérieur : il ne cache aucun pixel sélectionné.
    fn frame(&self, d: Rc, s: Rc) {
        let (w, h) = ((s.2 - s.0) as f32, (s.3 - s.1) as f32);
        let grad = move |x: f32, y: f32| brand(((x - s.0 as f32) / w + (y - s.1 as f32) / h) / 2.0);
        let t = self.px(1.5).max(1);
        for r in [
            (s.0 - t, s.1 - t, s.2 + t, s.1),
            (s.0 - t, s.3, s.2 + t, s.3 + t),
            (s.0 - t, s.1, s.0, s.3),
            (s.2, s.1, s.2 + t, s.3),
        ] {
            self.paint(d, r, |x, y| (grad(x, y), 1.0));
        }
        let th = 4.0 * self.k;
        let o = th / 2.0;
        let len = (22.0 * self.k).min(w / 3.0).min(h / 3.0);
        if len < 5.0 * self.k {
            return;
        }
        let (l, u, r, b) = (s.0 as f32 - o, s.1 as f32 - o, s.2 as f32 + o, s.3 as f32 + o);
        for (cx, cy, sx, sy) in [(l, u, 1.0, 1.0), (r, u, -1.0, 1.0), (l, b, 1.0, -1.0), (r, b, -1.0, -1.0)] {
            let (hx, vy) = (cx + sx * (len + o), cy + sy * (len + o));
            let m = th as i32 + 1;
            let bx = (
                cx.min(hx) as i32 - m,
                cy.min(vy) as i32 - m,
                cx.max(hx) as i32 + m,
                cy.max(vy) as i32 + m,
            );
            self.paint(d, bx, |x, y| {
                // Jamais par-dessus l'image sélectionnée.
                if x > s.0 as f32 && x < s.2 as f32 && y > s.1 as f32 && y < s.3 as f32 {
                    return ([0.0; 3], 0.0);
                }
                let dist = sd_seg(x, y, (cx, cy), (hx, cy)).min(sd_seg(x, y, (cx, cy), (cx, vy)));
                (grad(x, y), (th / 2.0 + 0.5 - dist).clamp(0.0, 1.0))
            });
        }
    }

    fn draw_loupe(&self, d: Rc, l: Rc) {
        let z = self.px(8.0);
        let rad = 12.0 * self.k;
        let rf = (l.0 as f32, l.1 as f32, l.2 as f32, l.3 as f32);
        let grow = (l.0 - 3, l.1 - 3, l.2 + 3, l.3 + 3);
        self.paint(d, grow, |x, y| {
            let sd = sd_rr(x, y, rf, rad);
            let bw = 2.0 * self.k.max(1.0);
            if sd > -bw {
                let t = ((x - rf.0) + (y - rf.1)) / (2.0 * (rf.2 - rf.0));
                return (brand(t), (0.5 - sd).clamp(0.0, 1.0));
            }
            let (gx, gy) = ((x as i32 - l.0) / z - 7, (y as i32 - l.1) / z - 7);
            let (sx, sy) = (self.cur.0 + gx, self.cur.1 + gy);
            let mut c = if sx < 0 || sy < 0 || sx >= self.orig.w || sy >= self.orig.h {
                [15.0, 23.0, 42.0]
            } else {
                let v = self.orig.row(sy, sx, sx + 1)[0].get();
                [(v >> 16 & 255) as f32, (v >> 8 & 255) as f32, (v & 255) as f32]
            };
            let (fx, fy) = ((x as i32 - l.0) % z, (y as i32 - l.1) % z);
            if gx == 0 && gy == 0 && (fx == 0 || fy == 0 || fx == z - 1 || fy == z - 1) {
                c = [255.0; 3];
            } else if (gx == 0) != (gy == 0) {
                (0..3).for_each(|i| c[i] = c[i] * 0.72 + brand(1.0)[i] * 0.28);
            }
            (c, 1.0)
        });
    }

    fn label(&self, d: Rc, t: &str, r: Rc) {
        let rf = (r.0 as f32, r.1 as f32, r.2 as f32, r.3 as f32);
        let rad = (8.0 * self.k).min((r.3 - r.1) as f32 / 2.0);
        self.paint(d, (r.0 - 1, r.1 - 1, r.2 + 1, r.3 + 1), |x, y| {
            ([15.0, 23.0, 42.0], (0.5 - sd_rr(x, y, rf, rad)).clamp(0.0, 1.0) * 0.94)
        });
        unsafe {
            let dc = self.back.dc;
            let saved = SaveDC(dc);
            IntersectClipRect(dc, d.0, d.1, d.2, d.3);
            SelectObject(dc, self.font.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0x00FCFAF8));
            let mut rc = RECT { left: r.0, top: r.1, right: r.2, bottom: r.3 };
            let mut v: Vec<u16> = t.encode_utf16().collect();
            let _ = DrawTextW(dc, &mut v, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
            let _ = RestoreDC(dc, saved);
            let _ = GdiFlush();
        }
    }

    fn redraw(&mut self, dc: HDC, all: bool) {
        self.track_monitor();
        let now = self.areas();
        let mut dirty = if all { vec![self.full()] } else { self.drawn.clone() };
        if !all {
            // Les grandes zones se recouvrent presque toujours : une seule passe suffit.
            for r in &now {
                match dirty.iter_mut().find(|o| clip(**o, *r).is_some()) {
                    Some(o) => *o = (o.0.min(r.0), o.1.min(r.1), o.2.max(r.2), o.3.max(r.3)),
                    None => dirty.push(*r),
                }
            }
        }
        for r in dirty {
            self.compose(r);
            unsafe {
                let _ = BitBlt(dc, r.0, r.1, r.2 - r.0, r.3 - r.1, Some(self.back.dc), r.0, r.1, SRCCOPY);
            }
        }
        self.drawn = now;
    }
}

impl Drop for Ov {
    fn drop(&mut self) {
        unsafe {
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font.into());
            }
        }
    }
}

extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let p = GetWindowLongPtrW(h, GWLP_USERDATA) as *mut Ov;
        if p.is_null() {
            return DefWindowProcW(h, m, wp, lp);
        }
        let xy = || ((lp.0 & 0xFFFF) as i16 as i32, (lp.0 >> 16 & 0xFFFF) as i16 as i32);
        // Accès court, jamais conservé pendant un appel Windows qui peut renvoyer un message.
        match m {
            WM_ERASEBKGND => return LRESULT(1),
            WM_DPICHANGED => return LRESULT(0),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let r = ps.rcPaint;
                let o = &mut *p;
                if r.right - r.left > 1 || o.drawn.is_empty() {
                    o.redraw(dc, true);
                }
                let _ = EndPaint(h, &ps);
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let c = xy();
                let o = &mut *p;
                let c = (c.0.clamp(0, o.back.w - 1), c.1.clamp(0, o.back.h - 1));
                if c != o.cur {
                    o.cur = c;
                    // Un seul dessin même si plusieurs mouvements sont en attente.
                    let mut next = MSG::default();
                    if !PeekMessageW(&mut next, Some(h), WM_MOUSEMOVE, WM_MOUSEMOVE, PM_NOREMOVE).as_bool() {
                        let dc = GetDC(Some(h));
                        o.redraw(dc, false);
                        ReleaseDC(Some(h), dc);
                    }
                }
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                SetCapture(h);
                let o = &mut *p;
                let c = xy();
                o.cur = (c.0.clamp(0, o.back.w - 1), c.1.clamp(0, o.back.h - 1));
                o.anchor = Some(o.cur);
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let o = &mut *p;
                if o.anchor.is_some() {
                    let c = xy();
                    o.cur = (c.0.clamp(0, o.back.w - 1), c.1.clamp(0, o.back.h - 1));
                    let s = o.sel().unwrap();
                    if s.2 - s.0 > 3 && s.3 - s.1 > 3 {
                        o.result = Some(s);
                        o.done = true;
                    } else {
                        // Simple clic : on laisse recommencer.
                        o.anchor = None;
                        let dc = GetDC(Some(h));
                        o.redraw(dc, true);
                        ReleaseDC(Some(h), dc);
                    }
                }
                let _ = ReleaseCapture();
                return LRESULT(0);
            }
            WM_RBUTTONDOWN | WM_CLOSE | WM_DISPLAYCHANGE => (*p).done = true,
            WM_HOTKEY if wp.0 == 7 => (*p).done = true,
            WM_KEYDOWN if wp.0 == VK_ESCAPE.0 as usize => (*p).done = true,
            _ => return DefWindowProcW(h, m, wp, lp),
        }
        LRESULT(0)
    }
}

/// Affiche la sélection et renvoie les pixels d'origine, ou `None` si l'utilisateur annule.
pub fn run(opts: Opts) -> Result<Option<Pixels>, ()> {
    if BUSY.swap(true, Ordering::Relaxed) {
        return Ok(None);
    }
    let r = unsafe { run_inner(opts) };
    BUSY.store(false, Ordering::Relaxed);
    Ok(r?.map(|(ov, s)| {
        let (sw, sh) = ((s.2 - s.0) as usize, (s.3 - s.1) as usize);
        let mut px = Vec::with_capacity(sw * sh * 4);
        for y in s.1..s.3 {
            px.extend(ov.orig.row(y, s.0, s.2).iter().flat_map(|c| (c.get() | 0xFF00_0000).to_le_bytes()));
        }
        Pixels { w: sw as u32, h: sh as u32, px }
    }))
}

/// Tout l'écran sous la souris, sans rien afficher.
pub fn screen() -> Result<Pixels, ()> {
    unsafe {
        let _ = DwmFlush();
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
            return Err(());
        }
        let m = mi.rcMonitor;
        let (w, h) = (m.right - m.left, m.bottom - m.top);
        let dc = GetDC(None);
        let d = Dib::new(dc, w, h);
        let ok = d.as_ref().is_some_and(|d| BitBlt(d.dc, 0, 0, w, h, Some(dc), m.left, m.top, SRCCOPY | CAPTUREBLT).is_ok());
        ReleaseDC(None, dc);
        let d = d.filter(|_| ok).ok_or(())?;
        let _ = GdiFlush();
        let mut px = Vec::with_capacity(w as usize * h as usize * 4);
        for y in 0..h {
            px.extend(d.row(y, 0, w).iter().flat_map(|c| (c.get() | 0xFF00_0000).to_le_bytes()));
        }
        Ok(Pixels { w: w as u32, h: h as u32, px })
    }
}

/// Seulement la zone, en coordonnées de l'écran.
pub fn pick(opts: Opts) -> Result<Option<Rc>, ()> {
    Ok(unsafe { run_inner(opts) }?.map(|(ov, s)| (s.0 + ov.org.0, s.1 + ov.org.1, s.2 + ov.org.0, s.3 + ov.org.1)))
}

unsafe fn run_inner(opts: Opts) -> Result<Option<(Box<Ov>, Rc)>, ()> {
    let _ = DwmFlush();
    let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
    let (w, h) = (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
    if w <= 0 || h <= 0 {
        return Err(());
    }
    let screen = GetDC(None);
    let (orig, back) = (Dib::new(screen, w, h), Dib::new(screen, w, h));
    let (Some(orig), Some(back)) = (orig, back) else {
        ReleaseDC(None, screen);
        return Err(());
    };
    let grabbed = BitBlt(orig.dc, 0, 0, w, h, Some(screen), x, y, SRCCOPY | CAPTUREBLT);
    ReleaseDC(None, screen);
    grabbed.map_err(|_| ())?;

    let inst: HINSTANCE = GetModuleHandleW(None).map_err(|_| ())?.into();
    let class = w!("ZonshotSelect");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(proc),
        hInstance: inst,
        hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
        lpszClassName: class,
        ..Default::default()
    };
    RegisterClassW(&wc);
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let ov = Box::into_raw(Box::new(Ov {
        orig,
        back,
        org: (x, y),
        opts,
        cur: ((pt.x - x).clamp(0, w - 1), (pt.y - y).clamp(0, h - 1)),
        anchor: None,
        drawn: Vec::new(),
        mon: (0, 0, w, h),
        k: 1.0,
        font: HFONT::default(),
        font_k: 0.0,
        result: None,
        done: false,
    }));
    let made = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW, class, w!("Zonshot"), WS_POPUP, x, y, w, h, None, None, Some(inst), None,
    );
    let Ok(hwnd) = made else {
        drop(Box::from_raw(ov));
        return Err(());
    };
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, ov as isize);
    let previous = GetForegroundWindow();
    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW);
    let _ = SetForegroundWindow(hwnd);
    let _ = SetFocus(Some(hwnd));
    // Échap fonctionne même si une autre application garde le clavier.
    let esc = RegisterHotKey(Some(hwnd), 7, MOD_NOREPEAT, VK_ESCAPE.0 as u32).is_ok();
    let _ = UpdateWindow(hwnd);

    let mut msg = MSG::default();
    let mut quit = None;
    // `done` est changé par la fenêtre pendant DispatchMessageW : relu à chaque tour.
    while !std::ptr::read_volatile(&raw const (*ov).done) {
        let g = GetMessageW(&mut msg, None, 0, 0).0;
        if g <= 0 {
            quit = Some(msg.wParam.0 as i32);
            break;
        }
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    if esc {
        let _ = UnregisterHotKey(Some(hwnd), 7);
    }
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    let _ = DestroyWindow(hwnd);
    if !previous.is_invalid() && IsWindow(Some(previous)).as_bool() {
        let _ = SetForegroundWindow(previous);
    }
    if let Some(c) = quit {
        PostQuitMessage(c);
    }
    let mut ov = Box::from_raw(ov);
    ov.back.free();
    Ok(ov.result.map(|s| (ov, s)))
}
