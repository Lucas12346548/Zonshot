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
    pub path: PathBuf,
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
        let worker_path = path.to_path_buf();
        let child = hwnd.0 as isize;
        let sh = shared.clone();
        let thread = std::thread::spawn(move || run(child, worker_path, sh, rx));
        Some(Player { path: path.to_path_buf(), hwnd, tx, shared, thread: Some(thread) })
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
    pub fn visible(&self, visible: bool) {
        unsafe {
            if IsWindowVisible(self.hwnd).as_bool() != visible {
                let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNA } else { SW_HIDE });
            }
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
    let mut start = Instant::now();
    let mut seen = false;
    // Cible d'un déplacement en cours : tant que mpv n'a pas rejoint ce temps,
    // on affiche la cible, pour que la barre ne saute pas à l'ancienne position.
    let mut seek_to: Option<f64> = None;
    // Sécurité : au bout de ce nombre de tours sans rejoindre la cible (fin de vidéo, etc.),
    // on rend la main à la position réelle pour ne jamais rester figé.
    let mut seek_age: u16 = 0;
    let mut pending = None;
    loop {
        let mut quit = false;
        while let Some(cmd) = pending.take().or_else(|| rx.try_recv().ok()) {
            match cmd {
                Cmd::Quit => quit = true,
                Cmd::Toggle => mpv.pause(!mpv.paused()),
                Cmd::Pause(on) => mpv.pause(on),
                Cmd::Fill(on) => mpv.fill(on),
                Cmd::Load(url, s) => {
                    mpv.load_at(&url, s);
                    seen = false;
                    start = Instant::now();
                    seek_to = Some(s);
                    seek_age = 0;
                    if let Ok(mut sh) = shared.lock() {
                        sh.pos = s;
                        sh.ended = false;
                        sh.failed = false;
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
        let idle = seen && seek_to.is_none() && (mpv.paused() || mpv.ended());
        let delay = std::time::Duration::from_millis(if idle { 500 } else { 60 });
        match rx.recv_timeout(delay) {
            Ok(command) => pending = Some(command),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => (),
        }
    }
    // mpv libère ici toute la mémoire de la vidéo.
    drop(mpv);
}

#[cfg(test)]
mod endurance {
    use super::*;
    use windows::core::w;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};

    #[test]
    #[ignore = "Nécessite libmpv, un média local et un bureau Windows."]
    fn playback_cycles() {
        let path = PathBuf::from(std::env::var_os("ZONSHOT_TEST_VIDEO").expect("Vidéo de test requise"));
        let seconds = std::env::var("ZONSHOT_TEST_SECONDS").ok().and_then(|v| v.parse().ok()).unwrap_or(1800);
        let cycles = std::env::var("ZONSHOT_TEST_CYCLES").ok().and_then(|v| v.parse().ok()).unwrap_or(4);
        let parent = unsafe { CreateWindowExW(Default::default(),w!("STATIC"),w!("Zonshot Test"),
            WS_POPUP,0,0,960,540,None,None,None,None).unwrap() };
        let duration=std::time::Duration::from_secs(seconds);
        for cycle in 0..cycles {
            let pl=Player::open(parent,&path,RECT {left:0,top:0,right:960,bottom:540}).expect("Lecteur");
            let start=Instant::now();
            let mut last=0;
            let mut played=false;
            while start.elapsed()<duration {
                let mut msg=MSG::default();
                unsafe { while PeekMessageW(&mut msg,None,0,0,PM_REMOVE).as_bool() {
                    let _=TranslateMessage(&msg); DispatchMessageW(&msg);
                } }
                let s=pl.state();
                assert!(!s.failed,"Échec lecture");
                played |= s.pos>0.15;
                if s.ended { pl.seek(0.0); pl.pause(false); }
                if start.elapsed().as_secs()/30>last {
                    last=start.elapsed().as_secs()/30;
                    sample(cycle,"lecture");
                }
                std::thread::sleep(std::time::Duration::from_millis(32));
            }
            assert!(played,"La position de lecture doit avancer");
            sample(cycle,"avant fermeture");
            drop(pl);
            sample(cycle,"après fermeture");
        }
        unsafe { DestroyWindow(parent).unwrap(); }
    }
    fn sample(cycle:u32,stage:&str) {
        unsafe {
            let process=GetCurrentProcess();
            let mut m=PROCESS_MEMORY_COUNTERS_EX::default();
            let size=std::mem::size_of_val(&m) as u32;
            GetProcessMemoryInfo(process,(&mut m as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),size).unwrap();
            let mut handles=0;
            GetProcessHandleCount(process,&mut handles).unwrap();
            println!("SAMPLE cycle={cycle} phase={stage:?} working_set={} private={} handles={handles}",m.WorkingSetSize,m.PrivateUsage);
        }
    }
}
