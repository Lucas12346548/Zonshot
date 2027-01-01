//! État de l'application et dessin des pages.
use crate::config::{Config, Notify, Sort, GIF_FPS, GIF_MAX};
use crate::editor::Editor;
use crate::format::{self, Format};
use crate::gfx::*;
use crate::host;
use crate::imaging::Pixels;
use crate::library::{fold, Library, Meta};
use crate::store::{self, Link, Links, Shot};
use crate::panels::{Dialog, Menu, Of};
use crate::sys;
use crate::toast::{Kind, Toasts};
use crate::ui::*;
use crate::worker::Decoder;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap, ID2D1HwndRenderTarget};

pub const SIDE_W: f32 = 232.0;
pub const TOP_H: f32 = 44.0;
/// Place prise en haut à droite par réduire, agrandir et fermer.
pub const WIN_W: f32 = 132.0;
/// Durée d'un message dans la fenêtre, en ms.
pub const NOTE_MS: u32 = 3600;
pub(crate) const PAD: f32 = 28.0;
pub(crate) const GAP: f32 = 18.0;

/// Actions demandées par l'interface. Elles sont exécutées après le dessin, jamais pendant.
#[derive(Clone, Debug)]
pub enum Cmd {
    LocalShare(PathBuf),
    FileInfo(PathBuf),
    Capture,
    /// Filme une zone en GIF.
    Film,
    CopyImage(PathBuf),
    CopyPath(PathBuf),
    Reveal(PathBuf),
    OpenWith(PathBuf),
    Play(PathBuf),
    Montage(PathBuf),
    MontageClassique(PathBuf),
    CopyFile(PathBuf),
    MakeLink(PathBuf),
    /// Met en ligne des images déposées, collées ou choisies.
    Send(Vec<PathBuf>),
    DropTemp(Vec<PathBuf>),
    PickImages,
    Paste,
    /// Copie le lien de la liste.
    CopyUrl(String),
    OpenUrl(String),
    Convert(PathBuf, Format),
    /// Taille de cette image dans chaque format.
    Measure(PathBuf),
    CopyLink(PathBuf),
    /// Connexion / déconnexion de Google Drive.
    DriveConnect,
    DriveDisconnect,
    /// Envoie une capture vers Google Drive. Le bool : envoi automatique.
    DriveSend(PathBuf, bool),
    /// Connexion / déconnexion de OneDrive.
    OneDriveConnect,
    OneDriveDisconnect,
    /// Envoie une capture vers OneDrive. Le bool : envoi automatique.
    OneDriveSend(PathBuf, bool),
    /// Connexion / déconnexion de Dropbox.
    DropboxConnect,
    DropboxDisconnect,
    /// Envoie une capture vers Dropbox. Le bool : envoi automatique.
    DropboxSend(PathBuf, bool),
    /// Montre la carte de la vidéo sur l'écran choisi.
    TryCard,
    /// Pose l'image en fond d'écran. None : tous les écrans ; Some(id) : un écran précis.
    Wallpaper(PathBuf, Option<String>),
    Trash(PathBuf),
    Restore(PathBuf),
    Purge(PathBuf),
    EmptyBin,
    SaveLib,
    PickColor,
    /// Enregistre l'image modifiée. `true` : remplace l'original.
    EditorSave(bool),
    LoadEditor(PathBuf),
    Quit,
    Browse,
    Refresh,
    ApplyAutostart,
    Save,
    TestHosts,
    WatchMemory,
    Video(crate::clips::Do),
    /// `true` : installe la version trouvée. `false` : cherche.
    Update(bool),
    Minimize,
    Maximize,
    /// Vrai plein écran du lecteur vidéo (fenêtre sans bordure couvrant l'écran), ou retour.
    PlayerFull(bool),
    Close,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Home = 0,
    Gallery = 1,
    Settings = 2,
    About = 3,
    Guide = 6, // 4 et 5 : listes défilantes des collections
    Links = 7,
    Stats = 8,
    Look = 9,
    Videos = 10,
    Tube = 11,
    History = 12,
    Remover = 13,
}

impl Page {
    /// Place dans le menu, pour que les pages glissent dans le bon sens.
    fn rank(self) -> u8 {
        [Page::Home, Page::Gallery, Page::Links, Page::Videos, Page::Stats, Page::History, Page::Remover, Page::Tube, Page::Look, Page::Settings, Page::Guide, Page::About]
            .iter()
            .position(|p| *p == self)
            .unwrap_or(0) as u8
    }
}

/// Ce que montre la galerie. Il n'y a qu'une seule galerie, filtrée selon la catégorie.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum View {
    All,
    Fav,
    Pin,
    Col(u32),
    Bin,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum When {
    Any,
    Today,
    Week,
    Month,
    Fav,
}

const CHIPS: [(When, &str); 5] = [
    (When::Any, "Toutes"),
    (When::Today, "Aujourd'hui"),
    (When::Week, "Cette semaine"),
    (When::Month, "Ce mois-ci"),
    (When::Fav, "Favoris"),
];

pub struct Gfx {
    pub fonts: Fonts,
    pub hrt: ID2D1HwndRenderTarget,
    pub kit: Kit,
    pub tape: Tape,
    pub logo: Option<ID2D1Bitmap>,
}

struct Thumb {
    bmp: Option<ID2D1Bitmap>,
    used: u64,
    t0: Instant,
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Scroll {
    pub(crate) cur: f32,
    pub to: f32,
    grab: f32,
}

/// Capture à la corbeille, avec son emplacement d'origine et la date de suppression.
pub struct Binned {
    pub shot: Shot,
    pub origin: PathBuf,
    pub when: i64,
}

pub struct Viewer {
    pub path: PathBuf,
    t0: Instant,
    from: R,
    closing: Option<Instant>,
    bmp: Option<ID2D1Bitmap>,
    /// L'image est réduite à la fenêtre. La taille réelle n'est chargée que pour zoomer.
    small: Option<(u32, u32)>,
    /// GIF animé en cours de lecture.
    play: Option<crate::anim::Player>,
    reel: crate::reel::Reel,
    failed: bool,
    zoom: f32,
    pan: (f32, f32),
    grab: Option<((f32, f32), (f32, f32))>,
}

/// Capture non enregistrée, gardée le temps que la notification propose de la conserver.
pub struct Pending {
    pub px: Pixels,
    pub png: Vec<u8>,
}

/// Image déposée dans la page des liens.
pub struct Send {
    pub path: PathBuf,
    pub name: String,
    /// Images déposées ensemble : leurs liens sont copiés ensemble.
    pub batch: u32,
    /// Lien reçu, ou raison de l'échec.
    pub done: Option<Result<String, String>>,
}

pub struct App {
    pub hwnd: HWND,
    pub cfg: Config,
    pub links: Links,
    pub shots: Vec<Shot>,
    pub scanned: bool,
    pub page: Page,
    pub(crate) page_t0: Instant,
    /// Sens d'arrivée de la page : 1 par le bas, -1 par le haut.
    page_dir: f32,
    /// Hauteur des notes de version, mesurée au dessin précédent.
    scroll_h: f32,
    pub history: crate::history::Panel,
    pub remover: crate::remover::Panel,
    pub transfers: crate::transfers::Panel,
    pub inspector: Option<crate::fileinfo::Panel>,
    pub shares: crate::local_share::Panel,
    pub(crate) scroll: [Scroll; 13], // accueil, galerie, paramètres, à propos, collections, choix de collection, guide, liens, statistiques, apparence, réglages de la vidéo, vidéos
    pub ui: Ui,
    pub gfx: Option<Gfx>,
    pub size: (u32, u32),
    pub dpi: f32,
    last: Instant,
    pub search: Input,
    pub selected: Option<PathBuf>,
    pub(crate) menu: Option<Menu>,
    pub(crate) dialog: Option<(Dialog, Instant)>,
    pub lib: Library,
    pub bin: Vec<Binned>,
    pub view: View,
    pub when: When,
    /// La liste affichée doit être recalculée.
    dirty: bool,
    today: i64,
    vis: Vec<usize>,
    hay: Vec<String>,
    pub(crate) counts: (usize, usize, HashMap<u32, usize>),
    pub scan_no: u64,
    pub editor: Option<Editor>,
    pub montage: Option<crate::studio::Studio>,
    pub multi: Option<crate::multitrack::Panel>,
    pub tube: crate::youtube::Tube,
    pub(crate) name: Input,
    pub(crate) name_err: &'static str,
    last_size: (u32, u32),
    pub viewer: Option<Viewer>,
    /// Lecteur vidéo intégré, ouvert sur une vidéo.
    pub player: Option<crate::player::Player>,
    /// Barre de lecture visible jusqu'à ce moment (elle se cache quand la souris ne bouge plus).
    pub player_ui: Instant,
    /// L'utilisateur fait glisser la barre d'avancement.
    pub player_seek: Option<f64>,
    /// Position gardée juste après un déplacement, le temps que la vidéo rejoigne (barre sans saut).
    pub player_seek_hold: Option<f64>,
    pub player_seek_age: u8,
    /// Lecteur en vrai plein écran.
    pub player_full: bool,
    /// Style et position de la fenêtre avant le plein écran, pour revenir à l'identique.
    pub full_restore: Option<(i32, windows::Win32::Foundation::RECT)>,
    /// Volume du lecteur, de 0 à 100.
    pub player_vol: u32,
    /// Son coupé dans le lecteur.
    pub player_mute: bool,
    /// Connexion à Google Drive en cours.
    pub drive_busy: bool,
    /// Connexion à OneDrive en cours.
    pub od_busy: bool,
    /// Connexion à Dropbox en cours.
    pub dbx_busy: bool,
    /// Écrans trouvés quand on choisit un fond d'écran : étiquette et identifiant.
    pub wall_screens: Vec<(String, String)>,
    /// Téléchargement de libmpv au premier lancement du lecteur : octets faits et total.
    pub mpv_get: Option<(u64, u64)>,
    /// Vidéo à ouvrir une fois libmpv téléchargé.
    pub mpv_pending: Option<(PathBuf, bool)>,
    pub uploads: HashMap<PathBuf, f32>,
    /// Envois qui attendent leur tour, et envois en cours.
    pub queue: std::collections::VecDeque<PathBuf>,
    pub sending: usize,
    pub sends: Vec<Send>,
    pub batch: u32,
    /// Page des liens : `true` pour les photos.
    pub photos: bool,
    /// Un fichier est au-dessus de la fenêtre. `true` : c'est une image.
    pub drag: Option<bool>,
    pub copying: bool,
    pub scanning: bool,
    pub fresh: Option<(PathBuf, Instant)>,
    thumbs: HashMap<PathBuf, Thumb>,
    /// Fichiers dont la miniature a échoué : on n'essaie plus de les décoder, pour ne pas tourner en boucle.
    thumb_bad: HashSet<PathBuf>,
    decoder: Option<Decoder>,
    need: Vec<PathBuf>,
    pub recording: bool,
    /// Raccourcis libres : capture, GIF, vidéo, clip.
    pub key_ok: [bool; 6],
    /// Dernier raccourci demandé à Windows.
    pub registered: Option<[Option<sys::Hotkey>; 6]>,
    /// Raccourci en cours de choix, dans le même ordre.
    pub rec_key: usize,
    pub asked: bool,
    pub video: crate::clips::Video,
    /// Fenêtre masquée le temps d'une capture.
    pub held: bool,
    /// Un premier ordre du gardien a été traité.
    pub served: bool,
    pub last_order: Instant,
    pub ping: Option<[bool; 3]>,
    pub pinging: bool,
    pub cmds: Vec<Cmd>,
    pub toasts: Toasts,
    /// Message dans la fenêtre, quand les notifications sont coupées.
    pub note: Option<(Kind, String, String, Instant)>,
    pub measuring: bool,
    /// Millisecondes avant la prochaine image du GIF ouvert.
    pub play_wait: Option<u32>,
    mem_page: Instant,
    /// Version plus récente trouvée par le gardien, 0 sinon.
    pub update: usize,
    /// Nom, largeur, hauteur et taille de la dernière capture dans chaque format.
    pub measured: Option<(String, u32, u32, [u64; 6])>,
    pub pending: Option<Pending>,
    pub maximized: bool,
    cols: usize,
    order: Vec<PathBuf>,
    reveal_sel: bool,
    /// Calculées à l'ouverture de la page, puis gardées tant que la galerie ne change pas.
    pub(crate) stats: Option<Box<crate::pages::Stats>>,
    pub(crate) period: usize,
    pub(crate) welcome: Option<crate::pages::Welcome>,
    /// Fondu d'un thème à l'autre.
    morph: Option<(Palette, Palette, Instant)>,
}

/// État d'un lien, en clair.
fn link_state(l: &Link) -> (String, C) {
    let left = l.expires - sys::now_unix();
    if l.dead {
        ("Ce lien ne marche plus".into(), danger())
    } else if l.over() {
        ("Lien expiré".into(), danger())
    } else if l.expires == 0 {
        ("sans date de fin".into(), soft())
    } else if left < 3600 {
        ("expire dans moins d'une heure".into(), warn())
    } else {
        (format!("encore {} h", left / 3600), warn())
    }
}

impl App {
    pub fn new(hwnd: HWND, cfg: Config, toasts: Toasts) -> App {
        let mut a = App {
            hwnd,
            cfg,
            links: Links::load(),
            shots: Vec::new(),
            scanned: false,
            page: Page::Gallery,
            page_t0: Instant::now(),
            page_dir: 1.0,
            scroll_h: 0.0,
            history: Default::default(),
            remover: Default::default(),
            transfers: Default::default(),
            inspector: None,
            shares: Default::default(),
            scroll: Default::default(),
            ui: Ui::default(),
            gfx: None,
            size: (0, 0),
            dpi: 96.0,
            last: Instant::now(),
            search: Input::default(),
            selected: None,
            menu: None,
            dialog: None,
            lib: Library::load(),
            bin: Vec::new(),
            view: View::All,
            when: When::Any,
            dirty: true,
            today: 0,
            vis: Vec::new(),
            hay: Vec::new(),
            counts: Default::default(),
            scan_no: 0,
            editor: None,
            montage: None,
            multi: None,
            tube: Default::default(),
            name: Input::default(),
            name_err: "",
            last_size: (0, 0),
            viewer: None,
            player: None,
            player_ui: Instant::now(),
            player_seek: None,
            player_seek_hold: None,
            player_seek_age: 0,
            player_full: false,
            full_restore: None,
            player_vol: 100,
            player_mute: false,
            drive_busy: false,
            od_busy: false,
            dbx_busy: false,
            wall_screens: Vec::new(),
            mpv_get: None,
            mpv_pending: None,
            uploads: HashMap::new(),
            queue: Default::default(),
            sending: 0,
            sends: Vec::new(),
            batch: 0,
            photos: false,
            drag: None,
            copying: false,
            scanning: false,
            fresh: None,
            thumbs: HashMap::new(),
            thumb_bad: HashSet::new(),
            decoder: None,
            need: Vec::new(),
            recording: false,
            key_ok: [true; 6],
            registered: None,
            rec_key: 0,
            asked: false,
            video: Default::default(),
            held: false,
            served: false,
            last_order: Instant::now(),
            ping: None,
            pinging: false,
            cmds: Vec::new(),
            toasts,
            note: None,
            measuring: false,
            play_wait: None,
            mem_page: Instant::now(),
            update: 0,
            measured: None,
            pending: None,
            maximized: false,
            cols: 1,
            order: Vec::new(),
            reveal_sel: false,
            stats: None,
            period: 0,
            welcome: None,
            morph: None,
        };
        a.apply_look();
        a.welcome = (!a.cfg.welcomed).then(crate::pages::Welcome::default);
        a
    }

    fn target(&self) -> Palette {
        palette(self.cfg.theme, self.cfg.accent, self.cfg.custom)
    }

    /// Applique l'apparence enregistrée, sans fondu.
    pub fn apply_look(&mut self) {
        set_palette(self.target());
        self.morph = None;
        self.set_still();
        self.toasts.round = ROUND[self.cfg.corners];
        self.toasts.screen.clone_from(&self.cfg.film_screen);
    }

    /// Animations réduites : choix de l'utilisateur ou réglage de Windows.
    pub fn set_still(&mut self) {
        self.ui.still = !self.cfg.anims || !sys::animations_enabled();
        self.toasts.still = !self.cfg.anims;
    }

    /// Change le thème ou l'accent : les couleurs glissent vers les nouvelles.
    pub fn set_look(&mut self, theme: usize, accent: usize) {
        self.cfg.theme = theme;
        self.cfg.accent = accent;
        self.morph = Some((pal(), self.target(), Instant::now()));
        self.cmds.push(Cmd::Save);
    }

    pub fn shot(&self, p: &PathBuf) -> Option<&Shot> {
        self.shots.iter().chain(self.bin.iter().map(|b| &b.shot)).find(|s| &s.path == p)
    }

    pub fn binned(&self, p: &PathBuf) -> Option<&Binned> {
        self.bin.iter().find(|b| &b.shot.path == p)
    }

    pub fn meta(&self, s: &Shot) -> Meta {
        self.lib.get(&s.path).cloned().unwrap_or_default()
    }

    /// À appeler après tout changement qui touche la liste affichée.
    pub fn touch(&mut self) {
        self.dirty = true;
        self.stats = None;
    }

    /// Change le classement d'une capture et l'enregistre.
    pub fn mark(&mut self, p: &PathBuf, f: impl FnOnce(&mut Meta)) {
        if let Some(s) = self.shots.iter().find(|s| &s.path == p).cloned() {
            self.lib.edit(&s, f);
            self.touch();
            self.cmds.push(Cmd::SaveLib);
        }
    }

    pub fn set_view(&mut self, v: View) {
        // Un deuxième clic sur la catégorie enlève le filtre rapide.
        let same = self.page == Page::Gallery && self.view == v && self.when == When::Any;
        self.set_page(Page::Gallery);
        if !same {
            self.view = v;
            self.when = When::Any;
            self.selected = None;
            self.scroll[1] = Scroll::default();
            self.page_t0 = Instant::now();
            self.touch();
        }
    }

    /// Recalcule la liste affichée, seulement quand quelque chose a changé ou que la date a tourné.
    fn refresh_vis(&mut self) {
        let today = sys::day(sys::now_unix());
        if !self.dirty && self.today == today.n {
            return;
        }
        self.dirty = false;
        self.today = today.n;
        let metas: Vec<Meta> = self.shots.iter().map(|s| self.meta(s)).collect();
        self.counts = Default::default();
        for m in &metas {
            self.counts.0 += m.fav as usize;
            self.counts.1 += m.pin as usize;
            m.cols.iter().for_each(|c| *self.counts.2.entry(*c).or_default() += 1);
        }
        let terms: Vec<String> = fold(&self.search.text).split_whitespace().map(String::from).collect();
        let bin = self.view == View::Bin;
        let list: Vec<&Shot> = if bin { self.bin.iter().map(|b| &b.shot).collect() } else { self.shots.iter().collect() };
        // Nom, collections, date et favoris réunis : un mot suffit, plusieurs mots affinent.
        // « Photo 3 » est le nom d'une image : on ne montre pas aussi toutes celles prises à 20 h 32.
        let named = terms.len() > 1 && {
            let all = fold(&self.search.text);
            list.iter().any(|s| fold(&s.name).contains(all.trim()))
        };
        self.hay = if terms.is_empty() {
            Vec::new()
        } else if named {
            list.iter().map(|s| fold(&s.name)).collect()
        } else {
            list.iter()
                .enumerate()
                .map(|(i, s)| {
                    let mut h = fold(&s.name) + " " + &sys::search_date(s.created);
                    if !bin {
                        for c in &metas[i].cols {
                            h = h + " " + &fold(self.lib.name(*c).unwrap_or(""));
                        }
                        h += if metas[i].fav { " favori favoris" } else { "" };
                        h += if metas[i].pin { " epinglee epinglees" } else { "" };
                    }
                    h
                })
                .collect()
        };
        let mut v: Vec<usize> = (0..list.len())
            .filter(|&i| {
                let ok = bin
                    || match self.view {
                        View::Fav => metas[i].fav,
                        View::Pin => metas[i].pin,
                        View::Col(c) => metas[i].cols.contains(&c),
                        _ => true,
                    };
                let day = || sys::day(list[i].created);
                ok && terms.iter().all(|t| self.hay[i].contains(t.as_str()))
                    && (bin
                        || match self.when {
                            When::Any => true,
                            When::Fav => metas[i].fav,
                            When::Today => day().n == today.n,
                            When::Week => (today.n - today.dow as i64..=today.n).contains(&day().n),
                            When::Month => day().month == today.month,
                        })
            })
            .collect();
        if !bin {
            let names: Vec<String> = match self.cfg.sort {
                Sort::Az | Sort::Za => list.iter().map(|s| fold(&s.name)).collect(),
                _ => Vec::new(),
            };
            let area = |i: usize| list[i].w as u64 * list[i].h as u64;
            v.sort_by(|&a, &b| {
                let new = list[b].order.cmp(&list[a].order);
                // Les captures épinglées restent en tête, quel que soit le tri.
                metas[b].pin.cmp(&metas[a].pin).then_with(|| match self.cfg.sort {
                    Sort::New => new,
                    Sort::Old => new.reverse(),
                    Sort::Az => names[a].cmp(&names[b]).then(new),
                    Sort::Za => names[b].cmp(&names[a]).then(new),
                    Sort::Big => area(b).cmp(&area(a)).then(new),
                })
            });
        }
        self.order = v.iter().map(|&i| list[i].path.clone()).collect();
        self.vis = v;
    }

    fn item(&self, n: usize) -> Shot {
        let i = self.vis[n];
        if self.view == View::Bin { self.bin[i].shot.clone() } else { self.shots[i].clone() }
    }

    pub fn set_page(&mut self, p: Page) {
        if self.page != p {
            self.page_dir = if p.rank() >= self.page.rank() { 1.0 } else { -1.0 };
            self.page = p;
            if p != Page::History {self.history.release_cache();}
            if p != Page::Remover {self.remover.release_graphics();}
            self.page_t0 = Instant::now();
            self.recording = false;
            self.ui.focus = 0;
            self.video.tab = false;
            if p == Page::History {
                self.history.dirty = true;
            }
            if p == Page::Videos {
                self.cmds.push(Cmd::Video(crate::clips::Do::Refresh));
            }
        }
        self.menu = None;
    }

    pub fn set_shots(&mut self, v: Vec<Shot>, bin: Vec<Binned>) {
        // Une image modifiée ailleurs perd sa miniature, qui sera refaite.
        let old: HashMap<PathBuf, u128> =
            self.shots.iter().chain(self.bin.iter().map(|b| &b.shot)).map(|s| (s.path.clone(), s.mtime)).collect();
        let now: HashMap<&PathBuf, u128> =
            v.iter().chain(bin.iter().map(|b| &b.shot)).map(|s| (&s.path, s.mtime)).collect();
        self.thumbs.retain(|p, _| now.contains_key(p) && now.get(p) == old.get(p));
        self.thumb_bad.retain(|p| now.contains_key(p) && now.get(p) == old.get(p));
        if self.selected.as_ref().is_some_and(|p| !now.contains_key(p)) {
            self.selected = None;
        }
        if self.viewer.as_ref().is_some_and(|x| !now.contains_key(&x.path)) {
            self.viewer = None;
        }
        self.shots = v;
        self.bin = bin;
        self.scanned = true;
        self.touch();
    }

    pub fn forget_thumb(&mut self, p: &PathBuf) {
        self.thumbs.remove(p);
        // On réessaiera sa miniature : le fichier a peut-être fini d'être écrit.
        self.thumb_bad.remove(p);
    }

    /// Repart en arrière de la liste, sans attendre la prochaine lecture du dossier.
    pub fn drop_shot(&mut self, p: &PathBuf) {
        let v = self.shots.iter().filter(|s| &s.path != p).cloned().collect();
        let bin = std::mem::take(&mut self.bin).into_iter().filter(|b| &b.shot.path != p).collect();
        self.set_shots(v, bin);
    }

    pub fn show_new(&mut self, p: PathBuf) {
        self.fresh = Some((p, Instant::now()));
        self.scroll[Page::Gallery as usize].to = 0.0;
        self.touch();
    }

    /// Fenêtre masquée : on rend la mémoire graphique, les miniatures et le fil de décodage.
    pub fn sleep(&mut self) {
        self.viewer = None;
        self.menu = None;
        self.dialog = None;
        // Un travail en cours dans l'éditeur survit à la fermeture de la fenêtre.
        if let Some(e) = &mut self.editor {
            e.drop_target();
        }
        if let Some(s) = &mut self.montage {
            s.drop_player();
        }
        self.recording = false;
        self.drag = None;
        self.sends.retain(|s| s.done.is_none());
        self.thumbs = HashMap::new();
        self.decoder = None;
        self.gfx = None;
        self.remover.release_graphics();
        self.history.release_cache();
        self.stats = None;
        self.ui = Ui::default();
        self.set_still();
    }

    /// La page À propos se redessine toute seule : ce n'est pas une activité.
    pub fn ticking(&self) -> bool {
        self.page == Page::About && self.mem_page == self.page_t0
    }

    /// Fils occupés à attendre des miniatures : ils ne comptent pas comme un travail.
    pub fn decoding(&self) -> isize {
        self.decoder.is_some() as isize
    }

    /// La fenêtre est ouverte mais ne sert plus : seul ce qui est à l'écran reste en mémoire.
    pub fn rest(&mut self) {
        let now = self.ui.frame;
        self.thumbs.retain(|_, t| t.used == now);
        // Le lecteur d'images redémarre tout seul au prochain dessin qui en a besoin.
        if self.decoder.as_ref().is_some_and(|d| d.idle()) {
            self.decoder = None;
        }
        self.shots.shrink_to_fit();
        self.hay = Vec::new();
        if let Some(g) = &self.gfx {
            crate::gfx::trim_target(&g.hrt);
            g.fonts.forget(0);
        }
    }

    pub fn wake(&mut self) {
        self.page_t0 = Instant::now();
        self.set_still();
    }

    /// La prochaine image est dessinée en entier, sans compter sur la précédente.
    pub fn redraw_all(&mut self) {
        if let Some(g) = &mut self.gfx {
            g.tape.reset();
        }
    }

    pub fn drop_target(&mut self) {
        self.thumbs.clear();
        self.thumb_bad.clear();
        if let Some(v) = &mut self.viewer {
            v.bmp = None;
            v.play = None;
            v.reel = Default::default();
        }
        if let Some(e) = &mut self.editor {
            e.drop_target();
        }
        if let Some(s) = &mut self.montage {
            s.drop_player();
        }
        self.gfx = None;
        self.remover.release_graphics();
        self.history.release_cache();
    }

    pub fn thumb_ready(&mut self, path: PathBuf, px: Option<Pixels>) {
        if let Some(d) = &self.decoder {
            d.done(&path);
        }
        let Some(g) = &self.gfx else { return };
        let bmp = px.and_then(|px| P::new(&g.kit, &g.fonts).bitmap(&px).ok());
        if bmp.is_none() {
            // Miniature impossible : on le retient pour ne jamais relancer un décodage qui rate.
            self.thumb_bad.insert(path);
            return;
        }
        self.thumbs.insert(path, Thumb { bmp, used: self.ui.frame, t0: Instant::now() });
    }

    pub fn full_ready(&mut self, path: PathBuf, px: Option<Pixels>) {
        let (Some(g), Some(v)) = (&self.gfx, &mut self.viewer) else { return };
        if v.path != path {
            return;
        }
        let made = px.and_then(|px| {
            let p = P::new(&g.kit, &g.fonts);
            let m = p.max_bitmap();
            if px.w > m || px.h > m {
                let k = m as f32 / px.w.max(px.h) as f32;
                let s = crate::imaging::preview(&px, (px.w as f32 * k) as u32, (px.h as f32 * k) as u32);
                return p.bitmap(&s).ok();
            }
            p.bitmap(&px).ok()
        });
        v.failed = made.is_none();
        v.bmp = made;
        if v.play.is_none() && Format::of(&path) == Some(Format::Gif) {
            v.play = crate::anim::Player::open(&path).and_then(|mut pl| {
                let mut reel = crate::reel::Reel::new(&P::new(&g.kit, &g.fonts), pl.w, pl.h)?;
                pl.step(&mut reel);
                v.bmp = reel.bitmap();
                v.reel = reel;
                Some(pl)
            });
        }
    }

    /// Image en grand tout de suite, sans l'animation qui part de la galerie.
    pub fn view_now(&mut self, path: PathBuf) {
        self.open_viewer(path, r(0.0, 0.0, 0.0, 0.0));
        if let Some(v) = &mut self.viewer {
            v.t0 = Instant::now().checked_sub(std::time::Duration::from_secs(1)).unwrap_or(v.t0);
        }
    }

    pub fn open_viewer(&mut self, path: PathBuf, from: R) {
        let gif = Format::of(&path) == Some(Format::Gif);
        let small = self.shot(&path).filter(|_| !gif).and_then(|s| {
            let (w, h) = self.dips();
            let k = self.dpi / 96.0;
            let z = ((w - 152.0) * k / s.w as f32).min((h - 158.0) * k / s.h as f32);
            // Presque à taille réelle : autant la charger en entier.
            (z < 0.85).then(|| ((s.w as f32 * z).ceil().max(1.0) as u32, (s.h as f32 * z).ceil().max(1.0) as u32))
        });
        self.decoder.get_or_insert_with(Decoder::start).full(path.clone(), small);
        self.selected = Some(path.clone());
        self.menu = None;
        self.ui.focus = 0;
        self.viewer = Some(Viewer {
            path,
            t0: Instant::now(),
            from,
            closing: None,
            bmp: None,
            small,
            play: None,
            reel: Default::default(),
            failed: false,
            zoom: 1.0,
            pan: (0.0, 0.0),
            grab: None,
        });
    }

    pub fn ask_link(&mut self, p: PathBuf) {
        if self.uploads.contains_key(&p) {
            return;
        }
        if self.cfg.link_ok {
            self.cmds.push(Cmd::MakeLink(p));
        } else {
            self.dialog = Some((Dialog::FirstLink(p), Instant::now()));
        }
    }

    pub fn dips(&self) -> (f32, f32) {
        let k = 96.0 / self.dpi;
        (self.size.0 as f32 * k, self.size.1 as f32 * k)
    }

    // ---------------------------------------------------------------- image

    /// Dessine une image complète. Renvoie `true` si une animation continue.
    pub fn frame(&mut self) -> bool {
        if self.size.0 == 0 || self.size.1 == 0 {
            return false;
        }
        if self.gfx.is_none() {
            let Ok(fonts) = Fonts::new() else { return false };
            let Ok(hrt) = window_target(&fonts, self.hwnd, self.size.0, self.size.1, self.dpi) else { return false };
            let Ok(kit) = as_rt(&hrt).and_then(Kit::new) else { return false };
            let logo = crate::imaging::decode_mem(include_bytes!("../assets/logo.png"), None)
                .and_then(|px| P::new(&kit, &fonts).bitmap(&px))
                .ok();
            self.gfx = Some(Gfx { fonts, hrt, kit, tape: Tape::default(), logo });
        }
        let mut gfx = self.gfx.take().unwrap();
        let mut ui = std::mem::take(&mut self.ui);
        // Après une pause, on repart d'un pas normal pour ne pas sauter le début de l'animation.
        let dt = self.last.elapsed().as_secs_f32().min(if ui.moving { 0.05 } else { 0.016 });
        self.last = Instant::now();
        ui.begin(dt);
        // Essais : F12 refait toute l'image, pour la comparer à celle faite par morceaux.
        #[cfg(feature = "e2e")]
        if ui.key(0x7B, 0) {
            gfx.tape.reset();
        }
        self.need.clear();
        self.play_wait = None;

        if let Some((from, to, t0)) = self.morph {
            let t = ui.since(t0, 0.0, 380.0);
            set_palette(if t < 1.0 { from.mix(&to, t) } else { to });
            gfx.kit.recolor();
            gfx.tape.reset();
            if t >= 1.0 {
                self.morph = None;
            }
        }
        let mut p = P::on_tape(&gfx.kit, &gfx.fonts, &gfx.tape);
        p.round.set(ROUND[self.cfg.corners]);
        #[cfg(feature = "e2e")]
        let t_draw = Instant::now();
        self.draw(&mut ui, &mut p, &gfx);
        gfx.kit.glow = p.glows();
        #[cfg(feature = "e2e")]
        let us = t_draw.elapsed().as_micros() as u64;
        let lost = gfx.tape.play(&gfx.hrt, &gfx.kit, &gfx.fonts, bg()).is_err();
        #[cfg(feature = "e2e")]
        crate::count::frame(us);
        ui.end();
        self.ui = ui;
        self.gfx = Some(gfx);
        if lost {
            self.drop_target();
            return true;
        }

        if !self.need.is_empty() || self.decoder.is_some() {
            let k = self.dpi / 96.0;
            let need = std::mem::take(&mut self.need);
            self.decoder
                .get_or_insert_with(Decoder::start)
                .want(need, ((340.0 * k) as u32, (210.0 * k) as u32));
        }
        // On ne garde que les miniatures récemment visibles.
        // Assez grand pour garder une page entière de vignettes, pour ne pas les redécoder sans cesse.
        if self.thumbs.len() > 240 {
            let mut v: Vec<u64> = self.thumbs.values().map(|t| t.used).collect();
            v.sort_unstable();
            let cut = v[v.len() - 240];
            let now = self.ui.frame;
            self.thumbs.retain(|_, t| t.used >= cut || t.used == now);
        }
        self.ui.moving
    }

    fn draw(&mut self, ui: &mut Ui, p: &mut P, g: &Gfx) {
        let (w, h) = self.dips();
        let area = r(SIDE_W, 0.0, w - SIDE_W, h);
        let t = ui.since(self.page_t0, 0.0, 210.0);
        let oy = (1.0 - t) * 16.0 * self.page_dir;
        self.refresh_vis();
        if let Some(panel)=&mut self.inspector {
            if let Some(pl)=&self.player { unsafe { let _=windows::Win32::UI::WindowsAndMessaging::ShowWindow(pl.hwnd,windows::Win32::UI::WindowsAndMessaging::SW_HIDE); } }
            if panel.draw(ui,p,w,h,self.hwnd) {
                self.inspector=None;
                if let Some(pl)=&self.player { unsafe { let _=windows::Win32::UI::WindowsAndMessaging::ShowWindow(pl.hwnd,windows::Win32::UI::WindowsAndMessaging::SW_SHOWNA); } }
            }
            return;
        }
        self.shortcuts(ui);
        // L'éditeur occupe toute la fenêtre : inutile de dessiner ce qu'il cache.
        if let Some(mut multi) = self.multi.take() {
            let close = multi.draw(ui,p,w,h,self.hwnd,self.dpi);
            if !close {
                if multi.waiting() { self.play_wait=Some(200); }
                self.multi=Some(multi);
            }
        } else if self.montage.is_some() {
            // Le monteur couvre tout.
            self.studio(ui, p, w, h);
        } else if self.player.is_some() {
            // Le lecteur couvre tout : la page derrière n'est pas dessinée pour rien.
            self.player_view(ui, p, w, h);
        } else if self.mpv_get.is_some() {
            self.halo(ui, p, w, h);
            self.mpv_loading(ui, p, w, h);
        } else if self.welcome.is_some() {
            self.halo(ui, p, w, h);
        } else if self.viewer.as_ref().is_some_and(|v| v.closing.is_none() && v.t0.elapsed().as_millis() > 260) {
            // Une image ouverte en grand cache tout : la page derrière n'est pas dessinée pour rien.
            self.viewer(ui, p, w, h);
        } else if !self.editor.as_ref().is_some_and(|e| e.covers()) {
            self.halo(ui, p, w, h);
            p.with(t, |p| match self.page {
                Page::Home => self.home(ui, p, area, oy),
                Page::Gallery => self.gallery(ui, p, area, oy),
                Page::Settings => self.settings(ui, p, area, oy),
                Page::About => self.about(ui, p, g, area, oy),
                Page::Guide => self.guide(ui, p, area, oy),
                Page::Links => self.links_page(ui, p, area, oy),
                Page::Stats => self.stats_page(ui, p, area, oy),
                Page::Remover => { self.remover.draw(ui,p,area,self.hwnd); if self.remover.animating() && !ui.still { self.play_wait=Some(100); } },
                Page::History => self.history_page(ui, p, area, oy),
                Page::Tube => self.tube_page(ui, p, area, oy),
                Page::Look => self.look_page(ui, p, area, oy),
                Page::Videos => self.videos_page(ui, p, area, oy),
            });
            self.sidebar(ui, p, g, h);
            self.viewer(ui, p, w, h);
        }
        self.welcome(ui, p, g, w, h);
        self.editor(ui, p, w, h);
        if self.multi.is_none() {
            self.transfers.draw(ui, p, w, h);
        }
        self.window_buttons(ui, p, w);
        self.menu(ui, p, w, h);
        self.dialog(ui, p, w, h);
        self.shares.draw(ui,p,g,w,h,self.hwnd);
        self.draw_note(p, ui, w, h);
        self.draw_drag(p, w, h);
        self.last_size = self.size;
    }

    fn shortcuts(&mut self, ui: &mut Ui) {
        if self.recording || self.overlay_open() {
            return;
        }
        if ui.key(0x74, 0) {
            self.cmds.push(Cmd::Refresh);
        }
        if self.page == Page::Links && ui.key(0x56, 2) {
            self.cmds.push(Cmd::Paste);
        }
        if ui.key(0x46, 2) {
            if self.page != Page::Gallery {
                self.set_view(View::All);
            }
            ui.focus = id("search");
            self.search.all = !self.search.text.is_empty();
        }
        if self.page != Page::Gallery || ui.focus == id("search") || ui.kbd && ui.focus != 0 {
            return;
        }
        let Some(cur) = self.selected.clone() else {
            if [0x25, 0x26, 0x27, 0x28].iter().any(|&k| ui.key(k, 0)) {
                self.selected = self.order.first().cloned();
                self.reveal_sel = true;
            }
            return;
        };
        if let Some(i) = self.order.iter().position(|x| x == &cur) {
            let n = self.order.len();
            let c = self.cols;
            let j = if ui.key(0x25, 0) {
                i.saturating_sub(1)
            } else if ui.key(0x27, 0) {
                (i + 1).min(n - 1)
            } else if ui.key(0x26, 0) {
                if i >= c { i - c } else { i }
            } else if ui.key(0x28, 0) {
                if i + c < n { i + c } else { i }
            } else {
                i
            };
            if j != i {
                self.selected = Some(self.order[j].clone());
                self.reveal_sel = true;
            }
        }
        if ui.key(0x0D, 0) {
            let (w, h) = self.dips();
            self.open_viewer(cur.clone(), r(w * 0.4, h * 0.4, w * 0.2, h * 0.2));
        }
        if ui.key(0x43, 2) {
            self.cmds.push(Cmd::CopyImage(cur.clone()));
        }
        if ui.key(0x2E, 0) {
            self.delete_action(ui, cur.clone());
        }
        if self.view == View::Bin {
            return;
        }
        if ui.key(0x4C, 2) {
            self.link_action(cur.clone());
        }
        if ui.key(0x45, 2) {
            self.cmds.push(Cmd::LoadEditor(cur.clone()));
        }
        if ui.key(0x44, 2) {
            self.mark(&cur, |m| m.fav ^= true);
        }
    }

    /// Une capture part à la corbeille. Depuis la corbeille, elle n'est effacée qu'après confirmation.
    pub(crate) fn delete_action(&mut self, ui: &mut Ui, p: PathBuf) {
        if self.binned(&p).is_some() {
            self.ask(ui, Dialog::Purge(p));
        } else {
            self.cmds.push(Cmd::Trash(p));
        }
    }

    /// Copie le lien existant, ou en crée un.
    /// Lien encore bon pour cette capture ou cette vidéo.
    pub fn live_link(&self, p: &PathBuf) -> Option<&Link> {
        if let Some(s) = self.shot(p) {
            return self.links.live(s);
        }
        let c = self.video.info.as_ref()?.list.iter().find(|c| c.shot.path == *p)?;
        self.links.live_at(p, c.shot.size, c.mtime)
    }

    pub(crate) fn link_action(&mut self, p: PathBuf) {
        if self.live_link(&p).is_some() {
            self.cmds.push(Cmd::CopyLink(p));
        } else {
            self.ask_link(p);
        }
    }

    // ---------------------------------------------------------------- barre latérale

    fn sidebar(&mut self, ui: &mut Ui, p: &mut P, g: &Gfx, h: f32) {
        // Un panneau posé sur le fond, avec le même espace tout autour.
        const M: f32 = 10.0;
        let panel = r(M, M, SIDE_W - 2.0 * M, h - 2.0 * M);
        p.fill(panel, 16.0, side());
        p.stroke(panel, 16.0, 1.0, hair());
        let (x, w) = (panel.x + 10.0, panel.w - 20.0);
        if let Some(l) = &g.logo {
            let b = r(x + 4.0, panel.y + 14.0, 36.0, 36.0);
            p.image(l, b, b, 8.0, 1.0);
        }
        p.text("Zonshot", r(x + 52.0, panel.y + 14.0, 130.0, 35.0), 20.0, 700, Al::L, fg());

        // Les deux actions principales, toujours au même endroit.
        let y = panel.y + 64.0;
        let cap = r(x, y, w - 60.0, 44.0);
        if ui.button(p, id("Capturer"), cap, Some(Ic::Shot), "Capturer", Btn::Main) {
            self.cmds.push(Cmd::Capture);
        }
        if ui.button(p, id("film"), r(cap.right() + 8.0, y, 52.0, 44.0), None, "GIF", Btn::Plain) {
            self.cmds.push(Cmd::Film);
        }

        let gal = |v: View| self.page == Page::Gallery && self.view == v;
        let now = [
            self.page == Page::Home,
            gal(View::All),
            gal(View::Fav),
            gal(View::Pin),
            self.page == Page::Links,
            self.page == Page::Videos,
            self.page == Page::Stats,
            self.page == Page::Tube,
            gal(View::Bin),
            self.page == Page::Look,
            self.page == Page::Settings,
            self.page == Page::Guide,
            self.page == Page::About,
            self.page == Page::History,
            self.page == Page::Remover,
        ];
        let rows = [
            (Ic::Home, "Accueil", 0),
            (Ic::Gallery, "Galerie", 0),
            (Ic::Star, "Favoris", self.counts.0),
            (Ic::Pin, "Épinglées", self.counts.1),
            (Ic::Link, "Liens", self.links.len()),
            (Ic::Film, "Vidéos", 0),
            (Ic::Chart, "Statistiques", 0),
            (Ic::Tube, "YouTube", 0),
            (Ic::Trash, "Corbeille", self.bin.len()),
            (Ic::Palette, "Apparence", 0),
            (Ic::Sliders, "Paramètres", 0),
            (Ic::Book, "Guide", 0),
            (Ic::Info, "À propos", 0),
            (Ic::Copy, "Presse-papiers", 0),
            (Ic::Edit, "Background Remover", 0),
        ];
        // Une petite fenêtre resserre les lignes plutôt que de cacher les collections.
        let rh = if h < 580.0 { 24.0 } else if h < 640.0 { 28.0 } else if h < 720.0 { 32.0 } else { 38.0 };
        let top = y + 56.0;
        let low = panel.bottom() - 8.0 - 5.0 * rh;
        let at = |i: usize| match i {
            14 => r(x, top + 8.0 * rh, w, rh - 3.0),
            13 => r(x, top + 7.0 * rh, w, rh - 3.0),
            0..=6 => r(x, top + i as f32 * rh, w, rh - 3.0),
            7..=10 => r(x, low + (i - 7) as f32 * rh, w, rh - 3.0),
            _ => r(x + (i - 11) as f32 * (w * 0.45), low + 4.0 * rh, if i == 11 { w * 0.45 - 2.0 } else { w * 0.55 }, rh - 3.0),
        };
        let head = top + 9.0 * rh + 6.0;
        let zone = r(panel.x, head + 32.0, panel.w, (low - 8.0 - head - 32.0).max(32.0));
        let cols = self.lib.cols.clone();
        let cur_col = match self.view {
            View::Col(c) if self.page == Page::Gallery => cols.iter().position(|x| x.0 == c),
            _ => None,
        };

        // Le repère s'étire vers la nouvelle page, puis se pose.
        let goal = match cur_col {
            Some(i) => r(x, (zone.y + i as f32 * 34.0 - self.scroll[4].cur).clamp(zone.y - 2.0, zone.bottom() - 32.0), w, 32.0),
            None => at(now.iter().position(|x| *x).unwrap_or(1)),
        };
        let (a, b) = (ui.anim(id("nav-a"), goal.y, 150.0), ui.anim(id("nav-b"), goal.y, 280.0));
        let (nx, nw) = (ui.anim(id("nav-x"), goal.x, 200.0), ui.anim(id("nav-w"), goal.w, 200.0));
        let mark = r(nx, a.min(b), nw, goal.h + (a - b).abs());
        p.with(0.26, |p| p.fill_brand(mark, 10.0));
        p.with(0.6, |p| p.stroke_brand(mark, 10.0, 1.2));

        for (i, (ic, name, n)) in rows.into_iter().enumerate() {
            let q = self.nav_row(ui, p, at(i), id(name), ic, name, now[i], n);
            if i == 5 && self.video.filming() {
                let b = at(i);
                p.circle((b.right() - 18.0, b.mid().1), 4.5, None, rgb(0xFF3B4E));
            }
            // Notes de version pas encore vues.
            if i == 7 && self.tube.busy() {
                let b = at(i);
                p.circle((b.right() - 18.0, b.mid().1), 4.5, None, accent());
            }
            if i == 12 && self.cfg.notes_seen != env!("CARGO_PKG_VERSION") {
                let b = at(i);
                p.circle((b.right() - 9.0, b.y + 9.0), 3.5, None, accent());
            }
            if q.clicked {
                match i {
                    0 => self.set_page(Page::Home),
                    1 => self.set_view(View::All),
                    2 => self.set_view(View::Fav),
                    3 => self.set_view(View::Pin),
                    4 => {
                        // Un deuxième appui sur Liens referme la page et revient à la galerie.
                        if self.page == Page::Links {
                            self.set_view(View::All);
                        } else {
                            self.set_page(Page::Links);
                        }
                    }
                    5 => self.set_page(Page::Videos),
                    6 => self.set_page(Page::Stats),
                    7 => self.set_page(Page::Tube),
                    8 => self.set_view(View::Bin),
                    9 => self.set_page(Page::Look),
                    10 => self.set_page(Page::Settings),
                    11 => self.set_page(Page::Guide),
                    13 => self.set_page(Page::History),
                    14 => self.set_page(Page::Remover),
                    _ => self.set_page(Page::About),
                }
            }
        }

        if low < head + 64.0 { return; }
        p.fill(r(x + 10.0, head - 4.0, w - 20.0, 1.0), 0.0, hair());
        p.text("Collections", r(x + 12.0, head, 120.0, 30.0), 13.0, 600, Al::L, soft());
        if ui.icon_button(p, id("col-new"), r(x + w - 32.0, head + 1.0, 28.0, 28.0), Ic::Plus, soft(), false) {
            self.ask_name(ui, None, None);
        }
        if cols.is_empty() {
            if zone.h > 40.0 {
                p.para("Range tes captures par thème, sans déplacer les fichiers.", x + 12.0, zone.y + 2.0, w - 24.0, 12.5, soft());
            }
            return;
        }
        ui.set_clip(Some(zone));
        p.clip(zone, |p| {
            let free = !self.overlay_open();
            let s = self.scroller(ui, p, 4, zone, cols.len() as f32 * 34.0 + 4.0, free);
            for (i, (cid, name)) in cols.iter().enumerate() {
                let me = sub(id("col"), *cid as u64);
                // Une nouvelle collection entre en glissant.
                let t = ui.anim_from(sub(me, 9), 0.0, 1.0, 260.0);
                let b = r(x - (1.0 - t) * 16.0, zone.y + i as f32 * 34.0 - s, w, 32.0);
                if b.bottom() < zone.y || b.y > zone.bottom() {
                    continue;
                }
                let n = self.counts.2.get(cid).copied().unwrap_or(0);
                let q = p.with(t, |p| self.nav_row(ui, p, b, me, Ic::Stack, name, cur_col == Some(i), n));
                if q.clicked {
                    self.set_view(View::Col(*cid));
                }
                if q.right {
                    self.open_menu(ui.mouse, Of::Col(*cid));
                }
            }
        });
        ui.set_clip(None);
    }

    #[allow(clippy::too_many_arguments)]
    fn nav_row(&mut self, ui: &mut Ui, p: &mut P, b: R, me: Id, ic: Ic, name: &str, on: bool, n: usize) -> Resp {
        let q = ui.zone(b, me, true);
        let hv = ui.anim(sub(me, 1), q.hover as u8 as f32, 130.0);
        let on = ui.anim(sub(me, 2), on as u8 as f32, 160.0);
        p.fill(b, 10.0, veil(0.05 * hv * (1.0 - on)));
        let c = blend(soft(), fg(), hv.max(on));
        p.icon(ic, (b.x + 23.0, b.mid().1), 19.0, c);
        let nw = if n > 0 { 34.0 } else { 0.0 };
        let tx = if b.w < 120.0 { 38.0 } else { 41.0 };
        p.text(name, r(b.x + tx, b.y, b.w - tx - 1.0 - nw, b.h - 1.0), 14.0, 600, Al::L, c);
        if n > 0 {
            p.text(&n.to_string(), r(b.right() - 52.0, b.y, 40.0, b.h - 1.0), 12.0, 400, Al::Rt, soft());
        }
        if ui.focused(me) {
            p.stroke(b.grow(1.0), 11.0, 2.0, accent());
        }
        q
    }

    fn window_buttons(&mut self, ui: &mut Ui, p: &mut P, w: f32) {
        let mid = if self.maximized { Ic::Restore } else { Ic::Max };
        for (i, (ic, c)) in [(Ic::Min, Cmd::Minimize), (mid, Cmd::Maximize), (Ic::Close, Cmd::Close)].into_iter().enumerate() {
            let b = r(w - 8.0 - 40.0 * (3 - i) as f32, 8.0, 36.0, 30.0);
            let me = sub(id("win"), i as u64);
            let q = ui.zone(b, me, false);
            let h = ui.anim(sub(me, 1), q.hover as u8 as f32, 110.0);
            p.fill(b, 8.0, if i == 2 { rgba(0xD9304A, h) } else { veil(0.1 * h) });
            p.icon(ic, b.mid(), 15.0, blend(soft(), if i == 2 { white() } else { fg() }, h));
            if q.clicked {
                self.cmds.push(c);
            }
        }
    }

    /// Défilement fluide d'une zone. Renvoie le décalage à appliquer.
    pub(crate) fn scroller(&mut self, ui: &mut Ui, p: &mut P, k: usize, view: R, content: f32, on: bool) -> f32 {
        let max = (content - view.h).max(0.0);
        let mut s = self.scroll[k];
        if on && ui.wheel != 0.0 && view.has(ui.mouse) {
            s.to -= ui.wheel * 110.0;
        }
        if on && k != 4 && !ui.typing() && !self.recording {
            for (vk, d) in [(0x21, -view.h * 0.9), (0x22, view.h * 0.9), (0x24, -1e9), (0x23, 1e9)] {
                if ui.key(vk, 0) {
                    s.to += d;
                }
            }
        }
        s.to = s.to.clamp(0.0, max);
        if max > 0.0 {
            let th = (view.h * view.h / content).max(40.0);
            let track = view.h - th;
            let me = sub(id("scroll"), k as u64);
            let bar = r(view.right() - 10.0, view.y + s.cur / max * track, 10.0, th);
            let q = ui.zone(bar, me, false);
            if q.down {
                if s.grab == 0.0 {
                    s.grab = ui.mouse.1 - bar.y + 0.001;
                }
                s.to = ((ui.mouse.1 - s.grab - view.y) / track * max).clamp(0.0, max);
                s.cur = s.to;
            } else {
                s.grab = 0.0;
            }
            let hv = ui.anim(sub(me, 1), (q.hover || q.down) as u8 as f32, 130.0);
            p.fill(r(bar.x + 3.0 - hv, bar.y + 3.0, 4.0 + 2.0 * hv, th - 6.0), 3.0, veil(0.16 + 0.2 * hv));
        }
        if ui.still || (s.to - s.cur).abs() < 0.4 {
            s.cur = s.to;
        } else {
            s.cur += (s.to - s.cur) * (1.0 - (-ui.dt * 18.0).exp());
            ui.moving = true;
        }
        self.scroll[k] = s;
        s.cur.round()
    }

    // ---------------------------------------------------------------- galerie

    fn gallery(&mut self, ui: &mut Ui, p: &mut P, a: R, oy: f32) {
        let x = a.x + PAD;
        let w = a.w - 2.0 * PAD;
        let len = self.vis.len();
        let top = 156.0;
        let view = r(a.x, top, a.w, a.h - top);
        let on = !self.overlay_open();

        if len == 0 {
            self.empty(ui, p, view, oy);
        } else if self.cfg.list_view {
            self.cols = 1;
            let rh = 64.0;
            let content = len as f32 * rh + 30.0;
            self.keep_visible(view, |i| (i as f32 * rh, rh));
            ui.set_clip(Some(view));
            p.clip(view, |p| {
                let s = self.scroller(ui, p, 1, view, content, on);
                let first = (s / rh) as usize;
                let last = (((s + view.h) / rh) as usize + 1).min(len);
                for n in first..last {
                    let shot = self.item(n);
                    let b = self.glide(ui, &shot, r(x, n as f32 * rh, w, rh - 8.0));
                    self.line(ui, p, &shot, b.dy(view.y - s + oy), n - first);
                }
            });
            ui.set_clip(None);
        } else {
            let cols = (((w + GAP) / (232.0 + GAP)) as usize).max(1);
            self.cols = cols;
            let cw = (w - GAP * (cols - 1) as f32) / cols as f32;
            let ch = cw * 0.6 + 66.0;
            let rh = ch + GAP;
            let rows = len.div_ceil(cols);
            let content = rows as f32 * rh + 20.0;
            self.keep_visible(view, |i| ((i / cols) as f32 * rh, rh));
            ui.set_clip(Some(view));
            p.clip(view, |p| {
                let s = self.scroller(ui, p, 1, view, content, on);
                let first = (s / rh) as usize;
                let last = (((s + view.h) / rh) as usize + 1).min(rows);
                for n in first * cols..(last * cols).min(len) {
                    let shot = self.item(n);
                    let to = r(x + (n % cols) as f32 * (cw + GAP), 4.0 + (n / cols) as f32 * rh, cw, ch);
                    let b = self.glide(ui, &shot, to);
                    self.card(ui, p, &shot, b.dy(view.y - s + oy), n - first * cols);
                }
            });
            ui.set_clip(None);
        }

        // Première ligne : titre, recherche, tri, affichage
        let mut rx = x + w - 38.0;
        if ui.icon_button(p, id("refresh"), r(rx, 56.0, 38.0, 38.0), Ic::Refresh, soft(), false) {
            self.cmds.push(Cmd::Refresh);
        }
        rx -= 88.0;
        let seg = r(rx, 56.0, 80.0, 38.0);
        p.fill(seg, 10.0, card());
        p.stroke(seg, 10.0, 1.0, hair());
        for (i, ic) in [Ic::Grid, Ic::List].into_iter().enumerate() {
            let b = r(seg.x + 3.0 + i as f32 * 37.0, seg.y + 3.0, 37.0, 32.0);
            let sel = self.cfg.list_view == (i == 1);
            if ui.icon_button(p, sub(id("seg"), i as u64), b, ic, soft(), sel) && !sel {
                self.cfg.list_view = i == 1;
                self.page_t0 = Instant::now();
                self.scroll[1] = Scroll::default();
                self.cmds.push(Cmd::Save);
            }
        }
        let sw = (w * 0.34).clamp(170.0, 300.0);
        let sb = r(rx - sw - 12.0, 56.0, sw, 38.0);
        self.search_box(ui, p, sb);

        let title = match self.view {
            View::All => "Galerie".to_string(),
            View::Fav => "Favoris".into(),
            View::Pin => "Épinglées".into(),
            View::Bin => "Corbeille".into(),
            View::Col(c) => self.lib.name(c).unwrap_or("Collection").to_string(),
        };
        let room = sb.x - x - 16.0;
        let tw = p.width(&title, 28.0, 700).min(room);
        p.text(&title, r(x, 54.0, tw + 2.0, 40.0), 28.0, 700, Al::L, fg());
        if self.scanned && room - tw > 90.0 {
            let t = if len < 2 { format!("{len} capture") } else { format!("{len} captures") };
            p.text(&t, r(x + tw + 14.0, 60.0, room - tw - 14.0, 34.0), 14.0, 400, Al::L, soft());
        }

        // Deuxième ligne : filtres rapides et tri, ou vidage de la corbeille
        let y = 108.0;
        if self.view == View::Bin {
            p.text("Rien n'est effacé sans ta confirmation.", r(x, y, w - 200.0, 32.0), 13.5, 400, Al::L, soft());
            if !self.bin.is_empty() && ui.button(p, id("empty-bin"), r(x + w - 176.0, y, 176.0, 34.0), Some(Ic::Trash), "Vider la corbeille", Btn::Plain) {
                self.ask(ui, Dialog::EmptyBin);
            }
            return;
        }
        let mut cx = x;
        for (k, name) in CHIPS {
            if k == When::Fav && self.view == View::Fav {
                continue;
            }
            let me = sub(id("chip"), k as u64);
            let b = r(cx, y, p.width(name, 13.0, 600) + 26.0, 32.0);
            cx += b.w + 8.0;
            let q = ui.zone(b, me, true);
            let hv = ui.anim(sub(me, 1), q.hover as u8 as f32, 120.0);
            let sel = ui.anim(sub(me, 2), (self.when == k) as u8 as f32, 170.0);
            p.fill(b, 16.0, blend(card(), card_hi(), hv));
            p.stroke(b, 16.0, 1.0, hair());
            p.with(sel, |p| p.fill_brand(b, 16.0));
            p.text(name, r(b.x, b.y, b.w, b.h - 1.0), 13.0, 600, Al::M, blend(blend(soft(), fg(), hv), on_brand(), sel));
            if ui.focused(me) {
                p.stroke(b.grow(3.0), 19.0, 2.0, accent());
            }
            if q.clicked && self.when != k {
                self.when = k;
                self.scroll[1] = Scroll::default();
                self.page_t0 = Instant::now();
                self.touch();
                ui.moving = true;
            }
        }
        let l = self.cfg.sort.label();
        let long = x + w - cx > 180.0;
        let bw = if long { p.width(l, 13.0, 600) + 58.0 } else { 38.0 };
        let b = r(x + w - bw, y, bw, 32.0);
        let me = id("sort");
        let q = ui.zone(b, me, true);
        let hv = ui.anim(sub(me, 1), q.hover as u8 as f32, 120.0);
        p.fill(b, 10.0, blend(card(), card_hi(), hv));
        p.stroke(b, 10.0, 1.0, hair());
        p.icon(Ic::Sort, (b.x + 19.0, b.mid().1), 17.0, blend(soft(), fg(), hv));
        if long {
            p.text(l, r(b.x + 34.0, b.y, bw - 56.0, b.h - 1.0), 13.0, 600, Al::L, blend(soft(), fg(), hv));
            p.icon(Ic::Down, (b.right() - 15.0, b.mid().1), 13.0, soft());
        }
        if ui.focused(me) {
            p.stroke(b.grow(3.0), 13.0, 2.0, accent());
        }
        if q.clicked {
            self.open_menu((b.right() - 236.0, b.bottom() + 6.0), Of::Sort);
        }
    }

    /// Quand la liste change, les cartes glissent vers leur nouvelle place.
    fn glide(&mut self, ui: &mut Ui, s: &Shot, to: R) -> R {
        let me = sub(id(if self.cfg.list_view { "gl" } else { "gc" }), id(&s.path.to_string_lossy()));
        // Pendant un redimensionnement, la mise en page suit la fenêtre sans délai.
        let ms = if self.last_size == self.size { 190.0 } else { 1.0 };
        r(ui.anim(sub(me, 1), to.x, ms), ui.anim(sub(me, 2), to.y, ms), to.w, to.h)
    }

    fn keep_visible(&mut self, view: R, at: impl Fn(usize) -> (f32, f32)) {
        if !std::mem::take(&mut self.reveal_sel) {
            return;
        }
        if let Some(i) = self.selected.as_ref().and_then(|s| self.order.iter().position(|x| x == s)) {
            let (y, h) = at(i);
            let s = &mut self.scroll[1];
            s.to = s.to.min(y).max(y + h - view.h);
        }
    }

    pub(crate) fn search_box(&mut self, ui: &mut Ui, p: &mut P, b: R) {
        let me = id("search");
        if ui.focus == me && ui.key(0x1B, 0) {
            self.search = Input::default();
            ui.focus = 0;
            ui.moving = true;
            self.touch();
        }
        let mut t = std::mem::take(&mut self.search);
        let mut changed = ui.field(p, me, b, &mut t, "Nom, date, collection", Some(Ic::Search), self.hwnd);
        if !t.text.is_empty() && ui.icon_button(p, id("clear"), r(b.right() - 31.0, b.y + 6.0, 26.0, 26.0), Ic::Close, soft(), false) {
            t = Input::default();
            changed = true;
        }
        self.search = t;
        if changed {
            self.scroll[1] = Scroll::default();
            self.touch();
            ui.moving = true;
        }
    }

    fn empty(&mut self, ui: &mut Ui, p: &mut P, view: R, oy: f32) {
        if !self.scanned {
            return;
        }
        let (cx, cy) = (view.mid().0, view.y + view.h * 0.42 + oy);
        let b = r(cx - 220.0, cy - 115.0, 440.0, 230.0);
        p.brackets(b, 40.0, 7.0);
        let hk = format!("Appuie sur {} et dessine une zone.", self.cfg.hotkey.label());
        let first = self.shots.is_empty() && self.view == View::All;
        let (t, d) = if !self.search.text.is_empty() || self.when != When::Any {
            ("Aucun résultat", "Change la recherche ou le filtre.")
        } else {
            match self.view {
                View::All => ("Aucune capture pour l'instant", hk.as_str()),
                View::Fav => ("Aucun favori", "Clique sur l'étoile d'une capture pour la garder ici."),
                View::Pin => ("Aucune capture épinglée", "Clic droit sur une capture, puis Épingler."),
                View::Col(_) => ("Collection vide", "Clic droit sur une capture, puis Collections."),
                View::Bin => ("La corbeille est vide", "Les captures supprimées arrivent ici."),
            }
        };
        let up = if first { 34.0 } else { 0.0 };
        p.text(t, r(b.x, cy - 38.0 - up, b.w, 32.0), 20.0, 600, Al::M, fg());
        p.text(d, r(b.x + 16.0, cy - 2.0 - up, b.w - 32.0, 24.0), 14.0, 400, Al::M, soft());
        if first && ui.button(p, id("new2"), r(cx - 100.0, cy + 14.0, 200.0, 46.0), Some(Ic::Shot), "Nouvelle capture", Btn::Main) {
            self.cmds.push(Cmd::Capture);
        }
    }

    /// Miniature : les petites images restent à leur taille réelle, les grandes remplissent la zone.
    pub(crate) fn thumb(&mut self, ui: &mut Ui, p: &mut P, s: &Shot, b: R, rad: f32) {
        p.fill(b, rad, well());
        let k = 96.0 / self.dpi;
        if self.thumb_bad.contains(&s.path) {
            p.icon(Ic::Warn, b.mid(), 22.0, warn());
            return;
        }
        let Some(t) = self.thumbs.get_mut(&s.path) else {
            self.need.push(s.path.clone());
            return;
        };
        t.used = ui.frame;
        let a = ui.since(t.t0, 0.0, 200.0);
        match &t.bmp {
            Some(bmp) => {
                // La miniature est déjà coupée à la zone visible. Une petite image garde sa taille réelle.
                let px = unsafe { bmp.GetPixelSize() };
                let q = 1.0 / k;
                let made = ((340.0 * q) / s.w as f32).max((210.0 * q) / s.h as f32).min(1.0);
                let (iw, ih) = (px.width as f32 * k, px.height as f32 * k);
                let z = (b.w / iw).max(b.h / ih).min(1.0 / made);
                let (dw, dh) = (iw * z, ih * z);
                let y = if dh > b.h { b.y } else { b.y + (b.h - dh) / 2.0 };
                let at = r(b.x + (b.w - dw) / 2.0, y, dw, dh);
                let small = dw < b.w - 1.0 || dh < b.h - 1.0;
                p.image(bmp, at, b, if small { rad.min(4.0) } else { rad }, a);
            }
            None => p.icon(Ic::Warn, b.mid(), 22.0, warn()),
        }
    }

    pub(crate) fn progress(&self, ui: &mut Ui, p: &mut P, path: &PathBuf, b: R, rad: f32) {
        let Some(&v) = self.uploads.get(path) else { return };
        let me = sub(id("up"), id(&path.to_string_lossy()));
        let f = ui.anim_from(me, 0.0, v, 220.0);
        p.fill(b, rad, fade(card(), 0.86));
        let t = if v >= 0.995 { "Création du lien".to_string() } else { format!("Envoi {} %", (f * 100.0) as u32) };
        if b.w > 120.0 {
            p.text(&t, r(b.x, b.mid().1 - 26.0, b.w, 24.0), 13.0, 600, Al::M, fg());
        }
        let m = if b.w > 120.0 { 24.0 } else { 8.0 };
        let bar = r(b.x + m, b.mid().1 + if b.w > 120.0 { 4.0 } else { -2.0 }, b.w - 2.0 * m, 5.0);
        p.fill(bar, 2.5, veil(0.18));
        p.fill_brand(r(bar.x, bar.y, (bar.w * f).max(5.0), 5.0), 2.5);
    }

    fn card_events(&mut self, ui: &mut Ui, s: &Shot, q: Resp, from: R) {
        if q.clicked && !q.double {
            self.selected = Some(s.path.clone());
        }
        if q.double {
            self.open_viewer(s.path.clone(), from);
        }
        if q.right {
            self.selected = Some(s.path.clone());
            self.open_menu(ui.mouse, Of::Shot(s.path.clone()));
        }
    }

    /// Boutons rapides au survol. Dans la corbeille : restaurer ou effacer.
    #[allow(clippy::too_many_arguments)]
    fn quick(&mut self, ui: &mut Ui, p: &mut P, s: &Shot, right: f32, y: f32, a: f32, me: Id) {
        if a < 0.02 {
            return;
        }
        let bin = self.binned(&s.path).is_some();
        let icons: &[Ic] = if bin { &[Ic::Undo, Ic::Trash] } else { &[Ic::Edit, Ic::Copy, Ic::Link, Ic::Trash] };
        let w = icons.len() as f32 * 33.0 + 5.0;
        let b = r(right - w, y, w, 36.0);
        p.with(a, |p| {
            p.fill(b, 10.0, pill());
            p.stroke(b, 10.0, 1.0, veil(0.12));
            for (i, ic) in icons.iter().enumerate() {
                let q = r(b.x + 3.0 + i as f32 * 33.0, b.y + 3.0, 32.0, 30.0);
                if ui.icon_button(p, sub(me, 100 + i as u64), q, *ic, soft(), false) {
                    self.selected = Some(s.path.clone());
                    match ic {
                        Ic::Undo => self.cmds.push(Cmd::Restore(s.path.clone())),
                        Ic::Edit => self.cmds.push(Cmd::LoadEditor(s.path.clone())),
                        Ic::Copy => self.cmds.push(Cmd::CopyImage(s.path.clone())),
                        Ic::Link => self.link_action(s.path.clone()),
                        _ => self.delete_action(ui, s.path.clone()),
                    }
                }
            }
        });
    }

    /// Étoile des favoris : elle grossit un instant quand on l'allume.
    pub(crate) fn star_button(&mut self, ui: &mut Ui, p: &mut P, s: &Shot, m: (f32, f32), size: f32, me: Id) {
        let fav = self.lib.get(&s.path).is_some_and(|m| m.fav);
        let q = ui.zone(r(m.0 - 15.0, m.1 - 14.0, 30.0, 28.0), me, false);
        let hv = ui.anim(sub(me, 1), q.hover as u8 as f32, 120.0);
        let t = ui.anim(sub(me, 2), fav as u8 as f32, 260.0);
        let pop = 1.0 + 0.45 * (t * std::f32::consts::PI).sin() + 0.12 * hv;
        p.star(m, size * pop, t, blend(fade(soft(), 0.75), fg(), hv));
        if q.clicked {
            self.mark(&s.path, |m| m.fav ^= true);
            ui.moving = true;
        }
    }

    fn fresh_glow(&mut self, ui: &mut Ui, s: &Shot) -> (f32, f32) {
        let Some((f, t0)) = &self.fresh else { return (1.0, 0.0) };
        if f != &s.path {
            return (1.0, 0.0);
        }
        let (a, b) = (ui.since(*t0, 0.0, 320.0), ui.since(*t0, 600.0, 900.0));
        if b >= 1.0 {
            self.fresh = None;
        }
        (a, 1.0 - b)
    }

    pub(crate) fn card(&mut self, ui: &mut Ui, p: &mut P, s: &Shot, b: R, n: usize) {
        let me = sub(id("card"), id(&s.path.to_string_lossy()));
        let bin = self.binned(&s.path).is_some();
        let q = ui.zone(b, me, false);
        let over = b.has(ui.mouse) && ui.hot != 0 && !self.overlay_open() && self.page_area().has(ui.mouse);
        let menu_here = self.menu.as_ref().is_some_and(|m| m.of == Of::Shot(s.path.clone()));
        let hv = ui.anim(sub(me, 1), (q.hover || over || menu_here) as u8 as f32, 150.0);
        let sel = self.selected.as_ref() == Some(&s.path);
        let sl = ui.anim(sub(me, 2), sel as u8 as f32, 150.0);
        let t = ui.since(self.page_t0, 40.0 + n.min(12) as f32 * 28.0, 260.0);
        let (pop, glow) = self.fresh_glow(ui, s);
        let b = b.dy((1.0 - t) * 16.0).grow(-(1.0 - pop) * 14.0);
        p.with(t * pop, |p| {
            if hv > 0.02 {
                p.with(hv, |p| p.shadow(b, 14.0, 14.0, 0.42));
            }
            p.fill(b, 14.0, blend(card(), card_hi(), hv));
            p.stroke(b, 14.0, 1.0, blend(hair(), veil(0.18), hv));
            let th = r(b.x + 8.0, b.y + 8.0, b.w - 16.0, b.h - 66.0 - 8.0);
            self.thumb(ui, p, s, th, 8.0);
            self.progress(ui, p, &s.path, th, 8.0);
            p.text(&s.name, r(b.x + 14.0, th.bottom() + 9.0, b.w - 28.0 - if bin { 0.0 } else { 24.0 }, 22.0), 13.5, 600, Al::L, fg());
            let y = th.bottom() + 32.0;
            let dims = format!("{} × {}", s.w, s.h);
            let dw = p.width(&dims, 12.0, 400);
            p.text(&dims, r(b.right() - 14.0 - dw, y, dw + 2.0, 18.0), 12.0, 400, Al::L, soft());
            let date = match self.binned(&s.path) {
                Some(b) => format!("Supprimée : {}", sys::pretty_date(b.when).to_lowercase()),
                None => sys::pretty_date(s.created),
            };
            p.text(&date, r(b.x + 14.0, y, b.w - 40.0 - dw, 18.0), 12.0, 400, Al::L, soft());
            if self.links.live(s).is_some() && !self.uploads.contains_key(&s.path) {
                let c = r(th.x + 7.0, th.bottom() - 33.0, 26.0, 26.0);
                p.fill(c, 8.0, pill());
                p.icon(Ic::Link, c.mid(), 15.0, accent());
            }
            if Format::of(&s.path) == Some(Format::Gif) {
                let c = r(th.right() - 43.0, th.bottom() - 29.0, 36.0, 22.0);
                p.fill(c, 7.0, pill());
                p.text("GIF", r(c.x, c.y, c.w, c.h - 1.0), 11.5, 700, Al::M, accent());
            }
            if sl > 0.01 || glow > 0.01 {
                p.with(sl.max(glow), |p| p.stroke_brand(b, 14.0, 2.5));
            }
            self.card_events(ui, s, q, th);
            if !bin {
                self.star_button(ui, p, s, (b.right() - 23.0, th.bottom() + 20.0), 17.0, sub(me, 50));
                self.pin_badge(ui, p, s, r(th.x + 7.0, th.y + 7.0, 30.0, 30.0), hv, sub(me, 60));
            }
            if !self.uploads.contains_key(&s.path) {
                self.quick(ui, p, s, th.right() - 7.0, th.y + 7.0, hv, me);
            }
        });
    }

    /// Épingle : toujours visible quand elle est posée, proposée au survol sinon.
    fn pin_badge(&mut self, ui: &mut Ui, p: &mut P, s: &Shot, b: R, hv: f32, me: Id) {
        let on = self.lib.get(&s.path).is_some_and(|m| m.pin);
        let t = ui.anim(sub(me, 2), on as u8 as f32, 200.0);
        let a = hv.max(t);
        if a < 0.02 {
            return;
        }
        let q = ui.zone(b, me, false);
        let h = ui.anim(sub(me, 1), q.hover as u8 as f32, 120.0);
        p.with(a, |p| {
            p.fill(b, 9.0, pill());
            p.stroke(b, 9.0, 1.0, veil(0.12));
            p.with(t, |p| p.fill_brand(b, 9.0));
            p.icon(Ic::Pin, b.mid(), 16.0 + h, blend(blend(soft(), fg(), h), on_brand(), t));
        });
        if q.clicked {
            self.mark(&s.path, |m| m.pin ^= true);
            ui.moving = true;
        }
    }

    fn line(&mut self, ui: &mut Ui, p: &mut P, s: &Shot, b: R, n: usize) {
        let me = sub(id("line"), id(&s.path.to_string_lossy()));
        let bin = self.binned(&s.path).is_some();
        let q = ui.zone(b, me, false);
        let over = b.has(ui.mouse) && ui.hot != 0 && !self.overlay_open() && self.page_area().has(ui.mouse);
        let menu_here = self.menu.as_ref().is_some_and(|m| m.of == Of::Shot(s.path.clone()));
        let hv = ui.anim(sub(me, 1), (q.hover || over || menu_here) as u8 as f32, 130.0);
        let sel = self.selected.as_ref() == Some(&s.path);
        let sl = ui.anim(sub(me, 2), sel as u8 as f32, 150.0);
        let t = ui.since(self.page_t0, n.min(14) as f32 * 18.0, 220.0);
        let (pop, glow) = self.fresh_glow(ui, s);
        let b = b.dy((1.0 - t) * 12.0);
        p.with(t * pop, |p| {
            p.fill(b, 12.0, blend(card(), card_hi(), hv));
            p.stroke(b, 12.0, 1.0, hair());
            let th = r(b.x + 7.0, b.y + 6.0, 74.0, b.h - 12.0);
            self.thumb(ui, p, s, th, 7.0);
            self.progress(ui, p, &s.path, th, 7.0);
            let c = |v: f32| b.x + b.w * v;
            let nx = if bin { b.x + 96.0 } else { b.x + 122.0 };
            if !bin {
                self.star_button(ui, p, s, (b.x + 102.0, b.mid().1), 17.0, sub(me, 50));
            }
            p.text(&s.name, r(nx, b.y, c(0.5) - nx - 8.0, b.h - 1.0), 14.0, 600, Al::L, fg());
            let when = self.binned(&s.path).map_or(s.created, |b| b.when);
            p.text(&sys::pretty_date(when), r(c(0.5), b.y, b.w * 0.2, b.h - 1.0), 13.0, 400, Al::L, soft());
            p.with(1.0 - hv, |p| {
                p.text(&format!("{} × {}", s.w, s.h), r(c(0.71), b.y, b.w * 0.14, b.h - 1.0), 13.0, 400, Al::L, soft());
                p.text(&sys::pretty_size(s.size), r(c(0.85), b.y, b.w * 0.15 - 46.0, b.h - 1.0), 13.0, 400, Al::Rt, soft());
                if self.lib.get(&s.path).is_some_and(|m| m.pin) {
                    p.icon(Ic::Pin, (b.right() - 24.0, b.mid().1), 16.0, accent());
                } else if self.links.live(s).is_some() {
                    p.icon(Ic::Link, (b.right() - 24.0, b.mid().1), 16.0, accent());
                }
            });
            if sl > 0.01 || glow > 0.01 {
                p.with(sl.max(glow), |p| p.stroke_brand(b, 12.0, 2.0));
            }
            self.card_events(ui, s, q, th);
            if !self.uploads.contains_key(&s.path) {
                self.quick(ui, p, s, b.right() - 10.0, b.y + (b.h - 36.0) / 2.0, hv, me);
            }
        });
    }

    // ---------------------------------------------------------------- visionneuse

    fn viewer(&mut self, ui: &mut Ui, p: &mut P, w: f32, h: f32) {
        let Some(mut v) = self.viewer.take() else { return };
        let Some(s) = self.shot(&v.path).cloned() else { return };
        let open = match v.closing {
            Some(t) => 1.0 - ui.since(t, 0.0, 170.0),
            None => ui.since(v.t0, 0.0, 230.0),
        };
        if v.closing.is_some() && open <= 0.0 {
            ui.moving = true;
            return;
        }
        let bg = ui.block(r(0.0, 0.0, w, h), id("view"));
        let free = self.dialog.is_none() && self.menu.is_none() && self.editor.is_none();
        let area = r(76.0, 66.0, w - 152.0, h - 66.0 - 92.0);
        let k = 96.0 / self.dpi;
        let (iw, ih) = (s.w as f32 * k, s.h as f32 * k);
        let fit = (area.w / iw).min(area.h / ih).min(1.0);

        if free && ui.wheel != 0.0 {
            // Zoom vers le curseur
            let old = v.zoom;
            v.zoom = (v.zoom * 1.25f32.powf(ui.wheel)).clamp(1.0, (8.0 / fit).max(1.0));
            let f = v.zoom / old;
            let c = area.mid();
            let m = (ui.mouse.0 - c.0, ui.mouse.1 - c.1);
            v.pan = (m.0 - (m.0 - v.pan.0) * f, m.1 - (m.1 - v.pan.1) * f);
        }
        if bg.down {
            let g = *v.grab.get_or_insert((ui.mouse, v.pan));
            v.pan = (g.1 .0 + ui.mouse.0 - g.0 .0, g.1 .1 + ui.mouse.1 - g.0 .1);
        } else {
            v.grab = None;
        }
        let z = fit * ui.anim(id("zoom"), v.zoom, 120.0);
        // Zoom, ou fenêtre agrandie : il faut maintenant tous les pixels.
        if v.closing.is_none() && v.small.is_some_and(|m| v.zoom > 1.0 || iw * fit / k > m.0 as f32 * 1.1) {
            v.small = None;
            self.decoder.get_or_insert_with(Decoder::start).full(v.path.clone(), None);
        }
        let (dw, dh) = (iw * z, ih * z);
        let (mx, my) = (((dw - area.w) / 2.0).max(0.0), ((dh - area.h) / 2.0).max(0.0));
        v.pan = (v.pan.0.clamp(-mx, mx), v.pan.1.clamp(-my, my));
        let c = area.mid();
        let to = r(c.0 - dw / 2.0 + v.pan.0, c.1 - dh / 2.0 + v.pan.1, dw, dh);
        let at = v.from.lerp(&to, open);

        p.fill(r(0.0, 0.0, w, h), 0.0, fade(view_bg(), open));
        let sharp = z > 1.99 * k;
        if let (Some(pl), Some(_)) = (&mut v.play, &v.bmp) {
            pl.step(&mut v.reel);
            if !ui.still {
                // Pas une action : une action redemande un dessin, et le GIF tournerait sans jamais se reposer.
                self.play_wait = Some(pl.wait());
            }
        }
        if let Some(b) = &v.bmp {
            p.image_live(b, at, open, sharp, v.reel.turn);
        } else if let Some(Thumb { bmp: Some(b), .. }) = self.thumbs.get(&v.path) {
            p.image_plain(b, at, open, false);
        }
        if v.failed {
            p.text("Cette image est illisible ou a été déplacée.", area, 15.0, 400, Al::M, warn());
        }
        let double = bg.double;
        // Un clic dans le vide ferme, un double-clic sur l'image bascule entre ajusté et taille réelle.
        let mut close = free && (ui.key(0x1B, 0) || bg.clicked && !to.has(ui.mouse) && v.zoom <= 1.0);
        if double && to.has(ui.mouse) {
            v.zoom = if v.zoom > 1.0 { 1.0 } else { (1.0 / fit).max(2.0) };
            v.pan = (0.0, 0.0);
        }
        if bg.right {
            self.open_menu(ui.mouse, Of::Shot(v.path.clone()));
        }

        let mut go: Option<PathBuf> = None;
        p.with(open, |p| {
            let head = r(68.0, 10.0, w - 230.0, 24.0);
            p.fill(r(0.0, 0.0, w, 58.0), 0.0, fade(view_bg(), 0.7));
            if ui.icon_button(p,id("viewer-info"),r(w-178.0,12.0,32.0,32.0),Ic::Info,fg(),false) {self.cmds.push(Cmd::FileInfo(v.path.clone()));}
            p.text(&s.name, head, 14.0, 600, Al::L, fg());
            let info = format!(
                "{}    {} × {} px    {}    {} %",
                sys::pretty_date(s.created), s.w, s.h, sys::pretty_size(s.size), (z / k * 100.0).round()
            );
            p.text(&info, head.dy(20.0), 12.0, 400, Al::L, soft());

            let list: &[PathBuf] = if self.order.contains(&v.path) { &self.order } else { &[] };
            let pos = list.iter().position(|x| x == &v.path);
            for (i, ic) in [Ic::Prev, Ic::Next].into_iter().enumerate() {
                let to = pos.and_then(|n| if i == 0 { n.checked_sub(1) } else { Some(n + 1) }).and_then(|n| list.get(n));
                let Some(to) = to else { continue };
                let b = r(if i == 0 { 18.0 } else { w - 62.0 }, h / 2.0 - 22.0, 44.0, 44.0);
                p.fill(b, 8.0, fade(card(), 0.88));
                let hit = ui.icon_button(p, sub(id("vnav"), i as u64), b, ic, soft(), false);
                if hit || free && ui.focus == 0 && ui.key(if i == 0 { 0x25 } else { 0x27 }, 0) {
                    go = Some(to.clone());
                }
            }
            let live = self.links.live(&s).is_some();
            let up = self.uploads.contains_key(&v.path);
            let bin = self.binned(&v.path).is_some();
            let bw: &[f32] =
                if bin { &[130.0, 210.0] } else { &[96.0, 106.0, 116.0, if live { 146.0 } else { 140.0 }, 104.0, 122.0, 40.0, 40.0] };
            let total: f32 = bw.iter().sum::<f32>() + 8.0 * (bw.len() - 1) as f32;
            let bar = r((w - total) / 2.0 - 10.0, h - 74.0, total + 20.0, 56.0);
            p.shadow(bar, 14.0, 14.0, 0.5);
            p.fill(bar, 14.0, pop());
            p.stroke(bar, 14.0, 1.0, veil(0.1));
            ui.zone(bar, id("vbar"), false);
            let at = |i: usize| r(bar.x + 10.0 + bw[..i].iter().sum::<f32>() + 8.0 * i as f32, bar.y + 9.0, bw[i], 38.0);
            let path = v.path.clone();
            if bin {
                if ui.button(p, id("v0"), at(0), Some(Ic::Undo), "Restaurer", Btn::Main) {
                    self.cmds.push(Cmd::Restore(path.clone()));
                }
                if ui.button(p, id("v1"), at(1), Some(Ic::Trash), "Effacer définitivement", Btn::Plain) || free && ui.key(0x2E, 0) {
                    self.delete_action(ui, path.clone());
                }
            } else {
                if ui.button(p, id("v0"), at(0), Some(Ic::Copy), "Copier", Btn::Plain) {
                    self.cmds.push(Cmd::CopyImage(path.clone()));
                }
                if ui.button(p, id("ve"), at(1), Some(Ic::Edit), "Modifier", Btn::Plain) || free && ui.key(0x45, 2) {
                    self.cmds.push(Cmd::LoadEditor(path.clone()));
                }
                if ui.button(p, id("vc"), at(2), Some(Ic::Refresh), "Convertir", Btn::Plain) {
                    self.open_menu((at(2).x, bar.y - 4.0), Of::Convert(path.clone()));
                }
                let lb = at(3);
                if up {
                    p.fill(lb, 10.0, card_hi());
                    self.progress(ui, p, &path, lb, 10.0);
                } else if ui.button(p, id("v1"), lb, Some(Ic::Link), if live { "Copier le lien" } else { "Créer un lien" }, Btn::Main) {
                    self.link_action(path.clone());
                }
                if ui.button(p, id("v2"), at(4), Some(Ic::Folder), "Dossier", Btn::Plain) {
                    self.cmds.push(Cmd::Reveal(path.clone()));
                }
                if ui.button(p, id("v3"), at(5), Some(Ic::Open), "Ouvrir avec", Btn::Plain) {
                    self.cmds.push(Cmd::OpenWith(path.clone()));
                }
                self.star_button(ui, p, &s, at(6).mid(), 20.0, id("vstar"));
                if ui.icon_button(p, id("v4"), at(7), Ic::Trash, danger(), false) || free && ui.key(0x2E, 0) {
                    self.delete_action(ui, path.clone());
                }
            }
            if ui.icon_button(p, id("vx"), r(16.0, 11.0, 38.0, 38.0), Ic::Prev, fg(), true) {
                close = true;
            }
        });
        if free && ui.key(0x43, 2) {
            self.cmds.push(Cmd::CopyImage(v.path.clone()));
        }
        if let Some(n) = go.filter(|_| v.closing.is_none()) {
            self.open_viewer(n, area.grow(-area.w * 0.03));
            ui.moving = true;
            return;
        }
        if close && v.closing.is_none() {
            v.closing = Some(Instant::now());
            v.zoom = 1.0;
            ui.moving = true;
        }
        self.viewer = Some(v);
    }

    // ---------------------------------------------------------------- paramètres

    fn settings(&mut self, ui: &mut Ui, p: &mut P, a: R, oy: f32) {
        let view = r(a.x, 112.0, a.w, a.h - 112.0);
        let on = self.dialog.is_none();
        p.text("Paramètres", r(a.x + PAD, 54.0, 300.0, 40.0), 28.0, 700, Al::L, fg());
        let w = (a.w - 2.0 * PAD).max(1.0);
        let x = a.x + PAD;
        if let Some(i) = ui.segment(p, id("set-tab"), r(x + w - 220.0, 56.0, 220.0, 38.0), &["Général", "Vidéo"], self.video.tab as usize) {
            self.recording = false;
            if i == 1 {
                self.open_video_settings();
            } else {
                self.video.tab = false;
            }
            self.page_t0 = Instant::now();
        }
        if self.video.tab {
            self.video_settings(ui, p, a, oy);
            return;
        }
        const RH: f32 = 66.0;
        let jpg = self.cfg.format == Format::Jpg;
        let groups: [(&str, usize); 9] = [
            ("Capture", 5),
            ("GIF", 3),
            ("Enregistrement", 3 + jpg as usize),
            ("Notifications", 1),
            ("Presse-papiers", 1),
            ("Liens", 3),
            ("Démarrage", 3),
            ("Stockage Cloud", 7),
            ("Windows", 1),
        ];
        let content: f32 = groups.iter().map(|g| 40.0 + g.1 as f32 * RH + 26.0).sum::<f32>() + 10.0;
        ui.set_clip(Some(view));
        p.clip(view, |p| {
            let s = self.scroller(ui, p, 2, view, content, on);
            let mut y = view.y - s + oy;
            let mut open = |p: &mut P, i: usize| -> f32 {
                let (name, n) = groups[i];
                p.text(name, r(x, y, w, 30.0), 16.0, 600, Al::L, fg());
                let b = r(x, y + 38.0, w, n as f32 * RH);
                p.fill(b, 14.0, card());
                p.stroke(b, 14.0, 1.0, hair());
                for k in 1..n {
                    p.fill(r(x + 20.0, b.y + k as f32 * RH, w - 40.0, 1.0), 0.0, hair());
                }
                y += 40.0 + n as f32 * RH + 26.0;
                b.y
            };
            let rx = x + w - 20.0;
            let row = |p: &mut P, y: f32, t: &str, d: &str, room: f32, c: C| {
                p.text(t, r(x + 20.0, y + 11.0, w - room - 50.0, 22.0), 14.0, 600, Al::L, fg());
                p.text(d, r(x + 20.0, y + 33.0, w - room - 50.0, 20.0), 12.5, 400, Al::L, c);
            };

            // Capture
            let g = open(p, 0);
            let rec = self.recording && self.rec_key == 0;
            let label = if rec { "Appuie sur une touche".into() } else { self.cfg.hotkey.label() };
            let bw = (p.width(&label, 14.0, 600) + 40.0).max(110.0);
            let (d, c) = if rec {
                ("Échap pour garder le raccourci actuel.", soft())
            } else if self.key_ok[0] {
                ("Fonctionne partout, même quand Zonshot est réduit. Clique pour changer.", soft())
            } else {
                ("Déjà pris par une autre application. Choisis une autre touche.", warn())
            };
            row(p, g, "Raccourci clavier", d, bw, c);
            if ui.button(p, id("hotkey"), r(rx - bw, g + 14.0, bw, 38.0), None, &label, if rec { Btn::Main } else { Btn::Plain })
                && !self.recording
            {
                self.recording = true;
                self.rec_key = 0;
                ui.focus = id("hotkey");
                ui.keys.clear();
            }
            row(p, g + RH, "Assombrissement de l'écran", "Pendant la sélection.", 230.0, soft());
            p.text(&format!("{} %", self.cfg.dim), r(rx - 230.0, g + RH, 46.0, RH), 13.0, 600, Al::Rt, soft());
            if let Some(v) = ui.slider(p, id("dim"), r(rx - 170.0, g + RH + 23.0, 170.0, 20.0), self.cfg.dim, 10, 80) {
                self.cfg.dim = v;
                self.cmds.push(Cmd::Save);
            }
            row(p, g + 2.0 * RH, "Loupe", "Agrandit les pixels autour du curseur pour viser juste.", 44.0, soft());
            if ui.toggle(p, id("t-loupe"), rx - 44.0, g + 2.0 * RH + 21.0, self.cfg.loupe) {
                self.cfg.loupe ^= true;
                self.cmds.push(Cmd::Save);
            }
            row(p, g + 3.0 * RH, "Lignes de repère", "Croise deux lignes sur le curseur avant la sélection.", 44.0, soft());
            if ui.toggle(p, id("t-guides"), rx - 44.0, g + 3.0 * RH + 21.0, self.cfg.guides) {
                self.cfg.guides ^= true;
                self.cmds.push(Cmd::Save);
            }
            let rec = self.recording && self.rec_key == 4;
            let label = if rec { "Appuie sur une touche".into() } else { self.cfg.read_key.label() };
            let bw = (p.width(&label, 14.0, 600) + 40.0).max(110.0);
            let (d, c) = if rec {
                ("Échap pour garder le raccourci actuel.", soft())
            } else if self.key_ok[4] {
                ("Lit le texte à l'écran : sélectionne, copie, recherche, ouvre les liens. Clique pour changer.", soft())
            } else {
                ("Déjà pris par une autre application. Choisis une autre touche.", warn())
            };
            row(p, g + 4.0 * RH, "Lecture de texte", d, bw, c);
            if ui.button(p, id("readkey"), r(rx - bw, g + 4.0 * RH + 14.0, bw, 38.0), None, &label, if rec { Btn::Main } else { Btn::Plain })
                && !self.recording
            {
                self.recording = true;
                self.rec_key = 4;
                ui.focus = id("readkey");
                ui.keys.clear();
            }

            // GIF
            let g = open(p, 1);
            let rec = self.recording && self.rec_key == 1;
            let label = if rec { "Appuie sur une touche".into() } else { self.cfg.gif_key.label() };
            let bw = (p.width(&label, 14.0, 600) + 40.0).max(110.0);
            let (d, c) = if rec {
                ("Échap pour garder le raccourci actuel.", soft())
            } else if self.key_ok[1] {
                ("Une fois pour choisir la zone, une deuxième fois pour terminer. 60 s au maximum.", soft())
            } else {
                ("Déjà pris par une autre application. Choisis une autre touche.", warn())
            };
            row(p, g, "Raccourci GIF", d, bw, c);
            if ui.button(p, id("gifkey"), r(rx - bw, g + 14.0, bw, 38.0), None, &label, if rec { Btn::Main } else { Btn::Plain }) && !self.recording {
                self.recording = true;
                self.rec_key = 1;
                ui.focus = id("gifkey");
                ui.keys.clear();
            }
            row(p, g + RH, "Images par seconde", "Plus il y en a, plus le GIF est fluide et lourd.", 210.0, soft());
            let cur = GIF_FPS.iter().position(|n| *n == self.cfg.gif_fps).unwrap_or(1);
            if let Some(i) = ui.segment(p, id("fps"), r(rx - 210.0, g + RH + 14.0, 210.0, 38.0), &["10", "15", "20"], cur) {
                self.cfg.gif_fps = GIF_FPS[i];
                self.cmds.push(Cmd::Save);
            }
            row(p, g + 2.0 * RH, "Taille maximale", "Une grande zone est réduite, pour un GIF plus léger.", 270.0, soft());
            let cur = GIF_MAX.iter().position(|n| *n == self.cfg.gif_max).unwrap_or(1);
            if let Some(i) = ui.segment(p, id("gifmax"), r(rx - 270.0, g + 2.0 * RH + 14.0, 270.0, 38.0), &["480 px", "800 px", "Réelle"], cur) {
                self.cfg.gif_max = GIF_MAX[i];
                self.cmds.push(Cmd::Save);
            }

            // Enregistrement
            let g = open(p, 2);
            row(p, g, "Dossier", &self.cfg.dir.display().to_string(), 120.0, soft());
            if ui.button(p, id("browse"), r(rx - 110.0, g + 14.0, 110.0, 38.0), None, "Parcourir", Btn::Plain) {
                self.cmds.push(Cmd::Browse);
            }
            let d = match (self.cfg.notify, self.cfg.autocopy) {
                (Notify::All, _) => "Sinon, la notification propose d'enregistrer chaque capture.",
                (_, true) => "Sinon, l'image est seulement copiée : les notifications sont coupées.",
                (_, false) if self.cfg.autosave => "La copie et les notifications sont coupées : c'est la seule façon de garder tes captures.",
                _ => "Toujours actif ici : sans copie ni notification, la capture serait perdue.",
            };
            row(p, g + RH, "Enregistrement automatique", d, 44.0, soft());
            if ui.toggle(p, id("t-save"), rx - 44.0, g + RH + 21.0, self.cfg.autosave) {
                self.cfg.autosave ^= true;
                self.cmds.push(Cmd::Save);
            }
            let f = self.cfg.format;
            let d = match f {
                Format::Jpg => "Perd un peu de détail. Le guide explique quand le choisir.",
                Format::Gif => "Garde 256 couleurs au maximum.",
                _ => "Sans perte, à la taille exacte de la sélection.",
            };
            row(p, g + 2.0 * RH, "Format", d, 250.0, soft());
            let b = r(rx - 110.0, g + 2.0 * RH + 14.0, 110.0, 38.0);
            if ui.button(p, id("format"), b, Some(Ic::Down), f.name(), Btn::Plain) {
                self.open_menu((b.x, b.bottom() + 4.0), Of::Format);
            }
            if ui.button(p, id("go-guide"), r(b.x - 118.0, b.y, 108.0, 38.0), Some(Ic::Book), "Guide", Btn::Plain) {
                self.set_page(Page::Guide);
            }
            if jpg {
                row(p, g + 3.0 * RH, "Qualité JPG", "Plus haut : plus net, plus lourd.", 230.0, soft());
                p.text(&format!("{} %", self.cfg.quality), r(rx - 230.0, g + 3.0 * RH, 46.0, RH), 13.0, 600, Al::Rt, soft());
                if let Some(v) = ui.slider(p, id("quality"), r(rx - 170.0, g + 3.0 * RH + 23.0, 170.0, 20.0), self.cfg.quality, 50, 100) {
                    self.cfg.quality = v;
                    self.cmds.push(Cmd::Save);
                }
            }

            // Notifications
            let g = open(p, 3);
            let d = match self.cfg.notify {
                Notify::All => "En bas à droite de l'écran. Rien ne s'affiche pendant un jeu en plein écran.",
                Notify::Errors => "Seulement quand quelque chose ne marche pas.",
                Notify::Off => "Rien ne s'affiche, même si un enregistrement échoue.",
            };
            row(p, g, "Notifications de Zonshot", d, 270.0, soft());
            if let Some(i) = ui.segment(p, id("notify"), r(rx - 270.0, g + 14.0, 270.0, 38.0), &Notify::ALL.map(|n| n.1), self.cfg.notify as usize) {
                self.cfg.notify = Notify::ALL[i].0;
                if self.cfg.notify != Notify::All {
                    self.toasts.clear();
                }
                self.cmds.push(Cmd::Save);
            }

            // Presse-papiers
            let g = open(p, 4);
            row(p, g, "Copie automatique", "Chaque capture est prête à coller avec Ctrl + V.", 44.0, soft());
            if ui.toggle(p, id("t-copy"), rx - 44.0, g + 21.0, self.cfg.autocopy) {
                self.cfg.autocopy ^= true;
                self.cmds.push(Cmd::Save);
            }

            // Liens
            let g = open(p, 5);
            let own = &host::HOSTS[self.cfg.host];
            let d = ["Lien sans date de fin.", "Lien de 72 h, puis l'image disparaît.", "Lien de 3 h, 128 Mo au maximum."][self.cfg.host];
            row(p, g, "Hébergeur", d, 290.0, soft());
            if let Some(i) = ui.segment(p, id("host"), r(rx - 290.0, g + 14.0, 290.0, 38.0), &[host::HOSTS[0].name, host::HOSTS[1].name, host::HOSTS[2].name], self.cfg.host) {
                self.cfg.host = i;
                self.cmds.push(Cmd::Save);
            }
            let rest: Vec<&str> = host::order(self.cfg.host, true)[1..].iter().map(|i| host::HOSTS[*i].name).collect();
            let d = if self.cfg.fallback {
                format!("Si {} ne répond pas : {}, puis {}. La durée est indiquée.", own.name, rest[0], rest[1])
            } else {
                format!("Si {} ne répond pas, l'image n'est pas envoyée.", own.name)
            };
            row(p, g + RH, "Relais en cas de panne", &d, 44.0, soft());
            if ui.toggle(p, id("t-fall"), rx - 44.0, g + RH + 21.0, self.cfg.fallback) {
                self.cfg.fallback ^= true;
                self.cmds.push(Cmd::Save);
            }
            row(p, g + 2.0 * RH, "État", "Lesquels répondent ?", 440.0, soft());
            let l = if self.pinging { "Test en cours" } else { "Tester" };
            if ui.button(p, id("ping"), r(rx - 124.0, g + 2.0 * RH + 14.0, 124.0, 38.0), None, l, Btn::Plain) && !self.pinging {
                self.pinging = true;
                self.ping = None;
                self.cmds.push(Cmd::TestHosts);
            }
            let mut sx = rx - 146.0;
            for (i, hst) in host::HOSTS.iter().enumerate().rev() {
                let tw = p.width(hst.name, 13.0, 600);
                sx -= tw;
                p.text(hst.name, r(sx, g + 2.0 * RH, tw + 2.0, RH), 13.0, 600, Al::L, fg());
                let m = (sx - 14.0, g + 2.5 * RH + 0.5);
                match self.ping {
                    None => p.circle(m, 4.0, Some(1.5), soft()),
                    Some(v) if v[i] => p.icon(Ic::Check, m, 15.0, accent()),
                    Some(_) => p.icon(Ic::Close, m, 14.0, danger()),
                }
                sx -= 40.0;
            }

            // Démarrage
            let g = open(p, 6);
            let rows: [(&str, &str, &str); 3] = [
                ("t-auto", "Démarrer avec Windows", "Le raccourci est prêt dès l'ouverture de ta session."),
                ("t-min", "Démarrer minimisé", "Au démarrage de Windows, Zonshot reste près de l'horloge."),
                ("t-tray", "Fermer vers la zone de notification", "La croix masque la fenêtre. Quitter se fait depuis l'icône près de l'horloge."),
            ];
            for (i, (k, t, d)) in rows.iter().enumerate() {
                let y = g + i as f32 * RH;
                if i == 0 && sys::packaged() {
                    row(p,y,t,"Géré dans les paramètres de démarrage de Windows.",44.0,soft());
                    continue;
                }
                row(p, y, t, d, 44.0, soft());
                let v = [self.cfg.autostart, self.cfg.start_min, self.cfg.close_tray][i];
                if ui.toggle(p, id(k), rx - 44.0, y + 21.0, v) {
                    match i {
                        0 => {
                            self.cfg.autostart ^= true;
                            self.cmds.push(Cmd::ApplyAutostart);
                        }
                        1 => self.cfg.start_min ^= true,
                        _ => self.cfg.close_tray ^= true,
                    }
                    self.cmds.push(Cmd::Save);
                }
            }

            // Stockage Cloud
            let g = open(p, 7);
            let on = crate::drive::is_connected();
            let d = if self.drive_busy {
                "Connexion en cours. Accepte dans ton navigateur."
            } else if on {
                "Ton compte Google est connecté. Les captures peuvent partir dans un dossier Zonshot sur ton Drive."
            } else {
                "Connecte ton compte Google pour envoyer tes captures sur Google Drive."
            };
            row(p, g, "Google Drive", d, 150.0, soft());
            let label = if self.drive_busy { "..." } else if on { "Déconnecter" } else { "Connecter" };
            let bw = (p.width(label, 14.0, 600) + 40.0).max(120.0);
            if ui.button(p, id("gdrive"), r(rx - bw, g + 14.0, bw, 38.0), None, label, if on { Btn::Plain } else { Btn::Main }) && !self.drive_busy {
                self.cmds.push(if on { Cmd::DriveDisconnect } else { Cmd::DriveConnect });
            }
            let y = g + RH;
            row(p, y, "Envoi automatique", "Chaque nouvelle capture part toute seule vers Google Drive.", 44.0, soft());
            if ui.toggle(p, id("t-cloud"), rx - 44.0, y + 21.0, self.cfg.cloud_auto) {
                self.cfg.cloud_auto ^= true;
                self.cmds.push(Cmd::Save);
            }

            // OneDrive
            let on_od = crate::onedrive::is_connected();
            let d_od = if self.od_busy {
                "Connexion en cours. Accepte dans ton navigateur."
            } else if on_od {
                "Ton compte Microsoft est connecté. Les captures peuvent partir dans un dossier Zonshot sur ton OneDrive."
            } else {
                "Connecte ton compte Microsoft pour envoyer tes captures sur OneDrive."
            };
            let y = g + 2.0 * RH;
            row(p, y, "OneDrive", d_od, 150.0, soft());
            let lbl_od = if self.od_busy { "..." } else if on_od { "Déconnecter" } else { "Connecter" };
            let bwo = (p.width(lbl_od, 14.0, 600) + 40.0).max(120.0);
            if ui.button(p, id("onedrive"), r(rx - bwo, y + 14.0, bwo, 38.0), None, lbl_od, if on_od { Btn::Plain } else { Btn::Main }) && !self.od_busy {
                self.cmds.push(if on_od { Cmd::OneDriveDisconnect } else { Cmd::OneDriveConnect });
            }
            let y = g + 3.0 * RH;
            row(p, y, "Envoi automatique", "Chaque nouvelle capture part toute seule vers OneDrive.", 44.0, soft());
            if ui.toggle(p, id("t-cloud-od"), rx - 44.0, y + 21.0, self.cfg.cloud_auto_od) {
                self.cfg.cloud_auto_od ^= true;
                self.cmds.push(Cmd::Save);
            }

            // Dropbox
            let on_db = crate::dropbox::is_connected();
            let d_db = if self.dbx_busy {
                "Connexion en cours. Accepte dans ton navigateur."
            } else if on_db {
                "Ton compte Dropbox est connecté. Les captures peuvent partir dans un dossier Zonshot sur ton Dropbox."
            } else {
                "Connecte ton compte Dropbox pour envoyer tes captures dessus."
            };
            let y = g + 4.0 * RH;
            row(p, y, "Dropbox", d_db, 150.0, soft());
            let lbl_db = if self.dbx_busy { "..." } else if on_db { "Déconnecter" } else { "Connecter" };
            let bwd = (p.width(lbl_db, 14.0, 600) + 40.0).max(120.0);
            if ui.button(p, id("dropbox"), r(rx - bwd, y + 14.0, bwd, 38.0), None, lbl_db, if on_db { Btn::Plain } else { Btn::Main }) && !self.dbx_busy {
                self.cmds.push(if on_db { Cmd::DropboxDisconnect } else { Cmd::DropboxConnect });
            }
            let y = g + 5.0 * RH;
            row(p, y, "Envoi automatique", "Chaque nouvelle capture part toute seule vers Dropbox.", 44.0, soft());
            if ui.toggle(p, id("t-cloud-db"), rx - 44.0, y + 21.0, self.cfg.cloud_auto_db) {
                self.cfg.cloud_auto_db ^= true;
                self.cmds.push(Cmd::Save);
            }

            // Presse-papiers après un envoi automatique
            let y = g + 6.0 * RH;
            let dc = if self.cfg.cloud_link_clip {
                "Après un envoi auto, le lien cloud est copié, prêt à coller."
            } else {
                "Après un envoi auto, l'image reste dans le presse-papiers (le lien n'est pas copié)."
            };
            row(p, y, "Copier le lien plutôt que l'image", dc, 44.0, soft());
            if ui.toggle(p, id("t-cloud-clip"), rx - 44.0, y + 21.0, self.cfg.cloud_link_clip) {
                self.cfg.cloud_link_clip ^= true;
                self.cmds.push(Cmd::Save);
            }

            // Windows
            let g = open(p, 8);
            if sys::packaged() {
                row(p,g,"Menu clic droit","Disponible dans la version classique.",44.0,soft());
                return;
            }
            let on_menu = crate::shellmenu::installed();
            row(p, g, "Menu clic droit", "Ajoute Zonshot au clic droit de Windows pour convertir image, audio et vidéo. Sous Afficher plus d'options sur Windows 11.", 44.0, soft());
            if ui.toggle(p, id("t-menu"), rx - 44.0, g + 21.0, on_menu) {
                if on_menu {
                    let _ = crate::shellmenu::uninstall();
                } else if let Ok(exe) = std::env::current_exe() {
                    let _ = crate::shellmenu::install(&exe);
                }
            }

        });
        ui.set_clip(None);
    }

    // ---------------------------------------------------------------- liens

    fn links_page(&mut self, ui: &mut Ui, p: &mut P, a: R, oy: f32) {
        let x = a.x + PAD;
        let w = (a.w - 2.0 * PAD).max(1.0);
        p.text("Liens", r(x, 54.0, 200.0, 40.0), 28.0, 700, Al::L, fg());
        if let Some(i) = ui.segment(p, id("links-tab"), r(x + w - 230.0, 56.0, 230.0, 38.0), &["Envoyer", "Photos"], self.photos as usize) {
            self.photos = i == 1;
            self.scroll[7] = Scroll::default();
            self.page_t0 = Instant::now();
        }
        let view = r(a.x, 112.0, a.w, a.h - 112.0);
        ui.set_clip(Some(view));
        p.clip(view, |p| if self.photos { self.photos_tab(ui, p, view, x, w, oy) } else { self.send_tab(ui, p, view, x, w, oy) });
        ui.set_clip(None);
    }

    fn send_tab(&mut self, ui: &mut Ui, p: &mut P, view: R, x: f32, w: f32, oy: f32) {
        const ROW: f32 = 68.0;
        const ZONE: f32 = 236.0;
        // Les envois de cette session, puis les derniers liens déjà créés.
        let sends = self.sends.iter().filter(|s| !matches!(s.done, Some(Ok(_)))).count();
        let recent: Vec<(String, Link)> = self.links.recent().into_iter().take(12).collect();
        let n = sends + recent.len();
        let content = ZONE + 74.0 + n as f32 * ROW + 30.0;
        let on = !self.overlay_open();
        let y = view.y - self.scroller(ui, p, 7, view, content, on) + oy;

        let b = r(x, y + 2.0, w, ZONE);
        let me = id("drop-zone");
        let q = ui.zone(b, me, true);
        let hv = ui.anim(sub(me, 1), q.hover as u8 as f32, 150.0);
        p.fill(b, 18.0, blend(card(), card_hi(), hv * 0.7));
        p.dashes(b, 18.0, 1.6, blend(blend(track(), soft(), 0.5), accent(), hv));
        if ui.focused(me) {
            p.stroke(b.grow(3.0), 21.0, 2.0, accent());
        }
        let m = b.mid();
        p.fill_brand(r(m.0 - 30.0, b.y + 34.0 - 4.0 * hv, 60.0, 60.0), 18.0);
        p.icon(Ic::Up, (m.0, b.y + 64.0 - 4.0 * hv), 30.0, on_brand());
        p.text("Glisse ton image ou ta vidéo ici", r(b.x, b.y + 108.0, b.w, 30.0), 20.0, 600, Al::M, fg());
        p.text("Ou clique pour choisir, ou Ctrl + V pour coller une image copiée", r(b.x, b.y + 140.0, b.w, 24.0), 14.0, 400, Al::M, soft());
        p.text("PNG, JPG, WebP, GIF, BMP, TIFF et MP4. Au-dessus de 200 Mo, une vidéo reste 3 jours en ligne.", r(b.x, b.y + 180.0, b.w, 22.0), 12.5, 400, Al::M, soft());
        if q.clicked {
            self.cmds.push(Cmd::PickImages);
        }
        p.text("Toute personne qui a le lien voit le fichier. Zonshot ne peut pas le retirer du site.", r(x, b.bottom() + 8.0, w, 22.0), 12.5, 400, Al::L, soft());

        let mut ry = b.bottom() + 46.0;
        let seen = |ry: f32| ry + ROW > view.y && ry < view.bottom();
        let list: Vec<usize> = (0..self.sends.len()).filter(|&i| !matches!(self.sends[i].done, Some(Ok(_)))).collect();
        for i in list {
            if seen(ry) {
                self.send_row(ui, p, r(x, ry, w, ROW - 8.0), i);
            }
            ry += ROW;
        }
        for (k, l) in &recent {
            if seen(ry) {
                self.link_row(ui, p, r(x, ry, w, ROW - 8.0), k, l);
            }
            ry += ROW;
        }
    }

    fn row_box(&self, ui: &mut Ui, p: &mut P, b: R, me: Id) {
        let hv = ui.anim(sub(me, 1), b.has(ui.mouse) as u8 as f32, 130.0);
        p.fill(b, 12.0, blend(card(), card_hi(), hv * 0.6));
        p.stroke(b, 12.0, 1.0, hair());
    }

    fn send_row(&mut self, ui: &mut Ui, p: &mut P, b: R, i: usize) {
        let s = &self.sends[i];
        let me = sub(id("send"), id(&s.path.to_string_lossy()) ^ s.batch as u64);
        let (path, name, why) = (s.path.clone(), s.name.clone(), s.done.as_ref().and_then(|d| d.clone().err()));
        self.row_box(ui, p, b, me);
        let t = r(b.x + 8.0, b.y + 8.0, 70.0, b.h - 16.0);
        p.fill(t, 8.0, well());
        p.icon(if why.is_some() { Ic::Warn } else { Ic::Up }, t.mid(), 20.0, if why.is_some() { warn() } else { accent() });
        let tx = t.right() + 16.0;
        p.text(&name, r(tx, b.y + 9.0, b.right() - tx - 210.0, 22.0), 14.0, 600, Al::L, fg());
        match why {
            Some(why) => {
                p.text(&why, r(tx, b.y + 31.0, b.right() - tx - 210.0, 20.0), 12.5, 400, Al::L, warn());
                if ui.icon_button(p, sub(me, 3), r(b.right() - 44.0, b.y + 13.0, 34.0, 34.0), Ic::Close, soft(), false) {
                    let s = self.sends.remove(i);
                    self.cmds.push(Cmd::DropTemp(vec![s.path]));
                    return;
                }
                if ui.button(p, sub(me, 4), r(b.right() - 158.0, b.y + 13.0, 106.0, 34.0), None, "Réessayer", Btn::Plain) {
                    self.sends.remove(i);
                    self.cmds.push(Cmd::Send(vec![path]));
                }
            }
            None => {
                let v = self.uploads.get(&path).copied().unwrap_or(0.0);
                let wait = self.queue.contains(&path);
                let v = ui.anim(sub(me, 5), v, 160.0);
                let l = if wait { "En attente".to_string() } else { format!("{} %", (v * 100.0) as u32) };
                p.text(&l, r(b.right() - 130.0, b.y, 114.0, b.h), 13.0, 600, Al::Rt, soft());
                let bar = r(tx, b.y + 38.0, b.right() - tx - 140.0, 5.0);
                p.fill(bar, 2.5, track());
                if !wait {
                    p.fill_brand(r(bar.x, bar.y, (bar.w * v).max(5.0), 5.0), 2.5);
                }
            }
        }
    }

    fn link_row(&mut self, ui: &mut Ui, p: &mut P, b: R, k: &str, l: &Link) {
        let me = sub(id("link"), id(k));
        self.row_box(ui, p, b, me);
        let t = r(b.x + 8.0, b.y + 8.0, 70.0, b.h - 16.0);
        self.link_thumb(ui, p, k, l, t);
        let tx = t.right() + 16.0;
        let room = b.right() - tx - 214.0;
        p.text(&self.link_name(k, l), r(tx, b.y + 9.0, room, 22.0), 14.0, 600, Al::L, fg());
        let (s, c) = link_state(l);
        let s = if l.works() { format!("{}, {s}", l.url.trim_start_matches("https://")) } else { s };
        p.text(&s, r(tx, b.y + 31.0, room, 20.0), 12.5, 400, Al::L, c);
        self.link_buttons(ui, p, r(b.right() - 196.0, b.y + 13.0, 186.0, 34.0), k, me);
    }

    /// Avant la 1.5, le nom était gardé en minuscules : on reprend celui du fichier s'il est encore là.
    fn link_name(&self, k: &str, l: &Link) -> String {
        let old = if l.mtime == 0 { self.shots.iter().find(|s| store::key(&s.path) == k) } else { None };
        old.map_or(&l.name, |s| &s.name).clone()
    }

    /// Copier, ouvrir et retirer.
    fn link_buttons(&mut self, ui: &mut Ui, p: &mut P, b: R, k: &str, me: Id) {
        let bw = b.w - 80.0;
        if ui.button(p, sub(me, 2), r(b.x, b.y, bw, b.h), Some(Ic::Copy), "Copier", Btn::Plain) {
            self.cmds.push(Cmd::CopyUrl(k.to_string()));
        }
        if ui.icon_button(p, sub(me, 3), r(b.right() - 74.0, b.y, 34.0, b.h), Ic::Open, soft(), false) {
            self.cmds.push(Cmd::OpenUrl(k.to_string()));
        }
        if ui.icon_button(p, sub(me, 4), r(b.right() - 36.0, b.y, 34.0, b.h), Ic::Close, soft(), false) {
            self.ask(ui, Dialog::DropLink(k.to_string()));
        }
    }

    fn link_thumb(&mut self, ui: &mut Ui, p: &mut P, k: &str, l: &Link, b: R) {
        p.fill(b, 8.0, well());
        // Les liens d'avant la 1.5 n'ont pas de miniature : on ouvre la capture d'origine.
        let path = l.thumb_path().or_else(|| self.shots.iter().map(|s| &s.path).find(|q| store::key(q) == k).cloned());
        let Some(path) = path else {
            p.icon(Ic::Gallery, b.mid(), 22.0, soft());
            return;
        };
        if self.thumb_bad.contains(&path) {
            p.icon(Ic::Gallery, b.mid(), 22.0, soft());
            return;
        }
        let Some(t) = self.thumbs.get_mut(&path) else {
            self.need.push(path);
            return;
        };
        t.used = ui.frame;
        let a = ui.since(t.t0, 0.0, 200.0);
        match &t.bmp {
            Some(bmp) => {
                let s = unsafe { bmp.GetPixelSize() };
                let q = 96.0 / self.dpi;
                let (iw, ih) = (s.width as f32 * q, s.height as f32 * q);
                let z = (b.w / iw).max(b.h / ih);
                // Une petite image n'est pas agrandie.
                let z = if z > 1.6 { (b.w / iw).min(b.h / ih).min(1.0) } else { z };
                let (dw, dh) = (iw * z, ih * z);
                let y = if dh > b.h { b.y } else { b.y + (b.h - dh) / 2.0 };
                p.image(bmp, r(b.x + (b.w - dw) / 2.0, y, dw, dh), b, 8.0, a);
            }
            None => p.icon(Ic::Gallery, b.mid(), 22.0, soft()),
        }
    }

    /// Toutes les images mises en ligne, de la plus récente à la plus ancienne.
    fn photos_tab(&mut self, ui: &mut Ui, p: &mut P, view: R, x: f32, w: f32, oy: f32) {
        let v = self.links.recent();
        if v.is_empty() {
            let m = view.mid();
            p.icon(Ic::Link, (m.0, m.1 - 70.0), 44.0, soft());
            p.text("Aucune photo en ligne", r(view.x, m.1 - 30.0, view.w, 30.0), 20.0, 600, Al::M, fg());
            p.text("Dépose une image dans Envoyer, elle s'affichera ici avec son lien.", r(view.x, m.1 + 2.0, view.w, 24.0), 14.0, 400, Al::M, soft());
            return;
        }
        let cols = (((w + GAP) / (240.0 + GAP)) as usize).max(1);
        let cw = (w - GAP * (cols - 1) as f32) / cols as f32;
        let ch = cw * 0.58 + 110.0;
        let rh = ch + GAP;
        let rows = v.len().div_ceil(cols);
        let on = !self.overlay_open();
        let s = self.scroller(ui, p, 7, view, rows as f32 * rh + 20.0, on);
        let first = (s / rh) as usize;
        let last = (((s + view.h) / rh) as usize + 1).min(rows);
        for n in first * cols..(last * cols).min(v.len()) {
            let (k, l) = &v[n];
            let me = sub(id("photo"), id(k));
            let b = r(x + (n % cols) as f32 * (cw + GAP), view.y + 4.0 + (n / cols) as f32 * rh - s + oy, cw, ch);
            let hv = ui.anim(sub(me, 1), b.has(ui.mouse) as u8 as f32, 150.0);
            p.fill(b, 14.0, blend(card(), card_hi(), hv));
            p.stroke(b, 14.0, 1.0, blend(hair(), veil(0.18), hv));
            let t = r(b.x + 8.0, b.y + 8.0, b.w - 16.0, cw * 0.58);
            self.link_thumb(ui, p, k, l, t);
            p.text(&self.link_name(k, l), r(b.x + 14.0, t.bottom() + 8.0, b.w - 28.0, 22.0), 13.5, 600, Al::L, fg());
            let (st, c) = link_state(l);
            let when = if l.created > 1 { sys::pretty_date(l.created) } else { String::new() };
            let st = if l.works() && l.expires == 0 { when } else { st };
            p.text(&st, r(b.x + 14.0, t.bottom() + 30.0, b.w - 28.0, 18.0), 12.0, 400, Al::L, c);
            self.link_buttons(ui, p, r(b.x + 10.0, b.bottom() - 44.0, b.w - 20.0, 34.0), k, me);
        }
    }

    /// Voile affiché quand un fichier passe au-dessus de la fenêtre.
    fn draw_drag(&self, p: &mut P, w: f32, h: f32) {
        let Some(ok) = self.drag else { return };
        p.fill(r(0.0, 0.0, w, h), 0.0, fade(view_bg(), 0.95));
        let b = r(28.0, 28.0, w - 56.0, h - 56.0);
        let m = b.mid();
        let (ic, t, d, c) = if ok {
            (Ic::Up, "Lâche pour créer le lien", "Le fichier sera visible par toute personne qui a le lien.", accent())
        } else {
            (Ic::Warn, "Ce n'est ni une image ni une vidéo", "Zonshot accepte PNG, JPG, WebP, GIF, BMP, TIFF et MP4.", warn())
        };
        p.dashes(b, 22.0, 2.0, c);
        p.icon(ic, (m.0, m.1 - 48.0), 56.0, c);
        p.text(t, r(b.x, m.1, b.w, 36.0), 24.0, 700, Al::M, fg());
        p.text(d, r(b.x, m.1 + 38.0, b.w, 24.0), 14.5, 400, Al::M, soft());
    }

    // ---------------------------------------------------------------- guide des formats

    fn guide(&mut self, ui: &mut Ui, p: &mut P, a: R, oy: f32) {
        let view = r(a.x, 112.0, a.w, a.h - 112.0);
        let on = !self.overlay_open();
        p.text("Guide des formats", r(a.x + PAD, 54.0, 500.0, 40.0), 28.0, 700, Al::L, fg());
        let w = (a.w - 2.0 * PAD).max(1.0);
        let x = a.x + PAD;
        let cols = if w >= 720.0 { 2 } else { 1 };
        const GAP: f32 = 16.0;
        let top = if self.measured.is_some() { 224.0 } else { 168.0 };
        const LINE_H: f32 = 25.0;
        let cw = (w - GAP * (cols - 1) as f32) / cols as f32;
        let tall = |v: &format::Advice| 118.0 + (v.good.len() + v.bad.len()) as f32 * LINE_H;
        let rows: Vec<f32> = format::GUIDE.chunks(cols).map(|c| c.iter().map(tall).fold(0.0, f32::max)).collect();
        let content = top + rows.iter().map(|h| h + GAP).sum::<f32>() + 20.0;
        ui.set_clip(Some(view));
        p.clip(view, |p| {
            let s = self.scroller(ui, p, 6, view, content, on);
            let y = view.y - s + oy;

            // Le conseil, puis la comparaison sur une vraie capture.
            let b = r(x, y, w, top - GAP);
            p.fill(b, 14.0, card());
            p.stroke(b, 14.0, 1.0, hair());
            p.fill_brand(r(b.x, b.y + 22.0, 3.0, 40.0), 1.5);
            p.text("Dans le doute, garde PNG", r(b.x + 24.0, b.y + 16.0, w - 48.0, 28.0), 18.0, 600, Al::L, fg());
            p.text("Prends WebP pour gagner de la place, JPG pour les photos et les jeux.", r(b.x + 24.0, b.y + 43.0, w - 48.0, 24.0), 14.0, 400, Al::L, soft());
            p.fill(r(b.x + 24.0, b.y + 82.0, w - 48.0, 1.0), 0.0, hair());
            let last = self.shots.first().map(|s| s.path.clone());
            let bx = r(b.right() - 24.0 - 150.0, b.y + 96.0, 150.0, 38.0);
            let label = if self.measuring { "Calcul en cours" } else { "Comparer" };
            if let Some(f) = last.clone() {
                if ui.button(p, id("measure"), bx, None, label, Btn::Plain) && !self.measuring {
                    self.measuring = true;
                    self.cmds.push(Cmd::Measure(f));
                }
            }
            let tw = bx.x - b.x - 40.0;
            match &self.measured {
                None => {
                    p.text("Quel poids pour ta dernière capture ?", r(b.x + 24.0, b.y + 94.0, tw, 22.0), 14.0, 600, Al::L, fg());
                    let t = if last.is_some() { "Zonshot la convertit dans chaque format, sans créer de fichier." } else { "Fais une capture pour pouvoir comparer." };
                    p.text(t, r(b.x + 24.0, b.y + 116.0, tw, 20.0), 12.5, 400, Al::L, soft());
                }
                Some((name, iw, ih, v)) => {
                    p.text(name, r(b.x + 24.0, b.y + 94.0, tw, 22.0), 14.0, 600, Al::L, fg());
                    p.text(&format!("{iw} × {ih} px, JPG à {} %", self.cfg.quality), r(b.x + 24.0, b.y + 116.0, tw, 20.0), 12.5, 400, Al::L, soft());
                    let most = v.iter().copied().max().unwrap_or(1).max(1) as f32;
                    let least = v.iter().copied().filter(|n| *n > 0).min();
                    let sw = (w - 48.0) / 6.0;
                    for (i, n) in v.iter().enumerate() {
                        let c = r(b.x + 24.0 + i as f32 * sw, b.y + 148.0, sw - 12.0, 50.0);
                        p.text(Format::ALL[i].name(), r(c.x, c.y, c.w, 18.0), 12.5, 600, Al::L, fg());
                        let best = Some(*n) == least;
                        let t = if *n == 0 { "Trop grande".to_string() } else { sys::pretty_size(*n) };
                        p.text(&t, r(c.x, c.y + 17.0, c.w, 18.0), 12.5, if best { 600 } else { 400 }, Al::L, if best { accent() } else { soft() });
                        p.fill(r(c.x, c.y + 40.0, c.w, 4.0), 2.0, track());
                        let g = ui.anim_from(sub(id("bar"), i as u64), 0.0, *n as f32 / most, 420.0);
                        p.fill_brand(r(c.x, c.y + 40.0, (c.w * g).max(4.0), 4.0), 2.0);
                    }
                }
            }

            let mut cy = y + top;
            for (k, pair) in format::GUIDE.chunks(cols).enumerate() {
                for (j, v) in pair.iter().enumerate() {
                    let b = r(x + j as f32 * (cw + GAP), cy, cw, rows[k]);
                    if b.bottom() > view.y && b.y < view.bottom() {
                        self.advice(ui, p, b, v, LINE_H);
                    }
                }
                cy += rows[k] + GAP;
            }
        });
        ui.set_clip(None);
    }

    fn advice(&mut self, ui: &mut Ui, p: &mut P, b: R, v: &format::Advice, lh: f32) {
        let mine = self.cfg.format == v.f;
        p.fill(b, 14.0, card());
        if mine {
            p.stroke_brand(b, 14.0, 1.6);
        } else {
            p.stroke(b, 14.0, 1.0, hair());
        }
        let x = b.x + 20.0;
        p.text(v.f.name(), r(x, b.y + 14.0, 120.0, 34.0), 22.0, 700, Al::L, fg());
        p.text(v.best, r(x, b.y + 48.0, b.w - 40.0, 24.0), 14.0, 600, Al::L, soft());
        let q = r(b.right() - 20.0 - 104.0, b.y + 14.0, 104.0, 34.0);
        if mine {
            p.text("Utilisé", r(q.x, q.y, q.w, q.h), 14.0, 600, Al::Rt, accent());
        } else if ui.button(p, sub(id("use"), v.f as u64), q, None, "Utiliser", Btn::Plain) {
            self.cfg.format = v.f;
            self.cmds.push(Cmd::Save);
        }
        let mut y = b.y + 84.0;
        for (list, ic, c) in [(v.good, Ic::Check, accent()), (v.bad, Ic::Close, warn())] {
            for t in list {
                p.icon(ic, (x + 8.0, y + lh / 2.0), 15.0, c);
                p.text(t, r(x + 26.0, y, b.w - 60.0, lh - 1.0), 13.5, 400, Al::L, fg());
                y += lh;
            }
            y += 6.0;
        }
    }

    /// Message court dans la fenêtre. Remplace les notifications quand elles sont coupées.
    fn draw_note(&mut self, p: &mut P, ui: &mut Ui, w: f32, h: f32) {
        let Some((kind, title, body, t0)) = &self.note else { return };
        let ms = t0.elapsed().as_millis() as f32;
        let end = NOTE_MS as f32;
        if ms > end + 200.0 {
            self.note = None;
            return;
        }
        let a = if ui.still { 1.0 } else { (ms / 160.0).min(1.0 - (ms - end).max(0.0) / 200.0).clamp(0.0, 1.0) };
        ui.moving |= a < 1.0 || ms >= end;
        let (ic, c) = match kind {
            Kind::Ok | Kind::Busy => (Ic::Check, accent()),
            Kind::Link => (Ic::Link, accent()),
            Kind::Warn => (Ic::Warn, warn()),
            Kind::Error => (Ic::Warn, danger()),
        };
        let tw = p.width(title, 14.0, 600);
        let bw = if body.is_empty() { 0.0 } else { p.width(body, 13.0, 400) + 12.0 };
        let full = (tw + bw + 62.0).min(w - 40.0);
        // Au-dessus des boutons de la visionneuse.
        let up = if self.viewer.is_some() { 128.0 } else { 64.0 };
        let b = r((w - full) / 2.0, h - up + (1.0 - a) * 12.0, full, 42.0);
        p.with(a, |p| {
            p.shadow(b, 12.0, 14.0, 0.55);
            p.fill(b, 12.0, pop());
            p.stroke(b, 12.0, 1.0, veil(0.13));
            p.icon(ic, (b.x + 22.0, b.mid().1), 18.0, c);
            p.text(title, r(b.x + 42.0, b.y, tw + 4.0, b.h - 1.0), 14.0, 600, Al::L, fg());
            p.text(body, r(b.x + 54.0 + tw, b.y, (b.right() - b.x - 70.0 - tw).max(0.0), b.h - 1.0), 13.0, 400, Al::L, soft());
        });
    }

    // ---------------------------------------------------------------- à propos

    fn about(&mut self, ui: &mut Ui, p: &mut P, g: &Gfx, a: R, oy: f32) {
        let x = a.x + PAD;
        let y = 72.0 + oy;
        if let Some(l) = &g.logo {
            let b = r(x, y, 112.0, 112.0);
            p.image(l, b, b, 24.0, 1.0);
        }
        p.text("Zonshot", r(x + 138.0, y + 12.0, 400.0, 46.0), 34.0, 700, Al::L, fg());
        p.text(&format!("Version {}", env!("CARGO_PKG_VERSION")), r(x + 138.0, y + 58.0, 400.0, 24.0), 14.0, 400, Al::L, soft());
        p.text("Capture d'écran gratuite et légère, écrite en Rust.", r(x + 138.0, y + 80.0, 500.0, 24.0), 14.0, 400, Al::L, soft());

        // Chiffres réels de ce PC, relus toutes les 2 secondes tant que la page est ouverte.
        let mem = |pid: u32| sys::memory(pid).map(|(m, top)| format!("{} (pic {})", sys::pretty_size(m), sys::pretty_size(top.max(m))));
        let core = crate::link::core_pid().and_then(mem).unwrap_or_else(|| "inconnu".into());
        let me = mem(std::process::id()).unwrap_or_else(|| "inconnu".into());
        p.text(&format!("RAM : en veille {core}, fenêtre ouverte {me}"), r(x + 138.0, y + 104.0, a.w - 200.0, 22.0), 12.5, 400, Al::L, soft());
        if self.mem_page != self.page_t0 {
            self.mem_page = self.page_t0;
            self.cmds.push(Cmd::WatchMemory);
        }

        if self.cfg.notes_seen != env!("CARGO_PKG_VERSION") {
            self.cfg.notes_seen = env!("CARGO_PKG_VERSION").into();
            self.cmds.push(Cmd::Save);
        }

        // Dossier et mise à jour, toujours visibles. Le reste défile.
        let y = y + 134.0;
        if ui.button(p, id("dir"), r(x, y, 220.0, 40.0), Some(Ic::Folder), "Dossier des captures", Btn::Plain) {
            self.cmds.push(Cmd::Reveal(self.cfg.dir.clone()));
        }
        let found = self.update != 0;
        let label = if found { format!("Installer la version {}", crate::update::label(self.update)) } else { "Chercher une mise à jour".into() };
        let kind = if found { Btn::Main } else { Btn::Plain };
        if crate::update::enabled() && ui.button(p, id("maj"), r(x + 236.0, y, 250.0, 40.0), None, &label, kind) {
            self.cmds.push(Cmd::Update(found));
        }
        let hk = self.cfg.hotkey.label();
        let gk = self.cfg.gif_key.label();
        let rows = [
            (hk.as_str(), "Capturer une zone"),
            (gk.as_str(), "Filmer une zone en GIF, puis terminer"),
            ("Échap", "Annuler, fermer"),
            ("Ctrl + F", "Rechercher dans la galerie"),
            ("Flèches, Entrée", "Se déplacer, ouvrir"),
            ("Ctrl + C", "Copier l'image"),
            ("Ctrl + E", "Modifier l'image"),
            ("Ctrl + D", "Ajouter aux favoris"),
            ("Ctrl + L", "Créer ou copier le lien"),
            ("Ctrl + V", "Page Liens : mettre en ligne l'image copiée"),
            ("Suppr", "Mettre à la corbeille"),
            ("F5", "Actualiser"),
        ];
        let w = a.w - 2.0 * PAD;
        let view = r(a.x, y + 56.0, a.w, (a.h - y - 56.0).max(0.0));
        // Côte à côte si la place le permet, sinon les nouveautés d'abord.
        let two = w > 860.0;
        let nw = if two { (w - 460.0 - 20.0).max(1.0) } else { w };
        let kw = if two { 460.0 } else { nw };
        let kh = rows.len() as f32 * 31.0 + 58.0;
        let nh = self.scroll_h;
        let content = if two { nh.max(kh) } else { nh + 20.0 + kh } + 24.0;
        let free = self.dialog.is_none() && self.menu.is_none();
        ui.set_clip(Some(view));
        p.clip(view, |p| {
            let y0 = view.y + 4.0 - self.scroller(ui, p, 3, view, content, free);
            // Quoi de neuf, version par version.
            let nb = r(x, y0, nw, nh);
            p.fill(nb, 14.0, card());
            p.stroke(nb, 14.0, 1.0, hair());
            let mut ly = nb.y + 16.0;
            for (i, (ver, lines)) in crate::update::notes().iter().take(6).enumerate() {
                if i > 0 {
                    p.fill(r(nb.x + 18.0, ly + 2.0, nb.w - 36.0, 1.0), 0.0, hair());
                    ly += 16.0;
                }
                let t = if i == 0 { format!("Nouveautés de la version {ver}") } else { format!("Version {ver}") };
                p.text(&t, r(nb.x + 18.0, ly, nb.w - 36.0, 24.0), if i == 0 { 16.0 } else { 14.0 }, 700, Al::L, fg());
                ly += 32.0;
                for l in lines {
                    p.circle((nb.x + 23.0, ly + 9.0), 2.5, None, accent());
                    ly += p.para(l, nb.x + 36.0, ly, nb.w - 56.0, 13.0, soft()).max(18.0) + 8.0;
                }
            }
            let h = ly + 8.0 - nb.y;
            if (h - self.scroll_h).abs() > 0.5 {
                self.scroll_h = h;
                ui.moving = true;
            }

            let b = if two { r(x + nw + 20.0, y0, kw, kh) } else { r(x, nb.bottom() + 20.0, kw, kh) };
            p.fill(b, 14.0, card());
            p.stroke(b, 14.0, 1.0, hair());
            p.text("Raccourcis", r(b.x + 20.0, b.y + 14.0, 300.0, 26.0), 16.0, 700, Al::L, fg());
            for (i, (k, t)) in rows.iter().enumerate() {
                let ry = b.y + 48.0 + i as f32 * 31.0;
                p.text(k, r(b.x + 20.0, ry, 130.0, 31.0), 13.5, 600, Al::L, fg());
                p.text(t, r(b.x + 150.0, ry, b.w - 164.0, 31.0), 13.5, 400, Al::L, soft());
            }
        });
        ui.set_clip(None);
    }

    // ---------------------------------------------------------------- clavier

    /// Échap ferme ce qui est ouvert, sinon retire la sélection.
    /// Le lecteur vidéo : la vidéo est dessinée par la carte graphique dans sa fenêtre fille,
    /// et par dessus flotte une barre de contrôle translucide, en verre.
    fn player_view(&mut self, ui: &mut Ui, p: &mut P, w: f32, h: f32) {
        let Some(pl) = &self.player else { return };
        let st = pl.state();
        let k = self.dpi / 96.0;
        // Bande du bas réservée à la barre ; la vidéo occupe tout le reste.
        let band = 92.0;
        let va_h = (h - band).max(0.0);
        pl.place(windows::Win32::Foundation::RECT { left: 0, top: 0, right: self.size.0 as i32, bottom: (va_h * k).round() as i32 });

        let _ = ui.block(r(0.0, 0.0, w, h), id("player"));
        p.fill(r(0.0, 0.0, w, h), 0.0, rgb(0x05070d));
        // Texte en niveaux de gris : le ClearType ne sait pas se poser sur la vidéo.
        p.gray_text(true);
        if st.failed {
            p.text("Lecture impossible. Le fichier est peut-être abîmé, protégé ou illisible.", r(0.0, 0.0, w, va_h), 16.0, 600, Al::M, warn());
        }

        // Après un déplacement, on garde la position voulue jusqu'à ce que la vidéo la rejoigne,
        // pour que la barre ne saute pas à l'ancien endroit.
        if self.player_seek.is_none() {
            if let Some(hld) = self.player_seek_hold {
                self.player_seek_age = self.player_seek_age.saturating_add(1);
                if (st.pos - hld).abs() < 0.6 || self.player_seek_age > 12 {
                    self.player_seek_hold = None;
                }
            }
        }
        let cur = self.player_seek.or(self.player_seek_hold).unwrap_or(st.pos).max(0.0);
        let dur = st.dur.max(cur);
        let mut toggle = false;
        let mut seek = None;
        let mut close = false;
        let mut full = false;

        // La pastille en verre, flottante, avec une marge et une ombre douce.
        let mg = 16.0;
        let ph = 68.0;
        let pill = r(mg, h - ph - 14.0, w - mg * 2.0, ph);
        p.shadow(pill, 20.0, 15.0, 0.55);
        p.fill(pill, 20.0, rgba(0x0f172a, 0.60));
        // Un liseré et un reflet clair en haut donnent l'effet verre.
        p.stroke(pill, 20.0, 1.0, rgba(0xffffff, 0.10));
        p.fill(r(pill.x + 18.0, pill.y + 1.5, pill.w - 36.0, 1.0), 0.5, rgba(0xffffff, 0.16));
        let pad = 20.0;

        // Ligne 1 : barre d'avancement sur toute la largeur.
        let track = r(pill.x + pad, pill.y + 17.0, pill.w - pad * 2.0, 6.0);
        {
            let q = ui.zone(track.grow(10.0), id("pl-seek"), true);
            let frac = if dur > 0.0 { (cur / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
            p.fill(track, 3.0, rgba(0xffffff, 0.16));
            p.fill(r(track.x, track.y, track.w * frac, track.h), 3.0, rgb(0x1a6bff));
            let knob = (track.x + track.w * frac, track.y + 3.0);
            p.circle(knob, 7.5, None, white());
            p.circle(knob, 11.0, Some(2.0), rgba(0x1a6bff, 0.35));
            if q.down {
                self.player_seek = Some(((ui.mouse.0 - track.x) / track.w).clamp(0.0, 1.0) as f64 * dur);
                ui.moving = true;
            } else if let Some(s) = self.player_seek.take() {
                seek = Some(s);
                self.player_seek_hold = Some(s);
                self.player_seek_age = 0;
            }
        }

        // Ligne 2 : commandes.
        let row = pill.y + 34.0;
        let bs = 34.0;
        // Lecture / pause, à gauche.
        let pb = r(pill.x + pad - 6.0, row, bs, bs);
        if ui.icon_button(p, id("pl-play"), pb, if st.playing { Ic::Pause } else { Ic::Play }, fg(), false) {
            toggle = true;
        }
        // Temps écoulé en blanc, total en gris.
        let el = crate::clips::clock(cur.round() as u64);
        p.text(&el, r(pb.right() + 10.0, row, 52.0, bs), 13.0, 700, Al::L, white());
        p.text(&format!("/ {}", crate::clips::clock(dur.round() as u64)), r(pb.right() + 10.0 + 52.0, row, 70.0, bs), 13.0, 500, Al::L, soft());

        // À droite, de droite à gauche : fermer, plein écran, réglette du son, haut-parleur.
        let mut rx = pill.right() - pad;
        rx -= bs;
        let cb = r(rx, row, bs, bs);
        if ui.icon_button(p, id("pl-close"), cb, Ic::Close, fg(), false) {
            close = true;
        }
        rx -= bs + 4.0;
        if ui.icon_button(p,id("pl-info"),r(rx,row,bs,bs),Ic::Info,fg(),false) {self.cmds.push(Cmd::FileInfo(pl.path.clone()));}
        rx -= bs + 4.0;
        let fb = r(rx, row, bs, bs);
        if ui.icon_button(p, id("pl-full"), fb, if self.player_full { Ic::Collapse } else { Ic::Expand }, fg(), false) {
            full = true;
        }
        rx -= 16.0;
        let volw = 90.0;
        rx -= volw;
        let vol = r(rx, row + bs / 2.0 - 4.0, volw, 8.0);
        let shown = if self.player_mute { 0 } else { self.player_vol };
        if let Some(n) = ui.slider(p, id("pl-vol"), vol, shown, 0, 100) {
            self.player_vol = n;
            self.player_mute = n == 0;
            if let Some(pl) = &self.player {
                pl.mute(self.player_mute);
                pl.volume(n as f32 / 100.0);
            }
        }
        rx -= bs + 2.0;
        let sb = r(rx, row, bs, bs);
        if ui.icon_button(p, id("pl-mute"), sb, if self.player_mute || self.player_vol == 0 { Ic::Mute } else { Ic::Sound }, fg(), false) {
            self.player_mute = !self.player_mute;
            if let Some(pl) = &self.player {
                pl.mute(self.player_mute);
            }
        }

        if ui.key(0x1B, 0) {
            // En plein écran, Échap revient à la fenêtre ; sinon ferme le lecteur.
            if self.player_full {
                self.player_full = false;
                self.cmds.push(Cmd::PlayerFull(false));
            } else {
                close = true;
            }
        }
        if ui.key(0x20, 0) {
            toggle = true;
        }
        if toggle {
            if let Some(pl) = &self.player {
                pl.toggle();
            }
        }
        if let Some(s) = seek {
            if let Some(pl) = &self.player {
                pl.seek(s);
            }
        }
        if full {
            self.player_full = !self.player_full;
            self.cmds.push(Cmd::PlayerFull(self.player_full));
        }
        if close {
            if self.player_full {
                self.player_full = false;
                self.cmds.push(Cmd::PlayerFull(false));
            }
            self.player = None;
        }
        // La vidéo tourne toute seule ; on rafraîchit la barre de temps (plus vite pendant un déplacement).
        if self.player.is_some() && (st.playing || self.player_seek_hold.is_some()) && self.player_seek.is_none() {
            self.play_wait = Some(if self.player_seek_hold.is_some() { 120 } else { 200 });
        }
    }

    /// Écran de téléchargement du lecteur, affiché une seule fois au premier lancement.
    fn mpv_loading(&mut self, ui: &mut Ui, p: &mut P, w: f32, h: f32) {
        let _ = ui.block(r(0.0, 0.0, w, h), id("mpv-load"));
        let (done, total) = self.mpv_get.unwrap_or((0, 0));
        let cw = 360.0;
        let card = r((w - cw) / 2.0, h / 2.0 - 70.0, cw, 140.0);
        p.fill(card, 16.0, rgba(0x0b1020, 0.98));
        p.text("Préparation du lecteur vidéo", r(card.x, card.y + 24.0, card.w, 24.0), 16.0, 700, Al::M, fg());
        p.text("Un petit composant est téléchargé une seule fois.", r(card.x, card.y + 50.0, card.w, 20.0), 12.5, 500, Al::M, soft());
        let track = r(card.x + 28.0, card.y + 92.0, card.w - 56.0, 7.0);
        p.fill(track, 3.5, veil(0.18));
        let frac = if total > 0 { (done as f32 / total as f32).clamp(0.0, 1.0) } else { 0.12 };
        p.fill(r(track.x, track.y, track.w * frac, track.h), 3.5, accent());
        let txt = if total > 0 {
            format!("{} / {}", crate::sys::pretty_size(done), crate::sys::pretty_size(total))
        } else {
            crate::sys::pretty_size(done)
        };
        p.text(&txt, r(card.x, card.y + 104.0, card.w, 20.0), 11.5, 500, Al::M, soft());
        // Le téléchargement avance en tâche de fond : on garde l'écran vivant.
        self.play_wait = Some(200);
    }

    pub fn overlay_open(&self) -> bool {
        self.menu.is_some() || self.dialog.is_some() || self.viewer.is_some() || self.editor.is_some() || self.welcome.is_some() || self.player.is_some() || self.mpv_get.is_some() || self.montage.is_some() || self.multi.is_some()
    }

    /// Un texte est en cours de saisie, dans un champ ou dans l'éditeur.
    pub fn typing(&self) -> bool {
        self.ui.typing() || self.dialog.is_none() && self.editor.as_ref().is_some_and(|e| e.typing())
    }

    /// Partie défilante de la page, sous la barre d'outils de la galerie.
    pub(crate) fn page_area(&self) -> R {
        let (w, h) = self.dips();
        let top = if self.page == Page::Gallery { 156.0 } else { 0.0 };
        r(SIDE_W, top, w - SIDE_W, h - top)
    }
}
