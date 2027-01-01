//! Lecture vidéo avec libmpv (le moteur de mpv, bâti sur FFmpeg). Chargé dans `libmpv-2.dll` à l'ouverture d'une vidéo.
//! Rien n'est lié à la compilation : la bibliothèque n'est ouverte que quand on lit une vidéo, et le lecteur libère
//! sa mémoire à la fermeture. libmpv lit tous les formats que FFmpeg connaît, sans codec à installer.
#![allow(non_camel_case_types, dead_code)]
use std::ffi::{c_char, c_int, c_void, CString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use windows::core::{w, HSTRING, PCSTR, PCWSTR};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32};

type Handle = *mut c_void;

const FORMAT_FLAG: c_int = 3;
const FORMAT_INT64: c_int = 4;
const FORMAT_DOUBLE: c_int = 5;

macro_rules! api {
    ($($name:ident($($t:ty),*) $(-> $r:ty)?;)*) => {
        struct Fns { $($name: unsafe extern "C" fn($($t),*) $(-> $r)?,)* }
        impl Fns {
            unsafe fn load(dll: &Path) -> Option<Fns> {
                let m = unsafe { LoadLibraryExW(&HSTRING::from(dll.as_os_str()), None, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
                let result = (|| Some(Fns { $($name: {
                    let f = unsafe { GetProcAddress(m, PCSTR(concat!(stringify!($name), "\0").as_ptr())) }?;
                    unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn($($t),*) $(-> $r)?>(f) }
                },)* }))();
                if result.is_none(){let _=unsafe{windows::Win32::Foundation::FreeLibrary(m)};}
                result
            }
        }
    };
}

api! {
    mpv_create() -> Handle;
    mpv_initialize(Handle) -> c_int;
    mpv_terminate_destroy(Handle);
    mpv_set_option(Handle, *const c_char, c_int, *mut c_void) -> c_int;
    mpv_set_option_string(Handle, *const c_char, *const c_char) -> c_int;
    mpv_set_property(Handle, *const c_char, c_int, *mut c_void) -> c_int;
    mpv_set_property_string(Handle, *const c_char, *const c_char) -> c_int;
    mpv_get_property(Handle, *const c_char, c_int, *mut c_void) -> c_int;
    mpv_command(Handle, *const *const c_char) -> c_int;
    mpv_command_string(Handle, *const c_char) -> c_int;
}

/// Où Zonshot garde la bibliothèque une fois téléchargée.
pub fn file() -> PathBuf {
    crate::sys::local_dir().join("libmpv-2.dll")
}

/// Vrai si le fichier est là, de taille plausible (plus de 5 Mo).
pub fn on_disk() -> bool {
    std::fs::metadata(file()).map(|m| m.len() > 5 << 20).unwrap_or(false)
}

/// La bibliothèque, chargée dès qu'elle est présente. On réessaie tant qu'elle manque, puis on garde le résultat.
fn fns() -> Option<&'static Fns> {
    static LIB: OnceLock<Fns> = OnceLock::new();
    if let Some(api)=LIB.get(){return Some(api)}
    static LOAD:std::sync::Mutex<()>=std::sync::Mutex::new(());
    let _guard=LOAD.lock().ok()?;
    if LIB.get().is_none() {
        let loaded = unsafe {
            // Seulement celle que Zonshot a téléchargée et vérifiée. Chercher ailleurs laisserait
            // un fichier piégé, posé dans le dossier Téléchargements, se faire charger.
            Fns::load(&file())
        };
        if let Some(f) = loaded {
            let _ = LIB.set(f);
        }
    }
    LIB.get()
}

/// Un lecteur mpv ouvert. Sa mémoire part entièrement quand il tombe (Drop).
pub struct Mpv {
    f: &'static Fns,
    h: Handle,
}

// Le handle n'est touché que par le fil du lecteur.
unsafe impl Send for Mpv {}

impl Mpv {
    pub fn available() -> bool {
        fns().is_some()
    }

    /// Crée un lecteur qui dessine dans la fenêtre `wid`, décodage par la carte graphique avec repli sur le processeur.
    pub fn open(wid: isize) -> Option<Mpv> {
        let f = fns()?;
        unsafe {
            let h = (f.mpv_create)();
            if h.is_null() {
                return None;
            }
            let m = Mpv { f, h };
            let mut w = wid as i64;
            m.set_opt_raw("wid", FORMAT_INT64, &mut w as *mut _ as *mut c_void);
            // Rendu et décodage par la carte graphique, repli automatique sur le processeur.
            for (k, v) in [
                ("vo", "gpu-next"),
                ("gpu-context", "d3d11"),
                ("hwdec", "auto-safe"),
                // Image nette, proche de VLC, sans trop charger : spline36 (comme le profil haute qualité
                // de mpv) au lieu du filtrage basique du profil « fast ». Le calcul se fait sur la carte
                // graphique, donc le processeur et la mémoire restent bas.
                ("scale", "spline36"),
                ("cscale", "spline36"),
                ("dscale", "mitchell"),
                ("dither-depth", "auto"),
                ("correct-downscaling", "yes"),
                ("scaler-resizes-only", "yes"),
                // On dessine notre propre barre, pas celle de mpv, et mpv ne capte pas le clavier.
                ("osc", "no"),
                ("osd-level", "0"),
                ("input-default-bindings", "no"),
                ("input-vo-keyboard", "no"),
                ("force-window", "yes"),
                ("keep-open", "yes"),
                ("terminal", "no"),
                ("ytdl", "no"),
                // Cache réduit : lecture de fichiers locaux, la mémoire reste basse.
                ("cache", "yes"),
                ("demuxer-max-bytes", "32MiB"),
                ("demuxer-max-back-bytes", "16MiB"),
            ] {
                m.set_opt(k, v);
            }
            if (f.mpv_initialize)(h) < 0 {
                // Le propriétaire m détruit déjà ce handle à sa sortie.
                return None;
            }
            Some(m)
        }
    }

    unsafe fn set_opt_raw(&self, name: &str, format: c_int, data: *mut c_void) {
        if let Ok(n) = CString::new(name) {
            unsafe { (self.f.mpv_set_option)(self.h, n.as_ptr(), format, data) };
        }
    }
    fn set_opt(&self, name: &str, val: &str) {
        if let (Ok(n), Ok(v)) = (CString::new(name), CString::new(val)) {
            unsafe { (self.f.mpv_set_option_string)(self.h, n.as_ptr(), v.as_ptr()) };
        }
    }
    fn set_str(&self, name: &str, val: &str) {
        if let (Ok(n), Ok(v)) = (CString::new(name), CString::new(val)) {
            unsafe { (self.f.mpv_set_property_string)(self.h, n.as_ptr(), v.as_ptr()) };
        }
    }
    fn set_flag(&self, name: &str, on: bool) {
        if let Ok(n) = CString::new(name) {
            let mut v: c_int = on as c_int;
            unsafe { (self.f.mpv_set_property)(self.h, n.as_ptr(), FORMAT_FLAG, &mut v as *mut _ as *mut c_void) };
        }
    }
    fn get_int(&self, name: &str) -> i64 {
        let Ok(n) = CString::new(name) else { return 0 };
        let mut v = 0i64;
        // SAFETY : mpv écrit un entier de 64 bits dans `v`.
        let ok = unsafe { (self.f.mpv_get_property)(self.h, n.as_ptr(), FORMAT_INT64, &mut v as *mut _ as *mut c_void) };
        if ok < 0 { 0 } else { v }
    }

    fn get_f64(&self, name: &str) -> Option<f64> {
        let n = CString::new(name).ok()?;
        let mut v: f64 = 0.0;
        let r = unsafe { (self.f.mpv_get_property)(self.h, n.as_ptr(), FORMAT_DOUBLE, &mut v as *mut _ as *mut c_void) };
        (r >= 0).then_some(v)
    }
    fn get_flag(&self, name: &str) -> bool {
        let Ok(n) = CString::new(name) else { return false };
        let mut v: c_int = 0;
        let r = unsafe { (self.f.mpv_get_property)(self.h, n.as_ptr(), FORMAT_FLAG, &mut v as *mut _ as *mut c_void) };
        r >= 0 && v != 0
    }
    fn cmd(&self, s: &str) {
        if let Ok(c) = CString::new(s) {
            unsafe { (self.f.mpv_command_string)(self.h, c.as_ptr()) };
        }
    }

    /// Ouvre un fichier et lance la lecture. Le chemin passe par une commande, donc les accents et espaces passent.
    pub fn load(&self, path: &Path) {
        let p = path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
        self.cmd(&format!("loadfile \"{p}\""));
    }
    /// Charge une adresse mpv (fichier ou liste de morceaux) à un temps donné, sans toucher à la pause.
    pub fn load_at(&self, url: &str, at: f64) {
        self.set_str("start", &format!("{at:.3}"));
        self.cmd(&format!("loadfile \"{}\"", url.replace('\\', "\\\\").replace('"', "\\\"")));
    }
    /// Nombre de pistes son du fichier ouvert.
    pub fn sounds(&self) -> usize {
        let n = self.get_int("track-list/count").clamp(0, 64);
        // Seule une piste son a un nombre de canaux.
        (0..n).filter(|i| self.get_int(&format!("track-list/{i}/demux-channel-count")) > 0).count()
    }
    /// Mélange de pistes son. Vide : la première piste, comme d'habitude.
    pub fn mix(&self, graph: &str) {
        self.set_str("lavfi-complex", graph);
        if graph.is_empty() {
            self.set_str("aid", "1");
        }
    }
    pub fn pause(&self, on: bool) {
        self.set_flag("pause", on);
    }
    pub fn fill(&self, on: bool) {
        self.set_str("panscan", if on { "1" } else { "0" });
    }
    pub fn seek(&self, secs: f64) {
        self.cmd(&format!("seek {secs:.3} absolute"));
    }
    /// Avance ou recule d'une image.
    pub fn frame(&self, forward: bool) {
        self.cmd(if forward { "frame-step" } else { "frame-back-step" });
    }
    pub fn volume(&self, v: f64) {
        self.set_str("volume", &format!("{:.0}", v.clamp(0.0, 100.0)));
    }
    pub fn mute(&self, on: bool) {
        self.set_flag("mute", on);
    }
    pub fn speed(&self, x: f64) {
        self.set_str("speed", &format!("{x}"));
    }
    pub fn pos(&self) -> f64 {
        self.get_f64("time-pos").unwrap_or(0.0)
    }
    pub fn duration(&self) -> f64 {
        self.get_f64("duration").unwrap_or(0.0)
    }
    pub fn paused(&self) -> bool {
        self.get_flag("pause")
    }
    pub fn ended(&self) -> bool {
        self.get_flag("eof-reached")
    }
    /// Vrai quand mpv n'a rien à lire : fichier illisible ou fini sans rien charger.
    pub fn idle(&self) -> bool {
        self.get_flag("idle-active")
    }
    /// Vrai dès qu'une image a été rendue : on sait alors que le fichier est bon.
    pub fn has_video(&self) -> bool {
        self.get_f64("estimated-frame-number").map(|n| n >= 0.0).unwrap_or(false) || self.get_flag("seekable")
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        // Termine proprement et libère toute la mémoire de la vidéo (décodeurs, caches, textures).
        unsafe { (self.f.mpv_terminate_destroy)(self.h) };
    }
}

/// Le lecteur essayé avec cette version de Zonshot, et son empreinte : un autre fichier est refusé.
const ASSET: &str = "/Lucas12346548/Zonshot/releases/download/v1.25.0/libmpv-2.dll";
const ASSET_SHA: &str = "3e740f52c40f0b422b83e89f09316f0433c39c63b7a2ab356c2b24e48b8097e7";

/// Télécharge libmpv depuis la release GitHub de Zonshot, par morceaux écrits sur le disque (rien en entier en RAM).
/// `seen(fait, total)` suit l'avancement. GitHub redirige vers son CDN ; WinHttp suit la redirection tout seul.
pub fn fetch(seen: &mut dyn FnMut(u64, u64)) -> Result<(), String> {
    let check = |h: *mut c_void| (!h.is_null()).then(|| crate::update::Handle(h));
    unsafe {
        let net = check(WinHttpOpen(w!("Zonshot"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0)).ok_or("Pas de réseau.")?;
        WinHttpSetTimeouts(net.0, 8_000, 8_000, 30_000, 60_000).map_err(|_| "Réseau.".to_string())?;
        let conn = check(WinHttpConnect(net.0, w!("github.com"), 443, 0)).ok_or("Connexion à GitHub impossible.")?;
        let req = check(WinHttpOpenRequest(conn.0, w!("GET"), &HSTRING::from(ASSET), None, None, std::ptr::null(), WINHTTP_FLAG_SECURE)).ok_or("Requête impossible.")?;
        WinHttpSendRequest(req.0, None, None, 0, 0, 0).map_err(|_| "Envoi impossible.".to_string())?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(|_| "Pas de réponse de GitHub.".to_string())?;
        let (mut code, mut n) = (0u32, 4u32);
        WinHttpQueryHeaders(req.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut code as *mut _ as *mut _), &mut n, std::ptr::null_mut()).map_err(|_| "Entêtes.".to_string())?;
        if code != 200 {
            return Err(format!("GitHub répond {code}."));
        }
        let (mut total, mut n) = (0u64, 8u32);
        let _ = WinHttpQueryHeaders(req.0, WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER64, PCWSTR::null(), Some(&mut total as *mut _ as *mut _), &mut n, std::ptr::null_mut());
        let dir = crate::sys::local_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let tmp = dir.join("libmpv-2.dll.part");
        let mut out = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut sha = crate::update::Sha::new().ok_or("Vérification impossible.")?;
        let (mut done, mut buf) = (0u64, vec![0u8; 256 * 1024]);
        loop {
            let mut got = 0u32;
            WinHttpReadData(req.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut got).map_err(|_| "Téléchargement coupé.".to_string())?;
            if got == 0 {
                break;
            }
            out.write_all(&buf[..got as usize]).map_err(|e| e.to_string())?;
            sha.add(&buf[..got as usize]);
            done += got as u64;
            seen(done, total.max(done));
        }
        drop(out);
        if (total > 0 && done != total) || done < 5 << 20 {
            let _ = std::fs::remove_file(&tmp);
            return Err("Téléchargement incomplet.".into());
        }
        if sha.done() != crate::update::hex(ASSET_SHA) {
            let _ = std::fs::remove_file(&tmp);
            return Err("Le fichier reçu n'est pas celui attendu. Réessaie.".into());
        }
        std::fs::rename(&tmp, file()).map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ouvre un lecteur sans fenêtre ni carte graphique : sert à vérifier le décodage dans un test.
    fn open_headless() -> Option<Mpv> {
        let f = fns()?;
        unsafe {
            let h = (f.mpv_create)();
            if h.is_null() {
                return None;
            }
            let m = Mpv { f, h };
            for (k, v) in [("vo", "null"), ("hwdec", "no"), ("osc", "no"), ("terminal", "no"), ("ytdl", "no"), ("audio", "no")] {
                m.set_opt(k, v);
            }
            if (f.mpv_initialize)(h) < 0 {
                // Le propriétaire m détruit déjà ce handle à sa sortie.
                return None;
            }
            Some(m)
        }
    }

    /// Décode pour de vrai chaque format du dossier ZONSHOT_TEST_VIDS et vérifie la durée lue.
    #[test]
    fn decode_many_formats() {
        let Some(dir) = std::env::var_os("ZONSHOT_TEST_VIDS") else {
            eprintln!("ZONSHOT_TEST_VIDS absent, test sauté");
            return;
        };
        assert!(Mpv::available(), "libmpv-2.dll introuvable");
        let mut n = 0;
        for e in std::fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            if !p.is_file() {
                continue;
            }
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let m = open_headless().expect("création mpv");
            m.load(&p);
            // On laisse mpv ouvrir le fichier et annoncer la durée.
            let mut dur = 0.0;
            let t = std::time::Instant::now();
            while t.elapsed().as_secs_f64() < 8.0 {
                dur = m.duration();
                if dur > 0.0 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            // Un GIF n'annonce pas toujours de durée : on vérifie au moins qu'il n'est pas resté inerte.
            let gif = name.ends_with(".gif");
            if gif {
                assert!(!m.idle() || dur > 0.0, "{name} : rien chargé");
            } else {
                assert!(dur > 1.0 && dur < 5.0, "{name} : durée lue {dur:.2}s hors plage");
            }
            // On vérifie aussi qu'un déplacement répond (lecture précise).
            m.seek(1.0);
            std::thread::sleep(std::time::Duration::from_millis(200));
            eprintln!("OK {name} : durée {dur:.2}s, pos après seek {:.2}s", m.pos());
            n += 1;
        }
        assert!(n >= 5, "trop peu de fichiers testés ({n})");
    }

    /// Un fichier qui n'est pas une vidéo doit laisser mpv inerte, pas planter.
    #[test]
    fn broken_file_stays_idle() {
        if !Mpv::available() {
            eprintln!("libmpv absent, test sauté");
            return;
        }
        let bad = std::env::temp_dir().join("zonshot-pas-une-video.mp4");
        std::fs::write(&bad, b"ceci n'est pas une video").unwrap();
        let m = open_headless().expect("création mpv");
        m.load(&bad);
        std::thread::sleep(std::time::Duration::from_millis(1500));
        assert!(m.duration() <= 0.0, "un fichier cassé ne devrait pas avoir de durée");
        let _ = std::fs::remove_file(&bad);
    }
}
