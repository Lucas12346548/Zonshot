//! Installateur et désinstallateur de Zonshot.
#![cfg_attr(not(test), windows_subsystem = "windows")]
// Les modules partagés avec Zonshot contiennent des fonctions dont l'installateur n'a pas besoin.
#![allow(dead_code)]

mod art;
#[path = "../../src/clipboard.rs"]
mod clipboard;
#[path = "../../src/gfx.rs"]
mod gfx;
#[path = "../../src/imaging.rs"]
mod imaging;
#[path = "../../src/look.rs"]
mod look;
mod setup;
#[path = "../../src/sys.rs"]
mod sys;
#[path = "../../src/ui.rs"]
mod ui;

use gfx::*;
use setup::Fail;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;
use ui::*;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const W: f32 = 1000.0;
pub const H: f32 = 624.0;
pub const TOP: f32 = 47.0;
pub const LEFT: f32 = 297.0;
pub const FOOT: f32 = 538.0;
/// Marge transparente pour l'ombre.
const M: f32 = 26.0;
const X: f32 = 342.0;
const MUTED: C = rgb(0xAEB6DA);
const WM_STEP: u32 = WM_APP + 1;
const TERMS: &str = include_str!("../assets/conditions.txt");

#[derive(Clone, PartialEq)]
enum Page {
    Setup,
    Remove,
    Working,
    Done,
    Failed(Fail),
}

enum Do {
    Go,
    Browse,
    Close,
    Minimize,
}

struct App {
    hwnd: HWND,
    k: f32,
    ui: Ui,
    cv: Option<Canvas>,
    art: Option<ID2D1Bitmap>,
    logo: Option<ID2D1Bitmap>,
    icon: Option<ID2D1Bitmap>,
    page: Page,
    t0: Instant,
    last: Instant,
    removing: bool,
    target: PathBuf,
    path: Input,
    path_err: &'static str,
    update: bool,
    icon_on: bool,
    launch: bool,
    /// Lancé par Zonshot pour une mise à jour : tout s'enchaîne sans clic.
    auto: bool,
    settings: bool,
    terms: Option<Instant>,
    step: (f32, &'static str),
    todo: Vec<Do>,
}

thread_local! { static APP: RefCell<Option<App>> = const { RefCell::new(None) }; }
/// Avancement envoyé par le fil de travail.
static NEWS: Mutex<Vec<Result<(f32, &'static str), Option<Fail>>>> = Mutex::new(Vec::new());

fn with<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // Aucun dossier ne doit rester occupé par notre dossier courant.
    let _ = std::env::set_current_dir(std::env::temp_dir());
    unsafe {
        // Lancé depuis Téléchargements : seules les bibliothèques de Windows comptent.
        use windows::Win32::System::LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32};
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    if let [_, verb, dir] = args.as_slice() {
        // Second processus, avec les droits administrateur et sans fenêtre.
        let f = match verb.as_str() {
            "--do-install" => setup::put_files,
            "--do-uninstall" => setup::take_files,
            _ => std::process::exit(6),
        };
        let code = match setup::check_dir(dir) {
            Ok(d) => setup::code_of(&f(&d)),
            Err(_) => 5,
        };
        std::process::exit(code);
    }
    let removing = args.iter().any(|a| a == "--uninstall");
    let auto = !removing && args.iter().any(|a| a == "--maj") && setup::installed().is_some();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if run(removing, auto).is_err() {
            MessageBoxW(None, w!("L'installateur n'a pas pu s'afficher."), w!("Zonshot"), MB_ICONERROR);
        }
    }
}

unsafe fn run(removing: bool, auto: bool) -> windows::core::Result<()> {
    let inst: HINSTANCE = GetModuleHandleW(None)?.into();
    let icon = |s| {
        let n = GetSystemMetrics(s);
        LoadImageW(Some(inst), windows::core::PCWSTR(std::ptr::without_provenance(1)), IMAGE_ICON, n, n, LR_SHARED)
            .map(|h| HICON(h.0))
            .unwrap_or_default()
    };
    let class = w!("ZonshotSetup");
    if let Ok(h) = FindWindowW(class, None) {
        let _ = SetForegroundWindow(h);
        return Ok(());
    }
    RegisterClassExW(&WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(proc),
        hInstance: inst,
        hIcon: icon(SM_CXICON),
        hIconSm: icon(SM_CXSMICON),
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        lpszClassName: class,
        ..Default::default()
    });
    let mut wa = RECT::default();
    let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    let (aw, ah) = ((wa.right - wa.left) as f32, (wa.bottom - wa.top) as f32);
    // La fenêtre garde ses proportions et tient toujours dans l'écran.
    let k = (GetDpiForSystem() as f32 / 96.0).min((aw + 2.0 * M) / (W + 2.0 * M)).min((ah + 2.0 * M) / (H + 2.0 * M));
    let (pw, ph) = (((W + 2.0 * M) * k).ceil() as i32, ((H + 2.0 * M) * k).ceil() as i32);
    let hwnd = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_APPWINDOW,
        class,
        if removing { w!("Désinstaller Zonshot") } else { w!("Installateur de Zonshot") },
        WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX,
        wa.left + (aw as i32 - pw) / 2,
        wa.top + (ah as i32 - ph) / 2,
        pw,
        ph,
        None,
        None,
        Some(inst),
        None,
    )?;
    let own = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_default();
    let dir = setup::default_dir();
    let mut ui = Ui::default();
    ui.mouse = (-1.0, -1.0);
    ui.still = !sys::animations_enabled();
    APP.with(|a| {
        *a.borrow_mut() = Some(App {
            hwnd,
            k,
            ui,
            cv: None,
            art: None,
            logo: None,
            icon: None,
            page: if removing { Page::Remove } else { Page::Setup },
            t0: Instant::now(),
            last: Instant::now(),
            removing,
            target: own,
            path: Input::of(&dir.to_string_lossy()),
            path_err: "",
            update: setup::installed().is_some(),
            // Une mise à jour ne recrée pas un raccourci du Bureau supprimé.
            icon_on: !auto,
            launch: true,
            auto,
            settings: false,
            terms: None,
            step: (0.0, ""),
            todo: vec![],
        })
    });
    if with(|a| a.frame()).flatten().is_none() {
        let _ = DestroyWindow(hwnd);
        return Err(windows::core::Error::empty());
    }
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);
    redraw();
    if auto {
        go();
    }
    let mut m = MSG::default();
    while GetMessageW(&mut m, None, 0, 0).0 > 0 {
        let _ = TranslateMessage(&m);
        DispatchMessageW(&m);
    }
    Ok(())
}

/// Dessine, puis exécute les actions demandées. La minuterie ne tourne que pendant une animation.
fn redraw() {
    let Some((h, moving)) = with(|a| (a.hwnd, a.frame() == Some(true))) else { return };
    unsafe {
        if moving {
            SetTimer(Some(h), 1, 15, None);
        } else {
            let _ = KillTimer(Some(h), 1);
        }
    }
    let Some(v) = with(|a| std::mem::take(&mut a.todo)) else { return };
    for d in v {
        match d {
            Do::Close => unsafe {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            Do::Minimize => unsafe {
                let _ = ShowWindow(h, SW_MINIMIZE);
            },
            Do::Browse => {
                let cur = with(|a| PathBuf::from(&a.path.text)).unwrap_or_default();
                let start = cur.ancestors().find(|d| d.is_dir()).map(Path::to_path_buf).unwrap_or_default();
                if let Some(p) = sys::pick_folder(h, "Dossier d'installation", &start) {
                    with(|a| {
                        a.path = Input::of(&setup::own_folder(p).to_string_lossy());
                        a.path_err = "";
                    });
                }
                redraw();
            }
            Do::Go => go(),
        }
    }
}

fn go() {
    let Some(job) = with(|a| {
        let dir = if a.removing {
            a.target.clone()
        } else {
            match setup::check_dir(&a.path.text) {
                Ok(d) => d,
                Err(e) => {
                    a.path_err = e;
                    a.page = Page::Setup;
                    return None;
                }
            }
        };
        a.target = dir.clone();
        a.set(Page::Working);
        a.step = (0.02, "Préparation");
        Some((a.hwnd.0 as isize, dir, a.removing, a.icon_on, a.settings))
    })
    .flatten() else {
        redraw();
        return;
    };
    redraw();
    std::thread::spawn(move || {
        let (h, dir, removing, icon, settings) = job;
        let send = |n| {
            NEWS.lock().unwrap().push(n);
            unsafe {
                let _ = PostMessageW(Some(HWND(h as *mut _)), WM_STEP, WPARAM(0), LPARAM(0));
            }
        };
        let step = |v, t| send(Ok((v, t)));
        let ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let r = if removing { setup::uninstall(&dir, settings, step) } else { setup::install(&dir, icon, step) };
        if ok {
            unsafe { CoUninitialize() };
        }
        send(Err(r.err()));
    });
}

impl App {
    fn set(&mut self, p: Page) {
        self.page = p;
        self.t0 = Instant::now();
        self.ui.focus = 0;
    }

    fn frame(&mut self) -> Option<bool> {
        let k = self.k;
        let (pw, ph) = (((W + 2.0 * M) * k).ceil() as i32, ((H + 2.0 * M) * k).ceil() as i32);
        if self.cv.is_none() {
            let cv = Canvas::new(k, pw, ph)?;
            let p = P::new(&cv.kit, &cv.fonts);
            let load = |b: &[u8]| imaging::decode_mem(b, None).and_then(|px| p.bitmap(&px)).ok();
            self.logo = load(include_bytes!("../assets/logo-transparent.png"));
            self.icon = load(include_bytes!("../../assets/logo.png"));
            self.art = load(include_bytes!("../assets/decor.png"));
            drop(p);
            self.cv = Some(cv);
        }
        let cv = self.cv.take()?;
        let mut ui = std::mem::take(&mut self.ui);
        let dt = self.last.elapsed().as_secs_f32().min(if ui.moving { 0.05 } else { 0.016 });
        self.last = Instant::now();
        ui.begin(dt);
        let rc = RECT { left: 0, top: 0, right: pw, bottom: ph };
        let mut p = P::new(&cv.kit, &cv.fonts);
        let done = unsafe {
            cv.rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let bound = cv.rt.BindDC(cv.dc, &rc);
            cv.rt.BeginDraw();
            cv.rt.Clear(Some(&rgba(0, 0.0)));
            self.draw(&mut ui, &mut p);
            cv.rt.EndDraw(None, None).is_ok() && bound.is_ok()
        };
        drop(p);
        ui.end();
        let moving = ui.moving;
        self.ui = ui;
        if !done {
            return None;
        }
        unsafe {
            let screen = GetDC(None);
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
            let _ = UpdateLayeredWindow(
                self.hwnd, Some(screen), None, Some(&SIZE { cx: pw, cy: ph }), Some(cv.dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA,
            );
            ReleaseDC(None, screen);
        }
        self.cv = Some(cv);
        Some(moving)
    }

    // ------------------------------------------------------------ dessin

    fn draw(&mut self, ui: &mut Ui, p: &mut P) {
        p.shadow(r(M, M, W, H), 16.0, M - 6.0, 0.6);
        p.space(1.0, M, M);
        let b = r(0.0, 0.0, W, H);
        if let Some(a) = &self.art {
            p.image(a, b, b, 16.0, 1.0);
        }
        p.stroke_brand(b, 16.0, 1.4);

        // Barre de titre
        if let Some(i) = &self.icon {
            let q = r(19.0, 11.0, 26.0, 26.0);
            p.image(i, q, q, 6.0, 1.0);
        }
        let t = if self.removing { "Zonshot - Désinstallation" } else { "Zonshot - Installateur" };
        p.text(t, r(60.0, 0.0, 400.0, TOP - 1.0), 16.0, 400, Al::L, fg());
        for (i, ic) in [Ic::Min, Ic::Close].into_iter().enumerate() {
            let q = r(W - 124.0 + i as f32 * 60.0, 5.0, 56.0, TOP - 10.0);
            if ui.icon_button(p, sub(id("w"), i as u64), q, ic, rgb(0xD5DBF5), false) {
                self.todo.push(if i == 0 { Do::Minimize } else { Do::Close });
            }
        }

        // Panneau de gauche
        if let Some(l) = &self.logo {
            p.image_plain(l, r(61.0, 135.0, 174.0, 169.0), 1.0, false);
        }
        p.text("Zonshot", r(0.0, 316.0, LEFT, 62.0), 47.0, 700, Al::M, rgb(0xFFFFFF));
        p.text("Capture ta zone en un clic", r(0.0, 380.0, LEFT, 32.0), 19.0, 400, Al::M, rgb(0xC3C6F2));

        let t = ui.since(self.t0, 0.0, 260.0);
        p.with(t, |p| match self.page.clone() {
            Page::Setup => self.setup(ui, p),
            Page::Remove => self.remove(ui, p),
            Page::Working => self.working(ui, p),
            Page::Done => self.done(ui, p),
            Page::Failed(f) => self.failed(ui, p, &f),
        });
        self.footer(ui, p);
        self.terms(ui, p);
        p.space(1.0, 0.0, 0.0);
    }

    fn head(&self, p: &P, a: &str, brand: &str, line: &str) {
        let y = 80.0;
        let w = p.width(a, 41.0, 700);
        p.text(a, r(X, y, w + 4.0, 66.0), 41.0, 700, Al::L, rgb(0xF4F5FF));
        if !brand.is_empty() {
            let bw = p.width(brand, 41.0, 700);
            p.text_brand(brand, r(X + w, y, bw + 2.0, 66.0), 41.0, 700);
        }
        p.text(line, r(X, 146.0, W - X - 40.0, 34.0), 20.5, 400, Al::L, MUTED);
    }

    fn check(&mut self, ui: &mut Ui, p: &mut P, name: &str, y: f32, on: bool) -> bool {
        let b = r(X + 3.0, y, 24.0, 24.0);
        let w = p.width(name, 16.5, 400);
        let me = id(name);
        let q = ui.zone(r(b.x - 4.0, y - 4.0, w + 60.0, 32.0), me, true);
        let hv = ui.anim(sub(me, 1), q.hover as u8 as f32, 120.0);
        let t = ui.anim(sub(me, 2), on as u8 as f32, 150.0);
        p.fill(b, 6.0, rgba(0x1A2150, 0.6));
        p.stroke(b, 6.0, 1.4, blend(rgba(0x7E86FF, 0.5), rgba(0xA9B0FF, 0.95), hv));
        p.with(t, |p| {
            p.fill(b, 6.0, rgb(0x7A3BFF));
            p.with(0.55, |p| p.fill_brand(b, 6.0));
            p.icon(Ic::Check, b.mid(), 18.0, fg());
        });
        p.text(name, r(b.right() + 20.0, y - 4.0, w + 10.0, 31.0), 16.5, 400, Al::L, blend(MUTED, fg(), hv));
        if ui.focused(me) {
            p.stroke(b.grow(3.0), 9.0, 2.0, accent());
        }
        q.clicked
    }

    fn cards(&self, p: &P) {
        let items: [(f32, f32, &str, &str); 3] =
            [(341.0, 191.0, "Capture rapide", "En un clic"), (546.0, 209.0, "Ultra léger", "Peu de ressources"), (769.0, 197.0, "Haute qualité", "En PNG")];
        for (i, (x, w, a, b)) in items.into_iter().enumerate() {
            let c = r(x, 222.0, w, 77.0);
            p.fill(c, 13.0, rgba([0x20123F, 0x151538, 0x0E1C40][i], 0.8));
            p.stroke(c, 13.0, 1.0, rgba(0x7F8CFF, 0.2));
            let m = (x + 34.0, c.mid().1);
            match i {
                0 => art::bolt(p, m, 36.0),
                1 => art::feather(p, (m.0 + 4.0, m.1), 36.0),
                _ => art::gem(p, (m.0 + 4.0, m.1), 36.0),
            }
            let tx = x + if i == 0 { 67.0 } else { 76.0 };
            p.text(a, r(tx, 239.0, w - 70.0, 23.0), 15.5, 600, Al::L, fg());
            p.text(b, r(tx, 261.0, w - 70.0, 20.0), 14.0, 400, Al::L, MUTED);
        }
    }

    fn setup(&mut self, ui: &mut Ui, p: &mut P) {
        self.head(p, "Bienvenue sur ", "Zonshot", "Un logiciel de capture d'écran moderne et performant");
        self.cards(p);
        art::folder(p, (X + 14.0, 356.0), 27.0);
        p.text("Dossier d'installation", r(X + 45.0, 342.0, 300.0, 28.0), 16.5, 600, Al::L, fg());
        let mut t = std::mem::take(&mut self.path);
        let f = r(X + 3.0, 377.0, 471.0, 45.0);
        if ui.field(p, id("path"), f, &mut t, "C:\\Program Files\\Zonshot", None, self.hwnd) {
            self.path_err = "";
        }
        p.stroke(f, 10.0, 1.2, rgba(0x7C7BFF, 0.45));
        self.path = t;
        if ui.button(p, id("browse"), r(X + 487.0, 377.0, 140.0, 45.0), Some(Ic::Folder), "Parcourir...", Btn::Plain) {
            self.todo.push(Do::Browse);
        }
        p.stroke(r(X + 487.0, 377.0, 140.0, 45.0), 10.0, 1.2, rgba(0x7C9BFF, 0.38));
        if !self.path_err.is_empty() {
            p.text(self.path_err, r(X + 3.0, 423.0, 620.0, 22.0), 13.0, 400, Al::L, warn());
        }
        if self.check(ui, p, "Créer un raccourci sur le Bureau", 449.0, self.icon_on) {
            self.icon_on ^= true;
        }
        if self.check(ui, p, "Démarrer Zonshot après l'installation", 484.0, self.launch) {
            self.launch ^= true;
        }
    }

    fn remove(&mut self, ui: &mut Ui, p: &mut P) {
        self.head(p, "Désinstaller ", "Zonshot", "Le programme et ses raccourcis seront retirés");
        let y = 226.0;
        let h = p.para(
            "Tes captures restent dans leur dossier, corbeille comprise. Tes favoris, collections et réglages sont gardés aussi, au cas où tu réinstalles Zonshot.",
            X, y, 600.0, 16.0, MUTED,
        );
        p.text(&self.target.display().to_string(), r(X, y + h + 16.0, 600.0, 26.0), 15.0, 600, Al::L, fg());
        if self.check(ui, p, "Supprimer aussi les réglages, favoris et collections", y + h + 66.0, self.settings) {
            self.settings ^= true;
        }
    }

    fn working(&mut self, ui: &mut Ui, p: &mut P) {
        let (a, l) = if self.removing { ("Désinstallation", "Encore un instant") } else { ("Installation", "Encore un instant") };
        self.head(p, a, "", l);
        let v = ui.anim_from(id("bar"), 0.0, self.step.0, 260.0);
        p.text(self.step.1, r(X, 280.0, 500.0, 30.0), 17.0, 600, Al::L, fg());
        p.text(&format!("{} %", (v * 100.0).round()), r(X + 427.0, 280.0, 200.0, 30.0), 16.0, 400, Al::Rt, MUTED);
        let b = r(X, 322.0, 627.0, 10.0);
        p.fill(b, 5.0, rgba(0x6E7BFF, 0.2));
        p.fill_brand(r(b.x, b.y, (b.w * v).max(10.0), b.h), 5.0);
        if self.step.0 > 0.25 && self.step.0 < 0.75 {
            p.para("Windows peut te demander d'autoriser l'opération.", X, 352.0, 600.0, 14.0, MUTED);
        }
    }

    fn done(&mut self, ui: &mut Ui, p: &mut P) {
        let m = (X + 42.0, 282.0);
        let t = ui.since(self.t0, 80.0, 420.0);
        p.circle(m, 38.0 * t, None, rgba(0x8B2CF5, 0.22));
        p.with(t, |p| {
            p.stroke_brand(r(m.0 - 38.0, m.1 - 38.0, 76.0, 76.0), 38.0, 3.0);
            p.icon(Ic::Check, m, 44.0, fg());
        });
        if self.removing {
            self.head(p, "Zonshot est ", "désinstallé", "Tes captures n'ont pas bougé");
            p.para("Tu peux fermer cette fenêtre.", X + 104.0, 270.0, 500.0, 17.0, MUTED);
            return;
        }
        self.head(p, "Zonshot est ", "prêt", if self.launch { "Il se lance dès que tu cliques sur Terminer" } else { "Tu le trouveras dans le menu Démarrer" });
        p.para("Appuie sur F8, dessine une zone, relâche. Ta capture est enregistrée et copiée.", X + 104.0, 258.0, 500.0, 17.0, fg());
        p.para("Pour le retirer un jour, passe par les applications dans les paramètres de Windows.", X, 372.0, 610.0, 14.5, MUTED);
    }

    fn failed(&mut self, ui: &mut Ui, p: &mut P, f: &Fail) {
        self.head(p, if self.removing { "Désinstallation en pause" } else { "Installation en pause" }, "", "Rien n'a été abîmé");
        let _ = ui;
        p.icon(Ic::Warn, (X + 18.0, 246.0), 36.0, warn());
        p.para(&f.text(), X + 54.0, 230.0, 560.0, 17.0, fg());
    }

    fn footer(&mut self, ui: &mut Ui, p: &mut P) {
        art::bolt(p, (51.0, 581.0), 33.0);
        p.text(&format!("Version {}", setup::VERSION), r(82.0, 558.0, 180.0, 24.0), 15.5, 400, Al::L, rgb(0xC9CDF3));
        p.text("Gratuit · Rapide · Léger", r(82.0, 580.0, 180.0, 20.0), 12.8, 400, Al::L, MUTED);
        let free = self.terms.is_none();
        let (no, yes) = (r(655.0, 557.0, 138.0, 50.0), r(806.0, 557.0, 168.0, 50.0));
        if self.page == Page::Setup {
            p.icon(Ic::Info, (272.0, 581.0), 17.0, rgb(0x6F8BFF));
            let a = "En installant Zonshot, vous acceptez nos ";
            let l = "conditions d'utilisation.";
            let (aw, lw) = (p.width(a, 11.8, 400), p.width(l, 11.8, 400));
            p.text(a, r(289.0, 570.0, aw + 4.0, 22.0), 11.8, 400, Al::L, MUTED);
            let b = r(289.0 + aw, 570.0, lw + 2.0, 22.0);
            let me = id("terms");
            let q = ui.zone(b, me, true);
            let hv = ui.anim(sub(me, 1), q.hover as u8 as f32, 110.0);
            p.text(l, b, 11.8, 400, Al::L, blend(rgb(0x2BC4F3), fg(), hv));
            p.fill(r(b.x, b.bottom() - 3.0, lw * hv, 1.0), 0.0, rgb(0x2BC4F3));
            if ui.focused(me) {
                p.stroke(b.grow(3.0), 5.0, 2.0, accent());
            }
            if q.clicked {
                self.terms = Some(Instant::now());
            }
        }
        let enter = free && ui.key(0x0D, 0) && (ui.focus == 0 || ui.focus == id("path"));
        match &self.page {
            Page::Setup | Page::Remove => {
                if ui.button(p, id("no"), no, None, "Annuler", Btn::Plain) {
                    self.todo.push(Do::Close);
                }
                p.stroke(no, 10.0, 1.2, rgba(0x7C9BFF, 0.38));
                let l = if self.removing { "Désinstaller" } else if self.update { "Mettre à jour" } else { "Installer" };
                let kind = if self.removing { Btn::Danger } else { Btn::Main };
                let icon = !self.removing && !self.update;
                let hit = ui.button(p, id("yes"), yes, None, if icon { "" } else { l }, kind);
                if icon {
                    let w = p.width(l, 18.0, 600) + 32.0;
                    let x = yes.x + (yes.w - w) / 2.0;
                    art::download(p, (x + 11.0, 581.0), 21.0, fg());
                    p.text(l, r(x + 32.0, yes.y, 120.0, 49.0), 18.0, 600, Al::L, fg());
                }
                if hit || enter {
                    self.todo.push(Do::Go);
                }
            }
            Page::Working => {}
            Page::Done => {
                if ui.button(p, id("end"), yes, None, "Terminer", Btn::Main) || enter {
                    self.todo.push(Do::Close);
                }
            }
            Page::Failed(_) => {
                if ui.button(p, id("back"), no, None, if self.removing { "Fermer" } else { "Retour" }, Btn::Plain) {
                    if self.removing {
                        self.todo.push(Do::Close);
                    } else {
                        self.set(Page::Setup);
                    }
                    ui.moving = true;
                }
                if ui.button(p, id("again"), yes, None, "Réessayer", Btn::Main) || enter {
                    self.todo.push(Do::Go);
                }
            }
        }
        if free && ui.key(0x1B, 0) && self.page != Page::Working {
            self.todo.push(Do::Close);
        }
    }

    fn terms(&mut self, ui: &mut Ui, p: &mut P) {
        let Some(t0) = self.terms else { return };
        let t = ui.since(t0, 0.0, 180.0);
        let all = r(0.0, 0.0, W, H);
        let out = ui.block(all, id("t-out"));
        p.fill(all, 16.0, rgba(0x03040C, 0.72 * t));
        let b = r(150.0, 74.0 + (1.0 - t) * 12.0, 700.0, 476.0);
        ui.zone(b, id("t-in"), false);
        let mut close = out.clicked || ui.key(0x1B, 0) || ui.focus == 0 && ui.key(0x0D, 0) && t > 0.5;
        p.with(t, |p| {
            p.shadow(b, 16.0, 24.0, 0.6);
            p.fill(b, 16.0, rgb(0x111833));
            p.stroke(b, 16.0, 1.0, rgba(0x8C9BFF, 0.35));
            p.text("Conditions d'utilisation", r(b.x + 32.0, b.y + 22.0, 500.0, 36.0), 21.0, 600, Al::L, fg());
            let mut y = b.y + 70.0;
            for s in TERMS.split("\n\n") {
                y += p.para(s.trim(), b.x + 32.0, y, b.w - 64.0, 13.8, rgb(0xC5CCEA)) + 9.0;
            }
            close |= ui.button(p, id("t-ok"), r(b.right() - 32.0 - 120.0, b.bottom() - 58.0, 120.0, 40.0), None, "Fermer", Btn::Main);
        });
        if close {
            self.terms = None;
            ui.focus = 0;
            ui.moving = true;
        }
    }
}

// ------------------------------------------------------------------ messages

extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let at = || {
            let k = with(|a| a.k).unwrap_or(1.0);
            ((lp.0 & 0xFFFF) as i16 as f32 / k - M, (lp.0 >> 16 & 0xFFFF) as i16 as f32 / k - M)
        };
        match m {
            WM_TIMER => redraw(),
            WM_STEP => {
                for n in std::mem::take(&mut *NEWS.lock().unwrap()) {
                    let end = n.is_err();
                    with(|a| match n {
                        Ok(s) => a.step = s,
                        Err(None) => a.set(Page::Done),
                        Err(Some(f)) => a.set(Page::Failed(f)),
                    });
                    if end {
                        if with(|a| a.auto && a.page == Page::Done) == Some(true) {
                            // Fermer lance la nouvelle version.
                            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                        // Le résultat passe devant : Zonshot a pu recouvrir l'installateur.
                        let keep = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
                        let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, keep);
                        let _ = SetWindowPos(h, Some(HWND_NOTOPMOST), 0, 0, 0, 0, keep);
                        let _ = SetForegroundWindow(h);
                    }
                }
                redraw();
            }
            WM_NCHITTEST => {
                let mut p = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: (lp.0 >> 16 & 0xFFFF) as i16 as i32 };
                let _ = ScreenToClient(h, &mut p);
                let k = with(|a| a.k).unwrap_or(1.0);
                let q = (p.x as f32 / k - M, p.y as f32 / k - M);
                let bar = (0.0..TOP).contains(&q.1) && with(|a| a.ui.hit(q) == 0) == Some(true);
                return LRESULT(if bar { HTCAPTION } else { HTCLIENT } as isize);
            }
            WM_MOUSEMOVE => {
                let p = at();
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
                let go = with(|a| {
                    a.ui.mouse = p;
                    let hot = a.ui.hit(p);
                    std::mem::replace(&mut a.ui.hot, hot) != hot
                });
                if go == Some(true) {
                    redraw();
                }
            }
            WM_MOUSELEAVE => {
                with(|a| {
                    a.ui.mouse = (-1.0, -1.0);
                    a.ui.hot = 0;
                });
                redraw();
            }
            WM_LBUTTONDOWN => {
                let p = at();
                SetCapture(h);
                with(|a| {
                    let u = &mut a.ui;
                    u.mouse = p;
                    u.hot = u.hit(p);
                    u.active = u.hot;
                    u.kbd = false;
                    u.focus = if u.fields.iter().any(|f| f.0 == u.hot) { u.hot } else { 0 };
                });
                redraw();
            }
            WM_LBUTTONUP => {
                let p = at();
                with(|a| {
                    let u = &mut a.ui;
                    u.mouse = p;
                    u.hot = u.hit(p);
                    if u.active == u.hot {
                        u.clicked = u.active;
                    }
                    u.active = 0;
                });
                let _ = ReleaseCapture();
                redraw();
            }
            WM_CAPTURECHANGED => {
                with(|a| a.ui.active = 0);
            }
            WM_KEYDOWN => {
                let (vk, mods) = (wp.0 as u32, sys::current_mods());
                with(|a| if vk == 0x09 { a.ui.tab(mods & 4 != 0) } else { a.ui.keys.push((vk, mods)) });
                redraw();
            }
            WM_CHAR => {
                if let Some(c) = char::from_u32(wp.0 as u32).filter(|c| !c.is_control()) {
                    with(|a| if a.ui.typing() { a.ui.chars.push(c) });
                    redraw();
                }
            }
            WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
                let t = with(|a| a.ui.cursor == Cur::Text).unwrap_or(false);
                if let Ok(c) = LoadCursorW(None, if t { IDC_IBEAM } else { IDC_ARROW }) {
                    SetCursor(Some(c));
                }
                return LRESULT(1);
            }
            WM_DPICHANGED => return LRESULT(0),
            WM_CLOSE => {
                // Zonshot s'ouvre à la fermeture : lancé avant, il cacherait l'écran final.
                if let Some(Some(d)) = with(|a| (a.page == Page::Done && !a.removing && a.launch).then(|| a.target.clone())) {
                    setup::start(&d.join("Zonshot.exe"));
                }
                // Mise à jour abandonnée : la version en place se relance, pour garder le raccourci clavier.
                if with(|a| a.auto && a.page != Page::Done && a.page != Page::Working) == Some(true) && FindWindowW(w!("ZonshotMain"), None).is_err() {
                    if let Some(d) = setup::installed() {
                        setup::start(&d.join("Zonshot.exe"));
                    }
                }
                // Une copie en cours se termine toujours.
                if with(|a| a.page == Page::Working) != Some(true) {
                    let _ = DestroyWindow(h);
                }
            }
            WM_DESTROY => {
                APP.with(|a| {
                    if let Ok(mut a) = a.try_borrow_mut() {
                        *a = None;
                    }
                });
                PostQuitMessage(0);
            }
            _ => return DefWindowProcW(h, m, wp, lp),
        }
        LRESULT(0)
    }
}
