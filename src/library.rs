//! Classement des captures : favoris, épingles, collections et corbeille.
//!
//! Les fichiers ne bougent pas quand on les range. Tout tient dans un petit fichier texte,
//! une ligne par capture classée, réécrit seulement quand quelque chose change.
use crate::store::{self, key, Shot};
use crate::sys;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Meta {
    pub fav: bool,
    pub pin: bool,
    pub cols: Vec<u32>,
    /// Date de création et taille : elles permettent de reconnaître un fichier renommé dans l'explorateur.
    created: u128,
    size: u64,
}

impl Meta {
    fn empty(&self) -> bool {
        !self.fav && !self.pin && self.cols.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Binned {
    pub file: PathBuf,
    pub origin: PathBuf,
    pub when: i64,
}

#[derive(Default, Debug)]
pub struct Library {
    pub cols: Vec<(u32, String)>,
    meta: HashMap<String, Meta>,
    pub bin: Vec<Binned>,
}

pub const BIN_DIR: &str = ".corbeille-zonshot";
pub const NAME_MAX: usize = 32;

fn clean(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NAME_MAX).collect()
}

/// Minuscules sans accents, pour chercher et comparer.
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(|c| c.to_lowercase())
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ÿ' | 'ý' => 'y',
            '’' => '\'',
            c => c,
        })
        .collect()
}

impl Library {
    fn file() -> PathBuf {
        sys::data_dir().join("bibliotheque.tsv")
    }

    pub fn load() -> Library {
        sys::read_kept(&Self::file(), |t| {
            let l = Self::parse(t);
            t.starts_with(sys::HEAD) || !(l.cols.is_empty() && l.meta.is_empty() && l.bin.is_empty())
        })
        .map(|t| Self::parse(&t))
        .unwrap_or_default()
    }

    pub fn parse(text: &str) -> Library {
        let mut l = Library::default();
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            match f.as_slice() {
                ["C", id, name] => {
                    if let Ok(id) = id.parse() {
                        l.cols.push((id, name.to_string()));
                    }
                }
                ["I", path, flags, cols, created, size] => {
                    l.meta.insert(
                        path.to_string(),
                        Meta {
                            fav: flags.contains('f'),
                            pin: flags.contains('e'),
                            cols: cols.split(',').filter_map(|c| c.parse().ok()).collect(),
                            created: created.parse().unwrap_or(0),
                            size: size.parse().unwrap_or(0),
                        },
                    );
                }
                ["B", file, origin, when] => {
                    l.bin.push(Binned { file: file.into(), origin: origin.into(), when: when.parse().unwrap_or(0) })
                }
                _ => {}
            }
        }
        let ids: Vec<u32> = l.cols.iter().map(|c| c.0).collect();
        l.meta.values_mut().for_each(|m| m.cols.retain(|c| ids.contains(c)));
        l
    }

    pub fn serialize(&self) -> String {
        let mut s = String::new();
        for (id, n) in &self.cols {
            s += &format!("C\t{id}\t{n}\n");
        }
        for (k, m) in self.meta.iter().filter(|m| !m.1.empty()) {
            let cols: Vec<String> = m.cols.iter().map(|c| c.to_string()).collect();
            s += &format!(
                "I\t{k}\t{}{}\t{}\t{}\t{}\n",
                if m.fav { "f" } else { "" },
                if m.pin { "e" } else { "" },
                cols.join(","),
                m.created,
                m.size
            );
        }
        for b in &self.bin {
            s += &format!("B\t{}\t{}\t{}\n", b.file.display(), b.origin.display(), b.when);
        }
        s
    }

    pub fn save(&self) -> bool {
        sys::write_kept(&Self::file(), &self.serialize()).is_ok()
    }

    pub fn get(&self, p: &Path) -> Option<&Meta> {
        self.meta.get(&key(p))
    }

    /// Modifie le classement d'une capture.
    pub fn edit(&mut self, s: &Shot, f: impl FnOnce(&mut Meta)) {
        let k = key(&s.path);
        let m = self.meta.entry(k.clone()).or_default();
        f(m);
        (m.created, m.size) = (s.order, s.size);
        if m.empty() {
            self.meta.remove(&k);
        }
    }

    fn rekey(&mut self, from: &Path, to: &Path) {
        if let Some(m) = self.meta.remove(&key(from)) {
            self.meta.insert(key(to), m);
        }
    }

    // ------------------------------------------------------------ collections

    pub fn name(&self, id: u32) -> Option<&str> {
        self.cols.iter().find(|c| c.0 == id).map(|c| c.1.as_str())
    }

    /// Nom prêt à l'emploi, ou la raison du refus.
    pub fn check_name(&self, name: &str, me: Option<u32>) -> Result<String, &'static str> {
        let n = clean(name);
        if n.is_empty() {
            return Err("Écris un nom.");
        }
        if self.cols.iter().any(|c| Some(c.0) != me && fold(&c.1) == fold(&n)) {
            return Err("Ce nom existe déjà.");
        }
        Ok(n)
    }

    pub fn create(&mut self, name: String) -> u32 {
        let id = self.cols.iter().map(|c| c.0).max().unwrap_or(0) + 1;
        self.cols.push((id, name));
        id
    }

    pub fn rename(&mut self, id: u32, name: String) {
        if let Some(c) = self.cols.iter_mut().find(|c| c.0 == id) {
            c.1 = name;
        }
    }

    /// Supprime la collection. Les captures restent en place.
    pub fn remove(&mut self, id: u32) {
        self.cols.retain(|c| c.0 != id);
        self.meta.values_mut().for_each(|m| m.cols.retain(|c| *c != id));
        self.meta.retain(|_, m| !m.empty());
    }

    // ------------------------------------------------------------ fichiers renommés

    /// Rattache le classement d'un fichier renommé ou déplacé hors de Zonshot.
    /// Renvoie `true` si quelque chose a changé.
    pub fn relink(&mut self, shots: &[Shot]) -> bool {
        let known: std::collections::HashSet<String> = shots.iter().map(|s| key(&s.path)).collect();
        let lost: Vec<String> = self.meta.keys().filter(|k| !known.contains(*k)).cloned().collect();
        let mut hit = false;
        for k in lost {
            let m = &self.meta[&k];
            let same = |s: &&Shot| m.created != 0 && s.order == m.created && s.size == m.size;
            let Some(s) = shots.iter().filter(|s| !self.meta.contains_key(&key(&s.path))).find(same) else { continue };
            // Le disque a le dernier mot : si l'ancien fichier existe encore, rien n'a été renommé.
            if !Path::new(&k).exists() {
                let to = key(&s.path);
                let m = self.meta.remove(&k).unwrap();
                self.meta.insert(to, m);
                hit = true;
            }
        }
        hit
    }

    // ------------------------------------------------------------ corbeille

    /// Met un fichier à la corbeille. Le classement le suit, pour revenir intact à la restauration.
    pub fn throw(&mut self, p: &Path) -> std::io::Result<PathBuf> {
        let to = store::move_unique(p, &bin_for(p)?)?;
        self.rekey(p, &to);
        self.bin.push(Binned { file: to.clone(), origin: p.to_path_buf(), when: sys::now_unix() });
        Ok(to)
    }

    /// Remet le fichier à sa place. Si le nom a été repris entre-temps, il en reçoit un nouveau.
    pub fn restore(&mut self, file: &Path, origin: &Path) -> std::io::Result<PathBuf> {
        let dir = origin.parent().ok_or_else(|| std::io::Error::other("dossier inconnu"))?;
        std::fs::create_dir_all(dir)?;
        let to = store::move_as(file, dir, origin.file_name().unwrap_or_default())?;
        self.rekey(file, &to);
        self.bin.retain(|b| b.file != file);
        Ok(to)
    }

    /// Efface pour de bon. Appelé uniquement après confirmation.
    pub fn purge(&mut self, file: &Path) -> std::io::Result<()> {
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        self.meta.remove(&key(file));
        self.bin.retain(|b| b.file != file);
        Ok(())
    }
}

/// Corbeille du dossier où se trouve l'image : le déplacement est instantané, même pour un gros fichier.
pub fn bin_for(p: &Path) -> std::io::Result<PathBuf> {
    let d = p.parent().ok_or_else(|| std::io::Error::other("dossier inconnu"))?.join(BIN_DIR);
    if !d.is_dir() {
        std::fs::create_dir_all(&d)?;
        sys::hide_file(&d);
    }
    Ok(d)
}

/// Contenu réel de la corbeille : l'index, plus les images présentes qu'il aurait oubliées.
pub fn scan_bin(index: &[Binned], dir: &Path) -> Vec<(Shot, PathBuf, i64)> {
    let mut v: Vec<(Shot, PathBuf, i64)> = index
        .iter()
        .filter_map(|b| Some((store::read_shot(&b.file)?, b.origin.clone(), b.when)))
        .collect();
    for s in store::scan(&dir.join(BIN_DIR), &HashMap::new()) {
        if !v.iter().any(|x| x.0.path == s.path) {
            let origin = dir.join(&s.name);
            let when = (s.mtime / 1_000_000_000) as i64;
            v.push((s, origin, when));
        }
    }
    for x in &mut v {
        x.0.name = x.1.file_name().unwrap_or_default().to_string_lossy().into_owned();
    }
    v.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| b.0.order.cmp(&a.0.order)));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png() -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        b.extend([0, 0, 0, 7, 0, 0, 0, 9, 8, 2, 0, 0, 0]);
        b
    }
    fn dir(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zlib{}{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn roundtrip_and_collections() {
        let d = dir("a");
        let s = store::read_shot(&store::save_unique(&d, "x", "png", &png()).unwrap()).unwrap();
        let mut l = Library::default();
        let g = l.create(l.check_name("  Gaming\t ", None).unwrap());
        let t = l.create("Travail".into());
        assert!(l.check_name("GÂMING", None).is_err());
        assert!(l.check_name("gaming", Some(g)).is_ok());
        assert!(l.check_name("   ", None).is_err());
        l.edit(&s, |m| {
            m.fav = true;
            m.pin = true;
            m.cols = vec![g, t];
        });
        let mut b = Library::parse(&l.serialize());
        assert_eq!(b.get(&s.path), l.get(&s.path));
        assert_eq!(b.name(g), Some("Gaming"));
        b.remove(g);
        assert_eq!(b.get(&s.path).unwrap().cols, vec![t]);
        assert!(s.path.exists());
        b.edit(&s, |m| *m = Meta::default());
        assert!(b.get(&s.path).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn bin_keeps_everything() {
        let d = dir("b");
        let p = store::save_unique(&d, "x", "png", &png()).unwrap();
        let s = store::read_shot(&p).unwrap();
        let mut l = Library::default();
        l.edit(&s, |m| m.fav = true);
        let f = l.throw(&p).unwrap();
        assert!(!p.exists() && f.exists());
        // Une deuxième image du même nom ne doit pas écraser la première, ni dans la corbeille ni au retour.
        let p2 = store::save_unique(&d, "x", "png", &png()).unwrap();
        assert_eq!(p, p2);
        let f2 = l.throw(&p2).unwrap();
        assert_ne!(f, f2);
        assert_eq!(scan_bin(&l.bin, &d).len(), 2);
        assert_eq!(scan_bin(&[], &d).len(), 2);
        let l2 = Library::parse(&l.serialize());
        assert_eq!(l2.bin, l.bin);
        let a = l.restore(&f, &p).unwrap();
        let b = l.restore(&f2, &p).unwrap();
        assert_eq!(a, p);
        assert_ne!(a, b);
        assert!(l.get(&a).unwrap().fav && l.get(&b).is_none() && l.bin.is_empty());
        let f = l.throw(&a).unwrap();
        l.purge(&f).unwrap();
        assert!(!f.exists() && l.get(&f).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn follows_renamed_files() {
        let d = dir("c");
        let p = store::save_unique(&d, "x", "png", &png()).unwrap();
        let mut l = Library::default();
        l.edit(&store::read_shot(&p).unwrap(), |m| m.pin = true);
        let q = d.join("Mon nom.png");
        std::fs::rename(&p, &q).unwrap();
        assert!(l.relink(&store::scan(&d, &HashMap::new())));
        assert!(l.get(&q).unwrap().pin && l.get(&p).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn folds() {
        assert_eq!(fold("Décembre ÇA"), "decembre ca");
    }
}
