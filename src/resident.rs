//! Le gardien : la seule partie qui reste en mémoire. Raccourci global, capture, enregistrement, icône.
use crate::config::{self, Config, Notify};
use crate::format;
use crate::imaging::{self, Pixels};
use crate::link::*;
use crate::sys::{self, Hotkey};
use crate::{clipboard, moteur, presse, store, tray, update, video};
use std::cell::RefCell;
use std::path::PathBuf;
use std::time::Instant;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const SHOT_READY: u32 = WM_APP + 30;
const CORE_CLOSING: u32 = WM_APP + 31;
const FILM_END: u32 = WM_APP + 32;
const UPDATE_CHECKED: u32 = WM_APP + 33;
const UPDATE_FAILED: u32 = WM_APP + 34;
const MENU_DO: u32 = WM_APP + 35;
const VIDEO_END: u32 = WM_APP + 36;
const VIDEO_TIMER: usize = 2;
const UPDATE_TIMER: usize = 1;
const HOTKEY_ID: i32 = 1;
const GIF_ID: i32 = 2;
const REC_ID: i32 = 3;
const CLIP_ID: i32 = 4;
const READ_ID: i32 = 5;
const HIST_ADDED: u32 = WM_APP + 47;
const HIST_ID: i32 = 6;
/// Petite attente après une copie : certaines applications écrivent en plusieurs fois.
const HIST_TIMER: usize = 0x5A50;

struct Core {
    hwnd: HWND,
    cfg: Config,
    /// Raccourcis demandés à Windows : capture, GIF, vidéo, clip.
    reg: [Option<Hotkey>; 6],
    ok: [bool; 6],
    video: Video,
    /// Windows nous prévient des copies.
    hist: bool,
    /// Un film est en cours, ou sa zone est en train d'être choisie.
    filming: bool,
    paused: bool,
    /// Suspendus depuis le menu, jusqu'à ce que l'utilisateur les remette.
    suspended: bool,
    /// Le menu est en train de s'ouvrir.
    menu: Option<Instant>,
    ui: HWND,
    launched: Option<Instant>,
    queue: Vec<String>,
    taskbar: u32,
    /// Version plus récente trouvée, 0 sinon.
    update: usize,
    checking: bool,
    /// La recherche en cours a été demandée : on répond même si rien n'est nouveau.
    asked: bool,
    installing: Option<Instant>,
}

/// Suivi du moteur vidéo, qui vit dans son propre programme.
#[derive(Default)]
struct Video {
    /// Le programme est lancé.
    up: bool,
    /// Il a répondu au moins une fois.
    ready: bool,
    replay: bool,
    film: Option<Instant>,
    /// Fermeture demandée par Zonshot : ce n'est pas une panne.
    closing: bool,
    /// Pannes à la suite. Après trois, le replay ne se relance plus tout seul.
    fails: u32,
    /// Dernière fois qu'un programme occupait tout l'écran.
    seen: Option<Instant>,
    /// Réglages avec lesquels le moteur a démarré.
    with: Option<config::Video>,
    /// Visualiseur de frappe avec lequel il a démarré : disposition, coin, souris.
    keys: (u8, u8, bool),
    /// Le moteur est en train d'être changé ou effacé.
    locked: bool,
}

struct Shot {
    px: Pixels,
    png: Vec<u8>,
    saved: Option<Result<PathBuf, String>>,
}

thread_local! {
    static CORE: RefCell<Option<Core>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&mut Core) -> T) -> Option<T> {
    CORE.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

pub unsafe fn run(auto: bool) -> windows::core::Result<()> {
    let inst: HINSTANCE = GetModuleHandleW(None)?.into();
    RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: CORE_CLASS, ..Default::default() });
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW, CORE_CLASS, w!("Zonshot"), WS_POPUP, 0, 0, 0, 0, None, None, Some(inst), None,
    )?;
    let cfg = Config::load();
    cfg.save();
    // Réécrit à chaque lancement : le chemin reste juste même si le fichier .exe a été déplacé.
    sys::set_autostart(cfg.autostart);
    let hidden = auto && cfg.start_min;
    CORE.with(|c| {
        *c.borrow_mut() = Some(Core {
            hwnd,
            cfg,
            reg: [None; 6],
            ok: [true; 6],
            video: Video::default(),
            hist: false,
            filming: false,
            paused: false,
            suspended: false,
            menu: None,
            ui: HWND::default(),
            launched: None,
            queue: Vec::new(),
            taskbar: RegisterWindowMessageW(w!("TaskbarCreated")),
            update: 0,
            checking: false,
            asked: false,
            installing: None,
        })
    });
    // Une recherche peu après le lancement, puis une fois par jour.
    if update::enabled() {
        SetTimer(Some(hwnd), UPDATE_TIMER, 30_000, None);
    }
    if !sync()[0] {
        notify("badkey", true);
    }
    hist_sync();
    hist_tidy();
    video_sync();
    if !hidden {
        open("show");
    }
    sys::trim_memory();

    let mut m = MSG::default();
    while GetMessageW(&mut m, None, 0, 0).0 > 0 {
        let _ = TranslateMessage(&m);
        DispatchMessageW(&m);
    }
    tray::remove(hwnd);
    Ok(())
}

fn tip() -> String {
    with(|c| if c.video.film.is_some() { format!("Vidéo en cours. {} pour arrêter", c.cfg.video.rec_key.label()) } else if c.suspended { "Raccourcis suspendus".into() } else { format!("Capturer : {}", c.cfg.hotkey.label()) }).unwrap_or_default()
}

/// Aligne les raccourcis globaux et l'icône sur les réglages. Renvoie `false` pour un raccourci déjà pris.
fn sync() -> [bool; 6] {
    let Some((h, want, have, ok, film)) = with(|c| (c.hwnd, if c.paused || c.suspended { [None; 6] } else { c.cfg.keys() }, c.reg, c.ok, c.video.film.is_some())) else { return [true; 6] };
    tray::add(h, &tip(), film);
    if want == have && ok == [true; 6] {
        return ok;
    }
    let mut ok = [true; 6];
    let ids = [HOTKEY_ID, GIF_ID, REC_ID, CLIP_ID, READ_ID, HIST_ID];
    unsafe {
        // Tous libérés d'abord : deux raccourcis peuvent avoir été échangés.
        for id in ids {
            let _ = UnregisterHotKey(Some(h), id);
        }
        for (i, id) in ids.into_iter().enumerate() {
            if let Some(k) = want[i] {
                ok[i] = RegisterHotKey(Some(h), id, HOT_KEY_MODIFIERS(k.mods) | MOD_NOREPEAT, k.vk).is_ok();
                // Windows garde Win + V pour lui jusqu'à la prochaine session : un raccourci voisin en attendant.
                if !ok[i] && id == HIST_ID && k == presse::WIN_V {
                    let s = presse::SPARE;
                    let _ = RegisterHotKey(Some(h), id, HOT_KEY_MODIFIERS(s.mods) | MOD_NOREPEAT, s.vk);
                }
            }
        }
    }
    with(|c| {
        c.reg = want;
        c.ok = ok;
    });
    ok
}

/// Demande à Windows de prévenir à chaque copie, ou d'arrêter. Aucune surveillance en boucle.
fn hist_sync() {
    let Some((h, want, have)) = with(|c| (c.hwnd, c.cfg.hist, std::mem::replace(&mut c.hist, c.cfg.hist))) else { return };
    unsafe {
        if want && !have {
            let _ = AddClipboardFormatListener(h);
        } else if have && !want {
            let _ = RemoveClipboardFormatListener(h);
        }
    }
}

/// Lit la copie dans un fil à part, qui s'arrête aussitôt : les raccourcis et les jeux ne l'attendent pas.
fn hist_take() {
    let Some((me, max, days, secret)) = with(|c| (c.hwnd.0 as isize, c.cfg.hist_max, c.cfg.hist_days, c.cfg.hist_secret)) else { return };
    std::thread::spawn(move || {
        sys::background_thread();
        if presse::take(&presse::Store::mine(), max, days, secret) {
            unsafe {
                let _ = PostMessageW(Some(HWND(me as *mut _)), HIST_ADDED, WPARAM(0), LPARAM(0));
            }
        }
    });
}

/// Retire ce qui est trop vieux, au lancement puis une fois par jour.
fn hist_tidy() {
    if let Some((max, days)) = with(|c| (c.cfg.hist_max, c.cfg.hist_days)) {
        std::thread::spawn(move || {
            sys::background_thread();
            presse::Store::mine().tidy(max, days);
        });
    }
}

/// Transmet un ordre à l'interface, en la lançant si besoin.
fn tell(cmd: &str) {
    let Some((me, ui)) = with(|c| (c.hwnd, c.ui)) else { return };
    match send_text(ui, me, cmd) {
        Sent::Done | Sent::Stuck => return,
        Sent::Gone => {}
    }
    let launch = with(|c| {
        c.ui = HWND::default();
        c.queue.push(cmd.to_string());
        // Une interface déjà en cours de lancement prendra la file entière.
        let l = c.launched.is_none_or(|t| t.elapsed().as_secs() > 15);
        if l {
            c.launched = Some(Instant::now());
        }
        l
    });
    if launch == Some(true) {
        let done = std::env::current_exe().and_then(|e| std::process::Command::new(e).arg("--ui").spawn());
        if done.is_err() {
            with(|c| c.launched = None);
        }
    }
}

/// Un ordre qui affiche une notification. Si elle est coupée, l'interface n'est pas lancée pour rien.
fn notify(cmd: &str, error: bool) {
    match with(|c| c.cfg.notify) {
        // En jeu plein écran, rien ne se lance et rien ne passe devant le jeu.
        _ if sys::gaming() => whisper(cmd),
        Some(Notify::All) => tell(cmd),
        Some(Notify::Errors) if error => tell(cmd),
        _ => whisper(cmd),
    }
}

/// La carte des clips et des vidéos : elle a son propre réglage, et se montre aussi devant un jeu.
fn card(cmd: &str) {
    if with(|c| c.cfg.film_card) == Some(true) {
        tell(cmd);
    } else {
        whisper(cmd);
    }
}

/// Comme `tell`, pour un ordre qui met la fenêtre au premier plan.
fn open(cmd: &str) {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    tell(cmd);
}

/// Seulement si l'interface tourne déjà.
fn whisper(cmd: &str) {
    if let Some((me, ui)) = with(|c| (c.hwnd, c.ui)) {
        send_text(ui, me, cmd);
    }
}

/// Lance le film dans son propre processus. Un deuxième appel l'arrête.
fn film() {
    use std::os::windows::process::CommandExt;
    let Some((me, busy)) = with(|c| (c.hwnd.0 as isize, std::mem::replace(&mut c.filming, true))) else { return };
    if busy || crate::capture::busy() {
        if !busy {
            with(|c| c.filming = false);
        }
        unsafe {
            if let Ok(h) = FindWindowW(crate::film::CLASS, None) {
                let _ = PostMessageW(Some(h), crate::film::STOP, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }
    whisper("hold");
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    std::thread::spawn(move || {
        const NO_WINDOW: u32 = 0x0800_0000;
        let run = std::env::current_exe().and_then(|e| std::process::Command::new(e).arg("--gif").creation_flags(NO_WINDOW).output());
        let said = run.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let p = Box::into_raw(Box::new(said));
        unsafe {
            if PostMessageW(Some(HWND(me as *mut _)), FILM_END, WPARAM(0), LPARAM(p as isize)).is_err() {
                drop(Box::from_raw(p));
            }
        }
    });
}

fn film_end(said: &str) {
    let Some((h, copy)) = with(|c| {
        c.filming = false;
        (c.hwnd, c.cfg.autocopy)
    }) else {
        return;
    };
    whisper("release");
    let f: Vec<&str> = said.split('\n').collect();
    match f[..] {
        ["ok", path, ms] => {
            let state = match copy {
                false => "0",
                true if clipboard::set_file(h, std::path::Path::new(path)) => "1",
                true => "2",
            };
            notify(&format!("gif\n{path}\n{state}\n{ms}"), state == "2");
        }
        ["rien"] => {}
        ["err", why] => notify(&format!("nogif\n{why}"), true),
        _ => notify("nogif\nL'enregistrement s'est arrêté.", true),
    }
}

/// L'écran est déjà pris par une sélection. Pendant un film, une capture reste possible.
fn taken() -> bool {
    crate::capture::busy() || with(|c| c.filming) == Some(true) && unsafe { FindWindowW(crate::film::CLASS, None) }.is_err()
}

fn shoot() {
    if taken() {
        return;
    }
    whisper("hold");
    let Some(opts) = with(|c| {
        crate::capture::tint(&c.cfg);
        crate::capture::Opts { dim: c.cfg.dim, loupe: c.cfg.loupe, guides: c.cfg.guides, hint: crate::capture::HINT }
    }) else { return };
    let r = crate::capture::run(opts);
    whisper("release");
    match r {
        Ok(Some(px)) => keep(px),
        Ok(None) => {}
        Err(()) => notify("noshot", true),
    }
    sys::trim_memory();
    #[cfg(feature = "e2e")]
    crate::count::report("gardien");
}

/// Capture tout l'écran, depuis le menu.
fn shoot_screen() {
    if taken() {
        return;
    }
    whisper("hold");
    // Le menu et la fenêtre de Zonshot doivent avoir quitté l'écran.
    std::thread::sleep(std::time::Duration::from_millis(160));
    let r = crate::capture::screen();
    whisper("release");
    match r {
        Ok(px) => keep(px),
        Err(()) => notify("noshot", true),
    }
}

/// Enregistre et copie une image, en arrière-plan.
fn keep(px: Pixels) {
            let Some((h, dir, fmt, q)) = with(|c| (c.hwnd.0 as isize, c.cfg.saves().then(|| c.cfg.dir.clone()), c.cfg.format, c.cfg.quality)) else { return };
            let stem = sys::file_stamp();
            std::thread::spawn(move || {
                // Un jeu garde la priorité sur l'encodage.
                sys::background_thread();
                // Captures rapprochées : une seule est encodée à la fois.
                let _g = crate::worker::one();
                // Le presse-papiers et les fichiers d'attente restent en PNG, compris partout.
                let shot = imaging::encode_png(&px).ok().map(|png| {
                    let saved = dir.map(|d| {
                        let own = if fmt == format::Format::Png { None } else { format::encode(&px, fmt, q) };
                        let (data, ext) = own.as_ref().map_or((&png, "png"), |o| (o, fmt.ext()));
                        store::save_unique(&d, &stem, ext, data).map_err(|e| sys::why(&e))
                    });
                    Shot { px, png, saved }
                });
                let p = Box::into_raw(Box::new(shot));
                unsafe {
                    if PostMessageW(Some(HWND(h as *mut _)), SHOT_READY, WPARAM(0), LPARAM(p as isize)).is_err() {
                        drop(Box::from_raw(p));
                    }
                }
            });
}

fn shot_ready(s: Option<Shot>) {
    let Some(s) = s else {
        notify("nopng", true);
        return;
    };
    let Some((h, copy, level)) = with(|c| (c.hwnd, c.cfg.autocopy, c.cfg.notify)) else { return };
    // Enregistrement impossible et notifications coupées : la copie sauve au moins l'image.
    let copy = copy || level == Notify::Off && matches!(s.saved, Some(Err(_)));
    let state = match copy {
        false => "0",
        true if clipboard::set_image(h, &s.px, &s.png) => "1",
        true => "2",
    };
    let (path, why) = match s.saved {
        Some(Ok(p)) => {
            notify(&format!("shot\n{}\n{state}", p.display()), state == "2");
            return;
        }
        Some(Err(e)) => (None, e.replace(['\r', '\n'], " ")),
        None => (Some(()), String::new()),
    };
    // Personne ne verra la proposition de l'enregistrer : pas de fichier temporaire à préparer.
    if path.is_some() && level != Notify::All || level == Notify::Off {
        if path.is_none() {
            whisper(&format!("failed\n\n{why}"));
        } else if state == "2" {
            notify("nocopy", true);
        }
        return;
    }
    // Non enregistrée : l'image passe par un fichier temporaire, que l'interface lit puis efface.
    let tmp = std::env::temp_dir();
    match store::save_unique(&tmp, &format!("zonshot-attente-{}", std::process::id()), "png", &s.png) {
        Ok(t) if path.is_some() => tell(&format!("pending\n{}\n{state}", t.display())),
        Ok(t) => tell(&format!("failed\n{}\n{why}", t.display())),
        Err(_) => tell(&format!("failed\n\n{why}")),
    }
}

// ------------------------------------------------------------------ vidéo

/// Envoie un ordre au moteur vidéo. `false` : il ne tourne pas.
fn to_video(msg: u32, w: usize) -> bool {
    unsafe { FindWindowW(video::CLASS, None).is_ok_and(|h| PostMessageW(Some(h), msg, WPARAM(w), LPARAM(0)).is_ok()) }
}

/// Lance le moteur vidéo dans son propre programme.
fn video_start(replay: bool, film: bool) {
    let Some((me, busy)) = with(|c| {
        let busy = c.video.up || c.video.locked;
        if !busy {
            c.video = Video { up: true, fails: c.video.fails, seen: c.video.seen, with: Some(c.cfg.video.clone()), keys: keys(&c.cfg), ..Default::default() };
        }
        (c.hwnd.0 as isize, busy)
    }) else {
        return;
    };
    if busy {
        return;
    }
    std::thread::spawn(move || {
        let flag = |b: bool| if b { "1" } else { "0" };
        let done = moteur::exe().and_then(|e| std::process::Command::new(e).arg("--video").arg(flag(replay)).arg(flag(film)).status());
        unsafe {
            let _ = PostMessageW(Some(HWND(me as *mut _)), VIDEO_END, WPARAM(done.is_ok_and(|s| s.success()) as usize), LPARAM(0));
        }
    });
}

fn video_usable() -> bool {
    if with(|c| c.cfg.video.on) != Some(true) {
        open("videos");
        return false;
    }
    if !moteur::ready() {
        notify("novideo\nLe moteur vidéo n'est pas installé. Ouvre les paramètres vidéo.", true);
        return false;
    }
    true
}

/// Commence ou termine un enregistrement.
fn record() {
    if !video_usable() || to_video(video::RECORD, 0) {
        return;
    }
    // Un moteur en train de démarrer ou de se fermer finit d'abord.
    if let Some(false) = with(|c| c.video.up) {
        with(|c| c.video.fails = 0);
        let keep = replay_wanted();
        video_start(keep, true);
    }
}

fn clip() {
    if !video_usable() {
        return;
    }
    if with(|c| c.video.replay) == Some(true) && to_video(video::CLIP, 0) {
        return;
    }
    let why = match with(|c| (c.cfg.video.replay, c.cfg.video.games)) {
        Some((true, true)) => "Le replay démarre quand un programme est en plein écran.",
        Some((true, false)) => "Le replay démarre. Réessaie dans quelques secondes.",
        _ => "Le replay est coupé. Active-le dans les paramètres vidéo.",
    };
    notify(&format!("novideo\n{why}"), true);
}

/// Le replay doit-il tourner maintenant ?
fn replay_wanted() -> bool {
    /// En sortant du plein écran, on garde le replay un moment : le temps de revenir, ou de garder un clip.
    const GRACE: u64 = 45;
    with(|c| {
        let v = &c.cfg.video;
        if !v.on || !v.replay || c.video.fails >= 3 || c.video.locked {
            return false;
        }
        if !v.games {
            return true;
        }
        // Pendant un enregistrement, le replay tourne aussi, pour pouvoir garder un clip
        // sans couper l'enregistrement, même en mode « seulement en plein écran ».
        if c.video.film.is_some() {
            return true;
        }
        if sys::full_screen() {
            c.video.seen = Some(Instant::now());
        }
        c.video.seen.is_some_and(|t| t.elapsed().as_secs() < GRACE)
    })
    .unwrap_or(false)
}

fn keys(c: &Config) -> (u8, u8, bool) {
    (c.keyviz, c.keyviz_corner, c.keyviz_mouse)
}

/// Aligne le moteur vidéo sur les réglages. Appelé après un changement, puis toutes les trois secondes si le replay attend un jeu.
fn video_sync() {
    let Some((h, v)) = with(|c| (c.hwnd, c.cfg.video.clone())) else { return };
    let watch = v.on && v.replay;
    unsafe {
        if watch {
            SetTimer(Some(h), VIDEO_TIMER, 3000, None);
        } else {
            let _ = KillTimer(Some(h), VIDEO_TIMER);
        }
    }
    let want = replay_wanted();
    let Some((up, ready, on, film, old)) = with(|c| (c.video.up, c.video.ready, c.video.replay, c.video.film.is_some(), c.video.with.clone())) else { return };
    if !up {
        if want && moteur::ready() {
            video_start(true, false);
        }
        return;
    }
    if !ready {
        return;
    }
    // Le volume change en direct. Le reste demande un nouveau départ, après l'enregistrement en cours.
    if let Some(old) = old {
        let same = old.engine() == v.engine() && with(|c| c.video.keys == keys(&c.cfg)) == Some(true);
        if (old.desk_vol, old.mic_vol) != (v.desk_vol, v.mic_vol) && same {
            to_video(video::SOUND, 0);
            with(|c| c.video.with = Some(v.clone()));
        }
        if !same && !film {
            video_close();
            return;
        }
    }
    if want != on {
        to_video(video::REPLAY, want as usize);
    }
}

fn video_close() {
    with(|c| c.video.closing = true);
    to_video(video::QUIT, 0);
}

/// Le son part d'ici, sans attendre l'interface : il confirme aussi en jeu plein écran, où rien ne s'affiche.
fn ding(clip: bool) {
    crate::son::play(with(|c| c.cfg.film_sound).unwrap_or(0), clip);
}

/// Nouvelles du moteur vidéo.
fn video_said(s: &str) {
    let f: Vec<&str> = s.split('\n').collect();
    match f[1..] {
        ["etat", replay, film, _] => {
            let was = with(|c| {
                let was = c.video.film.is_some();
                c.video.ready = true;
                c.video.replay = replay == "1";
                c.video.film = if film == "1" { c.video.film.or(Some(Instant::now())) } else { None };
                if replay == "1" || film == "1" {
                    c.video.fails = 0;
                }
                was
            });
            if was == Some(false) && film == "1" {
                card("filme");
            }
            sync();
            video_sync();
        }
        ["film", path, ms] => {
            ding(false);
            card(&format!("film\n{path}\n{ms}"));
        }
        ["clip", path] => {
            ding(true);
            card(&format!("clip\n{path}"));
        }
        ["err", why] => {
            // Un moteur qui refuse de démarrer n'est pas relancé en boucle.
            with(|c| if !c.video.ready { c.video.fails = 3 });
            notify(&format!("novideo\n{why}"), true);
        }
        _ => {}
    }
}

fn video_end(ok: bool) {
    let Some(asked) = with(|c| {
        let v = std::mem::take(&mut c.video);
        c.video.locked = v.locked;
        c.video.seen = v.seen;
        // Mort avant d'avoir répondu : inutile d'insister. Sinon, trois essais.
        c.video.fails = if ok || v.closing { v.fails } else if v.ready { v.fails + 1 } else { 3 };
        v.closing
    }) else {
        return;
    };
    if !ok && !asked {
        notify("novideo\nLe moteur vidéo s'est arrêté tout seul.", true);
    }
    sync();
    video_sync();
}

fn video_state() -> usize {
    with(|c| {
        let v = &c.video;
        let secs = v.film.map_or(0, |t| t.elapsed().as_secs() as usize);
        v.up as usize | (v.replay as usize) << 1 | (v.film.is_some() as usize) << 2 | ((v.up && !v.ready) as usize) << 3 | secs << 8
    })
    .unwrap_or(0)
}

/// Le moteur est coupé le temps d'être changé ou effacé. Répond 1 quand son programme est fermé.
fn video_lock(on: bool) -> usize {
    with(|c| {
        c.video.locked = on;
        c.video.fails = 0;
    });
    if on {
        video_close();
        return (with(|c| c.video.up) != Some(true)) as usize;
    }
    video_sync();
    1
}

fn check_update(asked: bool) {
    let Some((me, busy)) = with(|c| {
        c.asked |= asked;
        (c.hwnd.0 as isize, std::mem::replace(&mut c.checking, true))
    }) else {
        return;
    };
    if busy || !update::enabled() {
        return;
    }
    std::thread::spawn(move || {
        let (code, version) = match update::look() {
            update::Answer::UpToDate => (0, 0),
            update::Answer::Found(n) => (1, n),
            update::Answer::Failed => (2, 0),
        };
        unsafe {
            let _ = PostMessageW(Some(HWND(me as *mut _)), UPDATE_CHECKED, WPARAM(code), LPARAM(version as isize));
        }
    });
}

fn update_checked(code: usize, version: usize) {
    let Some((asked, new)) = with(|c| {
        c.checking = false;
        let new = code == 1 && c.update != version;
        match code {
            0 => c.update = 0,
            1 => c.update = version,
            _ => {}
        }
        (std::mem::take(&mut c.asked), new)
    }) else {
        return;
    };
    let found = format!("majdispo\n{}", update::label(version));
    match (code, asked) {
        (1, true) => open(&found),
        // Une seule annonce par version.
        (1, false) if new => notify(&found, false),
        (0, true) => open("majok"),
        (2, true) => open("majko"),
        _ => {}
    }
}

fn install_update() {
    let Some(Some((me, version))) = with(|c| {
        let busy = c.installing.is_some_and(|t| t.elapsed().as_secs() < 120);
        (!busy && c.update != 0).then(|| {
            c.installing = Some(Instant::now());
            (c.hwnd.0 as isize, c.update)
        })
    }) else {
        return;
    };
    notify(&format!("majencours\n{}", update::label(version)), false);
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    std::thread::spawn(move || {
        if !update::install() {
            unsafe {
                let _ = PostMessageW(Some(HWND(me as *mut _)), UPDATE_FAILED, WPARAM(0), LPARAM(0));
            }
        }
    });
}

/// Ouvre le menu de Zonshot dans son propre processus. `false` : celui de Windows prend le relais.
fn menu() -> bool {
    unsafe {
        if let Ok(h) = FindWindowW(crate::menu::CLASS, None) {
            // Déjà ouvert : un deuxième clic le ferme.
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            return true;
        }
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    let Some((off, found, wait)) = with(|c| (c.suspended, c.update, c.menu.is_some_and(|t| t.elapsed().as_millis() < 700))) else { return true };
    if wait {
        return true;
    }
    let maj = match found {
        _ if !update::enabled() => String::new(),
        0 => "Chercher une mise à jour".into(),
        n => format!("Installer la version {}", update::label(n)),
    };
    let ok = std::env::current_exe().and_then(|e| std::process::Command::new(e).arg("--menu").arg(if off { "1" } else { "0" }).arg(maj).arg(video_state().to_string()).spawn()).is_ok();
    if ok {
        with(|c| c.menu = Some(Instant::now()));
    }
    ok
}

/// Choix fait dans le menu.
fn menu_do(s: &str) {
    let f: Vec<&str> = s.split('\n').collect();
    let path = f.get(2).copied().unwrap_or("");
    match f.get(1).copied().unwrap_or("") {
        "zone" => shoot(),
        "ecran" => shoot_screen(),
        "gif" => film(),
        "video" => record(),
        "clip" => clip(),
        "vue" => open(&format!("view\n{path}")),
        "copie" => tell(&format!("copy\n{path}")),
        "lien" => open(&format!("link\n{path}")),
        "galerie" => open("gallery"),
        "stats" => open("stats"),
        "videos" => open("videos"),
        "reglages" => open("settings"),
        "dossier" => {
            if let Some(d) = with(|c| c.cfg.dir.clone()) {
                let _ = std::fs::create_dir_all(&d);
                let _ = std::process::Command::new("explorer.exe").arg(d).spawn();
            }
        }
        "maj" if with(|c| c.update != 0) == Some(true) => install_update(),
        "maj" => check_update(true),
        "quitter" => quit(),
        _ => {}
    }
}

/// L'interface demande confirmation si une image est en cours de modification.
fn quit() {
    let Some((me, ui, h)) = with(|c| (c.hwnd, c.ui, c.hwnd)) else { return };
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        if !matches!(send_text(ui, me, "quit"), Sent::Done) {
            let _ = DestroyWindow(h);
        }
    }
}

extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_HOTKEY if wp.0 as i32 == HOTKEY_ID => shoot(),
            WM_HOTKEY if wp.0 as i32 == GIF_ID => film(),
            WM_HOTKEY if wp.0 as i32 == REC_ID => record(),
            WM_HOTKEY if wp.0 as i32 == CLIP_ID => clip(),
            WM_HOTKEY if wp.0 as i32 == READ_ID => crate::ocr::run(),
            WM_HOTKEY if wp.0 as i32 == HIST_ID => open("clipboard"),
            WM_CLIPBOARDUPDATE => {
                if with(|c| c.cfg.hist && c.cfg.hist_pause <= sys::now_unix()) == Some(true) {
                    SetTimer(Some(h), HIST_TIMER, 120, None);
                }
            }
            WM_TIMER if wp.0 == HIST_TIMER => {
                let _ = KillTimer(Some(h), HIST_TIMER);
                hist_take();
            }
            HIST_ADDED => {
                whisper("presse");
                sys::trim_memory();
            }
            CORE_VIDEO => match wp.0 {
                0 => record(),
                1 => clip(),
                n => return LRESULT(video_lock(n == 2) as isize),
            },
            CORE_VIDEO_STATE => return LRESULT(video_state() as isize),
            VIDEO_END => video_end(wp.0 == 1),
            CORE_FILM => film(),
            FILM_END => film_end(&Box::from_raw(lp.0 as *mut String)),
            CORE_CAPTURE => {
                if taken() {
                    whisper("release");
                }
                shoot()
            }
            CORE_READY => {
                let q = with(|c| {
                    c.ui = HWND(wp.0 as *mut _);
                    c.launched = None;
                    std::mem::take(&mut c.queue)
                });
                q.into_iter().flatten().for_each(|s| tell(&s));
            }
            CORE_RELOAD => {
                with(|c| {
                    c.cfg = Config::load();
                    c.video.fails = 0;
                });
                hist_sync();
                video_sync();
            }
            CORE_SUSPEND => {
                with(|c| c.suspended = wp.0 == 1);
                sync();
            }
            // Le menu attend la réponse : l'ordre est mis de côté, puis exécuté.
            WM_COPYDATA => {
                let Some(s) = read_text(lp).filter(|s| s.starts_with("menu\n") || s.starts_with("video\n")) else { return LRESULT(0) };
                let p = Box::into_raw(Box::new(s));
                if PostMessageW(Some(h), MENU_DO, WPARAM(0), LPARAM(p as isize)).is_err() {
                    drop(Box::from_raw(p));
                }
                return LRESULT(1);
            }
            MENU_DO => {
                let s = Box::from_raw(lp.0 as *mut String);
                if s.starts_with("video\n") { video_said(&s) } else { menu_do(&s) }
            }
            CORE_PAUSE => {
                with(|c| {
                    c.paused = wp.0 == 1;
                    if !c.paused {
                        c.cfg = Config::load();
                    }
                });
                hist_sync();
                let bits = sync().iter().enumerate().fold(KEYS, |n, (i, ok)| n | (!ok as usize) << i);
                video_sync();
                return LRESULT(bits as isize);
            }
            CORE_QUIT => {
                let _ = DestroyWindow(h);
            }
            CORE_CLOSE => {
                // La réponse part d'abord, la fermeture suit.
                let _ = PostMessageW(Some(h), CORE_CLOSING, WPARAM(0), LPARAM(0));
                return LRESULT(CLOSE_OK as isize);
            }
            CORE_CLOSING => quit(),
            CORE_SHOW => open("show"),
            CORE_UPDATE if wp.0 == 1 => install_update(),
            CORE_UPDATE => check_update(true),
            CORE_UPDATE_FOUND => return LRESULT(with(|c| c.update).unwrap_or(0) as isize),
            UPDATE_CHECKED => update_checked(wp.0, lp.0 as usize),
            UPDATE_FAILED => {
                with(|c| c.installing = None);
                notify("majrate", true);
            }
            WM_TIMER if wp.0 == UPDATE_TIMER => {
                SetTimer(Some(h), UPDATE_TIMER, 24 * 3600 * 1000, None);
                check_update(false);
                hist_tidy();
            }
            WM_TIMER if wp.0 == VIDEO_TIMER => video_sync(),
            SHOT_READY => {
                shot_ready(*Box::from_raw(lp.0 as *mut Option<Shot>));
                sys::trim_memory();
            }
            tray::WM_TRAY => match lp.0 as u32 & 0xFFFF {
                WM_LBUTTONUP => open("show"),
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    if menu() {
                        return LRESULT(0);
                    }
                    let (l, g) = with(|c| (c.cfg.hotkey.label(), c.cfg.gif_key.label())).unwrap_or_default();
                    let found = with(|c| c.update).unwrap_or(0);
                    let item = update::enabled().then(|| if found == 0 { "Chercher une mise à jour".to_string() } else { format!("Installer la version {}", update::label(found)) });
                    match tray::menu(h, &l, &g, item.as_deref()) {
                        7 if found != 0 => install_update(),
                        7 => check_update(true),
                        1 => shoot(),
                        2 => open("show"),
                        3 => open("gallery"),
                        4 => open("settings"),
                        5 => quit(),
                        6 => film(),
                        _ => {}
                    }
                }
                _ => {}
            },
            WM_DESTROY => {
                // Un film en cours se termine proprement au lieu de rester seul.
                if let Ok(f) = FindWindowW(crate::film::CLASS, None) {
                    let _ = PostMessageW(Some(f), crate::film::STOP, WPARAM(0), LPARAM(0));
                }
                to_video(video::QUIT, 0);
                PostQuitMessage(0)
            }
            _ if m != 0 && with(|c| c.taskbar) == Some(m) => {
                // L'explorateur a redémarré : on remet l'icône.
                tray::add(h, &tip(), with(|c| c.video.film.is_some()) == Some(true));
            }
            _ => return DefWindowProcW(h, m, wp, lp),
        }
        LRESULT(0)
    }
}
