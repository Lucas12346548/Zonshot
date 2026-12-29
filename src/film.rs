//! Enregistrement d'une zone de l'écran en GIF. Tourne dans son propre processus (`zonshot.exe --gif`),
//! lancé par le gardien : toute sa mémoire est rendue à la fin du film.
use crate::anim::Film;
use crate::capture;
use crate::config::Config;
use crate::gfx::*;
use crate::sys;
use crate::ui::*;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: windows::core::PCWSTR = w!("ZonshotFilm");
/// Le gardien demande l'arrêt : le raccourci a été appuyé une deuxième fois.
pub const STOP: u32 = WM_APP + 1;
const ENDED: u32 = WM_APP + 2;
pub const MAX_SECS: u64 = 60;
const MIN_SIDE: i32 = 16;

type Rc = (i32, i32, i32, i32);

#[derive(Default)]
struct Live {
    stop: AtomicBool,
    cancel: AtomicBool,
    bytes: AtomicU64,
}

/// Compte ce qui est écrit, pour afficher le poids pendant le film.
struct Count(std::io::BufWriter<std::fs::File>, Arc<Live>);
impl std::io::Write for Count {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let n = self.0.write(b)?;
        self.1.bytes.fetch_add(n as u64, Relaxed);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

struct Bar {
    hwnd: HWND,
    ui: Ui,
    cv: Option<Canvas>,
    at: (i32, i32),
    k: f32,
    t0: Instant,
    last: Instant,
    live: Arc<Live>,
}

const W: f32 = 326.0;
const H: f32 = 54.0;
const M: f32 = 14.0;

thread_local! {
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&mut Bar) -> T) -> Option<T> {
    BAR.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

/// Résultat lu par le gardien sur la sortie du processus.
pub fn run() {
    let cfg = Config::load();
    let out = match unsafe { film(&cfg) } {
        Ok(Some((p, ms))) => format!("ok\n{}\n{ms}", p.display()),
        Ok(None) => "rien".into(),
        Err(e) => format!("err\n{e}"),
    };
    use std::io::Write;
    let _ = std::io::stdout().write_all(out.as_bytes());
}

unsafe fn film(cfg: &Config) -> Result<Option<(PathBuf, u64)>, String> {
    capture::tint(cfg);
    let opts = capture::Opts { dim: cfg.dim, loupe: cfg.loupe, guides: cfg.guides, hint: "Choisis la zone à filmer. Échap pour annuler." };
    let Some(z) = capture::pick(opts).map_err(|_| "Windows a refusé l'accès à l'écran.")? else { return Ok(None) };
    // L'écran de sélection doit avoir disparu avant la première image.
    let _ = windows::Win32::Graphics::Dwm::DwmFlush();
    std::thread::sleep(Duration::from_millis(80));
    if z.2 - z.0 < MIN_SIDE || z.3 - z.1 < MIN_SIDE {
        return Err("La zone est trop petite.".into());
    }
    // Le fichier est créé avant de filmer : un dossier impossible se voit tout de suite.
    std::fs::create_dir_all(&cfg.dir).map_err(|e| sys::why(&e))?;
    let tmp = cfg.dir.join(format!(".zonshot-gif-{}.tmp", std::process::id()));
    let file = std::fs::File::create(&tmp).map_err(|e| sys::why(&e))?;
    let live = Arc::new(Live::default());
    let r = record(z, cfg, file, live.clone());
    let done = match r {
        Ok(ms) if !live.cancel.load(Relaxed) => {
            let name = format!("{}.gif", sys::file_stamp());
            crate::store::move_as(&tmp, &cfg.dir, name.as_ref()).map(|p| Some((p, ms))).map_err(|e| sys::why(&e))
        }
        Ok(_) => Ok(None),
        Err(e) => Err(e),
    };
    let _ = std::fs::remove_file(&tmp);
    done
}

unsafe fn record(z: Rc, cfg: &Config, file: std::fs::File, live: Arc<Live>) -> Result<u64, String> {
    let inst: HINSTANCE = GetModuleHandleW(None).map_err(|e| e.message())?.into();
    RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(bar_proc),
        hInstance: inst,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        lpszClassName: CLASS,
        ..Default::default()
    });
    RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(edge_proc), hInstance: inst, lpszClassName: w!("ZonshotEdge"), ..Default::default() });
    let mon = MonitorFromRect(&RECT { left: z.0, top: z.1, right: z.2, bottom: z.3 }, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(mon, &mut mi);
    let (mut dx, mut dy) = (96, 96);
    let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    let k = dx as f32 / 96.0;

    let edge = edge_window(z, (3.0 * k).round().max(2.0) as i32, inst);
    // Sous la zone, sinon au-dessus, sinon dedans : la barre ne paraît jamais dans le film.
    let (bw, bh) = (((W + 2.0 * M) * k).ceil() as i32, ((H + 2.0 * M) * k).ceil() as i32);
    let wa = mi.rcWork;
    let x = ((z.0 + z.2 - bw) / 2).clamp(wa.left, (wa.right - bw).max(wa.left));
    let y = if z.3 + bh <= wa.bottom { z.3 } else if z.1 - bh >= wa.top { z.1 - bh } else { (z.3 - bh).min(wa.bottom - bh).max(wa.top) };
    let hwnd = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, CLASS, w!("Zonshot"), WS_POPUP, x, y, bw, bh, None, None, Some(inst), None,
    )
    .map_err(|e| e.message())?;
    for h in [Some(hwnd), edge].into_iter().flatten() {
        // Windows 10 version 2004 et plus : invisible pour les captures. Avant, la barre reste hors de la zone si possible.
        let _ = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE);
    }
    let now = Instant::now();
    BAR.with(|b| *b.borrow_mut() = Some(Bar { hwnd, ui: Ui::default(), cv: None, at: (x, y), k, t0: now, last: now, live: live.clone() }));
    redraw();
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    SetTimer(Some(hwnd), 1, 250, None);

    // Visualiseur de frappe dans un coin de la zone, capturé par le film.
    if cfg.keyviz > 0 {
        crate::keyviz::start(z, k, (cfg.keyviz - 1) as usize, cfg.keyviz_corner, cfg.keyviz_mouse);
    }

    let (fps, max, id) = (cfg.gif_fps.clamp(5, 25), cfg.gif_max as i32, hwnd.0 as isize);
    let l2 = live.clone();
    let job = std::thread::spawn(move || {
        let r = unsafe { shoot(z, fps, max, file, &l2) };
        unsafe {
            let _ = PostMessageW(Some(HWND(id as *mut _)), ENDED, WPARAM(0), LPARAM(0));
        }
        r
    });
    let mut m = MSG::default();
    while GetMessageW(&mut m, None, 0, 0).0 > 0 {
        let _ = TranslateMessage(&m);
        DispatchMessageW(&m);
    }
    live.stop.store(true, Relaxed);
    crate::keyviz::stop();
    if let Some(e) = edge {
        let _ = DestroyWindow(e);
    }
    let _ = DestroyWindow(hwnd);
    BAR.with(|b| *b.borrow_mut() = None);
    job.join().unwrap_or_else(|_| Err("L'enregistrement s'est arrêté.".into()))
}

/// Dimensions du film : le plus grand côté ne dépasse pas `max`. 0 : taille réelle.
fn fit(w: i32, h: i32, max: i32) -> (i32, i32) {
    let big = w.max(h);
    if max <= 0 || big <= max {
        return (w, h);
    }
    let f = |v: i32| ((v as i64 * max as i64 + big as i64 / 2) / big as i64).max(1) as i32;
    (f(w), f(h))
}

unsafe fn shoot(z: Rc, fps: u32, max: i32, file: std::fs::File, live: &Arc<Live>) -> Result<u64, String> {
    let (w, h) = (z.2 - z.0, z.3 - z.1);
    let (fw, fh) = fit(w, h, max);
    let refused = || "Windows a refusé l'accès à l'écran.".to_string();
    let screen = GetDC(None);
    let full = capture::Dib::new(screen, w, h);
    let small = if (fw, fh) == (w, h) { None } else { Some(capture::Dib::new(screen, fw, fh).ok_or_else(refused)?) };
    ReleaseDC(None, screen);
    let full = full.ok_or_else(refused)?;
    let out = Count(std::io::BufWriter::with_capacity(256 * 1024, file), live.clone());
    let mut film = Film::new(out, fw as u16, fh as u16).ok_or("Le disque est plein.")?;
    let step = Duration::from_micros(1_000_000 / fps as u64);
    let t0 = Instant::now();
    let mut next = t0;
    let ms = || t0.elapsed().as_millis() as u64;
    while !live.stop.load(Relaxed) && ms() < MAX_SECS * 1000 {
        let at = ms();
        let dc = GetDC(None);
        // Sans CAPTUREBLT : avec, le curseur clignote à chaque image.
        let ok = BitBlt(full.dc, 0, 0, w, h, Some(dc), z.0, z.1, SRCCOPY).is_ok();
        ReleaseDC(None, dc);
        if ok {
            cursor(full.dc, z);
            let _ = GdiFlush();
            let src = match &small {
                Some(s) => {
                    SetStretchBltMode(s.dc, HALFTONE);
                    let _ = SetBrushOrgEx(s.dc, 0, 0, None);
                    let _ = StretchBlt(s.dc, 0, 0, fw, fh, Some(full.dc), 0, 0, w, h, SRCCOPY);
                    let _ = GdiFlush();
                    s
                }
                None => &full,
            };
            film.add(src.pixels(), at)?;
        }
        next += step;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            // En retard : on saute des images plutôt que de ralentir le film.
            next = now;
        }
    }
    let end = ms();
    if live.cancel.load(Relaxed) {
        return Ok(0);
    }
    match film.finish(end)? {
        0 => Err(refused()),
        _ => Ok(end),
    }
}

unsafe fn cursor(dc: HDC, z: Rc) {
    let mut c = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, ..Default::default() };
    if GetCursorInfo(&mut c).is_err() || c.flags != CURSOR_SHOWING {
        return;
    }
    let mut i = ICONINFO::default();
    let mut icon = HICON(c.hCursor.0);
    if icon.is_invalid() || GetIconInfo(icon, &mut i).is_err() {
        // Curseur d'un autre programme illisible : la flèche normale montre au moins l'endroit.
        let Ok(arrow) = LoadCursorW(None, IDC_ARROW) else { return };
        icon = HICON(arrow.0);
        if GetIconInfo(icon, &mut i).is_err() {
            return;
        }
    }
    for b in [i.hbmMask, i.hbmColor] {
        if !b.is_invalid() {
            let _ = DeleteObject(b.into());
        }
    }
    let (x, y) = (c.ptScreenPos.x - i.xHotspot as i32 - z.0, c.ptScreenPos.y - i.yHotspot as i32 - z.1);
    let _ = DrawIconEx(dc, x, y, icon, 0, 0, 0, None, DI_NORMAL);
}

// ------------------------------------------------------------------ cadre et barre

/// Cadre autour de la zone. Les clics passent au travers.
unsafe fn edge_window(z: Rc, t: i32, inst: HINSTANCE) -> Option<HWND> {
    let (x, y, w, h) = (z.0 - t, z.1 - t, z.2 - z.0 + 2 * t, z.3 - z.1 + 2 * t);
    let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    let hwnd = CreateWindowExW(ex, w!("ZonshotEdge"), w!(""), WS_POPUP, x, y, w, h, None, None, Some(inst), None).ok()?;
    let ring = CreateRectRgn(0, 0, w, h);
    let hole = CreateRectRgn(t, t, w - t, h - t);
    CombineRgn(Some(ring), Some(ring), Some(hole), RGN_DIFF);
    let _ = DeleteObject(hole.into());
    // La région appartient ensuite à la fenêtre.
    SetWindowRgn(hwnd, Some(ring), false);
    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    Some(hwnd)
}

extern "system" fn edge_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if m != WM_PAINT {
            return DefWindowProcW(h, m, wp, lp);
        }
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(h, &mut ps);
        let mut rc = RECT::default();
        let _ = GetClientRect(h, &mut rc);
        // Dégradé violet vers cyan, en bandes.
        let n = 64;
        for i in 0..n {
            let c = capture::brand(i as f32 / (n - 1) as f32).map(|v| v as u32);
            let b = CreateSolidBrush(COLORREF(c[2] << 16 | c[1] << 8 | c[0]));
            FillRect(dc, &RECT { left: rc.right * i / n, right: rc.right * (i + 1) / n, ..rc }, b);
            let _ = DeleteObject(b.into());
        }
        let _ = EndPaint(h, &ps);
        LRESULT(0)
    }
}

fn redraw() {
    let act = with(|a| unsafe {
        let (pw, ph) = (((W + 2.0 * M) * a.k).ceil() as i32, ((H + 2.0 * M) * a.k).ceil() as i32);
        if a.cv.is_none() {
            a.cv = Canvas::new(a.k, pw, ph);
        }
        let cv = a.cv.take()?;
        let mut ui = std::mem::take(&mut a.ui);
        ui.begin(a.last.elapsed().as_secs_f32().min(0.04));
        a.last = Instant::now();
        let mut act = None;
        let bound = cv.rt.BindDC(cv.dc, &RECT { left: 0, top: 0, right: pw, bottom: ph });
        cv.rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        cv.rt.BeginDraw();
        cv.rt.Clear(Some(&rgba(0, 0.0)));
        {
            let mut p = P::new(&cv.kit, &cv.fonts);
            let b = r(M, M, W, H);
            p.shadow(b, 14.0, 10.0, 0.5);
            p.fill(b, 14.0, pop());
            p.stroke(b, 14.0, 1.0, veil(0.14));
            let s = a.t0.elapsed().as_secs().min(MAX_SECS);
            let blink = if a.t0.elapsed().subsec_millis() < 500 { 1.0 } else { 0.35 };
            p.circle((b.x + 22.0, b.mid().1), 6.0, None, fade(danger(), blink));
            p.text(&format!("{}:{:02}", s / 60, s % 60), r(b.x + 38.0, b.y, 44.0, H - 1.0), 15.0, 600, Al::L, fg());
            p.text(&sys::pretty_size(a.live.bytes.load(Relaxed)), r(b.x + 84.0, b.y, 76.0, H - 1.0), 13.0, 400, Al::L, soft());
            if ui.button(&mut p, id("stop"), r(b.right() - 158.0, b.y + 9.0, 104.0, 36.0), None, "Terminer", Btn::Main) {
                act = Some(false);
            }
            if ui.icon_button(&mut p, id("cancel"), r(b.right() - 46.0, b.y + 9.0, 36.0, 36.0), Ic::Close, soft(), false) {
                act = Some(true);
            }
        }
        let ok = bound.is_ok() && cv.rt.EndDraw(None, None).is_ok();
        ui.end();
        let moving = ui.moving;
        a.ui = ui;
        if ok {
            let screen = GetDC(None);
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
            let _ = UpdateLayeredWindow(
                a.hwnd, Some(screen), Some(&POINT { x: a.at.0, y: a.at.1 }), Some(&SIZE { cx: pw, cy: ph }), Some(cv.dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA,
            );
            ReleaseDC(None, screen);
            a.cv = Some(cv);
        }
        SetTimer(Some(a.hwnd), 1, if moving { 15 } else { 250 }, None);
        act
    })
    .flatten();
    if let Some(cancel) = act {
        end(cancel);
    }
}

fn end(cancel: bool) {
    with(|a| {
        a.live.cancel.store(cancel, Relaxed);
        a.live.stop.store(true, Relaxed);
    });
}

extern "system" fn bar_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let mouse = || {
            let k = with(|a| a.k).unwrap_or(1.0);
            ((lp.0 & 0xFFFF) as i16 as f32 / k, (lp.0 >> 16 & 0xFFFF) as i16 as f32 / k)
        };
        match m {
            WM_TIMER => redraw(),
            STOP => end(false),
            ENDED => PostQuitMessage(0),
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                let q = mouse();
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
                with(|a| {
                    let u = &mut a.ui;
                    u.mouse = q;
                    u.hot = u.hit(q);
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
            _ => return DefWindowProcW(h, m, wp, lp),
        }
        LRESULT(0)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sizes() {
        use super::fit;
        assert_eq!(fit(1920, 1080, 800), (800, 450));
        assert_eq!(fit(300, 200, 800), (300, 200));
        assert_eq!(fit(1080, 1920, 480), (270, 480));
        assert_eq!(fit(5000, 3, 480), (480, 1));
        assert_eq!(fit(1920, 1080, 0), (1920, 1080));
    }
}
