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
            gif_fps: 15,
            gif_max: 800,
            theme: 0,
            accent: 0,
            custom: 0xFF3B4E,
            corners: 1,
            anims: true,
            welcomed: false,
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
                "gif_fps" => c.gif_fps = v.parse().ok().filter(|n| GIF_FPS.contains(n)).unwrap_or(15),
                "gif_max" => c.gif_max = v.parse().ok().filter(|n| GIF_MAX.contains(n)).unwrap_or(800),
                "theme" => c.theme = v.parse().ok().filter(|i| *i < look::THEMES.len()).unwrap_or(0),
                "accent" => c.accent = v.parse().ok().filter(|i| *i <= look::CUSTOM).unwrap_or(0),
                "custom" => c.custom = u32::from_str_radix(v, 16).ok().filter(|n| *n <= 0xFFFFFF).unwrap_or(c.custom),
                "corners" => c.corners = v.parse().ok().filter(|i| *i < look::ROUND.len()).unwrap_or(1),
                "anims" => c.anims = b,
                "welcomed" => c.welcomed = b,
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
            "hotkey={},{}\ndim={}\nloupe={}\nguides={}\ndir={}\nautosave={}\nautocopy={}\nautostart={}\nstart_min={}\nclose_tray={}\nfallback={}\nlink_ok={}\nlist_view={}\nsort={}\nformat={}\nquality={}\nnotify={}\nhost={}\ngif_key={},{}\ngif_fps={}\ngif_max={}\ntheme={}\naccent={}\ncustom={:06X}\ncorners={}\nanims={}\nwelcomed={}\n",
            self.hotkey.mods, self.hotkey.vk, self.dim, b(self.loupe), b(self.guides), self.dir.display(),
            b(self.autosave), b(self.autocopy), b(self.autostart), b(self.start_min), b(self.close_tray),
            b(self.fallback), b(self.link_ok), b(self.list_view), self.sort as u8,
            self.format.ext(), self.quality, self.notify as u8, self.host,
            self.gif_key.mods, self.gif_key.vk, self.gif_fps, self.gif_max,
            self.theme, self.accent, self.custom, self.corners, b(self.anims), b(self.welcomed)
        )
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
        let d = Config::parse(&c.serialize());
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
    fn garbage_is_ignored() {
        let c = Config::parse("dim=999\nhotkey=0,65\nxx\n=\ndir=\n");
        assert_eq!(c.dim, 80);
        assert_eq!(c.hotkey, Hotkey::F8);
    }
}
