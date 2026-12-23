//! Fichiers de captures et liens associés.
use crate::format::{self, Format};
use crate::sys;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Shot {
    pub path: PathBuf,
    pub name: String,
    pub created: i64,
    pub order: u128,
    pub mtime: u128,
    pub size: u64,
    pub w: u32,
    pub h: u32,
}

pub fn read_shot(path: &Path) -> Option<Shot> {
    read_known(path, None)
}

/// Les fichiers inchangés depuis la dernière lecture ne sont pas rouverts.
fn read_known(path: &Path, old: Option<&Shot>) -> Option<Shot> {
    let md = std::fs::metadata(path).ok()?;
    if !md.is_file() {
        return None;
    }
    let nanos = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let mtime = md.modified().map(nanos).unwrap_or(0);
    let (w, h) = match old {
        Some(o) if o.mtime == mtime && o.size == md.len() => (o.w, o.h),
        _ => format::dims(path)?,
    };
    let t = md.created().or_else(|_| md.modified()).ok()?;
    let d = t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    Some(Shot {
        name: path.file_name()?.to_string_lossy().into_owned(),
        path: path.to_path_buf(),
        created: d.as_secs() as i64,
        order: d.as_nanos(),
        mtime,
        size: md.len(),
        w,
        h,
    })
}

/// Lit le dossier : la galerie reflète toujours ce qui est réellement sur le disque.
pub fn scan(dir: &Path, known: &HashMap<PathBuf, Shot>) -> Vec<Shot> {
    let mut v: Vec<Shot> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| Format::of(p).is_some())
        .filter_map(|p| read_known(&p, known.get(&p)))
        .collect();
    v.sort_by(|a, b| b.order.cmp(&a.order).then_with(|| b.name.cmp(&a.name)));
    v
}

/// Enregistre sans jamais écraser : `create_new` échoue si le nom existe déjà, on passe alors au suivant.
pub fn save_unique(dir: &Path, stem: &str, ext: &str, data: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    for i in 1..10_000 {
        let name = if i == 1 { format!("{stem}.{ext}") } else { format!("{stem}_{i}.{ext}") };
        let path = dir.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(data).and_then(|_| f.flush()) {
                    drop(f);
                    let _ = std::fs::remove_file(&path);
                    return Err(e);
                }
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("trop de fichiers du même nom"))
}

/// Déplace sans écraser, en gardant le nom du fichier si possible.
pub fn move_unique(from: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    move_as(from, dir, from.file_name().unwrap_or_default())
}

pub fn move_as(from: &Path, dir: &Path, name: &std::ffi::OsStr) -> std::io::Result<PathBuf> {
    let n = Path::new(name);
    let stem = n.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let ext = n.extension().map_or("png".into(), |e| e.to_string_lossy().into_owned());
    for i in 1..10_000 {
        let to = if i == 1 { dir.join(name) } else { dir.join(format!("{stem}_{i}.{ext}")) };
        match sys::move_new(from, &to) {
            Ok(()) => return Ok(to),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("trop de fichiers du même nom"))
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Link {
    pub url: String,
    pub host: String,
    pub expires: i64, // 0 = permanent
    pub size: u64,
    pub dead: bool,
    /// Date de l'envoi, 0 pour les liens des versions 1.0 à 1.4.
    pub created: i64,
    /// Date du fichier au moment de l'envoi, 0 si inconnue.
    pub mtime: i64,
    /// Fichier de la miniature, dans le dossier des miniatures.
    pub thumb: String,
    pub name: String,
}

impl Link {
    pub fn over(&self) -> bool {
        self.expires != 0 && self.expires <= sys::now_unix()
    }

    pub fn works(&self) -> bool {
        !self.dead && !self.over()
    }

    pub fn thumb_path(&self) -> Option<PathBuf> {
        // Un nom simple, jamais un chemin.
        let ok = !self.thumb.is_empty() && self.thumb.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c));
        ok.then(|| thumbs_dir().join(&self.thumb))
    }

    fn wipe(&self) {
        if let Some(p) = self.thumb_path() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Date de modification, en secondes.
pub fn mtime(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

pub fn thumbs_dir() -> PathBuf {
    sys::data_dir().join("miniatures")
}

#[derive(Default)]
pub struct Links {
    map: HashMap<String, Link>,
}

pub fn key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

impl Links {
    fn file() -> PathBuf {
        sys::data_dir().join("liens.tsv")
    }

    pub fn load() -> Links {
        let mut l = sys::read_kept(&Self::file(), |t| t.starts_with(sys::HEAD) || !Self::parse(t).map.is_empty())
            .map(|t| Self::parse(&t))
            .unwrap_or_default();
        // Anciens liens : la date du fichier est la meilleure information disponible.
        for (k, v) in l.map.iter_mut().filter(|(_, v)| v.created == 0) {
            let d = std::fs::metadata(k).and_then(|m| m.created().or_else(|_| m.modified()));
            v.created = d.ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(1, |d| d.as_secs() as i64);
        }
        l
    }

    pub fn parse(text: &str) -> Links {
        let mut map = HashMap::new();
        for l in text.lines() {
            let f: Vec<&str> = l.split('\t').collect();
            if (f.len() == 6 || f.len() == 10) && f[1].starts_with("https://") && !f[0].is_empty() {
                let more = |i: usize| f.get(i).copied().unwrap_or("");
                let base = f[0].rsplit('\\').next().unwrap_or("");
                map.insert(
                    f[0].to_string(),
                    Link {
                        url: f[1].into(),
                        host: f[2].into(),
                        expires: f[3].parse().unwrap_or(0),
                        size: f[4].parse().unwrap_or(0),
                        dead: f[5] == "1",
                        created: more(6).parse().unwrap_or(0),
                        mtime: more(7).parse().unwrap_or(0),
                        thumb: more(8).into(),
                        name: if more(9).is_empty() { base.into() } else { more(9).into() },
                    },
                );
            }
        }
        Links { map }
    }

    pub fn serialize(&self) -> String {
        let flat = |s: &str| s.replace(['\t', '\r', '\n'], " ");
        self.map
            .iter()
            .map(|(k, l)| {
                format!(
                    "{k}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                    l.url, l.host, l.expires, l.size, l.dead as u8, l.created, l.mtime, l.thumb, flat(&l.name)
                )
            })
            .collect()
    }

    fn save(&self) {
        let _ = sys::write_kept(&Self::file(), &self.serialize());
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn get(&self, key: &str) -> Option<&Link> {
        self.map.get(key)
    }

    /// Tous les liens, du plus récent au plus ancien.
    pub fn recent(&self) -> Vec<(String, Link)> {
        let mut v: Vec<_> = self.map.iter().map(|(k, l)| (k.clone(), l.clone())).collect();
        v.sort_by(|a, b| b.1.created.cmp(&a.1.created).then_with(|| a.0.cmp(&b.0)));
        v
    }

    /// Lien encore utilisable pour ce fichier, s'il n'a pas changé depuis l'envoi.
    pub fn live_at(&self, p: &Path, size: u64, mtime: i64) -> Option<&Link> {
        self.map.get(&key(p)).filter(|l| l.works() && l.size == size && (l.mtime == 0 || l.mtime == mtime))
    }

    /// Lien encore utilisable pour cette capture, s'il y en a un.
    pub fn live(&self, s: &Shot) -> Option<&Link> {
        self.live_at(&s.path, s.size, (s.mtime / 1_000_000_000) as i64)
    }

    pub fn set(&mut self, key: String, l: Link) {
        // L'ancien lien de cette image marche encore : il reste dans la liste des photos.
        if self.map.get(&key).is_some_and(|o| o.works() && o.url != l.url) {
            self.part(&key, false);
        }
        if let Some(o) = self.map.insert(key, l) {
            o.wipe();
        }
        self.save();
    }

    /// Le lien suit le fichier dans la corbeille et au retour.
    pub fn follow(&mut self, from: &Path, to: &Path) {
        if let Some(l) = self.map.remove(&key(from)) {
            self.map.insert(key(to), l);
            self.save();
        }
    }

    /// Le fichier n'est plus celui qui a été envoyé, mais son image reste en ligne : le lien reste dans la liste.
    /// `erased` : l'image a été effacée pour de bon, sa miniature aussi.
    pub fn detach(&mut self, p: &Path, erased: bool) {
        if self.part(&key(p), erased) {
            self.save();
        }
    }

    fn part(&mut self, k: &str, erased: bool) -> bool {
        let Some(mut l) = self.map.remove(k) else { return false };
        if erased {
            l.wipe();
            l.thumb.clear();
        }
        let n = (0..).map(|i| format!("ancien-{}-{i}", l.created)).find(|n| !self.map.contains_key(n)).unwrap();
        self.map.insert(n, l);
        true
    }

    /// Retire un lien de la liste. L'image reste en ligne.
    pub fn remove(&mut self, key: &str) {
        if let Some(l) = self.map.remove(key) {
            l.wipe();
            self.save();
        }
    }

    pub fn mark_dead(&mut self, url: &str) {
        let mut hit = false;
        for l in self.map.values_mut().filter(|l| l.url == url && !l.dead) {
            l.dead = true;
            hit = true;
        }
        if hit {
            self.save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Des fichiers de réglages abîmés de toutes les façons ne doivent jamais faire planter Zonshot.
    #[test]
    fn damaged_files_never_crash() {
        let good = [
            crate::config::Config::default().serialize(),
            "C\t1\tGaming\nI\tc:\\a.png\tfe\t1,2\t99\t5\nB\tc:\\b.png\tc:\\c.png\t7\n".to_string(),
            "c:\\a.png\thttps://x/y.png\tCatbox\t0\t5\t0\n".to_string(),
        ];
        let mut s = 77u64;
        let mut rnd = move |n: usize| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s % n.max(1) as u64) as usize
        };
        for round in 0..60_000 {
            let mut b = good[round % 3].clone().into_bytes();
            for _ in 0..1 + rnd(12) {
                let i = rnd(b.len());
                match rnd(4) {
                    0 => b[i] = rnd(256) as u8,
                    1 => b.truncate(i.max(1)),
                    2 => b.insert(i, b"\t\n=,-9\0\xC3"[rnd(8)]),
                    _ => { b.remove(i); if b.is_empty() { b.push(b'x') } }
                }
            }
            let t = String::from_utf8_lossy(&b);
            let c = crate::config::Config::parse(&t);
            assert!((10..=80).contains(&c.dim) && c.hotkey.usable());
            crate::config::Config::parse(&c.serialize());
            let l = crate::library::Library::parse(&t);
            crate::library::Library::parse(&l.serialize());
            let k = Links::parse(&t);
            Links::parse(&k.serialize());
        }
    }

    #[test]
    fn impossible_images_are_ignored() {
        let d = std::env::temp_dir().join(format!("zbad{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let head = |w: u32, h: u32| {
            let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
            b.extend(w.to_be_bytes());
            b.extend(h.to_be_bytes());
            b
        };
        for (i, b) in [vec![], b"pas une image".to_vec(), head(0, 5), head(5, 0), head(u32::MAX, u32::MAX), head(9, 9)].iter().enumerate() {
            std::fs::write(d.join(format!("{i}.png")), b).unwrap();
        }
        let v = scan(&d, &HashMap::new());
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].name, "5.png");
        std::fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn never_overwrites() {
        let d = std::env::temp_dir().join(format!("zt{}", std::process::id()));
        let a = save_unique(&d, "x", "png", b"un").unwrap();
        let b = save_unique(&d, "x", "png", b"deux").unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read(&a).unwrap(), b"un");
        assert_eq!(std::fs::read(&b).unwrap(), b"deux");
        std::fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn links_expire_and_die() {
        let s = Shot { path: "C:\\A.png".into(), name: "A.png".into(), created: 0, order: 0, mtime: 0, size: 5, w: 1, h: 1 };
        let l = Link { url: "https://x/y.png".into(), host: "h".into(), size: 5, created: 9, name: "A\u{e9}.png".into(), ..Default::default() };
        let mut m = Links::default();
        m.map.insert(key(&s.path), l.clone());
        let m = Links::parse(&m.serialize());
        assert_eq!(m.live(&s), Some(&l));
        for bad in [Link { expires: 10, ..l.clone() }, Link { dead: true, ..l.clone() }, Link { size: 6, ..l.clone() }, Link { mtime: 4, ..l.clone() }] {
            let mut m = Links::default();
            m.map.insert(key(&s.path), bad);
            assert!(m.live(&s).is_none());
        }
        // Un fichier de la version 1.4 se relit sans rien perdre.
        let old = Links::parse("c:\\a.png\thttps://x/y.png\tCatbox\t0\t5\t0\n");
        assert_eq!(old.live(&s).unwrap().name, "a.png");
        // Image effacée ou remplacée : le lien quitte le fichier mais reste dans la liste.
        let mut m = old;
        assert!(m.part("c:\\a.png", true));
        assert!(m.live(&s).is_none());
        assert_eq!(m.recent()[0].1.url, "https://x/y.png");
        // Un nom de miniature trafiqué ne sort jamais du dossier.
        for bad in ["..\\config.ini", "c:\\x.png", "", "a/b.jpg"] {
            assert!(Link { thumb: bad.into(), ..l.clone() }.thumb_path().is_none());
        }
    }
}
