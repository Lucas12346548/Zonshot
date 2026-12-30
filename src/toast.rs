//! Notifications animées, dans leur propre petite fenêtre en bas à droite de l'écran.
//! Celles de la vidéo ont leur carte à elles, en haut à gauche.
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

/// Moment d'un enregistrement, montré par la carte en haut à gauche.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Film {
    Start,
    Clip,
    Video,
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
    pub film: Option<Film>,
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
            film: None,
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
    /// Coin haut gauche de l'écran utilisé.
    corner: POINT,
    /// Fenêtre du haut à gauche, pour la vidéo.
    film: Option<Box<Toasts>>,
    left: bool,
    /// Écran choisi pour la vidéo, vide pour suivre le jeu.
    pub screen: String,
}

impl Toasts {
    pub fn with_film(mut self, hwnd: HWND) -> Toasts {
        self.film = Some(Box::new(Toasts { left: true, ..Toasts::new(hwnd) }));
        self
    }

    /// Les fenêtres à cacher des enregistrements.
    pub fn windows(&self) -> impl Iterator<Item = HWND> + '_ {
        std::iter::once(self.hwnd).chain(self.film.iter().map(|f| f.hwnd))
    }

    /// Le groupe affiché par cette fenêtre.
    pub fn at(&mut self, h: HWND) -> &mut Toasts {
        if self.film.as_ref().is_some_and(|f| f.hwnd == h) {
            return self.film.as_mut().unwrap();
        }
        self
    }

    pub fn new(hwnd: HWND) -> Toasts {
        Toasts { hwnd, items: Vec::new(), canvas: None, last: Instant::now(), held: false, round: 1.4, still: false, colors: None, film: None, left: false, corner: POINT::default(), screen: String::new() }
    }

    /// La carte vidéo va sur l'écran choisi dans les réglages, sinon sur celui où l'on joue.
    fn place(&mut self) {
        unsafe {
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(self.monitor(), &mut mi).as_bool() {
                self.corner = POINT { x: mi.rcWork.left, y: mi.rcWork.top };
            }
        }
    }

    unsafe fn monitor(&self) -> HMONITOR {
        if !self.screen.is_empty() {
            // Débranché : la carte revient sur l'écran où l'on joue, plutôt que de disparaître.
            if let Some(s) = crate::screens::screens().into_iter().find(|s| s.id == self.screen) {
                return MonitorFromPoint(POINT { x: s.at.0, y: s.at.1 }, MONITOR_DEFAULTTOPRIMARY);
            }
        }
        MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY)
    }

    pub fn push(&mut self, t: Toast) {
        if let Some(f) = self.film.as_mut() {
            (f.round, f.still) = (self.round, self.still);
            f.screen.clone_from(&self.screen);
            if t.film.is_some() {
                f.held = false;
                f.place();
                return f.push(t);
            }
            // Une erreur de vidéo chasse « Enregistrement lancé ».
            if f.items.iter().any(|i| i.t.key == t.key) {
                f.clear();
            }
        }
        let now = Instant::now();
        let end = (t.progress.is_none()).then(|| now + Duration::from_secs_f32(t.secs));
        if let Some(i) = self.items.iter_mut().find(|i| i.t.key == t.key && i.leaving.is_none()) {
            i.shown = if t.progress.is_some() { i.shown } else { 0.0 };
            i.t = t;
            i.end = end;
            if self.left {
                i.born = now; // la carte rejoue son animation
            }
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
        if let Some(f) = self.film.as_mut() {
            f.hold();
        }
    }

    pub fn show_again(&mut self) {
        self.held = false;
        self.paint();
        if let Some(f) = self.film.as_mut() {
            f.show_again();
        }
    }

    /// Notifications coupées dans les réglages : celles à l'écran partent aussi.
    pub fn clear(&mut self) {
        self.items.clear();
        self.paint();
        if let Some(f) = self.film.as_mut() {
            f.clear();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.film.as_ref().is_none_or(|f| f.is_empty())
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
        self.items.retain(|i| i.leaving.is_none_or(|l| l.elapsed().as_millis() < if self.left { OUT } else { 180 }));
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
        let (w, h) = (W + 2.0 * M, (H + 12.0) * if self.left { 1.0 } else { MAXN as f32 } + 2.0 * M);
        let (pw, ph) = ((w * k).ceil() as i32, (h * k).ceil() as i32);
        let still = !crate::sys::animations_enabled() || self.still;
        let (round, left) = (self.round, self.left);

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
                if left {
                    moving |= film_card(&mut p, i, still);
                    continue;
                }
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
            let pos = if left { self.corner } else { POINT { x: wa.right - pw, y: wa.bottom - ph } };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
            let _ = UpdateLayeredWindow(
                self.hwnd, Some(screen), Some(&pos), Some(&SIZE { cx: pw, cy: ph }), Some(dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA,
            );
            // Un jeu sans bordure peut être devant toutes les fenêtres : la carte y repasse à chaque image.
            if !self.held && (left || !IsWindowVisible(self.hwnd).as_bool()) {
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

/// Durée de la sortie de la carte vidéo.
const OUT: u128 = 260;

/// Dépasse un peu son but, puis revient s'y poser.
fn back(x: f32) -> f32 {
    let u = x - 1.0;
    1.0 + 2.4 * u * u * u + 1.4 * u * u
}

/// Carte de la vidéo : elle arrive de la gauche, repliée sur l'image, s'ouvre, puis coche l'enregistrement.
/// Renvoie vrai tant que quelque chose bouge.
fn film_card(p: &mut P, i: &mut Item, still: bool) -> bool {
    let film = i.t.film.unwrap_or(Film::Video);
    let ms = if still { 1e6 } else { i.born.elapsed().as_secs_f32() * 1000.0 };
    let lin = |from: f32, to: f32| ((ms - from) / (to - from)).clamp(0.0, 1.0);
    let out = |x: f32| 1.0 - (1.0 - x).powi(3);
    let (mut a, mut dx) = (lin(0.0, 140.0), (back(lin(0.0, 440.0)) - 1.0) * 150.0);
    if let Some(l) = i.leaving {
        let x = if still { 1.0 } else { (l.elapsed().as_millis() as f32 / OUT as f32).min(1.0) };
        (a, dx) = (1.0 - x * x, -120.0 * x * x);
    }
    let pic_w = if film == Film::Start { H } else { 112.0 };
    let b = r(M + dx, M, pic_w + (W - pic_w) * out(lin(260.0, 640.0)), H);
    let red = film == Film::Start;
    let col = if red { danger() } else { accent() };
    i.hits.clear();
    let t = &i.t;
    p.with(a, |p| {
        p.shadow(b, 14.0, 13.0, 0.55);
        p.fill(b, 14.0, pop());
        p.stroke(b, 14.0, 1.0, veil(0.13));
        let x = b.x + pic_w + if red { 0.0 } else { 6.0 };
        if red {
            // Point rouge et deux ondes, comme un témoin de caméra.
            let m = (b.x + H / 2.0, b.y + H / 2.0);
            for from in [240.0, 1040.0] {
                let q = lin(from, from + 900.0);
                if q > 0.0 && q < 1.0 {
                    p.circle(m, 13.0 + 21.0 * out(q), Some(2.5 * (1.0 - q) + 0.5), fade(col, 0.7 * (1.0 - q)));
                }
            }
            p.circle(m, 21.0, None, fade(col, 0.16));
            p.circle(m, (11.0 * back(lin(120.0, 460.0))).max(0.0), None, col);
        } else {
            let c = r(b.x + 10.0, b.y + 10.0, 92.0, H - 20.0);
            p.fill(c, 8.0, well());
            match t.thumb.as_ref().and_then(|t| p.bitmap(t).ok().map(|m| (m, t.w as f32, t.h as f32))) {
                Some((m, w, h)) => {
                    // L'image remplit son cadre, et recule doucement.
                    let z = (c.w / w).max(c.h / h) * (1.25 - 0.25 * out(lin(80.0, 760.0)));
                    p.clip(c, |p| p.image(&m, r(c.mid().0 - w * z / 2.0, c.mid().1 - h * z / 2.0, w * z, h * z), c, 8.0, 1.0));
                }
                None => p.icon(Ic::Film, c.mid(), 26.0, soft()),
            }
            // Éclair de l'obturateur.
            let flash = 0.8 * (1.0 - lin(170.0, 520.0)) * lin(110.0, 170.0);
            if flash > 0.0 {
                p.fill(c, 8.0, rgba(0xFFFFFF, flash));
            }
            // Pastille cochée, avec une onde au moment où le trait se ferme.
            let m = (c.right() - 6.0, c.bottom() - 6.0);
            let pop_in = back(lin(420.0, 760.0)).max(0.0);
            if lin(420.0, 760.0) > 0.0 {
                let q = lin(700.0, 1200.0);
                if q > 0.0 && q < 1.0 {
                    p.circle(m, 13.0 + 13.0 * out(q), Some(2.0), fade(col, 0.6 * (1.0 - q)));
                }
                p.circle(m, 14.5 * pop_in, None, pop());
                p.circle(m, 12.0 * pop_in, None, col);
                let v = [(m.0 - 5.0, m.1 + 0.4), (m.0 - 1.5, m.1 + 3.8), (m.0 + 5.2, m.1 - 3.6)];
                let to = |a: (f32, f32), b: (f32, f32), k: f32| (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k);
                let (k1, k2) = (lin(640.0, 720.0), lin(720.0, 880.0));
                if k1 > 0.0 {
                    p.line(v[0], to(v[0], v[1], k1), 2.4, on_brand());
                }
                if k2 > 0.0 {
                    p.line(v[1], to(v[1], v[2], k2), 2.4, on_brand());
                }
            }
        }
        // Le contenu se révèle pendant que la carte s'ouvre, ligne après ligne.
        let end = M + dx + W - 14.0;
        let tw = end - x;
        p.clip(r(x - 2.0, b.y, (b.right() - x - 6.0).max(0.0), H), |p| {
            let line = |p: &mut P, n: f32, f: &mut dyn FnMut(&mut P, f32)| {
                let q = lin(330.0 + n * 80.0, 650.0 + n * 80.0);
                if q > 0.0 {
                    p.with(q, |p| f(p, (out(q) - 1.0) * 18.0));
                }
            };
            let (ty, by) = if t.buttons.is_empty() { (22.0, 46.0) } else { (9.0, 30.0) };
            line(p, 0.0, &mut |p, d| p.text(&t.title, r(x + d, b.y + ty, tw, 23.0), 14.5, 700, Al::L, fg()));
            line(p, 1.0, &mut |p, d| p.text(&t.body, r(x + d, b.y + by, tw, 20.0), 12.5, 400, Al::L, soft()));
            let mut bx = x;
            for (n, (name, act)) in t.buttons.iter().enumerate() {
                let q = r(bx, b.bottom() - 38.0, p.width(name, 13.0, 600) + 24.0, 28.0);
                line(p, 2.0 + n as f32, &mut |p, d| {
                    let q = r(q.x + d, q.y, q.w, q.h);
                    p.fill(q, 8.0, card_hi());
                    p.stroke(q, 8.0, 1.0, veil(0.14));
                    p.text(name, r(q.x, q.y, q.w, q.h - 1.0), 13.0, 600, Al::M, fg());
                });
                i.hits.push((q, Some(act.clone())));
                bx += q.w + 8.0;
            }
        });
        i.hits.push((b, t.open.clone()));
    });
    i.leaving.is_some() || ms < 2000.0
}

pub const CLASS: windows::core::PCWSTR = w!("ZonshotToast");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ecran_de_la_carte() {
        let mut t = Toasts::new(HWND::default());
        for s in crate::screens::screens() {
            t.screen = s.id.clone();
            t.place();
            let (x, y) = (t.corner.x - s.at.0, t.corner.y - s.at.1);
            assert!(x >= 0 && y >= 0 && x < s.size.0 as i32 && y < s.size.1 as i32, "la carte sort de {}", s.name);
        }
        // Écran débranché : elle se place quand même.
        t.screen = "un écran parti".into();
        t.corner = POINT { x: -9999, y: -9999 };
        t.place();
        assert_ne!(t.corner.x, -9999);
    }

    fn film(f: Film) -> Toast {
        let px = (0..184 * 128).flat_map(|i: u32| [(i % 184) as u8, 90, (i / 184) as u8 * 2, 255]).collect::<Vec<u8>>();
        let thumb = (f != Film::Start).then(|| Pixels { w: 184, h: 128, px });
        let title = ["Enregistrement lancé", "Clip enregistré", "Vidéo enregistrée"][f as usize];
        let mut t = Toast { film: Some(f), thumb, ..Toast::new("film", Kind::Ok, title, "0:42, 18 Mo") };
        if f != Film::Start {
            t.buttons = vec![("Créer un lien", Act::Settings), ("Dossier", Act::Links)];
        }
        t
    }

    #[test]
    fn la_video_a_sa_carte() {
        let (a, b) = (HWND(1 as _), HWND(2 as _));
        let mut t = Toasts::new(a).with_film(b);
        t.push(film(Film::Start));
        assert!(t.items.is_empty() && t.at(b).items.len() == 1 && !t.is_empty());
        // Une erreur va en bas à droite et chasse la carte.
        t.push(Toast::new("film", Kind::Error, "Vidéo", "Disque plein"));
        assert!(t.items.len() == 1 && t.at(b).items.is_empty());
        t.push(film(Film::Clip));
        t.push(film(Film::Clip));
        assert_eq!(t.at(b).items.len(), 1);
        t.clear();
        assert!(t.is_empty());
    }

    #[test]
    fn animation_de_la_carte() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            // Windows Server coupe les animations : un PC normal les a.
            let _ = SystemParametersInfoW(SPI_SETCLIENTAREAANIMATION, 0, Some(1 as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        }
        if Canvas::new(1.0, 10, 10).is_none() {
            // Wine sans carte graphique. Sur un vrai Windows, l'absence de dessin est une panne.
            assert!(std::env::var("GITHUB_ACTIONS").is_err());
            return;
        }
        let mut t = Toasts::new(HWND(3 as _)).with_film(HWND(4 as _));
        for f in [Film::Start, Film::Clip, Film::Video] {
            t.push(film(f));
            let c = t.at(HWND(4 as _));
            let mut last = 0;
            for ms in [60, 150, 250, 350, 450, 600, 750, 900, 1100, 2500] {
                c.items[0].born = Instant::now() - Duration::from_millis(ms);
                let moving = unsafe { c.render() }.unwrap();
                assert_eq!(moving, ms < 2000, "{f:?} à {ms} ms");
                let cv = c.canvas.as_ref().unwrap();
                let (w, h) = cv.size;
                let mut px = vec![0u8; (w * h * 4) as usize];
                unsafe {
                    let _ = GdiFlush();
                    let mut bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: 40, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
                    let screen = GetDC(None);
                    GetDIBits(screen, HBITMAP(GetCurrentObject(cv.dc, OBJ_BITMAP).0), 0, h as u32, Some(px.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
                    ReleaseDC(None, screen);
                }
                last = px.chunks(4).filter(|p| p[3] > 250).count();
                if let Ok(d) = std::env::var("ZONSHOT_NOTIF") {
                    std::fs::write(format!("{d}/{f:?}-{ms:04}-{w}x{h}.bgra"), &px).unwrap();
                }
            }
            // Ouverte en entier à la fin, et le clic trouve ses boutons.
            assert!(last as f32 > W * H * 0.9, "{f:?} : {last} points");
            if f != Film::Start {
                assert!(matches!(c.items[0].hits[0].1, Some(Act::Settings)));
                assert!(c.items[0].hits.iter().take(2).all(|h| h.0.right() < M + W));
            }
        }
    }
}
