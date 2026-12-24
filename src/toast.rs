//! Notifications animées, dans leur propre petite fenêtre en bas à droite de l'écran.
use crate::gfx::*;
use crate::imaging::Pixels;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;

const W: f32 = 372.0;
const H: f32 = 92.0;
const M: f32 = 20.0; // marge pour l'ombre
const MAXN: usize = 3;

#[derive(Clone, Debug)]
pub enum Act {
    Open(PathBuf),
    Edit(PathBuf),
    Restore(PathBuf),
    SavePending,
    CopyPending,
    Retry(PathBuf),
    Settings,
    Links,
    /// Crée le lien, avec l'avertissement la première fois.
    Link(PathBuf),
    /// Installe la version trouvée.
    Update,
    /// Lit une vidéo, ou montre son fichier.
    Play(PathBuf),
    Reveal(PathBuf),
    /// Réglages de la vidéo.
    VideoSettings,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Ok,
    Link,
    Warn,
    Error,
    Busy,
}

pub struct Toast {
    /// Une notification avec la même clé remplace la précédente.
    pub key: String,
    pub kind: Kind,
    pub title: String,
    pub body: String,
    pub thumb: Option<Pixels>,
    pub progress: Option<f32>,
    pub open: Option<Act>,
    pub buttons: Vec<(&'static str, Act)>,
    pub secs: f32,
}

impl Toast {
    pub fn new(key: &str, kind: Kind, title: &str, body: &str) -> Toast {
        Toast {
            key: key.into(),
            kind,
            title: title.into(),
            body: body.into(),
            thumb: None,
            progress: None,
            open: None,
            buttons: vec![],
            secs: 3.6,
        }
    }
}

struct Item {
    t: Toast,
    born: Instant,
    end: Option<Instant>,
    leaving: Option<Instant>,
    y: f32,
    hits: Vec<(R, Option<Act>)>, // `None` : ferme simplement
    shown: f32,
}

pub struct Toasts {
    pub hwnd: HWND,
    items: Vec<Item>,
    canvas: Option<Canvas>,
    last: Instant,
    held: bool,
    /// Suivent les choix faits dans Apparence.
    pub round: f32,
    pub still: bool,
    colors: Option<Palette>,
}

impl Toasts {
    pub fn new(hwnd: HWND) -> Toasts {
        Toasts { hwnd, items: Vec::new(), canvas: None, last: Instant::now(), held: false, round: 1.4, still: false, colors: None }
    }

    pub fn push(&mut self, t: Toast) {
        let now = Instant::now();
        let end = (t.progress.is_none()).then(|| now + Duration::from_secs_f32(t.secs));
        if let Some(i) = self.items.iter_mut().find(|i| i.t.key == t.key && i.leaving.is_none()) {
            i.shown = if t.progress.is_some() { i.shown } else { 0.0 };
            i.t = t;
            i.end = end;
        } else {
            while self.items.len() >= MAXN {
                self.items.remove(0);
            }
            self.items.push(Item { t, born: now, end, leaving: None, y: -1.0, hits: vec![], shown: 0.0 });
        }
        self.paint();
    }

    pub fn progress(&mut self, key: &str, v: f32) {
        if let Some(i) = self.items.iter_mut().find(|i| i.t.key == key) {
            i.t.progress = Some(v);
            self.paint();
        }
    }

    /// Masque tout de suite, pour ne pas apparaître dans la capture qui suit.
    pub fn hold(&mut self) {
        self.items.retain(|i| i.t.progress.is_some());
        self.held = true;
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    pub fn show_again(&mut self) {
        self.held = false;
        self.paint();
    }

    /// Notifications coupées dans les réglages : celles à l'écran partent aussi.
    pub fn clear(&mut self) {
        self.items.clear();
        self.paint();
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn click(&mut self, x: f32, y: f32) -> Option<Act> {
        for i in self.items.iter_mut().filter(|i| i.leaving.is_none()) {
            if let Some((_, a)) = i.hits.iter().find(|h| h.0.has((x, y))) {
                let a = a.clone();
                if i.t.progress.is_none() {
                    i.leaving = Some(Instant::now());
                }
                self.paint();
                return a;
            }
        }
        None
    }

    pub fn scale(&self) -> f32 {
        unsafe { GetDpiForSystem() as f32 / 96.0 }
    }

    pub fn tick(&mut self) {
        let now = Instant::now();
        for i in &mut self.items {
            if i.leaving.is_none() && i.end.is_some_and(|e| e <= now) {
                i.leaving = Some(now);
            }
        }
        self.items.retain(|i| i.leaving.is_none_or(|l| l.elapsed().as_millis() < 180));
        self.paint();
    }

    fn paint(&mut self) {
        unsafe {
            if self.items.is_empty() {
                let _ = KillTimer(Some(self.hwnd), 1);
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                self.canvas = None;
                return;
            }
            let moving = self.render().unwrap_or(false);
            // Minuterie rapide pendant l'animation, puis un seul réveil à la fin de l'affichage.
            let wait = if moving {
                15
            } else {
                self.items
                    .iter()
                    .filter_map(|i| i.end)
                    .map(|e| e.saturating_duration_since(Instant::now()).as_millis() as u32 + 5)
                    .min()
                    .unwrap_or(0)
            };
            if wait > 0 {
                SetTimer(Some(self.hwnd), 1, wait.max(10), None);
            } else {
                let _ = KillTimer(Some(self.hwnd), 1);
            }
        }
    }

    unsafe fn render(&mut self) -> Option<bool> {
        let k = self.scale();
        let dt = self.last.elapsed().as_secs_f32().min(0.04);
        self.last = Instant::now();
        let (w, h) = (W + 2.0 * M, (H + 12.0) * MAXN as f32 + 2.0 * M);
        let (pw, ph) = ((w * k).ceil() as i32, (h * k).ceil() as i32);
        let still = !crate::sys::animations_enabled() || self.still;
        let round = self.round;

        if self.canvas.as_ref().is_none_or(|c| c.size != (pw, ph)) {
            self.canvas = Canvas::new(k, pw, ph);
            self.colors = None;
        }
        // Le thème a changé depuis la dernière notification.
        if self.colors != Some(pal()) {
            self.colors = Some(pal());
            self.canvas.as_mut()?.kit.recolor();
        }
        let cv = self.canvas.as_ref()?;
        let (dc, rt) = (cv.dc, &cv.rt);
        let mut moving = false;

        let draw = || -> windows::core::Result<()> {
            rt.BindDC(dc, &RECT { left: 0, top: 0, right: pw, bottom: ph })?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let mut p = P::new(&cv.kit, &cv.fonts);
            p.round.set(round);
            rt.BeginDraw();
            rt.Clear(Some(&rgba(0, 0.0)));
            let n = self.items.len();
            for (idx, i) in self.items.iter_mut().enumerate() {
                let goal = h - M - (H + 12.0) * (n - idx) as f32 + 12.0;
                if i.y < 0.0 || still {
                    i.y = goal;
                } else if (i.y - goal).abs() > 0.5 {
                    i.y += (goal - i.y) * (1.0 - (-dt * 20.0).exp());
                    moving = true;
                } else {
                    i.y = goal;
                }
                let ease = |t0: Instant, ms: f32| 1.0 - (1.0 - (t0.elapsed().as_secs_f32() * 1000.0 / ms).min(1.0)).powi(3);
                let mut a = if still { 1.0 } else { ease(i.born, 240.0) };
                moving |= a < 1.0;
                let mut dx = (1.0 - a) * 48.0;
                if let Some(l) = i.leaving {
                    a = if still { 0.0 } else { 1.0 - ease(l, 170.0) };
                    dx = (1.0 - a) * 24.0;
                    moving = true;
                }
                let b = r(M + dx, i.y, W, H);
                i.hits.clear();
                let t = &i.t;
                p.with(a, |p| {
                    p.shadow(b, 14.0, 13.0, 0.55);
                    p.fill(b, 14.0, pop());
                    p.stroke(b, 14.0, 1.0, veil(0.13));
                    let mut x = b.x + 14.0;
                    let ic = r(x, b.y + 24.0, 44.0, 44.0);
                    if let Some(bm) = t.thumb.as_ref().and_then(|t| p.bitmap(t).ok().map(|b| (b, t.w as f32, t.h as f32))) {
                        let c = r(b.x + 10.0, b.y + 10.0, 92.0, H - 20.0);
                        p.fill(c, 8.0, well());
                        let z = (c.w / bm.1).max(c.h / bm.2).min(1.0);
                        let at = r(c.x + (c.w - bm.1 * z) / 2.0, c.y + (c.h - bm.2 * z) / 2.0, bm.1 * z, bm.2 * z);
                        p.image(&bm.0, at, c, 8.0, 1.0);
                        x = c.right() + 14.0;
                    } else {
                        let (sym, col) = match t.kind {
                            Kind::Ok => (Ic::Check, accent()),
                            Kind::Link | Kind::Busy => (Ic::Link, accent()),
                            Kind::Warn => (Ic::Warn, warn()),
                            Kind::Error => (Ic::Warn, danger()),
                        };
                        p.fill(ic, 12.0, fade(col, 0.14));
                        p.icon(sym, ic.mid(), 22.0, col);
                        x = ic.right() + 14.0;
                    }
                    let mut rx = b.right() - 14.0;
                    for (name, act) in t.buttons.iter().rev() {
                        let bw = p.width(name, 13.0, 600) + 24.0;
                        let q = r(rx - bw, b.bottom() - 38.0, bw, 28.0);
                        p.fill(q, 8.0, card_hi());
                        p.stroke(q, 8.0, 1.0, veil(0.14));
                        p.text(name, r(q.x, q.y, q.w, q.h - 1.0), 13.0, 600, Al::M, fg());
                        i.hits.push((q, Some(act.clone())));
                        rx -= bw + 8.0;
                    }
                    let tw = b.right() - 14.0 - x;
                    if let Some(v) = t.progress {
                        i.shown = if still { v } else { i.shown + (v - i.shown) * (1.0 - (-dt * 14.0).exp()) };
                        if (v - i.shown).abs() > 0.004 {
                            moving = true;
                        } else {
                            i.shown = v;
                        }
                        p.text(&t.title, r(x, b.y + 24.0, tw - 50.0, 24.0), 14.5, 600, Al::L, fg());
                        p.text(&format!("{} %", (i.shown * 100.0) as u32), r(x + tw - 50.0, b.y + 24.0, 50.0, 24.0), 13.0, 400, Al::Rt, soft());
                        let bar = r(x, b.y + 58.0, tw, 6.0);
                        p.fill(bar, 3.0, veil(0.15));
                        p.fill_brand(r(bar.x, bar.y, (bar.w * i.shown).max(6.0), 6.0), 3.0);
                    } else if t.buttons.is_empty() {
                        p.text(&t.title, r(x, b.y + 22.0, tw, 24.0), 14.5, 600, Al::L, fg());
                        p.text(&t.body, r(x, b.y + 46.0, tw, 22.0), 13.0, 400, Al::L, soft());
                    } else {
                        p.text(&t.title, r(x, b.y + 9.0, tw, 22.0), 14.0, 600, Al::L, fg());
                        p.text(&t.body, r(x, b.y + 30.0, tw, 19.0), 12.0, 400, Al::L, soft());
                    }
                    // Un clic à côté des boutons ne doit pas faire perdre ce qu'ils proposent.
                    if t.buttons.is_empty() || t.open.is_some() {
                        i.hits.push((b, t.open.clone()));
                    }
                });
            }
            rt.EndDraw(None, None)
        };
        let ok = { let mut draw = draw; draw() }.is_ok();
        let screen = GetDC(None);

        if ok {
            let mut wa = RECT::default();
            let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
            let pos = POINT { x: wa.right - pw, y: wa.bottom - ph };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
            let _ = UpdateLayeredWindow(
                self.hwnd, Some(screen), Some(&pos), Some(&SIZE { cx: pw, cy: ph }), Some(dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA,
            );
            if !IsWindowVisible(self.hwnd).as_bool() && !self.held {
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
        }
        ReleaseDC(None, screen);
        if !ok {
            // Cible perdue : elle sera refaite à la prochaine image.
            self.canvas = None;
        }
        Some(moving)
    }
}

pub const CLASS: windows::core::PCWSTR = w!("ZonshotToast");
