//! Mise à jour : dernière version sur GitHub Releases, signature ECDSA P-256, téléchargement.
//! La recherche et le téléchargement tournent dans un second processus : la mémoire réseau ne reste pas dans Zonshot.
use crate::sys;
use std::io::{Read, Write};
use std::os::windows::{fs::OpenOptionsExt, process::CommandExt};
use std::process::Command;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::*;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPO: &str = "/Lucas12346548/Zonshot/releases/";
const SETUP: &str = "Zonshot-Installateur.exe";
const SHEET: &str = "zonshot-update.txt";
/// Clé publique qui vérifie les versions publiées (X puis Y). La clé privée est le secret `UPDATE_SIGNING_KEY` du dépôt.
pub const PUBLIC_KEY: &str = "7afd7f218a56d680541746e87e90792a58a53cd27e8ef39ed9ad113b9443f2bfab549a391fa621fc60ab0e09d49ef123748e389be065f31ab8b9f2ff58c398be";

/// Serveur et clé d'essai. Ils n'existent que dans le programme de test.
#[cfg(feature = "e2e")]
fn test_server() -> Option<(u16, String)> {
    Some((std::env::var("ZONSHOT_UPDATE_PORT").ok()?.parse().ok()?, std::env::var("ZONSHOT_UPDATE_KEY").ok()?))
}
#[cfg(not(feature = "e2e"))]
fn test_server() -> Option<(u16, String)> {
    None
}

/// Le programme de test ne contacte jamais GitHub.
pub fn enabled() -> bool {
    !crate::sys::packaged() && (!cfg!(feature = "e2e") || test_server().is_some())
}

// ------------------------------------------------------------------ versions

/// "1.7.0" devient 1007000. Sert aussi à passer un numéro d'un processus à l'autre.
pub fn number(v: &str) -> Option<usize> {
    let parts: Vec<&str> = v.split('.').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty() || p.len() > 3 || !p.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    parts.iter().try_fold(0usize, |n, p| Some(n * 1000 + p.parse::<usize>().ok()?))
}

pub fn label(n: usize) -> String {
    format!("{}.{}.{}", n / 1_000_000, n / 1000 % 1000, n % 1000)
}

// ------------------------------------------------------------------ côté gardien

/// Ce que dit le second processus.
pub enum Answer {
    /// Version plus récente trouvée.
    Found(usize),
    UpToDate,
    Failed,
}

fn child(arg: &str) -> Option<std::process::Output> {
    const NO_WINDOW: u32 = 0x0800_0000;
    Command::new(std::env::current_exe().ok()?).arg(arg).creation_flags(NO_WINDOW).output().ok()
}

/// Cherche une version plus récente, sans rien installer. Bloque : à appeler dans un fil.
pub fn look() -> Answer {
    match child("--maj-verifier") {
        Some(o) if o.status.success() => match number(String::from_utf8_lossy(&o.stdout).trim()) {
            Some(n) => Answer::Found(n),
            None => Answer::UpToDate,
        },
        _ => Answer::Failed,
    }
}

/// Télécharge, vérifie et lance l'installateur. Bloque : à appeler dans un fil.
pub fn install() -> bool {
    child("--maj-installer").is_some_and(|o| o.status.success())
}

// ------------------------------------------------------------------ second processus

struct Release {
    version: String,
    size: usize,
    sha: [u8; 32],
}

pub fn hex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != N * 2 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0; N];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

pub fn sha256(data: &[u8]) -> Option<[u8; 32]> {
    let mut out = [0; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out).ok().ok()? };
    Some(out)
}

/// SHA-256 au fil de l'eau : un gros fichier ne passe pas en entier en RAM.
pub struct Sha(BCRYPT_HASH_HANDLE);
impl Sha {
    pub fn new() -> Option<Sha> {
        let mut h = BCRYPT_HASH_HANDLE::default();
        unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut h, None, None, 0).ok().ok()? };
        Some(Sha(h))
    }
    pub fn add(&mut self, data: &[u8]) -> bool {
        unsafe { BCryptHashData(self.0, data, 0).is_ok() }
    }
    pub fn done(self) -> Option<[u8; 32]> {
        let mut out = [0; 32];
        unsafe { BCryptFinishHash(self.0, &mut out, 0).ok().ok()? };
        Some(out)
    }
}
impl Drop for Sha {
    fn drop(&mut self) {
        unsafe {
            let _ = BCryptDestroyHash(self.0);
        }
    }
}

/// signature : r puis s. key : X puis Y.
fn verify(text: &[u8], signature: &[u8; 64], key: &[u8; 64]) -> bool {
    // En-tête BCRYPT_ECCKEY_BLOB : "ECS1" puis la taille d'une coordonnée.
    let mut blob = [0x45, 0x43, 0x53, 0x31, 32, 0, 0, 0].to_vec();
    blob.extend_from_slice(key);
    let Some(hash) = sha256(text) else { return false };
    unsafe {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        if BCryptOpenAlgorithmProvider(&mut alg, BCRYPT_ECDSA_P256_ALGORITHM, PCWSTR::null(), Default::default()).is_err() {
            return false;
        }
        let mut k = BCRYPT_KEY_HANDLE::default();
        let ok = BCryptImportKeyPair(alg, None, BCRYPT_ECCPUBLIC_BLOB, &mut k, &blob, 0).is_ok()
            && BCryptVerifySignature(k, None, &hash, signature, Default::default()).is_ok();
        if !k.is_invalid() {
            let _ = BCryptDestroyKey(k);
        }
        let _ = BCryptCloseAlgorithmProvider(alg, 0);
        ok
    }
}

/// Fiche publiée avec chaque version : une ligne « nom=valeur ». La signature couvre version, taille et SHA-256.
fn read_sheet(text: &str, key: &str) -> Option<Release> {
    let value = |name: &str| text.lines().find_map(|l| l.trim().strip_prefix(name)?.strip_prefix('='));
    let (version, size, sha) = (value("version")?, value("size")?, value("sha256")?);
    number(version)?;
    let signed = format!("zonshot\n{version}\n{size}\n{sha}\n");
    if !verify(signed.as_bytes(), &hex(value("signature")?)?, &hex(key)?) {
        return None;
    }
    let size: usize = size.parse().ok().filter(|&n| n > 0 && n < 100_000_000)?;
    Some(Release { version: version.into(), size, sha: hex(sha)? })
}

pub struct Handle(pub *mut core::ffi::c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// HTTPS, certificats vérifiés par Windows, redirections suivies.
pub(crate) fn fetch_file(host: &str, path: &str, output: &std::path::Path, limit: u64, hash: Option<&str>) -> Option<()> {
    fetch_file_cancel(host, path, output, limit, hash, None)
}

pub(crate) fn fetch_file_cancel(host: &str, path: &str, output: &std::path::Path, limit: u64, hash: Option<&str>, cancel: Option<&std::sync::atomic::AtomicBool>) -> Option<()> {
    use std::{fs,io::Write,path::Path};
    use crate::sys;
    let checked = |h: *mut core::ffi::c_void| (!h.is_null()).then(|| Handle(h));
    unsafe {
        let net = checked(WinHttpOpen(
            w!("Zonshot"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            None,
            None,
            0,
        ))?;
        WinHttpSetTimeouts(net.0, 10000, 10000, 30000, 90000).ok()?;
        let conn = checked(WinHttpConnect(net.0, &HSTRING::from(host), 443, 0))?;
        let req = checked(WinHttpOpenRequest(
            conn.0,
            w!("GET"),
            &HSTRING::from(path),
            None,
            None,
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        WinHttpSendRequest(req.0, None, None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut()).ok()?;
        let mut status = 0u32;
        let mut len = 4;
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut len,
            std::ptr::null_mut(),
        )
        .ok()?;
        if status != 200 {
            return None;
        }
        let mut tmp = output.as_os_str().to_os_string();
        tmp.push(".part");
        let mut file = fs::File::create(&tmp).ok()?;
        let mut digest = Sha::new()?;
        let mut buf = vec![0; 256 * 1024];
        let mut total = 0;
        loop {
            if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
                drop(file);
                let _ = fs::remove_file(&tmp);
                return None;
            }
            let mut n = 0;
            WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n).ok()?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > limit || !digest.add(&buf[..n as usize]) {
                return None;
            }
            file.write_all(&buf[..n as usize]).ok()?;
        }
        if total == 0 || hash.is_some_and(|s| digest.done() != crate::update::hex(s)) {
            return None;
        }
        drop(file);
        sys::move_new(Path::new(&tmp), output).ok()
    }
}

pub(crate) fn fetch(path: &str, limit: usize) -> Option<Vec<u8>> {
    // Comme pour les liens : sur un Windows allégé sans proxy automatique, on refait en connexion directe.
    fetch_via(WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, path, limit).or_else(|| fetch_via(WINHTTP_ACCESS_TYPE_NO_PROXY, path, limit))
}

fn fetch_via(access: WINHTTP_ACCESS_TYPE, path: &str, limit: usize) -> Option<Vec<u8>> {
    let (host, port, flags) = match test_server() {
        Some((p, _)) => (w!("127.0.0.1"), p, WINHTTP_OPEN_REQUEST_FLAGS(0)),
        None => (w!("github.com"), 443, WINHTTP_FLAG_SECURE),
    };
    let check = |h: *mut core::ffi::c_void| (!h.is_null()).then(|| Handle(h));
    unsafe {
        let net = check(WinHttpOpen(w!("Zonshot"), access, None, None, 0))?;
        WinHttpSetTimeouts(net.0, 8_000, 8_000, 30_000, 45_000).ok()?;
        let conn = check(WinHttpConnect(net.0, host, port, 0))?;
        let req = check(WinHttpOpenRequest(conn.0, w!("GET"), &HSTRING::from(path), None, None, std::ptr::null(), flags))?;
        WinHttpSendRequest(req.0, None, None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut()).ok()?;
        let (mut code, mut len) = (0u32, 4u32);
        let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        WinHttpQueryHeaders(req.0, what, PCWSTR::null(), Some(&mut code as *mut _ as *mut _), &mut len, std::ptr::null_mut()).ok()?;
        if code != 200 {
            return None;
        }
        let (mut body, mut chunk) = (Vec::new(), vec![0u8; 65536]);
        loop {
            let mut n = 0;
            WinHttpReadData(req.0, chunk.as_mut_ptr() as *mut _, chunk.len() as u32, &mut n).ok()?;
            if n == 0 {
                return Some(body);
            }
            body.extend_from_slice(&chunk[..n as usize]);
            if body.len() > limit {
                return None;
            }
        }
    }
}

fn latest() -> Option<Release> {
    let sheet = fetch(&format!("{REPO}latest/download/{SHEET}"), 4096)?;
    let key = test_server().map_or_else(|| PUBLIC_KEY.to_string(), |t| t.1);
    read_sheet(std::str::from_utf8(&sheet).ok()?, &key)
}

/// --maj-verifier : écrit la version trouvée, rien si Zonshot est à jour. Code 0 si la recherche a réussi.
pub fn run_check() -> i32 {
    if !enabled() {
        return 1;
    }
    let Some(r) = latest() else { return 1 };
    if number(&r.version) > number(VERSION) {
        let _ = std::io::stdout().write_all(r.version.as_bytes());
    }
    0
}

/// --maj-installer : télécharge, vérifie puis lance l'installateur, qui remplace Zonshot et le relance.
pub fn run_install() -> i32 {
    if !enabled() {
        return 1;
    }
    let Some(r) = latest() else { return 1 };
    if number(&r.version) <= number(VERSION) {
        return 1;
    }
    let body = fetch(&format!("{REPO}download/v{}/{SETUP}", r.version), r.size);
    let Some(body) = body.filter(|b| b.len() == r.size && sha256(b) == Some(r.sha)) else { return 2 };
    let folder = sys::data_dir().join("maj");
    let file = folder.join(SETUP);
    if std::fs::create_dir_all(&folder).and_then(|_| std::fs::write(&file, &body)).is_err() {
        return 3;
    }
    // Le fichier reste ouvert en lecture seule pendant le contrôle et le lancement : personne ne peut le remplacer entre les deux.
    let Ok(mut held) = std::fs::OpenOptions::new().read(true).share_mode(1).open(&file) else { return 3 };
    let mut again = Vec::new();
    if held.read_to_end(&mut again).is_err() || sha256(&again) != Some(r.sha) {
        return 2;
    }
    let started = Command::new(&file).arg("--maj").current_dir(&folder).spawn().is_ok();
    drop(held);
    if started { 0 } else { 4 }
}

/// Les notes de toutes les versions, la plus récente d'abord, lues dans CHANGEMENTS.md intégré à l'exe.
/// Le numéro « 1. » de chaque ligne est retiré.
pub fn notes() -> &'static [(&'static str, Vec<&'static str>)] {
    const MD: &str = include_str!("../CHANGEMENTS.md");
    static ALL: std::sync::OnceLock<Vec<(&'static str, Vec<&'static str>)>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| {
        let mut all: Vec<(&str, Vec<&str>)> = Vec::new();
        for t in MD.lines().map(str::trim) {
            if let Some(v) = t.strip_prefix("## Version ") {
                all.push((v, Vec::new()));
            } else if let Some((_, lines)) = all.last_mut().filter(|_| !t.is_empty()) {
                lines.push(match t.split_once(". ") {
                    Some((n, rest)) if n.chars().all(|c| c.is_ascii_digit()) => rest,
                    _ => t,
                });
            }
        }
        all
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_collent_a_la_version() {
        let (v, lignes) = &notes()[0];
        // Garde-fou : chaque version publiée doit avoir sa section de notes.
        assert_eq!(*v, env!("CARGO_PKG_VERSION"), "ajoute la section de cette version dans CHANGEMENTS.md");
        assert!(!lignes.is_empty(), "la version n'a aucune note");
        assert!(!lignes[0].starts_with("1. "), "le numéro n'a pas été retiré");
        assert!(notes().iter().all(|n| !n.1.is_empty()));
    }

    #[test]
    fn versions() {
        assert_eq!(number("1.7.0"), Some(1_007_000));
        assert!(number("1.10.0") > number("1.9.9"));
        assert_eq!(number("1.7"), None);
        assert_eq!(number("1.a.0"), None);
        assert_eq!(label(1_007_000), "1.7.0");
        assert_eq!(label(number("12.34.567").unwrap()), "12.34.567");
    }

    #[test]
    fn public_key_is_well_formed() {
        assert!(hex::<64>(PUBLIC_KEY).is_some());
    }
}
