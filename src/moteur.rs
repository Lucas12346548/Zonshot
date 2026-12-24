//! Le moteur d'enregistrement d'OBS Studio : téléchargement, contrôle et suppression.
//!
//! Zonshot ne contient aucun fichier d'OBS. Il prend dans l'archive officielle publiée sur GitHub
//! seulement ce qui sert à filmer l'écran : 23 Mo au lieu de 236. Chaque fichier est comparé à son
//! empreinte SHA-256, notée ici. OBS Studio est un logiciel libre, sous licence GPL version 2.
use crate::sys;
use crate::update::{hex, sha256, Handle};
use std::io::Write;
use std::path::{Path, PathBuf};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::FreeLibrary;
use windows::Win32::Networking::WinHttp::*;

pub const VERSION: &str = "33.0.3";
const ARCHIVE: &str = "/obsproject/obs-studio/releases/download/33.0.3/OBS-Studio-33.0.3-Windows-x64.zip";
/// Place dans l'archive, taille compressée, taille, SHA-256 et nom de chaque fichier.
const FILES: &str = include_str!("moteur.tsv");
/// Deux fichiers séparés par moins que ça sont pris en une seule demande.
const GAP: u64 = 200_000;
/// Copie de Zonshot placée à côté du moteur : OBS cherche ses fichiers près du programme qui le lance.
pub const EXE: &str = "Zonshot-video.exe";

struct Entry {
    at: u64,
    packed: u64,
    size: usize,
    sha: [u8; 32],
    name: &'static str,
}

fn entries() -> Vec<Entry> {
    FILES
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let [at, packed, size, sha, name] = f[..] else { return None };
            Some(Entry { at: at.parse().ok()?, packed: packed.parse().ok()?, size: size.parse().ok()?, sha: hex(sha)?, name })
        })
        .collect()
}

/// Octets à télécharger, pour l'affichage.
pub fn weight() -> u64 {
    groups(&entries()).iter().map(|g| g.0.end - g.0.start).sum()
}

pub fn root() -> PathBuf {
    sys::local_dir().join("Moteur video")
}

pub fn dir() -> PathBuf {
    root().join(VERSION)
}

pub fn bin() -> PathBuf {
    dir().join("bin").join("64bit")
}

fn mark() -> PathBuf {
    dir().join("pret.txt")
}

/// Le moteur est là, en entier.
pub fn ready() -> bool {
    std::fs::read_to_string(mark()).is_ok_and(|t| t.trim() == VERSION)
}

/// Place occupée sur le disque.
pub fn disk() -> u64 {
    fn walk(d: &Path) -> u64 {
        std::fs::read_dir(d).map_or(0, |r| r.flatten().map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => walk(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        }).sum())
    }
    walk(&root())
}

pub fn remove() -> std::io::Result<()> {
    // Sans cette marque, un moteur à moitié effacé n'est jamais utilisé.
    let _ = std::fs::remove_file(mark());
    match std::fs::remove_dir_all(root()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Composant Microsoft dont OBS a besoin, présent sur presque tous les PC où un jeu est installé.
pub fn runtime_ok() -> bool {
    use windows::Win32::System::LibraryLoader::*;
    [w!("VCRUNTIME140.dll"), w!("VCRUNTIME140_1.dll"), w!("MSVCP140.dll")]
        .into_iter()
        .all(|n| unsafe { LoadLibraryExW(n, None, LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_SEARCH_SYSTEM32) }.map(|m| unsafe { FreeLibrary(m) }).is_ok())
}
pub const RUNTIME_URL: &str = "https://aka.ms/vs/17/release/vc_redist.x64.exe";

/// Prépare la copie de Zonshot qui fait tourner le moteur.
pub fn exe() -> std::io::Result<PathBuf> {
    let (me, to) = (std::env::current_exe()?, bin().join(EXE));
    let new = std::fs::read(&me)?;
    if std::fs::read(&to).is_ok_and(|old| old == new) {
        return Ok(to);
    }
    let tmp = to.with_extension("tmp");
    std::fs::write(&tmp, &new)?;
    std::fs::rename(&tmp, &to)?;
    Ok(to)
}

// ------------------------------------------------------------------ téléchargement

type Group<'a> = (std::ops::Range<u64>, Vec<&'a Entry>);

fn groups(list: &[Entry]) -> Vec<Group<'_>> {
    let mut out: Vec<Group> = Vec::new();
    for e in list {
        match out.last_mut() {
            Some((r, v)) if e.at.saturating_sub(r.end) < GAP => {
                r.end = r.end.max(e.at + e.packed);
                v.push(e);
            }
            _ => out.push((e.at..e.at + e.packed, vec![e])),
        }
    }
    out
}

fn good(path: &Path, e: &Entry) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() == e.size as u64) && std::fs::read(path).ok().and_then(|b| sha256(&b)) == Some(e.sha)
}

/// Une partie de l'archive. `seen` reçoit chaque morceau reçu.
fn part(access: WINHTTP_ACCESS_TYPE, r: &std::ops::Range<u64>, seen: &mut dyn FnMut(u64)) -> Option<Vec<u8>> {
    let check = |h: *mut core::ffi::c_void| (!h.is_null()).then(|| Handle(h));
    unsafe {
        let net = check(WinHttpOpen(w!("Zonshot"), access, None, None, 0))?;
        WinHttpSetTimeouts(net.0, 8_000, 8_000, 30_000, 45_000).ok()?;
        let conn = check(WinHttpConnect(net.0, w!("github.com"), 443, 0))?;
        let req = check(WinHttpOpenRequest(conn.0, w!("GET"), &HSTRING::from(ARCHIVE), None, None, std::ptr::null(), WINHTTP_FLAG_SECURE))?;
        let head: Vec<u16> = format!("Range: bytes={}-{}", r.start, r.end - 1).encode_utf16().collect();
        WinHttpSendRequest(req.0, Some(&head), None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut()).ok()?;
        let (mut code, mut len) = (0u32, 4u32);
        let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        WinHttpQueryHeaders(req.0, what, PCWSTR::null(), Some(&mut code as *mut _ as *mut _), &mut len, std::ptr::null_mut()).ok()?;
        // 206 : la partie demandée. Avec 200, le serveur enverrait l'archive entière.
        if code != 206 {
            return None;
        }
        let want = (r.end - r.start) as usize;
        let (mut body, mut chunk) = (Vec::with_capacity(want), vec![0u8; 65536]);
        loop {
            let mut n = 0;
            WinHttpReadData(req.0, chunk.as_mut_ptr() as *mut _, chunk.len() as u32, &mut n).ok()?;
            if n == 0 {
                return (body.len() == want).then_some(body);
            }
            body.extend_from_slice(&chunk[..n as usize]);
            seen(n as u64);
            if body.len() > want {
                return None;
            }
        }
    }
}

/// `--moteur-installer`, dans son propre processus. Écrit l'avancement, une ligne à la fois : « p fait total »,
/// puis « ok », ou « err raison ». Une installation interrompue reprend où elle en était.
pub fn run_install() -> i32 {
    let say = |s: String| {
        let mut o = std::io::stdout();
        // Fenêtre fermée pendant le téléchargement : on finit quand même.
        let _ = o.write_all(s.as_bytes()).and_then(|_| o.write_all(b"\n")).and_then(|_| o.flush());
    };
    match install(&say) {
        Ok(()) => {
            say("ok".into());
            0
        }
        Err(e) => {
            say(format!("err {e}"));
            1
        }
    }
}

fn install(say: &dyn Fn(String)) -> Result<(), String> {
    let (list, base) = (entries(), dir());
    let _ = std::fs::remove_file(mark());
    std::fs::create_dir_all(&base).map_err(|e| sys::why(&e))?;
    let todo: Vec<Entry> = list.into_iter().filter(|e| !good(&base.join(e.name), e)).collect();
    let groups = groups(&todo);
    let total: u64 = groups.iter().map(|g| g.0.end - g.0.start).sum();
    let (mut done, mut told) = (0u64, std::time::Instant::now());
    say(format!("p 0 {total}"));
    for (range, files) in &groups {
        let start = done;
        let mut body = None;
        // Trois essais, le deuxième sans proxy automatique : certains Windows allégés n'ont plus ce service.
        for access in [WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY] {
            done = start;
            body = part(access, range, &mut |n| {
                done += n;
                if told.elapsed().as_millis() > 80 {
                    told = std::time::Instant::now();
                    say(format!("p {done} {total}"));
                }
            });
            if body.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(600));
        }
        let body = body.ok_or("Le téléchargement a échoué. Vérifie ta connexion Internet, puis réessaie.")?;
        for e in files {
            let at = (e.at - range.start) as usize;
            let raw = miniz_oxide::inflate::decompress_to_vec_with_limit(&body[at..at + e.packed as usize], e.size).ok();
            let raw = raw.filter(|d| sha256(d) == Some(e.sha)).ok_or("Un fichier reçu est différent de l'original. Réessaie.")?;
            let to = base.join(e.name);
            let tmp = to.with_extension("tmp");
            let put = || {
                std::fs::create_dir_all(to.parent().unwrap_or(&base))?;
                std::fs::write(&tmp, &raw)?;
                std::fs::rename(&tmp, &to)
            };
            put().map_err(|e| sys::why(&e))?;
        }
    }
    say(format!("p {total} {total}"));
    // Anciennes versions du moteur.
    for d in std::fs::read_dir(root()).into_iter().flatten().flatten() {
        if d.file_name() != VERSION {
            let _ = std::fs::remove_dir_all(d.path());
        }
    }
    std::fs::write(mark(), VERSION).map_err(|e| sys::why(&e))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn list_is_complete() {
        let l = entries();
        assert_eq!(l.len(), FILES.lines().count());
        assert!(l.windows(2).all(|w| w[0].at + w[0].packed <= w[1].at), "l'ordre de l'archive");
        assert!(l.iter().all(|e| !e.name.contains("..") && !e.name.contains(':') && !e.name.starts_with('/')));
        for need in ["bin/64bit/obs.dll", "bin/64bit/libobs-d3d11.dll", "core/win-capture/win-capture.dll", "data/libobs/default.effect", "data/obs-studio/license/gplv2.txt"] {
            assert!(l.iter().any(|e| e.name == need), "{need}");
        }
        let g = groups(&l);
        assert_eq!(g.iter().map(|g| g.1.len()).sum::<usize>(), l.len());
        assert!(weight() < 24_000_000 && g.len() < 20);
        assert!(g.iter().all(|(r, v)| v.iter().all(|e| r.start <= e.at && e.at + e.packed <= r.end)));
    }
}
