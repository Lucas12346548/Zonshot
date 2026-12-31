//! Réglages, conservés dans %APPDATA%\Zonshot\config.ini.
use crate::format::Format;
use crate::look;
use crate::sys::{self, Hotkey};
use std::path::PathBuf;

#[derive(Clone)]
pub struct Config {
    pub hotkey: Hotkey,
    pub dim: u32, // assombrissement, en %
    pub loupe: bool,
    pub guides: bool,
    pub dir: PathBuf,
    pub autosave: bool,
    pub autocopy: bool,
    pub autostart: bool,
    pub start_min: bool,
    pub close_tray: bool,
    pub fallback: bool,
    /// Hébergeur choisi : sa place dans `HOSTS`.
    pub host: usize,
    pub link_ok: bool, // l'avertissement « lien public » a été accepté
    pub list_view: bool,
    pub sort: Sort,
    pub format: Format,
    pub quality: u32, // JPG, en %
    pub notify: Notify,
    pub gif_key: Hotkey,
    /// Lecture de texte à l'écran (OCR).
    pub read_key: Hotkey,
    pub history_key: Hotkey,
    pub monitor: bool,
    pub private_filter: bool,
    pub retention: u32,
    /// Visualiseur de frappe pendant l'enregistrement : 0 = éteint, sinon numéro de disposition + 1.
    pub keyviz: u8,
    /// Coin de l'affichage : 0 haut-gauche, 1 haut-droite, 2 bas-gauche, 3 bas-droite.
    pub keyviz_corner: u8,
    /// Montrer aussi la souris.
    pub keyviz_mouse: bool,
    /// Son quand un clip ou une vidéo est enregistré.
    /// 0 : aucun, sinon place dans `son::NAMES` plus un.
    pub film_sound: u8,
    /// Carte en haut à gauche. Elle ne dépend pas des autres notifications.
    pub film_card: bool,
    /// Écran de la carte : vide pour celui où l'on joue, sinon son identifiant.
    pub film_screen: String,
    pub gif_fps: u32,
    /// Plus grand côté du GIF, 0 pour la taille réelle.
    pub gif_max: u32,
    /// Apparence : places dans `THEMES`, `ACCENTS` (0 : celui du thème) et `ROUND`.
    pub theme: usize,
    pub accent: usize,
    pub custom: u32,
    pub corners: usize,
    pub anims: bool,
    /// La page de bienvenue a été vue.
    pub welcomed: bool,
    pub tube_dir: Option<PathBuf>,
    /// Dernière version dont les notes ont été ouvertes.
    pub notes_seen: String,
    /// Envoyer chaque nouvelle capture vers Google Drive.
    pub cloud_auto: bool,
    /// Envoyer chaque nouvelle capture vers OneDrive.
    pub cloud_auto_od: bool,
    /// Envoyer chaque nouvelle capture vers Dropbox.
    pub cloud_auto_db: bool,
    /// Après un envoi auto : vrai = copier le lien cloud, faux = garder l'image dans le presse-papiers.
    pub cloud_link_clip: bool,
    pub video: Video,
}

/// Vidéo : tout ce qui se règle, sans jamais ouvrir OBS.
#[derive(Clone, PartialEq, Debug)]
pub struct Video {
    pub on: bool,
    /// Place dans `PRESETS`.
    pub preset: usize,
    /// Hauteur de l'image, 0 pour celle de l'écran.
    pub height: u32,
    pub fps: u32,
    pub quality: usize,
    /// Écran à filmer, vide pour l'écran principal.
    pub screen: String,
    pub cursor: bool,
    pub desk: bool,
    pub desk_vol: u32,
    pub mic: bool,
    /// Micro choisi, vide pour celui de Windows.
    pub mic_id: String,
    pub mic_vol: u32,
    pub denoise: bool,
    /// Son du PC et micro aussi sur leurs propres pistes.
    pub tracks: bool,
    pub replay: bool,
    pub secs: u32,
    /// Le replay ne tourne que devant un programme en plein écran.
    pub games: bool,
    pub dir: PathBuf,
    /// Dossier montré par l'onglet Vidéos, choisi par l'utilisateur.
    pub gallery: PathBuf,
    pub rec_key: Hotkey,
    pub clip_key: Hotkey,
}

/// Nom, hauteur, images par seconde, qualité. La quatrième place est celle des réglages personnels,
/// depuis toujours : les suivantes se sont ajoutées après elle.
pub const PRESETS: [(&str, u32, u32, usize); 6] =
    [("Léger", 720, 30, 0), ("Standard", 720, 60, 1), ("Qualité", 1080, 60, 1), ("Personnalisé", 0, 0, 0), ("1440p", 1440, 60, 1), ("4K", 2160, 60, 1)];
pub const CUSTOM_PRESET: usize = 3;
/// Ordre à l'écran.
pub const PRESET_ORDER: [usize; 6] = [0, 1, 2, 4, 5, CUSTOM_PRESET];
pub const HEIGHTS: [u32; 6] = [480, 720, 1080, 1440, 2160, 0];
pub const FPS: [u32; 3] = [30, 60, 120];
pub const SECS: [u32; 5] = [15, 30, 60, 120, 300];

impl Default for Video {
    fn default() -> Self {
        Video {
            on: false,
            preset: 0,
            height: 720,
            fps: 60,
            quality: 1,
            screen: String::new(),
            cursor: true,
            desk: true,
            desk_vol: 100,
            mic: false,
            mic_id: String::new(),
            mic_vol: 100,
            denoise: true,
            tracks: false,
            replay: false,
            secs: 30,
            // Par défaut le replay tourne tout le temps (pas seulement en jeu plein écran),
            // pour pouvoir garder un clip à tout moment, même sur le bureau.
            games: false,
            dir: sys::default_clips_dir(),
            gallery: sys::default_videos_dir(),
            rec_key: Hotkey { mods: 2, vk: 0x78 },
            clip_key: Hotkey { mods: 2, vk: 0x79 },
        }
    }
}

impl Video {
    /// Hauteur, images par seconde et qualité retenues.
    pub fn plan(&self) -> (u32, u32, usize) {
        match PRESETS.get(self.preset) {
            Some(p) if self.preset != CUSTOM_PRESET => (p.1, p.2, p.3),
            _ => (self.height, self.fps, self.quality),
        }
    }

    /// Taille de la vidéo pour cet écran. La 1440p et la 4K agrandissent un écran plus petit : c'est leur but.
    pub fn size(&self, screen: (u32, u32)) -> (u32, u32) {
        let (w, h) = (screen.0.max(32), screen.1.max(32));
        let to = match self.plan().0 {
            0 => h,
            n if n <= 1080 => n.min(h),
            n => n,
        };
        // Les cartes graphiques refusent le H.264 au delà de 4096 points de large.
        let to = to.min((4096 * h as u64 / w as u64) as u32).max(32);
        // OBS demande une largeur multiple de 4 et une hauteur paire.
        (((w as u64 * to as u64 + h as u64 / 2) / h as u64) as u32 & !3, to & !1)
    }

    /// Débit au plus haut, en kilobits par seconde. Une image calme en utilise bien moins.
    pub fn kbps(&self, screen: (u32, u32)) -> u32 {
        let ((w, h), (_, fps, q)) = (self.size(screen), self.plan());
        // Une image de plus par seconde coûte moins cher que la précédente.
        let speed = 30.0 + (fps as f32 - 30.0).max(0.0) * 0.6;
        // Débit allégé d'environ un tiers : des fichiers bien plus légers, à qualité proche.
        let bits = w as f32 * h as f32 * speed * [0.057, 0.070, 0.113, 0.16][q.min(3)];
        ((bits / 1000.0) as u32).clamp(600, 120_000)
    }

    /// Ce qui demande un nouveau départ du moteur. Le reste change sans le couper.
    pub fn engine(&self) -> Video {
        let (height, fps, quality) = self.plan();
        let d = Video::default();
        Video {
            on: true, preset: CUSTOM_PRESET, height, fps, quality, desk_vol: 0, mic_vol: 0, replay: false, games: false,
            rec_key: d.rec_key, clip_key: d.clip_key, ..self.clone()
        }
    }

    pub fn sounds(&self) -> usize {
        if self.tracks && self.desk && self.mic { 3 } else { 1 }
    }

    /// RAM que le replay peut prendre au plus, en Mo.
    pub fn replay_mb(&self, screen: (u32, u32)) -> u32 {
        ((self.kbps(screen) as f32 * 1.1 + 160.0 * self.sounds() as f32) * self.secs as f32 / 8000.0).ceil() as u32
    }

    fn read(&mut self, k: &str, v: &str) {
        let b = v == "1";
        let key = |old: Hotkey| match v.split_once(',').map(|(m, k)| (m.parse(), k.parse())) {
            Some((Ok(mods), Ok(vk))) if (Hotkey { mods, vk }).usable() => Hotkey { mods, vk },
            _ => old,
        };
        match k {
            "on" => self.on = b,
            "preset" => self.preset = v.parse().ok().filter(|i| *i < PRESETS.len()).unwrap_or(self.preset),
            "height" => self.height = v.parse().ok().filter(|n| HEIGHTS.contains(n)).unwrap_or(self.height),
            "fps" => self.fps = v.parse().ok().filter(|n| FPS.contains(n)).unwrap_or(self.fps),
            "quality" => self.quality = v.parse().ok().filter(|n| *n < 4).unwrap_or(self.quality),
            "screen" => self.screen = v.into(),
            "cursor" => self.cursor = b,
            "desk" => self.desk = b,
            "desk_vol" => self.desk_vol = v.parse().unwrap_or(100).min(100),
            "mic" => self.mic = b,
            "mic_id" => self.mic_id = v.into(),
            "mic_vol" => self.mic_vol = v.parse().unwrap_or(100).min(200),
            "denoise" => self.denoise = b,
            "tracks" => self.tracks = b,
            "replay" => self.replay = b,
            "secs" => self.secs = v.parse().ok().filter(|n| SECS.contains(n)).unwrap_or(self.secs),
            "games" => self.games = b,
            "dir" if !v.is_empty() => self.dir = PathBuf::from(v),
            "gallery" if !v.is_empty() => self.gallery = PathBuf::from(v),
            "rec_key" => self.rec_key = key(self.rec_key),
            "clip_key" => self.clip_key = key(self.clip_key),
            _ => {}
        }
    }

    fn write(&self) -> String {
        let b = |x: bool| x as u8;
        let list: [(&str, String); 21] = [
            ("on", b(self.on).to_string()),
            ("preset", self.preset.to_string()),
            ("height", self.height.to_string()),
            ("fps", self.fps.to_string()),
            ("quality", self.quality.to_string()),
            ("screen", self.screen.clone()),
            ("cursor", b(self.cursor).to_string()),
            ("desk", b(self.desk).to_string()),
            ("desk_vol", self.desk_vol.to_string()),
            ("mic", b(self.mic).to_string()),
            ("mic_id", self.mic_id.clone()),
            ("mic_vol", self.mic_vol.to_string()),
            ("denoise", b(self.denoise).to_string()),
            ("tracks", b(self.tracks).to_string()),
            ("replay", b(self.replay).to_string()),
            ("secs", self.secs.to_string()),
            ("games", b(self.games).to_string()),
            ("dir", self.dir.display().to_string()),
            ("gallery", self.gallery.display().to_string()),
            ("rec_key", format!("{},{}", self.rec_key.mods, self.rec_key.vk)),
            ("clip_key", format!("{},{}", self.clip_key.mods, self.clip_key.vk)),
        ];
        list.iter().map(|(k, v)| format!("video_{k}={v}\n")).collect()
    }
}

pub const GIF_FPS: [u32; 3] = [10, 15, 20];
pub const GIF_MAX: [u32; 3] = [480, 800, 0];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Notify {
    All,
    Errors,
    Off,
}

impl Notify {
    pub const ALL: [(Notify, &'static str); 3] = [(Notify::All, "Toutes"), (Notify::Errors, "Erreurs"), (Notify::Off, "Aucune")];
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sort {
    New,
    Old,
    Az,
    Za,
    Big,
}

impl Sort {
    pub const ALL: [(Sort, &'static str); 5] = [
        (Sort::New, "Plus récentes"),
        (Sort::Old, "Plus anciennes"),
        (Sort::Az, "Nom A à Z"),
        (Sort::Za, "Nom Z à A"),
        (Sort::Big, "Dimensions"),
    ];
    pub fn label(self) -> &'static str {
        Self::ALL[self as usize].1
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            hotkey: Hotkey::F8,
            dim: 45,
            loupe: true,
            guides: false,
            dir: sys::default_shots_dir(),
            autosave: true,
            autocopy: true,
            autostart: true,
            start_min: true,
            close_tray: true,
            fallback: true,
            host: 0,
            link_ok: false,
            list_view: false,
            sort: Sort::New,
            format: Format::Png,
            quality: 92,
            notify: Notify::All,
            gif_key: Hotkey { mods: 2, vk: 0x77 },
            read_key: Hotkey { mods: 0, vk: 0x78 },
            history_key: Hotkey { mods: 3, vk: 0x56 },
            monitor: false,
            private_filter: true,
            retention: 0,
            keyviz: 0,
            keyviz_corner: 3,
            keyviz_mouse: true,
            film_sound: 1,
            film_card: true,
            film_screen: String::new(),
            gif_fps: 15,
            gif_max: 800,
            theme: 0,
            accent: 0,
            custom: 0xFF3B4E,
            corners: 1,
            anims: true,
            welcomed: false,
            tube_dir: None,
            notes_seen: String::new(),
            cloud_auto: false,
            cloud_auto_od: false,
            cloud_auto_db: false,
            cloud_link_clip: true,
            video: Video::default(),
        }
    }
}

impl Config {
    fn file() -> PathBuf {
        sys::data_dir().join("config.ini")
    }

    pub fn load() -> Config {
        sys::read_kept(&Self::file(), |t| t.starts_with(sys::HEAD) || t.contains("hotkey=") && t.contains("dir="))
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn parse(text: &str) -> Config {
        // Des réglages sans cette ligne viennent d'une version sans page de bienvenue : Zonshot est déjà connu.
        let mut c = Config { welcomed: true, ..Config::default() };
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            let b = v == "1";
            if let Some(k) = k.strip_prefix("video_") {
                c.video.read(k, v);
                continue;
            }
            match k {
                "hotkey" => {
                    if let Some((m, vk)) = v.split_once(',') {
                        if let (Ok(mods), Ok(vk)) = (m.parse(), vk.parse()) {
                            let h = Hotkey { mods, vk };
                            if h.usable() {
                                c.hotkey = h;
                            }
                        }
                    }
                }
                "gif_key" => {
                    if let Some((Ok(mods), Ok(vk))) = v.split_once(',').map(|(m, k)| (m.parse(), k.parse())) {
                        let h = Hotkey { mods, vk };
                        if h.usable() {
                            c.gif_key = h;
                        }
                    }
                }
                "monitor" => c.monitor = b,
                "private_filter" => c.private_filter = b,
                "retention" => c.retention = v.parse().ok().filter(|n| matches!(n, 1 | 7 | 30)).unwrap_or(0),
                "history_key" => {
                    if let Some((Ok(mods), Ok(vk))) = v.split_once(',').map(|(m,k)| (m.parse(),k.parse())) {
                        let h = Hotkey { mods, vk };
                        if h.usable() && !(mods == 8 && vk == 0x56) {
                            c.history_key = h;
                        }
                    }
                }
                "read_key" => {
                    if let Some((Ok(mods), Ok(vk))) = v.split_once(',').map(|(m, k)| (m.parse(), k.parse())) {
                        let h = Hotkey { mods, vk };
                        if h.usable() {
                            c.read_key = h;
                        }
                    }
                }
                "keyviz" => c.keyviz = v.parse().ok().filter(|n| *n <= 10).unwrap_or(0),
                "keyviz_corner" => c.keyviz_corner = v.parse().ok().filter(|n| *n <= 3).unwrap_or(3),
                "keyviz_mouse" => c.keyviz_mouse = v != "0",
                "film_sound" => c.film_sound = v.parse().ok().filter(|n| *n <= crate::son::NAMES.len() as u8).unwrap_or(1),
                "film_card" => c.film_card = v != "0",
                "film_screen" => c.film_screen = v.into(),
                "gif_fps" => c.gif_fps = v.parse().ok().filter(|n| GIF_FPS.contains(n)).unwrap_or(15),
                "gif_max" => c.gif_max = v.parse().ok().filter(|n| GIF_MAX.contains(n)).unwrap_or(800),
                "theme" => c.theme = v.parse().ok().filter(|i| *i < look::THEMES.len()).unwrap_or(0),
                "accent" => c.accent = v.parse().ok().filter(|i| *i <= look::CUSTOM).unwrap_or(0),
                "custom" => c.custom = u32::from_str_radix(v, 16).ok().filter(|n| *n <= 0xFFFFFF).unwrap_or(c.custom),
                "corners" => c.corners = v.parse().ok().filter(|i| *i < look::ROUND.len()).unwrap_or(1),
                "anims" => c.anims = b,
                "welcomed" => c.welcomed = b,
                "tube_dir" if !v.is_empty() => c.tube_dir = Some(v.into()),
                "notes_seen" => c.notes_seen = v.into(),
                "cloud_auto" => c.cloud_auto = b,
                "cloud_auto_od" => c.cloud_auto_od = b,
                "cloud_auto_db" => c.cloud_auto_db = b,
                "cloud_link_clip" => c.cloud_link_clip = b,
                "dim" => c.dim = v.parse().unwrap_or(c.dim).clamp(10, 80),
                "loupe" => c.loupe = b,
                "guides" => c.guides = b,
                "dir" if !v.is_empty() => c.dir = PathBuf::from(v),
                "autosave" => c.autosave = b,
                "autocopy" => c.autocopy = b,
                "autostart" => c.autostart = b,
                "start_min" => c.start_min = b,
                "close_tray" => c.close_tray = b,
                "fallback" => c.fallback = b,
                "host" => c.host = v.parse().ok().filter(|i| *i < crate::host::HOSTS.len()).unwrap_or(0),
                "link_ok" => c.link_ok = b,
                "list_view" => c.list_view = b,
                "sort" => c.sort = v.parse().ok().and_then(|i: usize| Sort::ALL.get(i)).map_or(Sort::New, |s| s.0),
                "format" => c.format = Format::of_ext(v).unwrap_or(Format::Png),
                "quality" => c.quality = v.parse().unwrap_or(c.quality).clamp(50, 100),
                "notify" => c.notify = v.parse().ok().and_then(|i: usize| Notify::ALL.get(i)).map_or(Notify::All, |n| n.0),
                _ => {}
            }
        }
        c
    }

    pub fn serialize(&self) -> String {
        let b = |x: bool| x as u8;
        format!(
            "hotkey={},{}\ndim={}\nloupe={}\nguides={}\ndir={}\nautosave={}\nautocopy={}\nautostart={}\nstart_min={}\nclose_tray={}\nfallback={}\nlink_ok={}\nlist_view={}\nsort={}\nformat={}\nquality={}\nnotify={}\nhost={}\ngif_key={},{}\nread_key={},{}\nkeyviz={}\nkeyviz_corner={}\nkeyviz_mouse={}\nfilm_sound={}\nfilm_card={}\nfilm_screen={}\ngif_fps={}\ngif_max={}\ntheme={}\naccent={}\ncustom={:06X}\ncorners={}\nanims={}\nwelcomed={}\nnotes_seen={}\ncloud_auto={}\ncloud_auto_od={}\ncloud_auto_db={}\ncloud_link_clip={}\n",
            self.hotkey.mods, self.hotkey.vk, self.dim, b(self.loupe), b(self.guides), self.dir.display(),
            b(self.autosave), b(self.autocopy), b(self.autostart), b(self.start_min), b(self.close_tray),
            b(self.fallback), b(self.link_ok), b(self.list_view), self.sort as u8,
            self.format.ext(), self.quality, self.notify as u8, self.host,
            self.gif_key.mods, self.gif_key.vk, self.read_key.mods, self.read_key.vk, self.keyviz, self.keyviz_corner, self.keyviz_mouse as u8, self.film_sound, b(self.film_card), self.film_screen, self.gif_fps, self.gif_max,
            self.theme, self.accent, self.custom, self.corners, b(self.anims), b(self.welcomed), self.notes_seen, b(self.cloud_auto), b(self.cloud_auto_od), b(self.cloud_auto_db), b(self.cloud_link_clip)
        ) + &self.video.write() + &self.tube_dir.as_ref().map(|p|format!("tube_dir={}\n",p.display())).unwrap_or_default() + &format!("history_key={},{}\nmonitor={}\nprivate_filter={}\nretention={}\n",
            self.history_key.mods, self.history_key.vk, b(self.monitor), b(self.private_filter), self.retention)
    }

    /// Raccourcis demandés à Windows : capture, GIF, vidéo, clip. Les deux derniers n'existent qu'avec la vidéo.
    pub fn keys(&self) -> [Option<Hotkey>; 6] {
        let v = |k: Hotkey| self.video.on.then_some(k);
        [Some(self.hotkey), Some(self.gif_key), v(self.video.rec_key), v(self.video.clip_key), Some(self.read_key), Some(self.history_key)]
    }

    pub fn key_mut(&mut self, i: usize) -> &mut Hotkey {
        match i {
            0 => &mut self.hotkey,
            1 => &mut self.gif_key,
            2 => &mut self.video.rec_key,
            3 => &mut self.video.clip_key,
            4 => &mut self.read_key,
            _ => &mut self.history_key,
        }
    }

    /// Sans notification, rien ne proposerait d'enregistrer : une capture ni enregistrée ni copiée serait perdue.
    pub fn saves(&self) -> bool {
        self.autosave || self.notify != Notify::All && !self.autocopy
    }

    pub fn save(&self) -> bool {
        sys::write_kept(&Self::file(), &self.serialize()).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip() {
        let mut c = Config::default();
        c.hotkey = Hotkey { mods: 6, vk: 0x53 };
        c.dim = 60;
        c.dir = PathBuf::from("D:\\Mes = captures\\été");
        c.autosave = false;
        c.sort = Sort::Big;
        c.format = Format::Webp;
        c.quality = 70;
        c.notify = Notify::Off;
        c.host = 2;
        c.gif_key = Hotkey { mods: 6, vk: 0x47 };
        c.gif_fps = 20;
        c.gif_max = 0;
        c.theme = 11;
        c.accent = look::CUSTOM;
        c.custom = 0x00FF7A;
        c.corners = 2;
        c.anims = false;
        c.welcomed = true;
        c.cloud_auto = true;
        c.cloud_auto_od = true;
        c.cloud_auto_db = true;
        c.cloud_link_clip = false;
        let d = Config::parse(&c.serialize());
        assert_eq!((d.cloud_auto, d.cloud_auto_od, d.cloud_auto_db, d.cloud_link_clip), (true, true, true, false));
        assert_eq!(d.serialize(), c.serialize());
        assert_eq!((d.format, d.quality, d.notify, d.host), (Format::Webp, 70, Notify::Off, 2));
        assert_eq!(Config::parse("host=9\n").host, 0);
        assert_eq!((d.theme, d.accent, d.custom, d.corners, d.anims), (11, look::CUSTOM, 0x00FF7A, 2, false));
        let bad = Config::parse("theme=99\naccent=99\ncustom=zz\ncorners=7\n");
        assert_eq!((bad.theme, bad.accent, bad.custom, bad.corners), (0, 0, 0xFF3B4E, 1));
        // La page de bienvenue est pour une première installation, pas pour une mise à jour.
        assert!(!Config::default().welcomed && Config::parse("hotkey=0,119\n").welcomed);
        assert!(!Config::parse(&Config::default().serialize()).welcomed);
        // Réglages d'une ancienne version : rien ne change pour l'utilisateur.
        let old = Config::parse("hotkey=0,119\nautosave=1\n");
        assert_eq!((old.format, old.quality, old.notify), (Format::Png, 92, Notify::All));
    }
    #[test]
    fn video() {
        let mut c = Config::default();
        c.video = Video {
            on: true, preset: CUSTOM_PRESET, height: 1440, fps: 120, quality: 2, screen: "\\\\?\\DISPLAY#A=B".into(), cursor: false, desk: false, desk_vol: 40, mic: true,
            mic_id: "{0.0.1}.{x}".into(), mic_vol: 180, denoise: false, tracks: true, replay: true, secs: 300, games: false, dir: PathBuf::from("E:\\Clips = jeux"),
            gallery: PathBuf::from("D:\\Mes vidéos = top"),
            rec_key: Hotkey { mods: 6, vk: 0x52 }, clip_key: Hotkey { mods: 1, vk: 0x79 },
        };
        assert_eq!(Config::parse(&c.serialize()).video, c.video);
        let d = Config::parse("video_preset=9\nvideo_secs=7\nvideo_fps=61\nvideo_mic_vol=999\nvideo_rec_key=0,65\n").video;
        assert_eq!((d.preset, d.secs, d.fps, d.mic_vol, d.rec_key), (0, 30, 60, 200, Video::default().rec_key));
        let of = |preset| Video { preset, ..Video::default() };
        assert_eq!(of(0).size((1920, 1080)), (1280, 720));
        assert_eq!(of(2).size((1366, 768)), (1364, 768));
        assert_eq!(of(2).size((2560, 1440)), (1920, 1080));
        assert_eq!(of(1).size((3440, 1440)), (1720, 720));
        // 1440p et 4K, même sur un écran plus petit. Jamais plus large que ce que les cartes acceptent.
        assert_eq!((of(4).size((1920, 1080)), of(5).size((1920, 1080))), ((2560, 1440), (3840, 2160)));
        assert_eq!(of(5).size((3440, 1440)).0, 4092);
        assert_eq!(of(CUSTOM_PRESET).plan(), (720, 60, 1));
        let rate = |p| of(p).kbps((1920, 1080));
        assert!(rate(2) < rate(4) && rate(4) < rate(5) && rate(5) < 60_000);
        assert!(rate(0) < rate(1) && rate(1) < rate(2), "{} {} {}", rate(0), rate(1), rate(2));
        assert!((1300..2000).contains(&rate(0)) && (6000..8000).contains(&rate(2)), "{} {}", rate(0), rate(2));
        assert!(of(0).replay_mb((1920, 1080)) < 12);
    }
    #[test]
    fn garbage_is_ignored() {
        let c = Config::parse("dim=999\nhotkey=0,65\nxx\n=\ndir=\n");
        assert_eq!(c.dim, 80);
        assert_eq!(c.hotkey, Hotkey::F8);
    }
}
