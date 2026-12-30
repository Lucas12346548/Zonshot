//! Zonshot : capture d'écran légère pour Windows 10 et 11.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod anim;
mod app;
mod capture;
mod clipboard;
mod clips;
mod config;
mod drop;
mod film;
mod editor;
mod format;
mod gfx;
mod cloud;
mod ocr;
mod keyviz;
mod convert;
mod monteur;
mod ffmpeg;
mod shellmenu;
mod son;
mod studio;
mod drive;
mod onedrive;
mod dropbox;
mod host;
mod imaging;
mod library;
mod look;
mod menu;
mod moteur;
mod obs;
mod pages;
mod link;
mod panels;
mod presse;
mod mpv;
mod player;
mod wallpaper;
mod reel;
mod resident;
mod store;
mod screens;
mod sys;
mod toast;
mod tray;
mod ui;
mod update;
mod video;
mod worker;
mod youtube;

/// Tests seulement : compte la mémoire réellement réservée par Zonshot, pour repérer une fuite.
#[cfg(feature = "e2e")]
mod count {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
    pub static BYTES: AtomicIsize = AtomicIsize::new(0);
    pub static BLOCKS: AtomicIsize = AtomicIsize::new(0);
    pub static PEAK: AtomicIsize = AtomicIsize::new(0);
    pub struct Counting;
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            let now = BYTES.fetch_add(l.size() as isize, Relaxed) + l.size() as isize;
            PEAK.fetch_max(now, Relaxed);
            BLOCKS.fetch_add(1, Relaxed);
            System.alloc(l)
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            BYTES.fetch_sub(l.size() as isize, Relaxed);
            BLOCKS.fetch_sub(1, Relaxed);
            System.dealloc(p, l)
        }
    }
    static FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static DRAW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    /// Une ligne par seconde où quelque chose a été dessiné : images, temps moyen de préparation, processeur du processus.
    pub fn frame(us: u64) {
        use std::io::Write;
        use std::sync::Mutex;
        use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        static LAST: Mutex<Option<(std::time::Instant, u64)>> = Mutex::new(None);
        let Some(to) = std::env::var_os("ZONSHOT_IMAGES") else { return };
        FRAMES.fetch_add(1, Relaxed);
        DRAW.fetch_add(us, Relaxed);
        let cpu = unsafe {
            let (mut a, mut b, mut k, mut u) = Default::default();
            let _ = GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u);
            let f = |t: windows::Win32::Foundation::FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
            (f(k) + f(u)) / 10
        };
        let mut l = LAST.lock().unwrap();
        let now = std::time::Instant::now();
        let Some((t, c)) = *l else {
            *l = Some((now, cpu));
            return;
        };
        let el = now.duration_since(t).as_micros() as u64;
        if el >= 1_000_000 {
            let n = FRAMES.swap(0, Relaxed);
            let d = DRAW.swap(0, Relaxed);
            if let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(to) {
                let _ = writeln!(f, "{:.1} img/s, dessin {} us, processeur {} % d'un coeur", n as f64 * 1e6 / el as f64, d / n.max(1), (cpu - c) * 100 / el);
            }
            *l = Some((now, cpu));
        }
    }
    #[global_allocator]
    static A: Counting = Counting;
    pub fn report(who: &str) {
        use std::io::Write;
        use windows::Win32::System::Threading::{GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS, GR_USEROBJECTS};
        let (g, u) = unsafe { (GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS), GetGuiResources(GetCurrentProcess(), GR_USEROBJECTS)) };
        let Some(to) = std::env::var_os("ZONSHOT_COMPTEURS") else { return };
        if let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(to) {
            let _ = writeln!(f, "{who} {} Ko, pic {} Ko, {} blocs, gdi {g}, user {u}", BYTES.load(Relaxed) / 1024, PEAK.load(Relaxed) / 1024, BLOCKS.load(Relaxed));
            PEAK.store(BYTES.load(Relaxed), Relaxed);
        }
    }
}

use app::{App, Cmd, Page, Pending};
use config::{Config, Notify};
use format::Format;
use std::cell::RefCell;
use std::path::PathBuf;
use store::Link;
use sys::Hotkey;
use toast::{Act, Film, Kind, Toast, Toasts};
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use worker::{Msg, WM_WORK};

const TIMER_IDLE: usize = 3;
/// Fin d'un message affiché dans la fenêtre.
const TIMER_NOTE: usize = 4;
/// Mesure de la mémoire, seulement quand la page « À propos » est ouverte.
const TIMER_MEM: usize = 5;
/// Image suivante d'un GIF ouvert en grand.
const TIMER_PLAY: usize = 6;
/// Fenêtre ouverte sans rien dessiner depuis un moment : elle rend sa mémoire.
const TIMER_REST: usize = 7;
/// État de l'enregistrement, seulement quand une page de la vidéo est ouverte.
const TIMER_VIDEO: usize = 8;
static RESTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Un ordre du gardien attend d'être traité.
const WM_ORDER: u32 = WM_APP + 5;

thread_local! {
    /// Réveil de la prochaine image d'une animation, et s'il est armé.
    static PACE: std::cell::Cell<Option<HANDLE>> = const { std::cell::Cell::new(None) };
    static NEXT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Début du dernier dessin.
    static DRAWN: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static ORDERS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static CLOSING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Accès à l'état. Renvoie `None` si un appel Windows nous rappelle pendant qu'il est déjà utilisé.
fn with<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

fn main_hwnd() -> HWND {
    with(|a| a.hwnd).unwrap_or_default()
}

/// Affiche une notification, si les réglages le permettent.
/// Coupée, elle devient un court message dans la fenêtre de Zonshot, et rien du tout si la fenêtre est fermée.
fn toast(t: Toast) {
    let h = main_hwnd();
    let open = unsafe { IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() };
    let note = with(|a| {
        let ok = match a.cfg.notify {
            _ if t.film.is_some() => a.cfg.film_card,
            Notify::All => true,
            Notify::Errors => matches!(t.kind, Kind::Warn | Kind::Error),
            Notify::Off => false,
        };
        if ok {
            // Une notification ne doit pas se retrouver dans la vidéo.
            // `ZONSHOT_PHOTO` : l'essai automatique doit pouvoir la photographier.
            if a.cfg.video.on && std::env::var_os("ZONSHOT_PHOTO").is_none() {
                unsafe {
                    for h in a.toasts.windows() {
                        let _ = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE);
                    }
                }
            }
            a.toasts.push(t);
            return false;
        }
        if open && t.progress.is_none() {
            a.note = Some((t.kind, t.title, t.body, std::time::Instant::now()));
        }
        open
    });
    if note == Some(true) {
        unsafe { SetTimer(Some(h), TIMER_NOTE, app::NOTE_MS, None) };
        repaint(false);
    }
}

fn main() {
    unsafe {
        // Le menu clic droit lance Zonshot depuis le dossier ouvert : aucune bibliothèque ne doit venir de là.
        let _ = windows::Win32::System::LibraryLoader::SetDllDirectoryW(w!(""));
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let has = |a: &str| std::env::args().any(|x| x == a);
        // Recherche et téléchargement d'une mise à jour, sans fenêtre.
        if has("--maj-verifier") {
            std::process::exit(update::run_check());
        }
        if has("--maj-installer") {
            std::process::exit(update::run_install());
        }
        if has("--moteur-installer") {
            std::process::exit(moteur::run_install());
        }
        // Conversion d'un fichier depuis le menu clic droit, sans fenêtre.
        if has("--convertir") {
            let a: Vec<String> = std::env::args().skip(2).collect();
            std::process::exit(convert::run_cli(&a));
        }
        // Essais : écrit la vidéo telle qu'elle part chez l'hébergeur.
        #[cfg(feature = "e2e")]
        if has("--web-essai") {
            let v: Vec<PathBuf> = std::env::args().skip(2).map(PathBuf::from).collect();
            let old = std::fs::read(&v[0]).unwrap();
            let Some((mut out, rest)) = clips::web_ready(&v[0]) else { std::process::exit(2) };
            rest.iter().for_each(|(a, n)| out.extend(&old[*a as usize..(*a + *n) as usize]));
            std::fs::write(&v[1], out).unwrap();
            return;
        }
        // Essais : 90 notifications de suite, et la mémoire du programme toutes les 30.
        #[cfg(feature = "e2e")]
        if has("--notif-essai") {
            let mut out = String::new();
            let mut t = toast::Toasts::new(HWND::default());
            t.still = true;
            for i in 0..=90 {
                t.push(toast::Toast::new("essai", toast::Kind::Link, "Lien copié !", "Colle-le avec Ctrl + V."));
                t.clear();
                t.tick();
                if i % 30 == 0 {
                    out += &format!("{}\n", gfx::private_bytes() / 1024);
                }
            }
            std::fs::write(std::env::args().nth(2).unwrap(), out).unwrap();
            return;
        }
        if has("--video-essai") {
            std::process::exit(video::run_test());
        }
        if has("--video") {
            video::run(&std::env::args().skip(2).collect::<Vec<_>>());
            return;
        }
        if has("--gif") {
            film::run();
            return;
        }
        if has("--menu") {
            menu::run(&std::env::args().skip(2).collect::<Vec<_>>());
            return;
        }
        if has("--ui") {
            // Lancé par le gardien : galerie, éditeur et notifications.
            if link::core().is_some() {
                // Aussi nécessaire pour recevoir des fichiers déposés.
                let _ = OleInitialize(None);
                let _ = run();
            }
            return;
        }
        let _mutex = CreateMutexW(None, false, w!("Local\\ZonshotInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Déjà lancé : on affiche la fenêtre existante.
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            link::post_core(link::CORE_SHOW, 0);
            return;
        }
        if resident::run(has("--autostart")).is_err() {
            MessageBoxW(None, w!("Zonshot n'a pas pu démarrer."), w!("Zonshot"), MB_ICONERROR);
        }
    }
}

unsafe fn run() -> windows::core::Result<()> {
    let inst: HINSTANCE = GetModuleHandleW(None)?.into();
    let base = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        hInstance: inst,
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        ..Default::default()
    };
    RegisterClassExW(&WNDCLASSEXW {
        style: CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(main_proc),
        hIcon: tray::icon(SM_CXICON),
        hIconSm: tray::icon(SM_CXSMICON),
        lpszClassName: link::UI_CLASS,
        ..base
    });
    RegisterClassExW(&WNDCLASSEXW {
        lpfnWndProc: Some(toast_proc),
        hCursor: LoadCursorW(None, IDC_HAND)?,
        lpszClassName: toast::CLASS,
        ..base
    });

    let k = GetDpiForSystem() as f32 / 96.0;
    let mut wa = RECT::default();
    let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    let (aw, ah) = (wa.right - wa.left, wa.bottom - wa.top);
    let (ww, wh) = (((1200.0 * k) as i32).min(aw), ((780.0 * k) as i32).min(ah));
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        link::UI_CLASS,
        w!("Zonshot"),
        WS_OVERLAPPEDWINDOW,
        wa.left + (aw - ww) / 2,
        wa.top + (ah - wh) / 2,
        ww,
        wh,
        None,
        None,
        Some(inst),
        None,
    )?;
    let small = || CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        toast::CLASS,
        w!("Zonshot"),
        WS_POPUP,
        0,
        0,
        1,
        1,
        None,
        None,
        Some(inst),
        None,
    );
    let (thwnd, fhwnd) = (small()?, small()?);
    let on = windows::core::BOOL(1);
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as *const _, 4);

    worker::attach(hwnd);
    let cfg = Config::load();
    let mut a = App::new(hwnd, cfg, Toasts::new(thwnd).with_film(fhwnd));
    a.dpi = GetDpiForWindow(hwnd).max(96) as f32;
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    a.size = (rc.right as u32, rc.bottom as u32);
    APP.with(|c| *c.borrow_mut() = Some(a));
    // Applique le cadre personnalisé.
    let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);

    drop::attach(hwnd, dragged);
    worker::spawn(drop::clean_temp);
    // Recharge la connexion Google Drive gardée, sans bloquer le démarrage.
    if drive::is_connected() {
        worker::spawn(|| {
            let _ = drive::resume_saved();
        });
    }
    // Pareil pour OneDrive.
    if onedrive::is_connected() {
        worker::spawn(|| {
            let _ = onedrive::resume_saved();
        });
    }
    // Pareil pour Dropbox.
    if dropbox::is_connected() {
        worker::spawn(|| {
            let _ = dropbox::resume_saved();
        });
    }
    after();
    // Essais : ouvre tout de suite le lecteur sur une vidéo, pour la capture d'écran.
    #[cfg(feature = "e2e")]
    if let Some(p) = std::env::var_os("ZONSHOT_AUTOPLAY") {
        with(|a| a.welcome = None);
        video(clips::Do::Play(std::path::PathBuf::from(p)));
    }
    link::post_core(link::CORE_READY, hwnd.0 as usize);
    SetTimer(Some(hwnd), TIMER_IDLE, 400, None);

    let mut m = MSG::default();
    loop {
        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
            if m.message == WM_QUIT {
                return Ok(());
            }
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        // Endormi jusqu'au prochain message, ou jusqu'à la prochaine image d'une animation.
        let next = PACE.get().filter(|_| NEXT.get());
        let on = next.as_slice();
        if MsgWaitForMultipleObjectsEx(Some(on), windows::Win32::System::Threading::INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE) == WAIT_OBJECT_0 && next.is_some() {
            NEXT.set(false);
            repaint(false);
        }
    }
}

/// Une image toutes les 13 ms au plus vite. Sans cette limite, une animation suivait la fréquence de l'écran :
/// sur un écran à 240 Hz, elle dessinait quatre fois trop d'images et occupait un cœur entier du processeur.
const FRAME: std::time::Duration = std::time::Duration::from_micros(13_000);

/// Demande l'image suivante d'une animation, à son heure.
fn pace(h: HWND, start: std::time::Instant) {
    use windows::Win32::System::Threading::*;
    let left = FRAME.saturating_sub(start.elapsed());
    unsafe {
        if PACE.get().is_none() {
            let fine = CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0);
            PACE.set(fine.or_else(|_| CreateWaitableTimerExW(None, None, 0, TIMER_ALL_ACCESS.0)).ok());
        }
        // Durée négative : à partir de maintenant, en dixièmes de microseconde.
        let at = -(left.as_nanos() as i64 / 100).max(1);
        match PACE.get() {
            Some(t) if !left.is_zero() && SetWaitableTimer(t, &at, 0, None, None, false).is_ok() => NEXT.set(true),
            _ => {
                let _ = InvalidateRect(Some(h), None, false);
            }
        }
    }
}

// ------------------------------------------------------------------ fenêtre

fn repaint(now: bool) {
    let h = main_hwnd();
    unsafe {
        let _ = InvalidateRect(Some(h), None, false);
        if now {
            let _ = UpdateWindow(h);
        }
    }
}

fn show(page: Option<Page>) {
    let h = main_hwnd();
    with(|a| {
        if let Some(p) = page {
            a.set_page(p);
        }
        a.wake();
    });
    unsafe {
        let _ = ShowWindow(h, if IsIconic(h).as_bool() { SW_RESTORE } else { SW_SHOW });
        let _ = SetForegroundWindow(h);
    }
    rescan();
    repaint(true);
}

fn hide() {
    unsafe {
        let _ = ShowWindow(main_hwnd(), SW_HIDE);
        SetTimer(Some(main_hwnd()), TIMER_IDLE, 400, None);
    }
    with(|a| a.sleep());
}

/// Fenêtre masquée et plus rien à faire : l'interface se ferme, et Windows récupère toute sa mémoire.
fn close_if_idle(h: HWND) {
    if unsafe { IsWindowVisible(h).as_bool() } {
        unsafe {
            let _ = KillTimer(Some(h), TIMER_IDLE);
        }
        return;
    }
    if link::core().is_none() {
        // Plus de gardien : une fenêtre masquée ne pourrait plus jamais revenir.
        let work = with(|a| a.editor.as_ref().is_some_and(|e| e.dirty())) == Some(true);
        if work {
            show(None);
        } else {
            end(h);
        }
        return;
    }
    let idle = with(|a| {
        a.uploads.is_empty()
            && a.video.load.is_none()
            && a.toasts.is_empty()
            && !a.held
            && !a.editor.as_ref().is_some_and(|e| e.dirty() || e.saving)
            // Quelques secondes de marge : des captures rapprochées gardent la même interface.
            && a.last_order.elapsed().as_millis() > if a.served { 2500 } else { 10_000 }
    });
    if idle == Some(true) && worker::jobs() == 0 && ORDERS.with(|o| o.borrow().is_empty()) {
        end(h);
    }
}

fn end(h: HWND) {
    CLOSING.set(true);
    unsafe {
        let _ = DestroyWindow(h);
    }
}

/// Ordre reçu du gardien. Les champs suivent, un par ligne.
fn order(s: &str) {
    let f: Vec<&str> = s.split('\n').collect();
    let arg = |i: usize| f.get(i).copied().unwrap_or("").to_string();
    with(|a| {
        a.served = true;
        a.last_order = std::time::Instant::now();
    });
    match f[0] {
        "show" => show(None),
        "gallery" => {
            with(|a| a.set_view(app::View::All));
            show(Some(Page::Gallery));
        }
        "settings" => show(Some(Page::Settings)),
        "clipboard" => {
            let h = main_hwnd();
            let away = unsafe { !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() || GetForegroundWindow() != h };
            with(|a| {
                a.presse.open();
                a.ui.focus = 0;
            });
            presse::reload();
            show(Some(Page::Presse));
            with(|a| {
                a.presse.quick = away;
                a.ui.focus = ui::id("pp-search");
            });
        }
        // Une copie vient d'être gardée.
        "presse" => {
            if with(|a| a.page == Page::Presse) == Some(true) {
                presse::reload();
            }
        }
        "stats" => show(Some(Page::Stats)),
        "videos" => {
            // Aussi quand la page est déjà ouverte : la liste a pu changer.
            with(|a| a.cmds.push(Cmd::Video(clips::Do::Refresh)));
            show(Some(Page::Videos));
        }
        "filme" => {
            read_video();
            let k = with(|a| a.cfg.video.rec_key.label()).unwrap_or_default();
            // Sans son : il se retrouverait au début de la vidéo.
            toast(Toast { film: Some(Film::Start), ..Toast::new("film", Kind::Ok, "Enregistrement lancé", &format!("{k} pour arrêter.")) });
        }
        "film" | "clip" => {
            read_video();
            let (path, replay, ms) = (PathBuf::from(arg(1)), f[0] == "clip", arg(2).parse().unwrap_or(0));
            if with(|a| a.page == Page::Videos) == Some(true) {
                with(|a| a.cmds.push(Cmd::Video(clips::Do::Refresh)));
            }
            worker::heavy(move || {
                let thumb = format::decode_thumb(&path, (184, 128)).ok();
                worker::post(Msg::Filmed { path, replay, ms, thumb });
            });
        }
        "novideo" => {
            read_video();
            let mut t = Toast::new("film", Kind::Error, "Vidéo", &arg(1));
            t.buttons = vec![("Réglages", Act::VideoSettings)];
            t.secs = 9.0;
            toast(t);
        }
        "view" => view(PathBuf::from(arg(1))),
        "copy" => exec(Cmd::CopyImage(PathBuf::from(arg(1)))),
        "link" => act(Act::Link(PathBuf::from(arg(1)))),
        "quit" => quit(),
        "badkey" => {
            with(|a| a.key_ok[0] = false);
            bad_key();
        }
        "majdispo" => {
            let mut t = Toast::new("maj", Kind::Ok, "Nouvelle version", &format!("Zonshot {} est disponible.", arg(1)));
            t.buttons = vec![("Installer", Act::Update)];
            t.secs = 12.0;
            toast(t);
        }
        "majok" => toast(Toast::new("maj", Kind::Ok, "Zonshot est à jour", &format!("Version {}", env!("CARGO_PKG_VERSION")))),
        "majko" => toast(Toast::new("maj", Kind::Error, "Recherche impossible", "Vérifie ta connexion Internet, puis réessaie.")),
        "majencours" => toast(Toast::new("maj", Kind::Ok, "Mise à jour", &format!("Téléchargement de Zonshot {}…", arg(1)))),
        "majrate" => toast(Toast::new("maj", Kind::Error, "Mise à jour impossible", "Le téléchargement a échoué. Réessaie plus tard.")),
        "noshot" => toast(Toast::new("shot", Kind::Error, "Capture impossible", "Windows a refusé l'accès à l'écran.")),
        "nopng" => toast(Toast::new("shot", Kind::Error, "Capture impossible", "La conversion de l'image a échoué.")),
        "nocopy" => clipboard_busy(),
        "nogif" => toast(Toast::new("gif", Kind::Error, "GIF impossible", &arg(1))),
        "gif" => {
            let (p, secs) = (PathBuf::from(arg(1)), arg(3).parse::<u64>().unwrap_or(0).div_ceil(1000));
            let size = std::fs::metadata(&p).map_or(0, |m| m.len());
            let copied = arg(2) == "1";
            let body = format!("{secs} s, {}{}", sys::pretty_size(size), if copied { ". Colle-le avec Ctrl + V." } else { "" });
            let mut t = Toast::new("gif", if arg(2) == "2" { Kind::Warn } else { Kind::Ok }, "GIF enregistré", &body);
            t.open = Some(Act::Open(p.clone()));
            t.buttons = vec![("Créer un lien", Act::Link(p.clone()))];
            t.secs = 7.0;
            toast(t);
            add_shot(&p);
        }
        "shot" => {
            let (p, state) = (PathBuf::from(arg(1)), arg(2));
            worker::heavy(move || {
                let thumb = format::decode_thumb(&p, (184, 128)).ok();
                worker::post(Msg::Shot { path: p, thumb, state });
            });
        }
        "pending" | "failed" => {
            let (p, extra, fail) = (PathBuf::from(arg(1)), arg(2), f[0] == "failed");
            worker::heavy(move || {
                let png = std::fs::read(&p).unwrap_or_default();
                let px = format::decode_file(&p, None, false).ok();
                let _ = std::fs::remove_file(&p);
                worker::post(Msg::Waiting { shot: px.map(|px| Pending { px, png }), extra, fail });
            });
        }
        _ => {}
    }
}

/// Affiche une capture en grand, sans passer par la galerie.
fn view(p: PathBuf) {
    // L'interface vient peut-être de démarrer : le dossier n'est pas encore lu.
    let shot = store::read_shot(&p);
    let ok = with(|a| {
        // Une image en cours de modification garde sa place.
        let s = shot.filter(|_| a.editor.is_none())?;
        a.search = Default::default();
        a.set_view(app::View::All);
        a.when = app::When::Any;
        if a.shot(&p).is_none() {
            a.shots.insert(0, s);
        }
        a.dialog = None;
        a.touch();
        a.view_now(p.clone());
        Some(())
    })
    .flatten();
    match ok {
        Some(()) => show(Some(Page::Gallery)),
        None => act(Act::Open(p)),
    }
}

fn bad_key() {
    let l = with(|a| a.cfg.hotkey.label()).unwrap_or_default();
    let mut t = Toast::new("hotkey", Kind::Warn, &format!("{l} est déjà pris"), "Choisis un autre raccourci.");
    t.buttons = vec![("Paramètres", Act::Settings)];
    t.secs = 8.0;
    toast(t);
}

fn rescan() {
    with(|a| {
        a.scan_no += 1;
        // Une seule lecture du dossier à la fois. Son résultat sera périmé, ce qui en relance une.
        if std::mem::replace(&mut a.scanning, true) {
            return;
        }
        let known = a.shots.iter().map(|s| (s.path.clone(), s.clone())).collect();
        worker::scan(a.scan_no, a.cfg.dir.clone(), known, a.lib.bin.clone());
    });
}

/// Exécute les actions en attente, puis demande au gardien d'appliquer le raccourci choisi.
fn after() {
    loop {
        let Some(v) = with(|a| std::mem::take(&mut a.cmds)) else { return };
        if v.is_empty() {
            break;
        }
        v.into_iter().for_each(exec);
    }
    let Some((want, have)) = with(|a| ((!a.recording).then(|| a.cfg.keys()), a.registered)) else { return };
    if want == have {
        return;
    }
    // Le raccourci est suspendu pendant qu'on en choisit un autre, puis le gardien relit les réglages.
    let said = link::ask_core(link::CORE_PAUSE, want.is_none() as usize);
    // Sans réponse, le gardien est occupé : on ne l'accuse pas d'un raccourci déjà pris.
    let bad = if said & link::KEYS != 0 && want.is_some() { said & 63 } else { 0 };
    let ok = bad & 1 == 0;
    let first = with(|a| {
        a.registered = want;
        a.key_ok = [0, 1, 2, 3, 4, 5].map(|i| bad >> i & 1 == 0);
        !std::mem::replace(&mut a.asked, true)
    });
    if !ok && want.is_some() && first == Some(false) {
        bad_key();
    }
    repaint(false);
}

fn exec(c: Cmd) {
    let h = main_hwnd();
    match c {
        Cmd::Capture => capture(link::CORE_CAPTURE),
        Cmd::Film => capture(link::CORE_FILM),
        // Une touche maintenue redemande la même copie : la première suffit.
        Cmd::CopyImage(_) if with(|a| std::mem::replace(&mut a.copying, true)) != Some(false) => {}
        Cmd::CopyImage(p) => worker::heavy(move || {
            if anim::moves(&p) {
                worker::post(Msg::FileReady(p));
                return;
            }
            let run = || {
                let data = std::fs::read(&p).ok()?;
                if format::sniff(&data) == Some(Format::Png) {
                    return Some((format::decode_file(&p, None, false).ok()?, data));
                }
                // Le presse-papiers reçoit toujours du PNG, compris partout.
                drop(data);
                let px = format::decode_file(&p, None, true).ok()?;
                let png = imaging::encode_png(&px).ok()?;
                Some((px, png))
            };
            worker::post(match run() {
                Some((px, png)) => Msg::ImageReady { px, png },
                None => Msg::ImageFailed,
            });
        }),
        Cmd::CopyPath(p) => {
            if clipboard::set_text(h, &p.to_string_lossy()) {
                toast(Toast::new("copy", Kind::Ok, "Chemin copié", &p.to_string_lossy()));
            } else {
                clipboard_busy();
            }
        }
        Cmd::Reveal(p) => {
            if p.is_dir() {
                sys::shell_open(&p.to_string_lossy());
            } else if p.exists() {
                sys::reveal(&p);
            } else if with(|a| a.cfg.dir == p) == Some(true) {
                // Dossier des captures pas encore créé.
                let _ = std::fs::create_dir_all(&p);
                sys::shell_open(&p.to_string_lossy());
            } else {
                toast(Toast::new("open", Kind::Error, "Fichier introuvable", "Il a été déplacé ou supprimé."));
                rescan();
            }
        }
        Cmd::OpenWith(p) => {
            if !sys::shell_open(&p.to_string_lossy()) {
                toast(Toast::new("open", Kind::Error, "Ouverture impossible", "Aucune application ne gère ce fichier."));
            }
        }
        Cmd::MakeLink(p) => make_link(p),
        Cmd::Send(v) => send_images(v),
        Cmd::DropTemp(v) => v.iter().filter(|p| drop::is_temp(p)).for_each(|p| {
            let _ = std::fs::remove_file(p);
        }),
        Cmd::PickImages => {
            let v = drop::pick(h);
            if !v.is_empty() {
                send_images(v);
            }
        }
        Cmd::Paste => match drop::pasted() {
            v if v.is_empty() => toast(Toast::new("paste", Kind::Warn, "Rien à coller", "Copie d'abord une image ou un fichier image.")),
            v => send_images(v),
        },
        Cmd::OpenUrl(k) => {
            if let Some(l) = with(|a| a.links.get(&k).cloned()).flatten().filter(|l| l.url.starts_with("https://")) {
                sys::shell_open(&l.url);
            }
        }
        Cmd::CopyUrl(k) => {
            if let Some(l) = with(|a| a.links.get(&k).cloned()).flatten() {
                copy_link(PathBuf::from(k), l);
            }
        }
        Cmd::Convert(p, f) => {
            let q = with(|a| a.cfg.quality).unwrap_or(92);
            worker::heavy(move || worker::post(Msg::Converted(convert(&p, f, q))));
        }
        Cmd::Measure(p) => {
            let q = with(|a| a.cfg.quality).unwrap_or(92);
            worker::heavy(move || {
                let r = format::decode_file(&p, None, true)
                    .ok()
                    .map(|px| (px.w, px.h, Format::ALL.map(|f| format::encode(&px, f, q).map_or(0, |d| d.len() as u64))));
                worker::post(Msg::Measured(p, r));
            });
        }
        Cmd::CopyLink(p) => {
            let Some(l) = with(|a| a.live_link(&p).cloned()).flatten() else { return };
            copy_link(p, l);
        }
        Cmd::DriveConnect => {
            with(|a| a.drive_busy = true);
            repaint(false);
            worker::spawn(|| worker::post(Msg::DriveAuth(drive::connect())));
        }
        Cmd::DriveDisconnect => {
            drive::disconnect();
            toast(Toast::new("gdrive", Kind::Ok, "Google Drive déconnecté", "Tes captures ne partent plus sur Drive."));
            repaint(false);
        }
        Cmd::DriveSend(p, auto) => {
            if !p.exists() {
                return;
            }
            toast(Toast::new("gdrive", Kind::Busy, "Envoi vers Google Drive", "En cours..."));
            worker::spawn(move || {
                let r = drive::send(&p);
                worker::post(Msg::DriveSent(p, auto, r));
            });
        }
        Cmd::OneDriveConnect => {
            with(|a| a.od_busy = true);
            repaint(false);
            worker::spawn(|| worker::post(Msg::OneDriveAuth(onedrive::connect())));
        }
        Cmd::OneDriveDisconnect => {
            onedrive::disconnect();
            toast(Toast::new("onedrive", Kind::Ok, "OneDrive déconnecté", "Tes captures ne partent plus sur OneDrive."));
            repaint(false);
        }
        Cmd::OneDriveSend(p, auto) => {
            if !p.exists() {
                return;
            }
            toast(Toast::new("onedrive", Kind::Busy, "Envoi vers OneDrive", "En cours..."));
            worker::spawn(move || {
                let r = onedrive::send(&p);
                worker::post(Msg::OneDriveSent(p, auto, r));
            });
        }
        Cmd::DropboxConnect => {
            with(|a| a.dbx_busy = true);
            repaint(false);
            worker::spawn(|| worker::post(Msg::DropboxAuth(dropbox::connect())));
        }
        Cmd::DropboxDisconnect => {
            dropbox::disconnect();
            toast(Toast::new("dropbox", Kind::Ok, "Dropbox déconnecté", "Tes captures ne partent plus sur Dropbox."));
            repaint(false);
        }
        Cmd::DropboxSend(p, auto) => {
            if !p.exists() {
                return;
            }
            toast(Toast::new("dropbox", Kind::Busy, "Envoi vers Dropbox", "En cours..."));
            worker::spawn(move || {
                let r = dropbox::send(&p);
                worker::post(Msg::DropboxSent(p, auto, r));
            });
        }
        Cmd::Wallpaper(p, mon) => {
            if wallpaper::set(&p, mon.as_deref()) {
                let d = if mon.is_some() { "Appliqué à l'écran choisi." } else { "Appliqué au bureau." };
                toast(Toast::new("wall", Kind::Ok, "Fond d'écran changé", d));
            } else {
                toast(Toast::new("wall", Kind::Error, "Changement impossible", "Windows a refusé de changer le fond d'écran."));
            }
        }
        Cmd::Trash(p) => trash(p),
        Cmd::Play(p) => video(clips::Do::Play(p)),
        Cmd::CopyFile(p) => video(clips::Do::CopyFile(p)),
        Cmd::Montage(p) if mpv::on_disk() => open_studio(p),
        Cmd::Montage(p) => fetch_player(p, true),
        Cmd::Restore(p) => restore(p),
        Cmd::Purge(p) => {
            let r = with(|a| a.lib.purge(&p));
            save_lib();
            if let Some(Err(_)) = r {
                toast(Toast::new("del", Kind::Error, "Suppression impossible", "Le fichier est utilisé ou protégé."));
            } else {
                with(|a| {
                    a.scan_no += 1;
                    a.links.detach(&p, true);
                    a.drop_shot(&p);
                });
                toast(Toast::new("del", Kind::Ok, "Capture effacée", "Elle est supprimée pour de bon."));
            }
        }
        Cmd::EmptyBin => {
            let Some(v) = with(|a| a.bin.iter().map(|b| b.shot.path.clone()).collect::<Vec<_>>()) else { return };
            let n = v.len();
            let left = with(|a| {
                v.iter().filter(|p| a.lib.purge(p).map(|_| a.links.detach(p, true)).is_err()).count()
            })
            .unwrap_or(0);
            save_lib();
            rescan();
            if left > 0 {
                toast(Toast::new("del", Kind::Warn, "Corbeille vidée en partie", &format!("{left} fichiers sont utilisés ou protégés.")));
            } else {
                let t = if n == 1 { "1 capture effacée.".to_string() } else { format!("{n} captures effacées.") };
                toast(Toast::new("del", Kind::Ok, "Corbeille vide", &t));
            }
        }
        Cmd::SaveLib => save_lib(),
        Cmd::LoadEditor(p) => edit(p),
        Cmd::PickColor => {
            let cur = with(|a| a.editor.as_ref().map_or(a.cfg.custom, |e| e.color())).unwrap_or(0xFF3B4E);
            if let Some(c) = sys::pick_color(h, cur) {
                with(|a| {
                    if let Some(e) = &mut a.editor {
                        e.picked = Some(c);
                    } else {
                        a.cfg.custom = c;
                        a.set_look(a.cfg.theme, look::CUSTOM);
                    }
                });
                repaint(false);
            }
        }
        Cmd::EditorSave(replace) => save_edit(replace),
        Cmd::Quit => {
            link::post_core(link::CORE_QUIT, 0);
            end(h);
        }
        Cmd::Browse => {
            let Some(d) = with(|a| a.cfg.dir.clone()) else { return };
            if let Some(n) = sys::pick_folder(h, "Dossier des captures", &d) {
                // Vérifie tout de suite que l'écriture est possible.
                let probe = n.join(format!(".zonshot-{}", std::process::id()));
                if std::fs::write(&probe, b"").is_ok() {
                    let _ = std::fs::remove_file(&probe);
                    with(|a| {
                        a.cfg.dir = n;
                        a.cfg.save();
                        a.set_shots(Vec::new(), Vec::new());
                        a.scanned = false;
                    });
                    link::post_core(link::CORE_RELOAD, 0);
                    rescan();
                } else {
                    toast(Toast::new("dir", Kind::Error, "Dossier refusé", "Zonshot ne peut pas écrire à cet endroit."));
                }
            }
        }
        Cmd::Refresh => {
            with(|a| a.wake());
            rescan();
        }
        Cmd::ApplyAutostart => {
            let on = with(|a| a.cfg.autostart).unwrap_or(false);
            if !sys::set_autostart(on) {
                with(|a| {
                    a.cfg.autostart = !on;
                    a.cfg.save();
                });
                toast(Toast::new("auto", Kind::Error, "Réglage refusé", "Windows bloque le démarrage automatique."));
            }
        }
        Cmd::Save => {
            let ok = with(|a| a.cfg.save());
            link::post_core(link::CORE_RELOAD, 0);
            if ok == Some(false) {
                toast(Toast::new("cfg", Kind::Error, "Réglages non enregistrés", "Le dossier de Zonshot est protégé."));
            }
        }
        Cmd::TestHosts => worker::spawn(|| {
            let j: Vec<_> = (0..3).map(|i| std::thread::spawn(move || host::ping(i))).collect();
            let v: Vec<bool> = j.into_iter().map(|t| t.join().unwrap_or(false)).collect();
            worker::post(Msg::Ping([v[0], v[1], v[2]]));
        }),
        Cmd::WatchMemory => {
            read_update();
            unsafe {
                SetTimer(Some(h), TIMER_MEM, 2000, None);
            }
        }
        Cmd::Update(install) => update_core(install),
        Cmd::Video(d) => video(d),
        Cmd::PresseBack(id) => {
            let Some(it) = with(|a| a.presse.items.iter().find(|i| i.id == id).cloned()).flatten() else { return };
            worker::heavy(move || worker::post(Msg::PresseBack(id, presse::Store::mine().open(&it))));
        }
        Cmd::PressePin(id) => {
            let full = with(|a| {
                let n = a.presse.items.iter().filter(|i| i.pin).count();
                let on = a.presse.items.iter().any(|i| i.id == id && i.pin);
                !on && n * 2 >= a.cfg.hist_max as usize
            });
            if full == Some(true) {
                toast(Toast::new("presse", Kind::Warn, "Trop d'éléments épinglés", "La moitié de l'historique est déjà épinglée. Enlève une épingle d'abord."));
            } else {
                presse::work(move |s| s.pin(id));
            }
        }
        Cmd::PresseDrop(id) => presse::work(move |s| s.remove(id)),
        Cmd::PresseClear => presse::work(|s| s.clear()),
        Cmd::PresseTidy => {
            let Some((max, days)) = with(|a| (a.cfg.hist_max, a.cfg.hist_days)) else { return };
            presse::work(move |s| {
                s.tidy(max, days);
                s.load()
            });
        }
        Cmd::WinV(on) => {
            if !presse::free_win_v(on) {
                toast(Toast::new("presse", Kind::Error, "Windows a refusé", "Ce réglage est protégé sur ce PC."));
                return;
            }
            with(|a| a.cfg.hist_key = if on { presse::WIN_V } else { presse::SPARE });
            exec(Cmd::Save);
            let s = if on { "Ferme ta session Windows et rouvre-la : Win + V ouvrira Zonshot." } else { "Win + V revient à Windows à ta prochaine session." };
            toast(Toast::new("presse", Kind::Ok, "C'est noté", s));
        }
        Cmd::Minimize => unsafe {
            let _ = ShowWindow(h, SW_MINIMIZE);
        },
        Cmd::Maximize => unsafe {
            let _ = ShowWindow(h, if IsZoomed(h).as_bool() { SW_RESTORE } else { SW_MAXIMIZE });
        },
        Cmd::PlayerFull(on) => unsafe {
            if on {
                // Vrai plein écran : on retire la bordure et on couvre tout l'écran.
                let style = GetWindowLongW(h, GWL_STYLE);
                let mut rc = RECT::default();
                let _ = GetWindowRect(h, &mut rc);
                with(|a| a.full_restore = Some((style, rc)));
                let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                if GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
                    let m = mi.rcMonitor;
                    SetWindowLongW(h, GWL_STYLE, (style as u32 & !WS_OVERLAPPEDWINDOW.0) as i32);
                    let _ = SetWindowPos(h, Some(HWND_TOP), m.left, m.top, m.right - m.left, m.bottom - m.top, SWP_FRAMECHANGED | SWP_NOOWNERZORDER);
                }
            } else if let Some((style, rc)) = with(|a| a.full_restore.take()).flatten() {
                // Retour : on remet le style et la position d'avant, à l'identique.
                SetWindowLongW(h, GWL_STYLE, style);
                let _ = SetWindowPos(h, None, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, SWP_FRAMECHANGED | SWP_NOZORDER);
            }
        },
        Cmd::Close => unsafe {
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        },
    }
}

fn save_lib() {
    if with(|a| a.lib.save()) == Some(false) {
        toast(Toast::new("cfg", Kind::Error, "Classement non enregistré", "Le dossier de Zonshot est protégé."));
    }
}

fn trash(p: PathBuf) {
    // Une image en cours d'envoi est encore lue.
    let r = with(|a| a.lib.throw(&p));
    match r {
        Some(Ok(to)) => {
            with(|a| {
                a.scan_no += 1; // une lecture du dossier en cours serait déjà périmée
                a.links.follow(&p, &to);
                a.drop_shot(&p);
            });
            save_lib();
            rescan();
            let mut t = Toast::new("del", Kind::Ok, "Mise à la corbeille", "Tu peux la restaurer.");
            t.buttons = vec![("Annuler", Act::Restore(to))];
            t.secs = 6.0;
            toast(t);
        }
        _ if !p.exists() => rescan(),
        _ => toast(Toast::new("del", Kind::Error, "Suppression impossible", "Le fichier est utilisé ou protégé.")),
    }
}

fn restore(p: PathBuf) {
    let r = with(|a| {
        let origin = a.binned(&p).map(|b| b.origin.clone()).or_else(|| a.lib.bin.iter().find(|b| b.file == p).map(|b| b.origin.clone()))?;
        Some((a.lib.restore(&p, &origin), origin))
    })
    .flatten();
    match r {
        Some((Ok(to), origin)) => {
            let here = with(|a| {
                a.scan_no += 1;
                a.links.follow(&p, &to);
                a.drop_shot(&p);
                to.parent() == Some(a.cfg.dir.as_path())
            });
            save_lib();
            rescan();
            let body = if here == Some(false) {
                format!("Dans {}", to.parent().unwrap_or(&to).display())
            } else if to != origin {
                format!("Nouveau nom : {}", name(&to))
            } else {
                name(&to)
            };
            let mut t = Toast::new("del", Kind::Ok, "Capture restaurée", &body);
            if here == Some(true) {
                t.open = Some(Act::Open(to));
            }
            toast(t);
        }
        Some((Err(_), _)) if p.exists() => {
            toast(Toast::new("del", Kind::Error, "Restauration impossible", "Le dossier d'origine est inaccessible."))
        }
        _ => rescan(),
    }
}

/// Ouvre l'éditeur. L'image est décodée en arrière-plan.
fn edit(p: PathBuf) {
    let ok = with(|a| {
        if a.editor.is_some() {
            return false;
        }
        a.viewer = None;
        a.ui.focus = 0;
        a.selected = Some(p.clone());
        a.editor = Some(editor::Editor::new(p.clone()));
        true
    });
    if ok != Some(true) {
        return;
    }
    repaint(false);
    worker::heavy(move || {
        let px = format::decode_file(&p, None, true).ok();
        worker::post(Msg::EditorBase(p, px));
    });
}

fn save_edit(replace: bool) {
    let Some(Some((job, path))) = with(|a| {
        let e = a.editor.as_mut().filter(|e| !e.saving)?;
        let j = e.job()?;
        e.saving = true;
        Some(((j, a.cfg.quality), e.path.clone()))
    }) else {
        return;
    };
    repaint(false);
    let (job, q) = job;
    worker::heavy(move || {
        let run = || -> Result<worker::Edited, String> {
            // Une seule image ne doit pas remplacer un film entier.
            let film = anim::moves(&path);
            if film && replace {
                return Err("Un GIF animé ne se remplace pas. Choisis Comme nouvelle image.".into());
            }
            let px = job.render().map_err(|e| format!("Rendu impossible ({:08X}).", e.code().0))?;
            let failed = || "La conversion de l'image a échoué.".to_string();
            let png = imaging::encode_png(&px).map_err(|_| failed())?;
            // L'image modifiée garde le format de l'original.
            let f = if film { Format::Png } else { Format::of(&path).unwrap_or(Format::Png) };
            let (data, f) = match f {
                Format::Png => (None, f),
                _ if replace => (Some(format::encode(&px, f, q).ok_or_else(failed)?), f),
                _ => format::encode_or_png(&px, f, q).map(|(d, f)| (Some(d), f)).ok_or_else(failed)?,
            };
            let data = data.as_ref().unwrap_or(&png);
            let dir = path.parent().ok_or("Dossier inconnu.")?;
            let text = |e: std::io::Error| sys::why(&e);
            if !replace {
                let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                let base = stem.trim_end_matches("_modifiee");
                let p = store::save_unique(dir, &format!("{base}_modifiee"), f.ext(), data).map_err(text)?;
                return Ok(worker::Edited { path: p, backup: None, px, png });
            }
            // L'original est d'abord copié dans la corbeille. Sans cette copie, on ne remplace rien.
            let bin = library::bin_for(&path).map_err(text)?;
            let old = std::fs::read(&path).map_err(text)?;
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let ext = path.extension().unwrap_or_default().to_string_lossy();
            let backup = store::save_unique(&bin, &stem, &ext, &old).map_err(text)?;
            let tmp = dir.join(format!(".zonshot-{}.tmp", std::process::id()));
            let done = std::fs::write(&tmp, data).and_then(|_| sys::replace_file(&path, &tmp));
            if let Err(e) = done {
                let _ = std::fs::remove_file(&tmp);
                let _ = std::fs::remove_file(&backup);
                return Err(sys::why(&e));
            }
            Ok(worker::Edited { path, backup: Some(backup), px, png })
        };
        worker::post(Msg::Edited(run()));
    });
}

fn edited(r: Result<worker::Edited, String>) {
    let h = main_hwnd();
    let e = match r {
        Ok(e) => e,
        Err(why) => {
            with(|a| {
                if let Some(e) = &mut a.editor {
                    e.saving = false;
                }
            });
            toast(Toast::new("edit", Kind::Error, "Enregistrement impossible", &why));
            return;
        }
    };
    // Sinon Ctrl + V collerait encore la version d'avant, sans le flou.
    let copied = with(|a| a.cfg.autocopy) == Some(true) && clipboard::set_image(h, &e.px, &e.png);
    let replaced = e.backup.is_some();
    with(|a| {
        a.scan_no += 1;
        if let Some(b) = &e.backup {
            a.lib.bin.push(library::Binned { file: b.clone(), origin: e.path.clone(), when: sys::now_unix() });
            a.links.detach(&e.path, false);
            a.forget_thumb(&e.path);
            if let Some(s) = store::read_shot(&e.path) {
                a.lib.edit(&s, |_| {});
            }
        }
        a.selected = Some(e.path.clone());
        a.close_editor();
    });
    save_lib();
    let mut t = Toast::new("edit", Kind::Ok, if replaced { "Image remplacée" } else { "Nouvelle image créée" }, "");
    t.body = if copied { "Enregistrée et copiée".into() } else { name(&e.path) };
    t.thumb = Some(imaging::preview(&e.px, 184, 128));
    t.open = Some(Act::Open(e.path.clone()));
    toast(t);
    if replaced {
        with(|a| {
            a.fresh = Some((e.path.clone(), std::time::Instant::now()));
            a.touch();
        });
    } else {
        add_shot(&e.path);
    }
    rescan();
}

/// Quitte, sauf si une image est en cours de modification : on demande d'abord.
fn quit() {
    if with(|a| a.editor.as_ref().is_some_and(|e| e.dirty())) == Some(true) {
        show(None);
        with(|a| a.dialog = Some((panels::Dialog::QuitApp, std::time::Instant::now())));
        repaint(false);
    } else {
        exec(Cmd::Quit);
    }
}

/// Le gardien fait la recherche ou l'installation : il reste quand la fenêtre se ferme.
fn update_core(install: bool) {
    unsafe {
        // L'installateur doit pouvoir passer au premier plan.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    link::post_core(link::CORE_UPDATE, install as usize);
}

fn read_video() {
    let s = link::ask_core(link::CORE_VIDEO_STATE, 0);
    let new = with(|a| {
        let new = (a.video.state ^ s) & 15 != 0;
        a.video.state = s;
        a.video.at = std::time::Instant::now();
        new
    });
    if new == Some(true) {
        repaint(false);
    }
}

/// Une page de la vidéo est à l'écran.
fn on_video() -> bool {
    let h = main_hwnd();
    with(|a| a.page == Page::Videos || a.page == Page::Settings && a.video.tab) == Some(true) && unsafe { IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() }
}

/// Images que le PC n'a pas eu le temps de faire, en pour cent.
fn lateness(s: &str) -> String {
    match s.parse::<u32>() {
        Ok(n) if n >= 5 => format!(", mais {n} % des images en retard. Choisis Léger."),
        _ => ".".into(),
    }
}

fn install_engine() {
    use std::io::BufRead;
    use std::os::windows::process::CommandExt;
    let run = std::env::current_exe().and_then(|e| std::process::Command::new(e).arg("--moteur-installer").creation_flags(NO_WINDOW).stdout(std::process::Stdio::piped()).spawn());
    let mut last = String::new();
    if let Ok(mut c) = run {
        for l in c.stdout.take().into_iter().flat_map(|o| std::io::BufReader::new(o).lines()).map_while(Result::ok) {
            last = l.clone();
            worker::post(Msg::Engine(l));
        }
        let _ = c.wait();
    }
    if last != "ok" && !last.starts_with("err ") {
        worker::post(Msg::Engine("err L'installation s'est arrêtée. Réessaie.".into()));
    }
}

fn remove_engine() {
    // Le moteur ferme d'abord ses fichiers.
    for _ in 0..40 {
        if link::ask_core(link::CORE_VIDEO, 2) != 0 || link::core().is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let r = moteur::remove();
    link::ask_core(link::CORE_VIDEO, 3);
    worker::post(Msg::Engine(match r {
        Ok(()) => "parti".into(),
        Err(e) => format!("reste {}", sys::why(&e)),
    }));
}

fn test_engine() {
    use std::os::windows::process::CommandExt;
    let r = moteur::exe().and_then(|e| std::process::Command::new(e).arg("--video-essai").creation_flags(NO_WINDOW).output());
    let said = r.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let f: Vec<&str> = said.split('\n').collect();
    worker::post(Msg::Tested(match f[..] {
        ["ok", "processeur", plan, late, _] => Ok(format!("Ça marche avec le processeur. {plan}{}", lateness(late))),
        ["ok", card, plan, late, _] => Ok(format!("Ça marche avec la carte {card}. {plan}{}", lateness(late))),
        ["err", why] if !why.is_empty() => Err(why.into()),
        _ => Err("Le moteur s'est arrêté pendant l'essai.".into()),
    }));
}

const NO_WINDOW: u32 = 0x0800_0000;

/// Ouvre le lecteur intégré sur une vidéo. Si libmpv refuse quand même, on passe au lecteur de Windows.
fn open_player(h: HWND, p: std::path::PathBuf) {
    // On ouvre la vidéo déjà à la taille de la fenêtre, pour éviter une première image minuscule.
    let mut area = windows::Win32::Foundation::RECT::default();
    unsafe {
        let _ = GetClientRect(h, &mut area);
    }
    match player::Player::open(h, &p, area) {
        Some(pl) => {
            with(|a| {
                a.player = Some(pl);
                a.player_ui = std::time::Instant::now();
                a.player_seek = None;
            });
        }
        None => exec(Cmd::OpenWith(p)),
    }
    repaint(false);
}

/// Premier usage : Zonshot télécharge le lecteur une seule fois, puis ouvre la vidéo, dans le monteur si `edit`.
fn fetch_player(p: std::path::PathBuf, edit: bool) {
    if with(|a| a.mpv_get.is_none()) != Some(true) {
        return;
    }
    with(|a| {
        a.mpv_get = Some((0, 0));
        a.mpv_pending = Some((p, edit));
    });
    worker::spawn(|| {
        let mut last = std::time::Instant::now();
        let r = mpv::fetch(&mut |done, total| {
            // On n'envoie pas toutes les 256 Ko : une fois par 150 ms suffit pour la barre.
            if last.elapsed().as_millis() >= 150 || done == total {
                last = std::time::Instant::now();
                worker::post(Msg::MpvGet(done, total, None));
            }
        });
        worker::post(Msg::MpvGet(0, 0, Some(r)));
    });
    repaint(false);
}

fn open_studio(p: std::path::PathBuf) {
    let d = clips::duration(&p).unwrap_or(0) as f64;
    with(|a| a.open_studio(p, d));
    repaint(false);
}

fn video(d: clips::Do) {
    use clips::Do;
    let h = main_hwnd();
    match d {
        Do::Record | Do::Clip => {
            link::post_core(link::CORE_VIDEO, (d == Do::Clip) as usize);
            unsafe {
                SetTimer(Some(h), TIMER_VIDEO, 250, None);
            }
        }
        Do::Refresh => {
            read_video();
            unsafe {
                SetTimer(Some(h), TIMER_VIDEO, 1000, None);
            }
            let Some((dir, gallery)) = with(|a| (a.cfg.video.dir.clone(), a.cfg.video.gallery.clone())) else { return };
            worker::spawn(move || worker::post(Msg::Video(Box::new(clips::look(&dir, &gallery)))));
        }
        Do::Install => {
            std::thread::spawn(install_engine);
        }
        Do::Remove => {
            with(|a| {
                a.cfg.video.on = false;
                a.video.test = None;
                a.cmds.push(Cmd::Save);
            });
            worker::spawn(remove_engine);
        }
        Do::Test => worker::spawn(test_engine),
        Do::Runtime => {
            sys::shell_open(moteur::RUNTIME_URL);
        }
        Do::Browse => {
            let Some(d) = with(|a| a.cfg.video.dir.clone()) else { return };
            let Some(n) = sys::pick_folder(h, "Dossier des vidéos", &d) else { return };
            let probe = n.join(format!(".zonshot-{}", std::process::id()));
            if std::fs::write(&probe, b"").is_ok() {
                let _ = std::fs::remove_file(&probe);
                with(|a| {
                    a.cfg.video.dir = n;
                    a.cmds.push(Cmd::Save);
                    a.cmds.push(Cmd::Video(Do::Refresh));
                });
            } else {
                toast(Toast::new("dir", Kind::Error, "Dossier refusé", "Zonshot ne peut pas écrire à cet endroit."));
            }
        }
        Do::PickGallery => {
            let Some(d) = with(|a| a.cfg.video.gallery.clone()) else { return };
            let start = if d.is_dir() { d } else { sys::default_videos_dir() };
            if let Some(n) = sys::pick_folder(h, "Dossier des vidéos à montrer", &start) {
                with(|a| {
                    a.cfg.video.gallery = n;
                    a.video.clips_tab = false;
                    a.cmds.push(Cmd::Save);
                    a.cmds.push(Cmd::Video(Do::Refresh));
                });
            }
        }
        Do::Play(p) => {
            if !p.exists() {
                toast(Toast::new("play", Kind::Error, "Vidéo introuvable", "Elle a été déplacée ou supprimée."));
                return;
            }
            if mpv::on_disk() {
                open_player(h, p);
            } else {
                fetch_player(p, false);
            }
        }
        Do::CopyFile(p) => {
            if clipboard::set_file(h, &p) {
                toast(Toast::new("copy", Kind::Ok, "Vidéo copiée", "Colle-la avec Ctrl + V."));
            } else {
                clipboard_busy();
            }
        }
        Do::Trash(p) => {
            if sys::recycle(h, &p) {
                with(|a| {
                    a.links.detach(&p, false);
                    if let Some(i) = &mut a.video.info {
                        i.list.retain(|c| c.shot.path != p);
                    }
                });
                toast(Toast::new("del", Kind::Ok, "Vidéo supprimée", "Elle est dans la corbeille de Windows."));
            } else if p.exists() {
                toast(Toast::new("del", Kind::Error, "Suppression impossible", "La vidéo est utilisée ou protégée."));
            }
            repaint(false);
        }
    }
}

fn read_update() {
    let n = link::ask_core(link::CORE_UPDATE_FOUND, 0);
    with(|a| a.update = n);
}

fn act(a: Act) {
    match a {
        Act::Open(p) => {
            with(|a| {
                a.search = Default::default();
                a.set_view(app::View::All);
                a.when = app::When::Any;
                a.selected = Some(p);
                a.touch();
            });
            show(Some(Page::Gallery));
        }
        Act::Edit(p) => {
            with(|a| a.set_view(app::View::All));
            show(Some(Page::Gallery));
            edit(p);
        }
        Act::Restore(p) => restore(p),
        Act::Update => update_core(true),
        Act::Settings => show(Some(Page::Settings)),
        Act::Play(p) => exec(Cmd::OpenWith(p)),
        Act::Reveal(p) => exec(Cmd::Reveal(p)),
        Act::VideoSettings => {
            show(Some(Page::Settings));
            with(|a| a.open_video_settings());
        }
        Act::Link(p) => {
            let ok = with(|a| a.cfg.link_ok);
            if ok == Some(false) {
                show(Some(if clips::is_video(&p) { Page::Videos } else { Page::Gallery }));
            }
            with(|a| a.ask_link(p));
            repaint(false);
        }
        Act::Links => {
            with(|a| a.photos = false);
            show(Some(Page::Links));
        }
        Act::Retry(p) => make_link(p),
        Act::SavePending => {
            let Some(Some((pd, dir))) = with(|a| a.pending.take().map(|p| (p, (a.cfg.dir.clone(), a.cfg.format, a.cfg.quality)))) else { return };
            let (dir, f, q) = dir;
            let own = if f == Format::Png { None } else { format::encode(&pd.px, f, q) };
            let (data, ext) = own.as_ref().map_or((&pd.png, "png"), |d| (d, f.ext()));
            match store::save_unique(&dir, &sys::file_stamp(), ext, data) {
                Ok(p) => {
                    add_shot(&p);
                    let mut t = Toast::new("shot", Kind::Ok, "Image enregistrée", &name(&p));
                    t.open = Some(Act::Open(p));
                    toast(t);
                }
                Err(e) => {
                    with(|a| a.pending = Some(pd));
                    save_failed(&sys::why(&e));
                }
            }
        }
        Act::CopyPending => {
            let ok = with(|a| a.pending.as_ref().map(|p| clipboard::set_image(a.hwnd, &p.px, &p.png))).flatten();
            match ok {
                Some(true) => toast(Toast::new("shot", Kind::Ok, "Image copiée", "Colle-la avec Ctrl + V.")),
                _ => clipboard_busy(),
            }
        }
    }
}

fn name(p: &std::path::Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn clipboard_busy() {
    toast(Toast::new("copy", Kind::Error, "Copie impossible", "Une autre application bloque le presse-papiers."));
}

fn save_failed(why: &str) {
    let mut t = Toast::new("shot", Kind::Error, "Enregistrement impossible", why);
    t.buttons = vec![("Copier", Act::CopyPending), ("Réessayer", Act::SavePending)];
    t.secs = 20.0;
    toast(t);
}

fn add_shot(p: &std::path::Path) {
    if let Some(s) = store::read_shot(p) {
        with(|a| {
            a.shots.retain(|x| x.path != s.path);
            a.shots.insert(0, s.clone());
            a.scan_no += 1;
            a.show_new(s.path);
        });
    }
    repaint(false);
}

// ------------------------------------------------------------------ capture et liens

/// Lancé depuis la fenêtre, qui se masque le temps de la capture. C'est le gardien qui capture.
fn capture(order: u32) {
    let h = main_hwnd();
    let hid = unsafe { IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() };
    with(|a| {
        a.toasts.hold();
        a.held = hid;
    });
    if hid {
        unsafe {
            let on = windows::core::BOOL(1);
            let _ = DwmSetWindowAttribute(h, DWMWA_TRANSITIONS_FORCEDISABLED, &on as *const _ as *const _, 4);
            let _ = ShowWindow(h, SW_HIDE);
            let _ = DwmFlush();
            std::thread::sleep(std::time::Duration::from_millis(90));
        }
    }
    if let Some(c) = link::core() {
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let _ = PostMessageW(Some(c), order, WPARAM(0), LPARAM(0));
            // Si le gardien disparaissait, la fenêtre reviendrait quand même.
            SetTimer(Some(h), TIMER_IDLE, 400, None);
        }
    } else {
        release();
    }
}

/// La capture est finie : la fenêtre et les notifications reviennent.
fn release() {
    let h = main_hwnd();
    if with(|a| std::mem::take(&mut a.held)) == Some(true) {
        unsafe {
            let _ = ShowWindow(h, SW_SHOW);
            let off = windows::core::BOOL(0);
            let _ = DwmSetWindowAttribute(h, DWMWA_TRANSITIONS_FORCEDISABLED, &off as *const _ as *const _, 4);
        }
    }
    with(|a| a.toasts.show_again());
}

/// Capture enregistrée. `state` : 1 copiée, 2 copie impossible, 0 copie désactivée.
fn shot_done(p: PathBuf, thumb: Option<imaging::Pixels>, state: &str) {
    with(|a| a.pending = None);
    let body = match state {
        "1" => "Image enregistrée et copiée",
        "2" => "Image enregistrée, copie impossible",
        _ => "Image enregistrée",
    };
    let kind = if state == "2" { Kind::Warn } else { Kind::Ok };
    let mut t = Toast::new("shot", kind, "Capture effectuée", body);
    t.thumb = thumb;
    t.open = Some(Act::Open(p.clone()));
    t.buttons = vec![("Modifier", Act::Edit(p.clone()))];
    t.secs = 5.0;
    toast(t);
    add_shot(&p);
    // Envoi automatique vers Google Drive, si activé et connecté.
    if with(|a| a.cfg.cloud_auto) == Some(true) && drive::is_connected() {
        exec(Cmd::DriveSend(p.clone(), true));
    }
    // Envoi automatique vers OneDrive, si activé et connecté.
    if with(|a| a.cfg.cloud_auto_od) == Some(true) && onedrive::is_connected() {
        exec(Cmd::OneDriveSend(p.clone(), true));
    }
    // Envoi automatique vers Dropbox, si activé et connecté.
    if with(|a| a.cfg.cloud_auto_db) == Some(true) && dropbox::is_connected() {
        exec(Cmd::DropboxSend(p, true));
    }
}

fn shot_waiting(shot: Option<Pending>, extra: String, fail: bool) {
    let Some(shot) = shot else {
        toast(Toast::new("shot", Kind::Error, "Enregistrement impossible", &extra));
        return;
    };
    let dims = format!("{} × {} px", shot.px.w, shot.px.h);
    let thumb = imaging::preview(&shot.px, 184, 128);
    with(|a| a.pending = Some(shot));
    if fail {
        save_failed(&extra);
        return;
    }
    let copied = extra == "1";
    let mut t = Toast::new("shot", Kind::Ok, "Capture effectuée", "");
    t.thumb = Some(thumb);
    t.body = if copied { format!("Image copiée, {dims}") } else { dims };
    t.buttons = vec![("Enregistrer", Act::SavePending)];
    if !copied {
        t.buttons.insert(0, ("Copier", Act::CopyPending));
    }
    t.secs = 14.0;
    toast(t);
}

fn copy_link(p: PathBuf, l: Link) {
    if !clipboard::set_text(main_hwnd(), &l.url) {
        clipboard_busy();
        return;
    }
    let left = (l.expires - sys::now_unix()) / 3600;
    if l.over() {
        toast(Toast::new("copy", Kind::Warn, "Lien copié, mais expiré", "L'image n'est plus en ligne."));
        return;
    }
    let body = if l.expires == 0 { l.url.clone() } else { format!("Encore valable {} h.", left.max(1)) };
    toast(Toast::new("copy", Kind::Link, "Lien copié !", &body));
    // Vérifie en arrière-plan que l'image est toujours en ligne.
    worker::spawn(move || {
        if let Some(ok) = host::link_alive(&l.url) {
            worker::post(Msg::LinkState(p, l.url, ok));
        }
    });
}

fn make_link(p: PathBuf) {
    // Un seul envoi à la fois pour une même image.
    if with(|a| !a.uploads.contains_key(&p)) != Some(true) {
        return;
    }
    let mut t = Toast::new(&format!("up:{}", p.display()), Kind::Busy, if clips::is_video(&p) { "Envoi de la vidéo" } else { "Envoi de l'image" }, "");
    t.progress = Some(0.0);
    toast(t);
    with(|a| {
        a.uploads.insert(p.clone(), 0.0);
        a.queue.push_back(p);
    });
    pump();
}

/// Deux envois en même temps au maximum : cinquante images déposées ne prennent pas plus de mémoire que deux.
fn pump() {
    while let Some(Some((p, first, fallback))) = with(|a| {
        if a.sending >= 2 {
            return None;
        }
        let p = a.queue.pop_front()?;
        a.sending += 1;
        Some((p, a.cfg.host, a.cfg.fallback))
    }) {
        worker::spawn(move || {
            let (sent, r) = upload(&p, first, fallback);
            worker::post(Msg::Uploaded(p, sent, r));
        });
    }
    repaint(false);
}

fn upload(p: &std::path::Path, first: usize, fallback: bool) -> (worker::Sent, Result<host::Uploaded, String>) {
    use host::Part;
    let mut sent = worker::Sent::default();
    let gone = || Err("Le fichier est introuvable.".to_string());
    let Ok(md) = std::fs::metadata(p) else { return (sent, gone()) };
    sent.size = md.len();
    sent.mtime = store::mtime(&md);
    let kind = format::head(p);
    let mut title = if drop::is_temp(p) { format!("image.{}", kind.unwrap_or(Format::Png).ext()) } else { name(p) };
    // Les navigateurs n'affichent pas BMP ni TIFF : ces images partent en PNG.
    let mut made = Vec::new();
    let mut from = 0;
    let mut ready = None;
    if clips::is_video(p) {
        if sent.size > drop::MAX_VIDEO {
            return (sent, Err("Vidéo trop lourde : 1 Go au maximum.".into()));
        }
        ready = clips::web_ready(p);
        title = format!("{}.mp4", p.file_stem().unwrap_or_default().to_string_lossy());
    }
    match kind {
        Some(f) if !f.on_web() => {
            let _g = worker::one();
            let Some(png) = format::decode_file(p, None, true).ok().and_then(|px| imaging::encode_png(&px).ok()) else {
                return (sent, Err("L'image est illisible.".into()));
            };
            made = png;
            from = sent.size;
            title = format!("{}.png", p.file_stem().unwrap_or_default().to_string_lossy());
        }
        Some(Format::Jpg) => {
            if let Some((head, at)) = format::jpg_without_private(p) {
                made = head;
                from = at;
            }
        }
        _ => {}
    }
    let mut last = -1.0f32;
    let parts: Vec<Part> = match &ready {
        Some((head, [a, b])) => vec![Part::Mem(head), Part::File(p, a.0, a.1), Part::File(p, b.0, b.1)],
        None => vec![Part::Mem(&made), Part::File(p, from, sent.size - from)],
    };
    let r = host::upload(&title, &parts, first, fallback, |v| {
        if (v - last).abs() >= 0.01 {
            last = v;
            worker::post(Msg::Progress(p.to_path_buf(), v));
        }
    });
    std::mem::drop(parts);
    std::mem::drop((made, ready));
    if r.is_ok() {
        let _g = worker::one();
        sent.thumb = format::make_thumb(p, &store::thumbs_dir()).unwrap_or_default();
    }
    (sent, r.map_err(|e| e.text()))
}

/// Vérifie un fichier déposé, sans le charger. Renvoie sa taille et sa date.
fn check_image(p: &std::path::Path) -> Result<(u64, i64), String> {
    let md = std::fs::metadata(p).map_err(|e| sys::why(&e))?;
    if md.is_dir() {
        return Err("C'est un dossier. Dépose les images qu'il contient.".into());
    }
    let film = clips::is_video(p);
    if !film && format::head(p).is_none() {
        return Err("Zonshot met en ligne les images et les vidéos MP4.".into());
    }
    if md.len() > if film { drop::MAX_VIDEO } else { drop::MAX_BYTES } {
        return Err(if film { "Vidéo trop lourde : 1 Go au maximum." } else { "Image trop lourde : 200 Mo au maximum." }.into());
    }
    Ok((md.len(), store::mtime(&md)))
}

/// Images déposées, collées ou choisies.
fn send_images(mut v: Vec<PathBuf>) {
    let ok = with(|a| {
        a.viewer = None;
        a.photos = false;
        a.set_page(Page::Links);
        a.cfg.link_ok
    });
    if v.is_empty() {
        toast(Toast::new("paste", Kind::Warn, "Rien à envoyer", "Dépose une image, ou copie-la puis colle-la."));
        return;
    }
    if ok != Some(true) {
        with(|a| a.dialog = Some((panels::Dialog::FirstSend(v), std::time::Instant::now())));
        repaint(false);
        return;
    }
    if v.len() > drop::MAX_FILES {
        v.truncate(drop::MAX_FILES);
        toast(Toast::new("many", Kind::Warn, "100 images à la fois", "Les suivantes ne sont pas envoyées."));
    }
    let batch = with(|a| {
        a.batch += 1;
        a.batch
    })
    .unwrap_or(0);
    for p in v {
        let r = check_image(&p);
        with(|a| {
            // Déjà en cours : inutile de l'envoyer deux fois.
            if a.uploads.contains_key(&p) {
                return;
            }
            a.sends.retain(|s| s.path != p);
            let done = match r {
                Ok((size, mtime)) => a.links.live_at(&p, size, mtime).map(|l| Ok(l.url.clone())),
                Err(e) => Some(Err(e)),
            };
            if done.is_none() {
                a.uploads.insert(p.clone(), 0.0);
                a.queue.push_back(p.clone());
            }
            let name = if drop::is_temp(&p) { "Image collée".into() } else { name(&p) };
            a.sends.push(app::Send { path: p, name, batch, done });
        });
    }
    pump();
    // Ici, seuls des liens déjà créés avant peuvent être prêts.
    batch_done(batch, false);
}

/// Prévient quand l'image n'est pas chez l'hébergeur choisi, avec la durée réelle du lien.
fn relay_text(own: &host::Host, used: &str, size: u64) -> String {
    let hours = host::HOSTS.iter().find(|h| h.name == used).map_or(0, |h| h.hours);
    if !own.takes(size) {
        let mo = own.max >> 20;
        return format!("Plus de {mo} Mo : lien de {hours} h, sur {used}.");
    }
    let own = own.name;
    match hours {
        0 => format!("{own} est en panne. Sur {used}, sans date de fin."),
        n => format!("{own} est en panne. Sur {used}, lien de {n} h."),
    }
}

/// Quand toutes les images déposées ensemble sont parties, leurs liens sont copiés, un par ligne.
fn batch_done(batch: u32, fresh: bool) {
    let Some(Some((urls, bad, short))) = with(|a| {
        let mine: Vec<_> = a.sends.iter().filter(|s| s.batch == batch).collect();
        if mine.is_empty() || mine.iter().any(|s| s.done.is_none()) {
            return None;
        }
        let urls: Vec<String> = mine.iter().filter_map(|s| s.done.clone()?.ok()).collect();
        let bad: Vec<String> = mine.iter().filter_map(|s| s.done.clone()?.err()).collect();
        // Un relais a servi à la place de l'hébergeur choisi.
        let own = &host::HOSTS[a.cfg.host];
        let other = a.links.recent().into_iter().find(|(_, l)| urls.contains(&l.url) && l.host != own.name && fresh);
        let short = other.map(|(_, l)| relay_text(own, &l.host, l.size));
        a.sends.retain(|s| s.batch != batch || matches!(s.done, Some(Err(_))));
        Some((urls, bad, short))
    }) else {
        return;
    };
    if !bad.is_empty() {
        let t = if bad.len() == 1 { "1 fichier non envoyé".to_string() } else { format!("{} fichiers non envoyés", bad.len()) };
        toast(Toast::new("send-bad", Kind::Error, &t, &bad[0]));
    }
    if urls.is_empty() {
        return;
    }
    if !clipboard::set_text(main_hwnd(), &urls.join("\r\n")) {
        clipboard_busy();
        return;
    }
    let title = if urls.len() == 1 { "Lien copié !".to_string() } else { format!("{} liens copiés !", urls.len()) };
    let mut t = Toast::new("send", Kind::Link, &title, "Colle avec Ctrl + V.");
    if let Some(text) = short {
        t.kind = Kind::Warn;
        t.body = text;
        t.secs = 7.0;
    }
    t.open = Some(Act::Links);
    toast(t);
}

/// Un fichier passe au-dessus de la fenêtre, ou y est déposé.
fn dragged(e: drop::Ev) -> bool {
    let h = main_hwnd();
    let dropped = matches!(e, drop::Ev::Dropped(_));
    let r = with(|a| {
        a.drag = None;
        match e {
            drop::Ev::Over(image) => {
                let free = a.dialog.is_none() && a.editor.is_none();
                a.drag = free.then_some(image);
                free
            }
            drop::Ev::Left => false,
            drop::Ev::Dropped(v) => {
                a.cmds.push(Cmd::Send(v));
                true
            }
        }
    });
    unsafe {
        if dropped {
            // Le clavier suit l'image : sinon Entrée et Échap iraient à l'autre fenêtre.
            let _ = SetForegroundWindow(h);
        }
        // Traité après le retour à l'application d'où vient l'image, qui attend cette réponse.
        let _ = PostMessageW(Some(h), WM_NULL, WPARAM(1), LPARAM(0));
    }
    r == Some(true)
}

/// Nouvelle copie dans un autre format, à côté de l'original.
fn convert(p: &std::path::Path, f: Format, q: u32) -> Result<(PathBuf, u64, u64), String> {
    let px = format::decode_file(p, None, true).map_err(|_| "L'image est illisible ou a été déplacée.".to_string())?;
    let data = format::encode(&px, f, q).ok_or_else(|| format!("Cette image est trop grande pour le format {}.", f.name()))?;
    let why = |e: std::io::Error| sys::why(&e);
    let before = std::fs::metadata(p).map_err(why)?.len();
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    let new = store::save_unique(p.parent().ok_or("Dossier inconnu.")?, &stem, f.ext(), &data).map_err(why)?;
    Ok((new, before, data.len() as u64))
}

fn work(m: Msg) {
    let h = main_hwnd();
    match m {
        Msg::Scan(n, v, bin) => {
            // Une lecture commencée avant une suppression ou une restauration n'est plus valable.
            let fresh = with(|a| {
                a.scanning = false;
                if n != a.scan_no {
                    return false;
                }
                let bin = bin.into_iter().map(|(shot, origin, when)| app::Binned { shot, origin, when }).collect();
                if a.lib.relink(&v) {
                    a.cmds.push(Cmd::SaveLib);
                }
                a.set_shots(v, bin);
                true
            });
            if fresh == Some(false) {
                rescan();
            }
        }
        Msg::EditorBase(p, px) => {
            with(|a| {
                if let Some(e) = a.editor.as_mut().filter(|e| e.path == p) {
                    e.set_base(px);
                }
            });
        }
        Msg::Edited(r) => edited(r),
        Msg::Thumb(p, px) => {
            with(|a| a.thumb_ready(p, px));
        }
        Msg::Full(p, px) => {
            with(|a| a.full_ready(p, px));
        }
        Msg::Shot { path, thumb, state } => shot_done(path, thumb, &state),
        Msg::Waiting { shot, extra, fail } => shot_waiting(shot, extra, fail),
        Msg::ImageReady { px, png } => {
            with(|a| a.copying = false);
            if clipboard::set_image(h, &px, &png) {
                toast(Toast::new("copy", Kind::Ok, "Image copiée", "Colle-la avec Ctrl + V."));
            } else {
                clipboard_busy();
            }
        }
        Msg::Converted(r) => match r {
            Ok((p, before, after)) => {
                add_shot(&p);
                let ext = Format::of(&p).map_or("", |f| f.name());
                let body = format!("{}, contre {} avant", sys::pretty_size(after), sys::pretty_size(before));
                let mut t = Toast::new("convert", Kind::Ok, &format!("Copie en {ext} créée"), &body);
                t.open = Some(Act::Open(p));
                toast(t);
                rescan();
            }
            Err(why) => toast(Toast::new("convert", Kind::Error, "Conversion impossible", &why)),
        },
        Msg::Measured(p, r) => {
            with(|a| {
                a.measuring = false;
                a.measured = r.map(|(w, h, v)| (name(&p), w, h, v));
            });
            if with(|a| a.measured.is_none()) == Some(true) {
                toast(Toast::new("measure", Kind::Error, "Comparaison impossible", "L'image est illisible ou a été déplacée."));
            }
        }
        Msg::FileReady(p) => {
            with(|a| a.copying = false);
            if clipboard::set_file(h, &p) {
                toast(Toast::new("copy", Kind::Ok, "GIF copié", "Colle-le avec Ctrl + V, il reste animé."));
            } else {
                clipboard_busy();
            }
        }
        Msg::ImageFailed => {
            with(|a| a.copying = false);
            toast(Toast::new("copy", Kind::Error, "Copie impossible", "L'image est illisible ou a été déplacée."));
            rescan();
        }
        Msg::Progress(p, v) => {
            with(|a| {
                if let Some(x) = a.uploads.get_mut(&p) {
                    *x = v;
                }
                a.toasts.progress(&format!("up:{}", p.display()), v);
            });
        }
        Msg::Uploaded(p, sent, r) => {
            let key = format!("up:{}", p.display());
            let now = sys::now_unix();
            let mine = with(|a| {
                a.uploads.remove(&p);
                a.sending = a.sending.saturating_sub(1);
                let temp = drop::is_temp(&p);
                if let Ok(u) = &r {
                    // Une image collée n'a pas de fichier à elle.
                    let k = if temp { format!("collee-{now}-{}", a.links.len()) } else { store::key(&p) };
                    let l = Link {
                        url: u.url.clone(),
                        host: u.host.into(),
                        expires: if u.hours == 0 { 0 } else { now + u.hours * 3600 },
                        size: sent.size,
                        created: now,
                        mtime: sent.mtime,
                        thumb: sent.thumb,
                        name: if temp { "Image collée".into() } else { name(&p) },
                        dead: false,
                    };
                    a.links.set(k, l);
                    if temp {
                        a.cmds.push(Cmd::DropTemp(vec![p.clone()]));
                    }
                }
                let s = a.sends.iter_mut().find(|s| s.path == p && s.done.is_none())?;
                s.done = Some(r.as_ref().map(|u| u.url.clone()).map_err(|e| e.clone()));
                Some(s.batch)
            })
            .flatten();
            pump();
            if let Some(b) = mine {
                batch_done(b, true);
                return;
            }
            match r {
                Ok(u) => {
                    let ok = clipboard::set_text(h, &u.url);
                    let mut t = Toast::new(&key, Kind::Link, "Lien copié !", "Colle-le avec Ctrl + V.");
                    let own = with(|a| a.cfg.host).map_or(&host::HOSTS[0], |i| &host::HOSTS[i]);
                    let sent_size = std::fs::metadata(&p).map_or(0, |m| m.len());
                    if u.hours > 0 && u.host == own.name {
                        t.body = format!("Il marche pendant {} h.", u.hours);
                    } else if u.host != own.name {
                        t.kind = Kind::Warn;
                        t.body = relay_text(own, u.host, sent_size);
                        t.secs = 7.0;
                    }
                    if !ok {
                        t.title = "Lien créé".into();
                        t.body = "Copie bloquée. Utilise « Copier le lien ».".into();
                        t.secs = 7.0;
                    }
                    toast(t);
                }
                Err(e) => {
                    let mut t = Toast::new(&key, Kind::Error, "Envoi impossible", &e);
                    t.buttons = vec![("Réessayer", Act::Retry(p))];
                    t.secs = 12.0;
                    toast(t);
                }
            }
        }
        Msg::LinkState(p, url, ok) => {
            if !ok {
                with(|a| a.links.mark_dead(&url));
                let mut t = Toast::new("copy", Kind::Warn, "Ce lien ne marche plus", "Le fichier a été retiré du site.");
                if p.is_file() {
                    t.buttons = vec![("Recréer", Act::Retry(p))];
                }
                t.secs = 10.0;
                toast(t);
            }
        }
        Msg::Video(i) => {
            with(|a| a.video.info = Some(*i));
        }
        Msg::Engine(s) => {
            let f: Vec<&str> = s.split(' ').collect();
            match f[..] {
                ["p", done, all] => {
                    with(|a| a.video.load = Some((done.parse().unwrap_or(0), all.parse().unwrap_or(0))));
                }
                ["ok"] => {
                    with(|a| {
                        a.video.load = None;
                        a.cfg.video.on = true;
                        a.cmds.push(Cmd::Save);
                        a.cmds.push(Cmd::Video(clips::Do::Refresh));
                    });
                }
                ["err", ..] => {
                    with(|a| {
                        a.video.load = None;
                        a.video.fail = s[4..].into();
                    });
                }
                _ => {
                    with(|a| a.cmds.push(Cmd::Video(clips::Do::Refresh)));
                    if let Some(why) = s.strip_prefix("reste ") {
                        toast(Toast::new("film", Kind::Error, "Suppression incomplète", why));
                    }
                }
            }
        }
        Msg::Tested(r) => {
            with(|a| {
                a.video.testing = false;
                a.video.test = Some(r);
            });
        }
        Msg::Filmed { path, replay, ms, thumb } => {
            let size = std::fs::metadata(&path).map_or(0, |m| m.len());
            let body = if replay { sys::pretty_size(size) } else { format!("{}, {}", clips::clock(ms / 1000), sys::pretty_size(size)) };
            let mut t = Toast::new("film", Kind::Ok, if replay { "Clip enregistré" } else { "Vidéo enregistrée" }, &body);
            t.thumb = thumb;
            t.open = Some(Act::Play(path.clone()));
            t.buttons = vec![("Créer un lien", Act::Link(path.clone())), ("Dossier", Act::Reveal(path.clone()))];
            t.secs = 8.0;
            t.film = Some(if replay { Film::Clip } else { Film::Video });
            toast(t);
            // Envoi automatique de la vidéo vers les clouds, comme pour les captures.
            if with(|a| a.cfg.cloud_auto) == Some(true) && drive::is_connected() {
                exec(Cmd::DriveSend(path.clone(), true));
            }
            if with(|a| a.cfg.cloud_auto_od) == Some(true) && onedrive::is_connected() {
                exec(Cmd::OneDriveSend(path.clone(), true));
            }
            if with(|a| a.cfg.cloud_auto_db) == Some(true) && dropbox::is_connected() {
                exec(Cmd::DropboxSend(path, true));
            }
        }
        Msg::Presse(no, v) => {
            with(|a| a.presse.hear(no, v));
            repaint(false);
        }
        Msg::PresseBack(id, b) => match b {
            Some(b) if clipboard::give_back(h, &b) => {
                let quick = with(|a| {
                    a.presse.told(id);
                    std::mem::take(&mut a.presse.quick)
                });
                if quick == Some(true) {
                    exec(Cmd::Minimize);
                    toast(Toast::new("presse", Kind::Ok, "Copié", "Colle avec Ctrl + V."));
                }
                repaint(false);
            }
            Some(_) => clipboard_busy(),
            None => {
                toast(Toast::new("presse", Kind::Error, "Élément illisible", "Son fichier a été effacé ou abîmé."));
                presse::reload();
            }
        },
        Msg::Tube(n) => {
            let end = matches!(n, youtube::News::End(_));
            if let Some(f) = with(|a| a.tube.hear(n)).flatten() {
                let mut t = Toast::new("youtube", Kind::Ok, "Téléchargement terminé", &f.file_name().unwrap_or_default().to_string_lossy());
                t.open = Some(Act::Open(f.clone()));
                t.buttons = vec![("Dossier", Act::Reveal(f))];
                t.secs = 7.0;
                toast(t);
            }
            if end || with(|a| a.page == Page::Tube) == Some(true) {
                repaint(false);
            }
        }
        Msg::Ping(v) => {
            with(|a| {
                a.ping = Some(v);
                a.pinging = false;
            });
        }
        Msg::MpvGet(done, total, res) => match res {
            None => {
                with(|a| a.mpv_get = Some((done, total)));
                repaint(false);
            }
            Some(Ok(())) => {
                let p = with(|a| {
                    a.mpv_get = None;
                    a.mpv_pending.take()
                })
                .flatten();
                match p {
                    Some((p, true)) => open_studio(p),
                    Some((p, false)) => open_player(main_hwnd(), p),
                    None => {}
                }
            }
            Some(Err(e)) => {
                let p = with(|a| {
                    a.mpv_get = None;
                    a.mpv_pending.take()
                })
                .flatten();
                toast(Toast::new("mpv", Kind::Error, "Lecteur indisponible", &e));
                match p {
                    // Couper et exporter marchent sans aperçu.
                    Some((p, true)) => open_studio(p),
                    // Pas de moteur : on ouvre quand même avec le lecteur de Windows.
                    Some((p, false)) => exec(Cmd::OpenWith(p)),
                    None => {}
                }
            }
        },
        Msg::DriveAuth(res) => {
            with(|a| a.drive_busy = false);
            match res {
                Ok(()) => toast(Toast::new("gdrive", Kind::Ok, "Google Drive connecté", "Un dossier Zonshot est prêt sur ton Drive.")),
                Err(e) => toast(Toast::new("gdrive", Kind::Error, "Connexion impossible", &e)),
            }
            repaint(false);
        }
        Msg::DriveSent(p, auto, res) => match res {
            Ok(link) => cloud_sent("gdrive", "Google Drive", auto, &link, clips::is_video(&p)),
            Err(e) => toast(Toast::new("gdrive", Kind::Error, "Envoi échoué", &e)),
        },
        Msg::OneDriveAuth(res) => {
            with(|a| a.od_busy = false);
            match res {
                Ok(()) => toast(Toast::new("onedrive", Kind::Ok, "OneDrive connecté", "Un dossier Zonshot est prêt sur ton OneDrive.")),
                Err(e) => toast(Toast::new("onedrive", Kind::Error, "Connexion impossible", &e)),
            }
            repaint(false);
        }
        Msg::OneDriveSent(p, auto, res) => match res {
            Ok(link) => cloud_sent("onedrive", "OneDrive", auto, &link, clips::is_video(&p)),
            Err(e) => toast(Toast::new("onedrive", Kind::Error, "Envoi échoué", &e)),
        },
        Msg::DropboxAuth(res) => {
            with(|a| a.dbx_busy = false);
            match res {
                Ok(()) => toast(Toast::new("dropbox", Kind::Ok, "Dropbox connecté", "Un dossier Zonshot est prêt sur ton Dropbox.")),
                Err(e) => toast(Toast::new("dropbox", Kind::Error, "Connexion impossible", &e)),
            }
            repaint(false);
        }
        Msg::DropboxSent(p, auto, res) => match res {
            Ok(link) => cloud_sent("dropbox", "Dropbox", auto, &link, clips::is_video(&p)),
            Err(e) => toast(Toast::new("dropbox", Kind::Error, "Envoi échoué", &e)),
        },
    }
}

/// Fin d'un envoi cloud réussi. Sur un envoi auto d'une image, on respecte le choix
/// presse-papiers : lien copié, ou image gardée. Pour une vidéo (pas d'image dans le
/// presse-papiers) et pour un transfert manuel, on copie toujours le lien.
fn cloud_sent(id: &str, name: &str, auto: bool, link: &str, video: bool) {
    let keep_image = auto && !video && with(|a| a.cfg.cloud_link_clip) == Some(false);
    if keep_image {
        toast(Toast::new(id, Kind::Ok, &format!("Envoyé sur {name}"), "L'image est restée dans le presse-papiers."));
    } else {
        clipboard::set_text(main_hwnd(), link);
        toast(Toast::new(id, Kind::Link, &format!("Envoyé sur {name}"), "Le lien est copié, colle-le avec Ctrl + V."));
    }
}

// ------------------------------------------------------------------ messages

fn record_key(vk: u32) {
    if Hotkey::is_modifier(vk) {
        return;
    }
    let k = Hotkey { mods: sys::current_mods(), vk };
    if vk == 0x1B && k.mods == 0 {
        with(|a| a.recording = false);
    } else if k.usable() && !(vk == 0x73 && k.mods == 1) {
        let same = with(|a| {
            let me = a.rec_key;
            // Aussi les raccourcis de la vidéo quand elle est coupée : elle peut être remise plus tard.
            let v = &a.cfg.video;
            if [a.cfg.hotkey, a.cfg.gif_key, v.rec_key, v.clip_key, a.cfg.read_key, a.cfg.hist_key].iter().enumerate().any(|(i, o)| i != me && *o == k) {
                return true;
            }
            *a.cfg.key_mut(me) = k;
            a.recording = false;
            a.cmds.push(Cmd::Save);
            false
        });
        if same == Some(true) {
            toast(Toast::new("hotkey", Kind::Warn, &format!("{} sert déjà dans Zonshot", k.label()), "Choisis une autre touche."));
        }
    } else {
        toast(Toast::new("hotkey", Kind::Warn, &format!("{} ne convient pas", k.label()), "Utilise F1 à F11, ou ajoute Ctrl, Alt ou Win."));
    }
}

fn mouse(lp: LPARAM) -> (f32, f32) {
    let k = with(|a| a.dpi).unwrap_or(96.0) / 96.0;
    ((lp.0 & 0xFFFF) as i16 as f32 / k, (lp.0 >> 16 & 0xFFFF) as i16 as f32 / k)
}

/// Une réaction de l'interface est affichée immédiatement.
fn input(f: impl FnOnce(&mut App)) {
    with(f);
    repaint(true);
    after();
}

fn frame_size(h: HWND) -> i32 {
    unsafe {
        let d = GetDpiForWindow(h);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, d) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, d)
    }
}

extern "system" fn main_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        // Moments où Windows a pu perdre l'image affichée : elle est refaite en entier.
        if matches!(m, WM_ACTIVATE | WM_SHOWWINDOW | WM_SIZE | WM_DISPLAYCHANGE | WM_DWMCOMPOSITIONCHANGED | WM_POWERBROADCAST) {
            with(|a| a.redraw_all());
            let _ = InvalidateRect(Some(h), None, false);
        }
        match m {
            WM_NCCALCSIZE if wp.0 != 0 => {
                // La barre de titre fait partie de notre dessin. Les bords restent gérés par Windows.
                let p = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
                let top = p.rgrc[0].top;
                let r = DefWindowProcW(h, m, wp, lp);
                p.rgrc[0].top = top + if IsZoomed(h).as_bool() { frame_size(h) } else { 0 };
                return r;
            }
            WM_NCHITTEST => {
                let r = DefWindowProcW(h, m, wp, lp);
                if r.0 != HTCLIENT as isize {
                    return r;
                }
                let mut p = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: (lp.0 >> 16 & 0xFFFF) as i16 as i32 };
                let _ = ScreenToClient(h, &mut p);
                let k = with(|a| a.dpi).unwrap_or(96.0) / 96.0;
                let (x, y) = (p.x as f32 / k, p.y as f32 / k);
                let free = with(|a| [0, ui::id("view"), ui::id("ed-bg"), ui::id("mo-bg"), ui::id("welcome")].contains(&a.ui.hit((x, y)))).unwrap_or(false);
                if !IsZoomed(h).as_bool() && y < 5.0 {
                    let w = with(|a| a.dips().0).unwrap_or(0.0);
                    return LRESULT(if x < 10.0 { HTTOPLEFT } else if x > w - 10.0 { HTTOPRIGHT } else { HTTOP } as isize);
                }
                return LRESULT(if y < app::TOP_H && free { HTCAPTION } else { HTCLIENT } as isize);
            }
            WM_GETMINMAXINFO => {
                let k = GetDpiForWindow(h).max(96) as f32 / 96.0;
                let (mut mw, mut mh) = ((900.0 * k) as i32, (580.0 * k) as i32);
                // Jamais plus grand que l'écran courant : la fenêtre reste
                // réductible et utilisable même sur une petite résolution.
                use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
                let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                if GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
                    mw = mw.min(mi.rcWork.right - mi.rcWork.left);
                    mh = mh.min(mi.rcWork.bottom - mi.rcWork.top);
                }
                let i = &mut *(lp.0 as *mut MINMAXINFO);
                i.ptMinTrackSize = POINT { x: mw, y: mh };
                return LRESULT(0);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(h, &mut ps);
                let _ = EndPaint(h, &ps);
                if IsWindowVisible(h).as_bool() {
                    let t0 = std::time::Instant::now();
                    DRAWN.set(Some(t0));
                    if with(|a| a.frame()) == Some(true) {
                        pace(h, t0);
                    }
                    if let Some(ms) = with(|a| a.play_wait).flatten() {
                        SetTimer(Some(h), TIMER_PLAY, ms.max(10), None);
                    }
                }
                if !RESTING.load(std::sync::atomic::Ordering::Relaxed) || with(|a| a.ticking()) != Some(true) {
                    RESTING.store(true, std::sync::atomic::Ordering::Relaxed);
                    SetTimer(Some(h), TIMER_REST, if GetForegroundWindow() == h { 5000 } else { 1500 }, None);
                }
                if with(|a| !a.cmds.is_empty() || a.registered != (!a.recording).then(|| a.cfg.keys())) == Some(true) {
                    // Traité hors du dessin.
                    let _ = PostMessageW(Some(h), WM_NULL, WPARAM(1), LPARAM(0));
                }
                return LRESULT(0);
            }
            WM_NULL if wp.0 == 1 => {
                after();
                repaint(false);
                return LRESULT(0);
            }
            WM_SIZE => {
                let s = ((lp.0 & 0xFFFF) as u32, (lp.0 >> 16 & 0xFFFF) as u32);
                if wp.0 as u32 == SIZE_MINIMIZED {
                    with(|a| {
                        a.recording = false;
                        a.drop_target();
                    });
                    after();
                    sys::trim_memory();
                    return LRESULT(0);
                }
                with(|a| {
                    a.size = s;
                    a.maximized = wp.0 as u32 == SIZE_MAXIMIZED;
                    let bad = a.gfx.as_ref().is_some_and(|g| g.hrt.Resize(&D2D_SIZE_U { width: s.0.max(1), height: s.1.max(1) }).is_err());
                    if bad {
                        a.drop_target();
                    }
                });
                let _ = InvalidateRect(Some(h), None, false);
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                with(|a| {
                    a.dpi = (wp.0 & 0xFFFF) as f32;
                    a.drop_target();
                });
                let r = *(lp.0 as *const RECT);
                let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let p = mouse(lp);
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
                let need = with(|a| {
                    a.ui.mouse = p;
                    let hot = a.ui.hit(p);
                    if a.ui.active != 0 && a.ui.trail.len() < 4096 {
                        a.ui.trail.push(p);
                    }
                    let c = hot != a.ui.hot || a.ui.active != 0 || a.ui.mid || a.ui.cursor != ui::Cur::Arrow || hot == ui::id("canvas") || hot == ui::id("mo-track");
                    a.ui.hot = hot;
                    c
                });
                // Une souris de jeu envoie jusqu'à 1000 positions par seconde : une image en suit plusieurs.
                if need == Some(true) && !NEXT.get() {
                    pace(h, DRAWN.get().unwrap_or_else(std::time::Instant::now));
                }
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                with(|a| {
                    a.ui.mouse = (-1.0, -1.0);
                    a.ui.hot = 0;
                });
                let _ = InvalidateRect(Some(h), None, false);
                return LRESULT(0);
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let p = mouse(lp);
                SetCapture(h);
                input(|a| {
                    let u = &mut a.ui;
                    u.mouse = p;
                    u.hot = u.hit(p);
                    u.active = u.hot;
                    u.kbd = false;
                    u.focus = if u.fields.iter().any(|f| f.0 == u.hot) { u.hot } else { 0 };
                    if m == WM_LBUTTONDBLCLK {
                        u.double = u.hot;
                    }
                });
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let p = mouse(lp);
                with(|a| {
                    let u = &mut a.ui;
                    u.mouse = p;
                    u.hot = u.hit(p);
                    if u.active == u.hot {
                        u.clicked = u.active;
                    }
                    u.active = 0;
                });
                // Après la lecture du clic : ce retrait nous rappelle avec WM_CAPTURECHANGED.
                let _ = ReleaseCapture();
                input(|_| {});
                return LRESULT(0);
            }
            WM_CAPTURECHANGED => {
                with(|a| a.ui.active = 0);
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let p = mouse(lp);
                input(|a| {
                    a.ui.mouse = p;
                    a.ui.hot = a.ui.hit(p);
                    a.ui.right = a.ui.hot;
                });
                return LRESULT(0);
            }
            WM_MBUTTONDOWN | WM_MBUTTONUP => {
                let p = mouse(lp);
                input(|a| {
                    a.ui.mouse = p;
                    a.ui.mid = m == WM_MBUTTONDOWN;
                });
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                let d = (wp.0 >> 16 & 0xFFFF) as i16 as f32 / 120.0;
                with(|a| a.ui.wheel += d);
                let _ = InvalidateRect(Some(h), None, false);
                return LRESULT(0);
            }
            WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
                let c = match with(|a| a.ui.cursor).unwrap_or_default() {
                    ui::Cur::Arrow => IDC_ARROW,
                    ui::Cur::Text => IDC_IBEAM,
                    ui::Cur::Cross => IDC_CROSS,
                    ui::Cur::Move => IDC_SIZEALL,
                    ui::Cur::Side => IDC_SIZEWE,
                };
                if let Ok(c) = LoadCursorW(None, c) {
                    SetCursor(Some(c));
                }
                return LRESULT(1);
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = wp.0 as u32;
                if with(|a| a.recording) == Some(true) {
                    record_key(vk);
                    after();
                    repaint(false);
                    return LRESULT(0);
                }
                #[cfg(feature = "e2e")]
                if vk == 0x79 {
                    count::report(&format!("interface d2d {}", with(|a| a.gfx.as_ref().map(|g| gfx::refs(&g.fonts.d2d))).flatten().unwrap_or(0)));
                }
                if m == WM_SYSKEYDOWN {
                    return DefWindowProcW(h, m, wp, lp);
                }
                let mods = sys::current_mods();
                // Frappe de texte : la lettre arrive juste après avec WM_CHAR, inutile de dessiner deux fois.
                let letter = matches!(vk, 0x20 | 0x30..=0x5A | 0x60..=0x6F | 0xBA..=0xE2);
                if letter && mods != 2 && with(|a| a.typing()) == Some(true) {
                    return LRESULT(0);
                }
                // Les lettres en attente passent avant cette touche.
                if with(|a| !a.ui.chars.is_empty()) == Some(true) {
                    repaint(true);
                }
                input(|a| {
                    if vk == 0x09 {
                        a.ui.tab(mods & 4 != 0);
                        return;
                    }
                    if vk == 0x1B && !a.overlay_open() && !a.typing() {
                        a.ui.focus = 0;
                        a.ui.kbd = false;
                        a.selected = None;
                    }
                    a.ui.keys.push((vk, mods));
                });
                return LRESULT(0);
            }
            WM_KEYUP if wp.0 == 0x2C && with(|a| a.recording) == Some(true) => {
                // Impr écran n'envoie que le relâchement.
                record_key(0x2C);
                after();
                repaint(false);
                return LRESULT(0);
            }
            WM_CHAR => {
                if let Some(c) = char::from_u32(wp.0 as u32).filter(|c| !c.is_control()) {
                    if with(|a| a.typing()) == Some(true) {
                        with(|a| a.ui.chars.push(c));
                        repaint(false);
                    }
                }
                return LRESULT(0);
            }
            WM_KILLFOCUS => {
                with(|a| a.recording = false);
                after();
                return LRESULT(0);
            }
            WM_ACTIVATE => {
                if wp.0 & 0xFFFF != 0 && IsWindowVisible(h).as_bool() {
                    rescan();
                } else if IsWindowVisible(h).as_bool() {
                    SetTimer(Some(h), TIMER_REST, 1500, None);
                }
                return DefWindowProcW(h, m, wp, lp);
            }
            WM_SETTINGCHANGE => {
                with(|a| a.set_still());
                return DefWindowProcW(h, m, wp, lp);
            }
            WM_COPYDATA => {
                if CLOSING.get() {
                    return LRESULT(0);
                }
                let Some(s) = link::read_text(lp) else { return LRESULT(0) };
                match s.as_str() {
                    // Attendu par le gardien avant de photographier l'écran.
                    "hold" => {
                        with(|a| a.toasts.hold());
                    }
                    _ => {
                        ORDERS.with(|o| o.borrow_mut().push(s));
                        let _ = PostMessageW(Some(h), WM_ORDER, WPARAM(0), LPARAM(0));
                    }
                }
                return LRESULT(1);
            }
            WM_ORDER => {
                for s in ORDERS.with(|o| std::mem::take(&mut *o.borrow_mut())) {
                    if s == "release" {
                        release();
                    } else {
                        order(&s);
                    }
                }
                after();
                return LRESULT(0);
            }
            WM_WORK => {
                worker::take().into_iter().for_each(work);
                after();
                if IsWindowVisible(h).as_bool() {
                    let _ = InvalidateRect(Some(h), None, false);
                }
                return LRESULT(0);
            }
            WM_TIMER if wp.0 == TIMER_REST => {
                RESTING.store(false, std::sync::atomic::Ordering::Relaxed);
                let _ = KillTimer(Some(h), TIMER_REST);
                // Un travail en cours a encore besoin de sa mémoire.
                if worker::jobs() <= with(|a| a.decoding()).unwrap_or(0) {
                    with(|a| a.rest());
                    sys::trim_memory();
                }
                return LRESULT(0);
            }
            WM_TIMER if wp.0 == TIMER_PLAY => {
                let _ = KillTimer(Some(h), TIMER_PLAY);
                repaint(false);
                return LRESULT(0);
            }
            WM_TIMER if wp.0 == TIMER_MEM => {
                if with(|a| a.page == Page::About) != Some(true) || !IsWindowVisible(h).as_bool() {
                    let _ = KillTimer(Some(h), TIMER_MEM);
                }
                read_update();
                repaint(false);
                return LRESULT(0);
            }
            WM_TIMER if wp.0 == TIMER_VIDEO => {
                if on_video() {
                    read_video();
                    let soon = with(|a| a.video.starting()) == Some(true);
                    SetTimer(Some(h), TIMER_VIDEO, if soon { 250 } else { 1000 }, None);
                } else {
                    let _ = KillTimer(Some(h), TIMER_VIDEO);
                }
                return LRESULT(0);
            }
            WM_TIMER if wp.0 == TIMER_NOTE => {
                let _ = KillTimer(Some(h), TIMER_NOTE);
                repaint(false);
                return LRESULT(0);
            }
            WM_TIMER if wp.0 == TIMER_IDLE => {
                if link::core().is_none() && with(|a| a.held) == Some(true) {
                    release();
                }
                close_if_idle(h);
                return LRESULT(0);
            }
            WM_CLOSE => {
                if with(|a| a.cfg.close_tray) == Some(true) {
                    hide();
                    after();
                } else {
                    quit();
                }
                return LRESULT(0);
            }
            WM_DESTROY => {
                drop::detach(h);
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(h, m, wp, lp)
    }
}

extern "system" fn toast_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_TIMER => {
                with(|a| a.toasts.at(h).tick());
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_LBUTTONUP => {
                let a = with(|a| {
                    let t = a.toasts.at(h);
                    let k = t.scale();
                    t.click((lp.0 & 0xFFFF) as i16 as f32 / k, (lp.0 >> 16 & 0xFFFF) as i16 as f32 / k)
                })
                .flatten();
                if let Some(a) = a {
                    act(a);
                    after();
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}
