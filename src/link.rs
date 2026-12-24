//! Dialogue entre les deux moitiés de Zonshot.
//!
//! Le gardien (`resident`) reste en mémoire : raccourci, capture, icône. Il n'utilise aucun moteur graphique.
//! L'interface (galerie, éditeur, notifications) est un second processus, lancé à la demande
//! et fermé dès qu'il ne sert plus. Windows récupère alors toute sa mémoire.
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CORE_CLASS: PCWSTR = w!("ZonshotMain");
pub const UI_CLASS: PCWSTR = w!("ZonshotUi");

// Vers le gardien
pub const CORE_READY: u32 = WM_APP + 20;
pub const CORE_CAPTURE: u32 = WM_APP + 21;
pub const CORE_RELOAD: u32 = WM_APP + 22;
/// 1 : suspend les raccourcis. 0 : relit les réglages et les remet. Réponse : `KEYS`, plus un bit par raccourci déjà pris ailleurs.
pub const CORE_PAUSE: u32 = WM_APP + 23;
pub const KEYS: usize = 0x100;
/// Vidéo : 0 commence ou termine un enregistrement, 1 garde les dernières secondes, 2 coupe le moteur (réponse 1 quand il est fermé), 3 le relance.
pub const CORE_VIDEO: u32 = WM_APP + 41;
/// Réponse : bit 0 moteur lancé, bit 1 replay en marche, bit 2 enregistrement, bit 3 démarrage, puis les secondes filmées à partir du bit 8.
pub const CORE_VIDEO_STATE: u32 = WM_APP + 42;
pub const CORE_QUIT: u32 = WM_APP + 24;
/// Filme une zone, ou arrête le film en cours.
pub const CORE_FILM: u32 = WM_APP + 26;
/// L'installateur demande une fermeture propre. Réponse : CLOSE_OK.
pub const CORE_CLOSE: u32 = WM_APP + 25;
pub const CLOSE_OK: usize = 77;
/// Mise à jour : 0 cherche, 1 installe.
pub const CORE_UPDATE: u32 = WM_APP + 27;
/// Réponse : la version plus récente déjà trouvée (voir `update::number`), 0 sinon.
pub const CORE_UPDATE_FOUND: u32 = WM_APP + 28;
/// Menu près de l'horloge : 1 suspend les raccourcis, 0 les remet.
pub const CORE_SUSPEND: u32 = WM_APP + 29;
/// Relance de Zonshot alors qu'il tourne déjà. Même numéro que dans les versions précédentes.
pub const CORE_SHOW: u32 = WM_APP + 3;

/// Les champs d'un message sont séparés par un retour à la ligne, interdit dans un nom de fichier Windows.
const TAG: usize = 0x5A53;

pub enum Sent {
    Done,
    /// L'interface est en train de se fermer, ou n'existe plus.
    Gone,
    /// Elle existe mais ne répond pas.
    Stuck,
}

pub fn send_text(to: HWND, from: HWND, s: &str) -> Sent {
    let d = COPYDATASTRUCT { dwData: TAG, cbData: s.len() as u32, lpData: s.as_ptr() as *mut _ };
    let mut res = 0usize;
    unsafe {
        if to.is_invalid() || !IsWindow(Some(to)).as_bool() {
            return Sent::Gone;
        }
        let ok = SendMessageTimeoutW(
            to,
            WM_COPYDATA,
            WPARAM(from.0 as usize),
            LPARAM(&d as *const _ as isize),
            SMTO_ABORTIFHUNG,
            3000,
            Some(&mut res),
        );
        match (ok.0 != 0, res) {
            (true, 1) => Sent::Done,
            (true, _) => Sent::Gone,
            _ if !IsWindow(Some(to)).as_bool() => Sent::Gone,
            _ => Sent::Stuck,
        }
    }
}

/// Lit le texte d'un WM_COPYDATA.
pub unsafe fn read_text(lp: LPARAM) -> Option<String> {
    let d = &*(lp.0 as *const COPYDATASTRUCT);
    if d.dwData != TAG || d.cbData > 1 << 20 || d.lpData.is_null() {
        return None;
    }
    String::from_utf8(std::slice::from_raw_parts(d.lpData as *const u8, d.cbData as usize).to_vec()).ok()
}

pub fn core() -> Option<HWND> {
    unsafe { FindWindowW(CORE_CLASS, None).ok() }
}

/// Processus du gardien, pour mesurer sa mémoire.
pub fn core_pid() -> Option<u32> {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(core()?, Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

pub fn ask_core(msg: u32, w: usize) -> usize {
    let mut res = 0usize;
    if let Some(h) = core() {
        unsafe {
            SendMessageTimeoutW(h, msg, WPARAM(w), LPARAM(0), SMTO_ABORTIFHUNG, 2000, Some(&mut res));
        }
    }
    res
}

pub fn post_core(msg: u32, w: usize) -> bool {
    core().is_some_and(|h| unsafe { PostMessageW(Some(h), msg, WPARAM(w), LPARAM(0)).is_ok() })
}
