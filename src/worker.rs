//! Travail en arrière-plan. Deux fils chargent les miniatures visibles.
use crate::imaging::Pixels;
use crate::library::{self, Binned};
use crate::store::{self, Shot};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_WORK: u32 = WM_APP + 1;

pub enum Msg {
    MaskSaved(Result<PathBuf,String>),
    FileInfo(u64, crate::fileinfo::Report),
    MaskPreview(Pixels),
    MaskStatus(&'static str),
    Mask(Result<crate::remover::ResultImage,String>),
    WaveReady,
    ShareUpdate,
    Transfer(crate::transfers::Event),
    /// Numéro de lecture, captures, corbeille.
    Scan(u64, Vec<Shot>, Vec<(Shot, PathBuf, i64)>),
    EditorBase(PathBuf, Option<Pixels>),
    Edited(Result<Edited, String>),
    Thumb(PathBuf, Option<Pixels>),
    Full(PathBuf, Option<Pixels>),
    /// Capture enregistrée par le gardien.
    Shot { path: PathBuf, thumb: Option<Pixels>, state: String },
    /// Capture à garder ou à réessayer.
    Waiting { shot: Option<crate::app::Pending>, extra: String, fail: bool },
    ImageReady { px: Pixels, png: Vec<u8> },
    ImageFailed,
    /// GIF animé : c'est le fichier qui est copié.
    FileReady(PathBuf),
    /// Nouveau fichier, taille avant, taille après.
    Converted(Result<(PathBuf, u64, u64), String>),
    /// Largeur, hauteur et taille dans chaque format. 0 : format impossible pour cette image.
    Measured(PathBuf, Option<(u32, u32, [u64; 6])>),
    Progress(PathBuf, f32),
    Uploaded(PathBuf, Sent, Result<crate::host::Uploaded, String>),
    LinkState(PathBuf, String, bool),
    Ping([bool; 3]),
    /// Téléchargement YouTube.
    Tube(crate::youtube::News),
    /// Moteur, écrans, micros et vidéos du dossier.
    Video(Box<crate::clips::Info>),
    /// Une ligne du téléchargement du moteur (voir `moteur::run_install`).
    Engine(String),
    /// Résultat de l'essai du moteur.
    Tested(Result<String, String>),
    /// Vidéo terminée : clip du replay ou non, durée en millisecondes, miniature.
    Filmed { path: PathBuf, replay: bool, ms: u64, thumb: Option<Pixels> },
    /// Téléchargement de libmpv : octets faits, total, et le résultat une fois fini.
    MpvGet(u64, u64, Option<Result<(), String>>),
    /// Connexion à Google Drive terminée (ok ou message d'erreur).
    DriveAuth(Result<(), String>),
    /// Envoi d'un fichier vers Google Drive : auto ?, le lien ou un message d'erreur.
    DriveSent(PathBuf, bool, Result<String, String>),
    /// Connexion à OneDrive terminée (ok ou message d'erreur).
    OneDriveAuth(Result<(), String>),
    /// Envoi d'un fichier vers OneDrive : auto ?, le lien ou un message d'erreur.
    OneDriveSent(PathBuf, bool, Result<String, String>),
    /// Connexion à Dropbox terminée (ok ou message d'erreur).
    DropboxAuth(Result<(), String>),
    /// Envoi d'un fichier vers Dropbox : auto ?, le lien ou un message d'erreur.
    DropboxSent(PathBuf, bool, Result<String, String>),
}

/// Ce qu'il faut retenir d'un fichier mis en ligne.
#[derive(Default)]
pub struct Sent {
    pub size: u64,
    pub mtime: i64,
    /// Nom de la miniature, vide si elle n'a pas pu être faite.
    pub thumb: String,
}

pub struct Edited {
    pub path: PathBuf,
    /// Copie de l'original mise à la corbeille, si l'image a été remplacée.
    pub backup: Option<PathBuf>,
    pub px: Pixels,
    pub png: Vec<u8>,
}

static HWND_MAIN: AtomicIsize = AtomicIsize::new(0);
static INBOX: Mutex<Vec<Msg>> = Mutex::new(Vec::new());

pub fn attach(h: HWND) {
    HWND_MAIN.store(h.0 as isize, Ordering::Release);
}

pub fn post(m: Msg) {
    let first = {
        let mut q = INBOX.lock().unwrap();
        q.push(m);
        q.len() == 1
    };
    if first {
        let h = HWND(HWND_MAIN.load(Ordering::Acquire) as *mut _);
        unsafe {
            let _ = PostMessageW(Some(h), WM_WORK, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn take() -> Vec<Msg> {
    std::mem::take(&mut *INBOX.lock().unwrap())
}

static JOBS: AtomicIsize = AtomicIsize::new(0);

/// Nombre de tâches en cours, messages en attente compris.
pub fn jobs() -> isize {
    JOBS.load(Ordering::Acquire) + INBOX.lock().unwrap().len() as isize
}

struct Job;
impl Drop for Job {
    fn drop(&mut self) {
        JOBS.fetch_sub(1, Ordering::Release);
    }
}

/// Lance une tâche courte, avec COM prêt à l'emploi.
pub fn spawn(f: impl FnOnce() + Send + 'static) {
    JOBS.fetch_add(1, Ordering::Acquire);
    let job = Job;
    let _ = std::thread::Builder::new().stack_size(512 * 1024).spawn(move || unsafe {
        let _job = job;
        let ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        f();
        if ok {
            CoUninitialize();
        }
    });
}

type Work = Box<dyn FnOnce() + Send>;
static HEAVY: Mutex<(bool, std::collections::VecDeque<Work>)> = Mutex::new((false, std::collections::VecDeque::new()));
static ONE: Mutex<()> = Mutex::new(());

/// À garder le temps de décoder ou d'encoder une image entière : une seule est en mémoire à la fois.
pub fn one() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Travail sur une image entière. Ils passent l'un après l'autre, dans un seul fil :
/// une touche maintenue ne peut plus remplir la mémoire.
pub fn heavy(f: impl FnOnce() + Send + 'static) {
    {
        let mut q = HEAVY.lock().unwrap();
        q.1.push_back(Box::new(f));
        if std::mem::replace(&mut q.0, true) {
            return;
        }
    }
    spawn(|| loop {
        let next = {
            let mut q = HEAVY.lock().unwrap();
            let n = q.1.pop_front();
            q.0 = n.is_some();
            n
        };
        let Some(f) = next else { return };
        let _g = one();
        f();
    });
}

pub fn scan(n: u64, dir: PathBuf, known: HashMap<PathBuf, Shot>, bin: Vec<Binned>) {
    spawn(move || post(Msg::Scan(n, store::scan(&dir, &known), library::scan_bin(&bin, &dir))));
}

#[derive(Default)]
struct Queue {
    full: Option<(PathBuf, Option<(u32, u32)>)>,
    thumbs: Vec<PathBuf>, // déjà dans l'ordre d'affichage, à l'envers
    busy: std::collections::HashSet<PathBuf>,
    size: (u32, u32),
    stop: bool,
}

pub struct Decoder {
    q: Arc<(Mutex<Queue>, Condvar)>,
}

impl Decoder {
    pub fn start() -> Decoder {
        let q: Arc<(Mutex<Queue>, Condvar)> = Default::default();
        for _ in 0..2 {
          let qq = q.clone();
          spawn(move || loop {
            let (path, full, size) = {
                let mut g = qq.0.lock().unwrap();
                loop {
                    if g.stop {
                        return;
                    }
                    if let Some((p, size)) = g.full.take() {
                        break (p, true, size);
                    }
                    if let Some(p) = g.thumbs.pop() {
                        if !g.busy.insert(p.clone()) { continue; }
                        break (p, false, Some(g.size));
                    }
                    g = qq.1.wait(g).unwrap();
                }
            };
            let px = {
                // Les vidéos ne chargent qu'une image réduite. Les images entières
                // restent sérialisées pour limiter leur consommation mémoire.
                let _g = if !full && crate::clips::is_video(&path) { None } else { Some(one()) };
                match size {
                    Some(s) if !full => crate::format::decode_thumb(&path, s),
                    _ => crate::format::decode_file(&path, size, true),
                }
                .ok()
            };
            post(if full { Msg::Full(path, px) } else { Msg::Thumb(path, px) });
          });
        }
        Decoder { q }
    }

    /// Remplace la file par les miniatures visibles maintenant : rien n'est décodé pour ce qui est hors écran.
    pub fn want(&self, mut v: Vec<PathBuf>, size: (u32, u32)) {
        v.reverse();
        let mut g = self.q.0.lock().unwrap();
        v.retain(|p| !g.busy.contains(p));
        if g.thumbs != v || g.size != size {
            g.thumbs = v;
            g.size = size;
            self.q.1.notify_all();
        }
    }

    /// Plus rien en attente : on peut l'arrêter sans perdre une demande.
    pub fn idle(&self) -> bool {
        let g = self.q.0.lock().unwrap();
        g.full.is_none() && g.thumbs.is_empty() && g.busy.is_empty()
    }

    pub fn done(&self, p: &PathBuf) {
        let mut g = self.q.0.lock().unwrap();
        g.busy.remove(p);
    }

    /// Image entière, réduite à `size` si elle n'est pas affichée en grand.
    pub fn full(&self, p: PathBuf, size: Option<(u32, u32)>) {
        self.q.0.lock().unwrap().full = Some((p, size));
        self.q.1.notify_all();
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.q.0.lock().unwrap().stop = true;
        self.q.1.notify_all();
    }
}

#[cfg(test)]
mod decoder_tests {
    use super::*;

    #[test]
    fn les_miniatures_en_cours_ne_sont_pas_redemandees() {
        let decoder = Decoder { q: Default::default() };
        let first = PathBuf::from("premier.mp4");
        let second = PathBuf::from("second.mp4");
        decoder.q.0.lock().unwrap().busy.insert(first.clone());
        decoder.want(vec![first.clone(), second.clone()], (340, 210));
        assert_eq!(decoder.q.0.lock().unwrap().thumbs, vec![second]);
        decoder.want(vec![], (340, 210));
        assert!(!decoder.idle());
        decoder.done(&first);
        assert!(decoder.idle());
    }
}
