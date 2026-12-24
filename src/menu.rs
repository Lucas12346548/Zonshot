//! Menu près de l'horloge. Tourne dans son propre processus (`zonshot.exe --menu`), le temps d'un choix :
//! le gardien ne charge jamais de moteur graphique et ne grossit pas.
use crate::config::Config;
use crate::format::{self, Format};
use crate::gfx::*;
use crate::imaging::Pixels;
use crate::link;
use crate::sys;
use crate::ui::*;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::Instant;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: windows::core::PCWSTR = w!("ZonshotMenu");
const LAST: u32 = WM_APP + 1;

const W: f32 = 344.0;
const M: f32 = 22.0;
const RH: f32 = 37.0;

/// Dernière capture et nombre de captures du jour, lus pendant que le menu s'ouvre.
struct Last {
    today: usize,
    path: Option<PathBuf>,
    when: i64,
    px: Option<Pixels>,
}

struct Menu {
    hwnd: HWND,
    cfg: Config,
    ui: Ui,
    cv: Option<Canvas>,
    thumb: Option<ID2D1Bitmap>,
    logo: Option<ID2D1Bitmap>,
    last: Option<Last>,
    seen: Instant,
    paused: bool,
    /// État de la vidéo donné par le gardien (voir `CORE_VIDEO_STATE`).
    video: usize,
    /// Texte de l'entrée de mise à jour, si elle a un sens dans cette version.
    update: Option<String>,
    at: (i32, i32),
    k: f32,
    h: f32,
    t0: Instant,
    tick: Instant,
    leaving: Option<Instant>,
    said: Option<String>,
    /// Fermeture faite : détruire la fenêtre la désactive, ce qui redemanderait une fermeture.
    gone: bool,
}

thread_local! {
    static MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&mut Menu) -> T) -> Option<T> {
    MENU.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

/// La capture la plus récente du dossier. Une seule lecture du dossier, sans ouvrir les fichiers.
fn newest(dir: &Path) -> (usize, Option<(PathBuf, i64)>) {
    let today = sys::day(sys::now_unix()).n;
    let (mut n, mut best) = (0, None::<(PathBuf, i64)>);
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if Format::of(&p).is_none() {
            continue;
        }
        let Some(t) = e.metadata().ok().filter(|m| m.is_file()).and_then(|m| m.created().or_else(|_| m.modified()).ok()) else { continue };
        let t = t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        n += (sys::day(t).n == today) as usize;
        if best.as_ref().is_none_or(|b| t > b.1) {
            best = Some((p, t));
        }
    }
    (n, best)
}

pub fn run(args: &[String]) {
    unsafe {
        let _ = go(args);
    }
}

unsafe fn go(args: &[String]) -> windows::core::Result<()> {
    let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    let cfg = Config::load();
    set_palette(palette(cfg.theme, cfg.accent, cfg.custom));
    let inst: HINSTANCE = GetModuleHandleW(None)?.into();
    RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(proc),
        hInstance: inst,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        lpszClassName: CLASS,
        ..Default::default()
    });
    let mut c = POINT::default();
    let _ = GetCursorPos(&mut c);
    let mon = MonitorFromPoint(c, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(mon, &mut mi);
    let (mut dx, mut dy) = (96, 96);
    let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    let k = dx as f32 / 96.0;
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    let update = Some(arg(1)).filter(|s| !s.is_empty());
    let film = if cfg.video.on { 62.0 } else { 0.0 };
    let rows = 7 + update.is_some() as usize;
    let h = 70.0 + 78.0 + film + 12.0 + 66.0 + 10.0 + rows as f32 * RH + 2.0 * 11.0 + 8.0;
    let (pw, ph) = (((W + 2.0 * M) * k).ceil() as i32, ((h + 2.0 * M) * k).ceil() as i32);
    // Au-dessus de l'icône, ou en dessous si la barre des tâches est en haut.
    let (wa, m) = (mi.rcWork, (M * k) as i32);
    let gap = (8.0 * k) as i32;
    let x = (c.x - pw / 2).clamp(wa.left - m + gap, (wa.right - pw + m - gap).max(wa.left - m + gap));
    let low = c.y > (mi.rcMonitor.top + mi.rcMonitor.bottom) / 2;
    let y = if low { c.y.min(wa.bottom) - ph + m - gap } else { c.y.max(wa.top) - m + gap };
    let y = y.clamp(wa.top - m, (wa.bottom - ph + m).max(wa.top - m));
    let hwnd = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, CLASS, w!("Zonshot"), WS_POPUP, x, y, pw, ph, None, None, Some(inst), None)?;
    let dir = cfg.dir.clone();
    let mut ui = Ui::default();
    ui.still = !cfg.anims || !sys::animations_enabled();
    let now = Instant::now();
    MENU.with(|a| {
        *a.borrow_mut() = Some(Menu {
            hwnd, cfg, ui, cv: None, thumb: None, logo: None, last: None, seen: now, paused: arg(0) == "1", video: arg(2).parse().unwrap_or(0), update,
            at: (x, y), k, h, t0: now, tick: now, leaving: None, said: None, gone: false,
        })
    });
    let to = hwnd.0 as isize;
    std::thread::spawn(move || {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        let (today, best) = newest(&dir);
        let px = best.as_ref().and_then(|b| format::decode_thumb(&b.0, ((76.0 * k) as u32, (50.0 * k) as u32)).ok());
        let (path, when) = best.map_or((None, 0), |b| (Some(b.0), b.1));
        let p = Box::into_raw(Box::new(Last { today, path, when, px }));
        if PostMessageW(Some(HWND(to as *mut _)), LAST, WPARAM(0), LPARAM(p as isize)).is_err() {
            drop(Box::from_raw(p));
        }
    });
    redraw();
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);
    let mut m = MSG::default();
    while GetMessageW(&mut m, None, 0, 0).0 > 0 {
        let _ = TranslateMessage(&m);
        DispatchMessageW(&m);
    }
    // L'ordre part une fois le menu disparu : il ne peut pas être dans la capture.
    if let Some(s) = with(|a| a.said.take()).flatten() {
        if let Some(core) = link::core() {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            link::send_text(core, HWND::default(), &s);
        }
    }
    Ok(())
}

impl Menu {
    fn say(&mut self, s: &str) {
        if self.leaving.is_none() {
            self.said = Some(s.to_string());
            self.leaving = Some(Instant::now());
        }
    }

    fn draw(&mut self, ui: &mut Ui, p: &mut P) {
        let (t0, seen) = (self.t0, self.seen);
        let b = r(M, M, W, self.h);
        p.shadow(b, 14.0, 18.0, 0.55);
        p.fill(b, 14.0, pop());
        p.stroke(b, 14.0, 1.0, veil(0.13));
        ui.zone(b, id("in"), false);
        // Chaque bloc entre à son tour, très vite.
        let enter = |ui: &mut Ui, i: usize| ui.since(t0, 30.0 + i as f32 * 22.0, 260.0);
        let x = b.x + 14.0;
        let w = b.w - 28.0;

        // En-tête
        let e = enter(ui, 0);
        p.with(e, |p| {
            let l = r(x + 2.0, b.y + 15.0, 40.0, 40.0);
            if let Some(m) = &self.logo {
                p.image(m, l, l, 8.0, 1.0);
            }
            p.text("Zonshot", r(x + 54.0, b.y + 14.0, 90.0, 22.0), 16.0, 700, Al::L, fg());
            let nw = p.width("Zonshot", 16.0, 700);
            p.text(env!("CARGO_PKG_VERSION"), r(x + 60.0 + nw, b.y + 15.0, 70.0, 22.0), 12.5, 400, Al::L, soft());
            let s = if self.paused {
                "Raccourcis suspendus".to_string()
            } else {
                match self.last.as_ref().map(|l| l.today) {
                    None => String::new(),
                    Some(0) => "Aucune capture aujourd'hui".into(),
                    Some(1) => "1 capture aujourd'hui".into(),
                    Some(n) => format!("{n} captures aujourd'hui"),
                }
            };
            let a = if self.paused { 1.0 } else { ui.since(seen, 0.0, 200.0) };
            p.with(a, |p| p.text(&s, r(x + 54.0, b.y + 35.0, w - 60.0, 20.0), 12.5, 400, Al::L, if self.paused { warn() } else { soft() }));
        });

        // Actions rapides
        let y = b.y + 70.0;
        let (hk, gk) = (self.cfg.hotkey.label(), self.cfg.gif_key.label());
        let tiles = [
            (Ic::Shot, "Zone", hk.as_str(), "zone"),
            (Ic::Screen, "Écran", "entier", "ecran"),
            (Ic::Gallery, "GIF", gk.as_str(), "gif"),
        ];
        let tw = (w - 16.0) / 3.0;
        for (i, (ic, name, key, act)) in tiles.into_iter().enumerate() {
            let e = enter(ui, 1 + i);
            let me = id(act);
            let c = r(x + i as f32 * (tw + 8.0), y + (1.0 - e) * 12.0, tw, 78.0);
            let q = ui.zone(c, me, true);
            let hv = ui.anim(sub(me, 1), (q.hover || ui.focused(me)) as u8 as f32, 150.0);
            let dn = ui.anim(sub(me, 2), q.down as u8 as f32, 70.0);
            let c = c.grow(-1.5 * dn);
            p.with(e, |p| {
                p.fill(c, 11.0, card_hi());
                p.with(hv, |p| p.fill_brand(c, 11.0));
                let ink = blend(fg(), on_brand(), hv);
                p.icon(ic, (c.mid().0, c.y + 25.0 - 2.0 * hv), 23.0 + 2.0 * hv, blend(accent(), on_brand(), hv));
                p.text(name, r(c.x, c.y + 40.0, c.w, 19.0), 13.5, 600, Al::M, ink);
                p.text(key, r(c.x, c.y + 57.0, c.w, 15.0), 10.5, 400, Al::M, blend(soft(), on_brand(), hv));
            });
            if q.clicked {
                self.say(&format!("menu\n{act}"));
            }
        }

        // Vidéo : filmer ou arrêter, garder un clip.
        let mut y = y + 78.0;
        if self.cfg.video.on {
            let (rec, on) = (self.video & 4 != 0, self.video & 2 != 0);
            let secs = (self.video >> 8) as u64 + t0.elapsed().as_secs();
            let (rk, ck) = (self.cfg.video.rec_key.label(), self.cfg.video.clip_key.label());
            let time = format!("Arrêter, {}", crate::clips::clock(secs));
            let tw = (w - 8.0) / 2.0;
            let red = rgb(0xFF3B4E);
            for (i, (ic, name, key, act, live)) in
                [(Ic::Rec, if rec { time.as_str() } else { "Filmer" }, rk.as_str(), "video", true), (Ic::Clip, "Garder le clip", if on { ck.as_str() } else { "Replay arrêté" }, "clip", on)].into_iter().enumerate()
            {
                let e = enter(ui, 3 + i);
                let me = id(act);
                let c = r(x + i as f32 * (tw + 8.0), y + 8.0 + (1.0 - e) * 12.0, tw, 54.0);
                let q = if live { ui.zone(c, me, true) } else { Default::default() };
                let hv = ui.anim(sub(me, 1), (live && (q.hover || ui.focused(me))) as u8 as f32, 150.0);
                p.with(e * if live { 1.0 } else { 0.55 }, |p| {
                    p.fill(c, 11.0, if rec && i == 0 { blend(card_hi(), red, 0.22) } else { card_hi() });
                    p.with(hv, |p| p.fill_brand(c, 11.0));
                    p.icon(ic, (c.x + 25.0, c.mid().1), 21.0 + 1.5 * hv, blend(if i == 0 { red } else { accent() }, on_brand(), hv));
                    p.text(name, r(c.x + 45.0, c.y + 9.0, c.w - 50.0, 19.0), 13.0, 600, Al::L, blend(fg(), on_brand(), hv));
                    p.text(key, r(c.x + 45.0, c.y + 27.0, c.w - 50.0, 16.0), 11.0, 400, Al::L, blend(soft(), on_brand(), hv));
                });
                if q.clicked {
                    self.say(&format!("menu\n{act}"));
                }
            }
            y += 62.0;
        }

        // Dernière capture
        let y = y + 12.0;
        let e = enter(ui, 4);
        let c = r(x, y + (1.0 - e) * 12.0, w, 66.0);
        let shot = self.last.as_ref().and_then(|l| l.path.clone().map(|p| (p, l.when)));
        p.with(e, |p| {
            p.fill(c, 11.0, card_hi());
            let Some((path, when)) = shot else {
                let t = if self.last.is_some() { "Ta dernière capture s'affichera ici" } else { "" };
                p.text(t, c, 13.0, 400, Al::M, soft());
                return;
            };
            let me = id("vue");
            let q = ui.zone(r(c.x, c.y, c.w - 86.0, c.h), me, true);
            let hv = ui.anim(sub(me, 1), (q.hover || ui.focused(me)) as u8 as f32, 130.0);
            p.fill(r(c.x, c.y, c.w - 86.0, c.h), 11.0, veil(0.06 * hv));
            let t = r(c.x + 8.0, c.y + 8.0, 76.0, 50.0);
            p.fill(t, 7.0, well());
            if let Some(m) = &self.thumb {
                let s = unsafe { m.GetPixelSize() };
                let z = (t.w / s.width as f32).max(t.h / s.height as f32);
                let (dw, dh) = (s.width as f32 * z, s.height as f32 * z);
                let a = ui.since(seen, 0.0, 240.0);
                p.image(m, r(t.mid().0 - dw / 2.0, t.mid().1 - dh / 2.0, dw, dh), t, 7.0, a);
            }
            let title = if Format::of(&path) == Some(Format::Gif) { "Dernier GIF" } else { "Dernière capture" };
            p.text(title, r(t.right() + 12.0, c.y + 13.0, c.w - 190.0, 20.0), 13.0, 600, Al::L, fg());
            p.text(&sys::pretty_date(when), r(t.right() + 12.0, c.y + 32.0, c.w - 190.0, 18.0), 12.0, 400, Al::L, soft());
            for (i, (ic, act)) in [(Ic::Copy, "copie"), (Ic::Link, "lien")].into_iter().enumerate() {
                let k = r(c.right() - 82.0 + i as f32 * 38.0, c.y + 15.0, 36.0, 36.0);
                if ui.icon_button(p, id(act), k, ic, soft(), false) {
                    self.said = Some(format!("menu\n{act}\n{}", path.display()));
                    self.leaving.get_or_insert(Instant::now());
                }
            }
            if q.clicked {
                self.say(&format!("menu\nvue\n{}", path.display()));
            }
        });

        // Entrées
        let mut y = y + 66.0 + 10.0;
        let update = self.update.clone();
        let rows: Vec<Option<(Ic, &str, &str)>> = [
            Some((Ic::Gallery, "Ouvrir la galerie", "galerie")),
            Some((Ic::Film, "Vidéos", "videos")),
            Some((Ic::Folder, "Dossier des captures", "dossier")),
            Some((Ic::Chart, "Statistiques", "stats")),
            None,
            Some((Ic::Pause, "Suspendre les raccourcis", "pause")),
            Some((Ic::Sliders, "Paramètres", "reglages")),
        ]
        .into_iter()
        .chain(update.as_deref().map(|u| Some((Ic::Up, u, "maj"))))
        .chain([None, Some((Ic::Power, "Quitter", "quitter"))])
        .collect();
        // Un seul repère, qui glisse d'une ligne à l'autre.
        let mut goal = None;
        let mut yy = y;
        for row in &rows {
            let Some((_, _, act)) = row else {
                yy += 11.0;
                continue;
            };
            if ui.hot == id(act) || ui.focused(id(act)) {
                goal = Some(yy);
            }
            yy += RH;
        }
        let on = ui.anim(id("mark"), goal.is_some() as u8 as f32, 130.0);
        if let Some(g) = goal {
            // Première apparition : directement au bon endroit.
            if on < 0.05 {
                ui.jump(id("mark-a"), g);
                ui.jump(id("mark-b"), g);
            }
        }
        let g = goal.unwrap_or(ui.value(id("mark-a")).unwrap_or(y));
        let (m0, m1) = (ui.anim(id("mark-a"), g, 90.0), ui.anim(id("mark-b"), g, 170.0));
        p.fill(r(x - 4.0, m0.min(m1), w + 8.0, RH - 2.0 + (m0 - m1).abs()), 9.0, veil(0.08 * on));

        let mut k = 5;
        for row in rows {
            let Some((ic, name, act)) = row else {
                p.fill(r(x + 6.0, y + 5.0, w - 12.0, 1.0), 0.0, hair());
                y += 11.0;
                continue;
            };
            let e = enter(ui, k);
            k += 1;
            let me = id(act);
            let c = r(x - 4.0, y, w + 8.0, RH - 2.0);
            y += RH;
            let q = ui.zone(c, me, true);
            let hv = ui.anim(sub(me, 1), (q.hover || ui.focused(me)) as u8 as f32, 120.0);
            p.with(e, |p| {
                let ink = if act == "quitter" { blend(fg(), danger(), hv) } else { fg() };
                let dx = 3.0 * hv - (1.0 - e) * 10.0;
                p.icon(ic, (c.x + 20.0 + dx, c.mid().1), 18.5, if act == "quitter" { blend(soft(), danger(), hv) } else { blend(soft(), accent(), hv) });
                p.text(name, r(c.x + 42.0 + dx, c.y, c.w - 100.0, c.h - 1.0), 14.0, 400, Al::L, if act == "maj" { accent() } else { ink });
                if act == "pause" && ui.toggle(p, id("pause-t"), c.right() - 54.0, c.y + (c.h - 24.0) / 2.0, self.paused) {
                    self.flip();
                }
            });
            if q.clicked {
                match act {
                    "pause" => self.flip(),
                    _ => self.say(&format!("menu\n{act}")),
                }
            }
        }
    }

    /// Le menu reste ouvert : on voit l'interrupteur changer.
    fn flip(&mut self) {
        self.paused ^= true;
        link::post_core(link::CORE_SUSPEND, self.paused as usize);
        self.ui.moving = true;
    }
}

fn redraw() {
    let over = with(|a| unsafe {
        if a.gone {
            return None;
        }
        let (pw, ph) = (((W + 2.0 * M) * a.k).ceil() as i32, ((a.h + 2.0 * M) * a.k).ceil() as i32);
        if a.cv.is_none() {
            a.cv = Canvas::new(a.k, pw, ph);
            if let Some(cv) = &a.cv {
                a.logo = crate::imaging::decode_mem(include_bytes!("../assets/logo.png"), Some((96, 96))).and_then(|px| P::new(&cv.kit, &cv.fonts).bitmap(&px)).ok();
            }
        }
        let cv = a.cv.take()?;
        if let Some(px) = a.last.as_mut().and_then(|l| l.px.take()) {
            a.thumb = P::new(&cv.kit, &cv.fonts).bitmap(&px).ok();
        }
        let mut ui = std::mem::take(&mut a.ui);
        let dt = a.tick.elapsed().as_secs_f32().min(if ui.moving { 0.05 } else { 0.016 });
        a.tick = Instant::now();
        ui.begin(dt);
        let open = ui.since(a.t0, 0.0, 220.0);
        let out = a.leaving.map_or(0.0, |t| ui.since(t, 0.0, 120.0));
        let bound = cv.rt.BindDC(cv.dc, &RECT { left: 0, top: 0, right: pw, bottom: ph });
        cv.rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        cv.rt.BeginDraw();
        cv.rt.Clear(Some(&rgba(0, 0.0)));
        {
            let mut p = P::new(&cv.kit, &cv.fonts);
            p.round.set(ROUND[a.cfg.corners]);
            a.draw(&mut ui, &mut p);
        }
        let ok = bound.is_ok() && cv.rt.EndDraw(None, None).is_ok();
        ui.end();
        let moving = ui.moving || a.ui.moving;
        a.ui = ui;
        if ok {
            let screen = GetDC(None);
            let v = (255.0 * open * (1.0 - out)) as u8;
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: v, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
            let dy = ((1.0 - open) * 16.0 * a.k) as i32 + (out * 8.0 * a.k) as i32;
            let _ = UpdateLayeredWindow(
                a.hwnd, Some(screen), Some(&POINT { x: a.at.0, y: a.at.1 + dy }), Some(&SIZE { cx: pw, cy: ph }), Some(cv.dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA,
            );
            ReleaseDC(None, screen);
        }
        a.cv = Some(cv);
        if out >= 1.0 {
            a.gone = true;
            return Some(a.hwnd);
        }
        if moving || a.leaving.is_some() {
            SetTimer(Some(a.hwnd), 1, 10, None);
        } else if a.video & 4 != 0 {
            // L'heure de l'enregistrement avance.
            SetTimer(Some(a.hwnd), 1, 500, None);
        } else {
            let _ = KillTimer(Some(a.hwnd), 1);
        }
        None
    })
    .flatten();
    if let Some(h) = over {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

fn leave() {
    with(|a| {
        a.leaving.get_or_insert(Instant::now());
    });
    redraw();
}

/// Flèches : passe d'une entrée à l'autre, dans l'ordre de l'écran.
fn step(back: bool) {
    with(|a| a.ui.tab(back));
    redraw();
}

extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_TIMER => redraw(),
            LAST => {
                let l = *Box::from_raw(lp.0 as *mut Last);
                with(|a| {
                    a.last = Some(l);
                    a.seen = Instant::now();
                });
                redraw();
            }
            // Un clic ailleurs ferme le menu.
            WM_ACTIVATE if wp.0 & 0xFFFF == 0 => leave(),
            WM_CLOSE => leave(),
            WM_KEYDOWN => match wp.0 as u32 {
                0x1B => leave(),
                0x28 | 0x27 => step(false),
                0x26 | 0x25 => step(true),
                0x09 => step(GetKeyState(0x10) < 0),
                vk @ (0x0D | 0x20) => {
                    with(|a| a.ui.keys.push((vk, 0)));
                    redraw();
                }
                _ => {}
            },
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP => {
                let k = with(|a| a.k).unwrap_or(1.0);
                let q = ((lp.0 & 0xFFFF) as i16 as f32 / k, (lp.0 >> 16 & 0xFFFF) as i16 as f32 / k);
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
                with(|a| {
                    let u = &mut a.ui;
                    u.mouse = q;
                    u.hot = u.hit(q);
                    u.kbd = false;
                    match m {
                        WM_LBUTTONDOWN => u.active = u.hot,
                        WM_LBUTTONUP => {
                            if u.active == u.hot {
                                u.clicked = u.active;
                            }
                            u.active = 0;
                        }
                        _ => {}
                    }
                });
                redraw();
            }
            WM_MOUSELEAVE => {
                with(|a| {
                    a.ui.mouse = (-1.0, -1.0);
                    a.ui.hot = 0;
                    a.ui.active = 0;
                });
                redraw();
            }
            WM_DESTROY => PostQuitMessage(0),
            _ => return DefWindowProcW(h, m, wp, lp),
        }
        LRESULT(0)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn newest_ignores_other_files() {
        let d = std::env::temp_dir().join(format!("zmenu{}", std::process::id()));
        std::fs::create_dir_all(d.join("dossier.png")).unwrap();
        for n in ["a.txt", "b.png", ".zonshot-gif-1.tmp"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        let (n, best) = super::newest(&d);
        assert_eq!((n, best.unwrap().0), (1, d.join("b.png")));
        assert_eq!(super::newest(&d.join("rien")).0, 0);
        let _ = std::fs::remove_dir_all(&d);
    }
}
