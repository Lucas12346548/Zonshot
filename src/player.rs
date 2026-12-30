//! Lecteur vidéo intégré. Le moteur est libmpv (mpv sur FFmpeg), qui lit tous les formats et décode avec la carte graphique.
//!
//! mpv dessine la vidéo dans une fenêtre fille de Zonshot. Un fil à part possède le lecteur mpv et reçoit les ordres
//! par un canal ; l'interface lit l'avancement dans `Shared`. mpv se charge à l'ouverture et libère tout à la fermeture.
#![allow(dead_code)]
use crate::mpv::Mpv;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

enum Cmd {
    Toggle,
    Pause(bool),
    /// Remplit la fenêtre en rognant les bords, comme l'export recadré.
    Fill(bool),
    Seek(f64),
    /// Adresse mpv et temps de départ.
    Load(String, f64),
    /// Mélange des pistes son, voir `Mpv::mix`.
    Mix(String),
    Volume(f32),
    Mute(bool),
    Speed(f64),
    Frame(bool),
    Quit,
}

/// Ce que l'interface lit à chaque image. Que des nombres, jamais d'objet du moteur.
#[derive(Default, Clone, Copy)]
pub struct Shared {
    pub pos: f64,
    pub dur: f64,
    pub playing: bool,
    pub ended: bool,
    pub ready: bool,
    pub failed: bool,
    /// Nombre de pistes son.
    pub sounds: usize,
}

pub struct Player {
    /// Fenêtre fille où la vidéo se dessine.
    pub hwnd: HWND,
    tx: Sender<Cmd>,
    shared: Arc<Mutex<Shared>>,
    thread: Option<JoinHandle<()>>,
}

/// Vrai si libmpv est présent (fichier livré à côté de l'exe).
pub fn engine_ready() -> bool {
    Mpv::available()
}

const CLASS: PCWSTR = windows::core::w!("ZonshotVideo");

extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_ERASEBKGND => LRESULT(1),
            _ => DefWindowProcW(h, m, w, l),
        }
    }
}

fn register() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: hinst.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(std::ptr::null_mut()),
            ..Default::default()
        };
        RegisterClassW(&wc);
    });
}

impl Player {
    pub fn open(parent: HWND, path: &Path, area: RECT) -> Option<Player> {
        if !Mpv::available() {
            return None;
        }
        register();
        let hwnd = unsafe {
            let hinst = GetModuleHandleW(None).ok()?;
            CreateWindowExW(
                Default::default(),
                CLASS,
                PCWSTR::null(),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
                area.left,
                area.top,
                area.right - area.left,
                area.bottom - area.top,
                Some(parent),
                None,
                Some(hinst.into()),
                None,
            )
            .ok()?
        };
        let (tx, rx) = channel();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let path = path.to_path_buf();
        let child = hwnd.0 as isize;
        let sh = shared.clone();
        let thread = std::thread::spawn(move || run(child, path, sh, rx));
        Some(Player { hwnd, tx, shared, thread: Some(thread) })
    }

    pub fn toggle(&self) {
        let _ = self.tx.send(Cmd::Toggle);
    }
    pub fn pause(&self, on: bool) {
        let _ = self.tx.send(Cmd::Pause(on));
    }
    pub fn fill(&self, on: bool) {
        let _ = self.tx.send(Cmd::Fill(on));
    }
    pub fn mix(&self, graph: String) {
        let _ = self.tx.send(Cmd::Mix(graph));
    }
    pub fn load(&self, url: String, at: f64) {
        let _ = self.tx.send(Cmd::Load(url, at.max(0.0)));
    }
    pub fn seek(&self, secs: f64) {
        let _ = self.tx.send(Cmd::Seek(secs.max(0.0)));
    }
    pub fn volume(&self, v: f32) {
        let _ = self.tx.send(Cmd::Volume(v.clamp(0.0, 1.0)));
    }
    pub fn mute(&self, m: bool) {
        let _ = self.tx.send(Cmd::Mute(m));
    }
    pub fn speed(&self, x: f64) {
        let _ = self.tx.send(Cmd::Speed(x));
    }
    pub fn frame(&self, forward: bool) {
        let _ = self.tx.send(Cmd::Frame(forward));
    }
    pub fn place(&self, area: RECT) {
        unsafe {
            let _ = SetWindowPos(self.hwnd, None, area.left, area.top, (area.right - area.left).max(1), (area.bottom - area.top).max(1), SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
    pub fn state(&self) -> Shared {
        *self.shared.lock().unwrap()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn run(child: isize, path: PathBuf, shared: Arc<Mutex<Shared>>, rx: Receiver<Cmd>) {
    let Some(mpv) = Mpv::open(child) else {
        shared.lock().unwrap().failed = true;
        return;
    };
    mpv.load(&path);
    {
        let mut s = shared.lock().unwrap();
        s.ready = true;
        s.playing = true;
    }
    let start = Instant::now();
    let mut seen = false;
    // Cible d'un déplacement en cours : tant que mpv n'a pas rejoint ce temps,
    // on affiche la cible, pour que la barre ne saute pas à l'ancienne position.
    let mut seek_to: Option<f64> = None;
    // Sécurité : au bout de ce nombre de tours sans rejoindre la cible (fin de vidéo, etc.),
    // on rend la main à la position réelle pour ne jamais rester figé.
    let mut seek_age: u16 = 0;
    loop {
        let mut quit = false;
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                Cmd::Quit => quit = true,
                Cmd::Toggle => mpv.pause(!mpv.paused()),
                Cmd::Pause(on) => mpv.pause(on),
                Cmd::Fill(on) => mpv.fill(on),
                Cmd::Load(url, s) => {
                    mpv.load_at(&url, s);
                    seek_to = Some(s);
                    seek_age = 0;
                    if let Ok(mut sh) = shared.lock() {
                        sh.pos = s;
                        sh.ended = false;
                    }
                }
                Cmd::Seek(s) => {
                    mpv.seek(s);
                    seek_to = Some(s);
                    seek_age = 0;
                    // On montre tout de suite la position voulue.
                    if let Ok(mut sh) = shared.lock() {
                        sh.pos = s;
                    }
                }
                Cmd::Mix(g) => mpv.mix(&g),
                Cmd::Volume(v) => mpv.volume(v as f64 * 100.0),
                Cmd::Mute(m) => mpv.mute(m),
                Cmd::Speed(x) => mpv.speed(x),
                Cmd::Frame(f) => mpv.frame(f),
            }
        }
        if quit {
            break;
        }
        let dur = mpv.duration();
        if dur > 0.0 {
            if !seen {
                shared.lock().unwrap().sounds = mpv.sounds();
            }
            seen = true;
        }
        // Position réelle de mpv ; pendant un déplacement, on garde la cible jusqu'à ce qu'il la rejoigne.
        let raw = mpv.pos();
        let shown = match seek_to {
            Some(t) if (raw - t).abs() < 0.4 => {
                seek_to = None;
                raw
            }
            // Au bout d'environ 2 secondes sans rejoindre la cible, on abandonne et on suit mpv.
            Some(_) if seek_age >= 33 => {
                seek_to = None;
                raw
            }
            Some(t) => {
                seek_age = seek_age.saturating_add(1);
                t
            }
            None => raw,
        };
        {
            let mut s = shared.lock().unwrap();
            s.pos = shown;
            s.dur = dur;
            s.playing = !mpv.paused();
            s.ended = mpv.ended();
            // Rien n'a pu être lu après un délai de grâce : fichier illisible, abîmé ou protégé.
            if !seen && mpv.idle() && start.elapsed().as_secs_f32() > 3.0 {
                s.failed = true;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
    // mpv libère ici toute la mémoire de la vidéo.
    drop(mpv);
}
