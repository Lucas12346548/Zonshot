//! ffmpeg, pour convertir image, audio et vidéo. Zonshot n'embarque pas
//! ffmpeg : il télécharge au besoin l'archive officielle (builds gyan.dev
//! publiés sur GitHub) et en extrait le seul ffmpeg.exe. ffmpeg est un
//! logiciel libre.
use crate::sys;
use crate::update::Handle;
use std::path::PathBuf;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

pub const VERSION: &str = "7.1";
const HOST: &str = "github.com";
/// Empreinte de l'archive : une archive modifiée est refusée.
const SHA: &str = "fa7d4d7e795db0e2503f49f105f46ed5852386f0cfdd819899be3b65ebde24fc";

fn archive() -> String {
    format!("/GyanD/codexffmpeg/releases/download/{VERSION}/ffmpeg-{VERSION}-essentials_build.zip")
}

pub fn dir() -> PathBuf {
    sys::local_dir().join("ffmpeg").join(VERSION)
}

pub fn path() -> PathBuf {
    dir().join("ffmpeg.exe")
}

/// ffmpeg est présent (taille plausible, pas un fichier à moitié écrit).
pub fn ready() -> bool {
    std::fs::metadata(path()).is_ok_and(|m| m.len() > 1_000_000)
}

/// Donne le chemin de ffmpeg, le téléchargeant une fois si besoin.
pub fn ensure() -> Result<PathBuf, String> {
    if ready() {
        return Ok(path());
    }
    if !consent() {
        return Err("ffmpeg est nécessaire pour convertir les fichiers.".into());
    }
    install()?;
    Ok(path())
}

fn consent() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::*;
    let t = w!("Pour convertir, Zonshot doit télécharger ffmpeg une seule fois (environ 90 Mo). Continuer ?");
    unsafe { MessageBoxW(None, t, w!("Zonshot"), MB_YESNO | MB_ICONQUESTION) == IDYES }
}

/// Sans question : quand le bouton cliqué dit déjà ce qui va se passer.
pub(crate) fn install() -> Result<(), String> {
    install_tool("ffmpeg.exe").map(|_| ())
}

pub fn probe() -> Result<PathBuf,String> {
    install_tool("ffprobe.exe")
}

fn install_tool(name: &str) -> Result<PathBuf,String> {
    static INSTALL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = INSTALL.lock().map_err(|_| "Installation interrompue.")?;
    let to = dir().join(name);
    if to.metadata().is_ok_and(|m| m.len()>1_000_000) {return Ok(to)}
    let zip = fetch().ok_or("Le téléchargement de ffmpeg a échoué. Vérifie ta connexion, puis réessaie.")?;
    if crate::update::sha256(&zip) != crate::update::hex(SHA) {
        return Err("L'archive de ffmpeg reçue n'est pas celle attendue. Réessaie.".into());
    }
    let exe = extract(&zip, &format!("bin/{name}"))?;
    drop(zip);
    let base = dir();
    std::fs::create_dir_all(&base).map_err(|e| sys::why(&e))?;
    let tmp = to.with_extension("tmp");
    std::fs::write(&tmp, &exe).map_err(|e| sys::why(&e))?;
    std::fs::rename(&tmp, &to).map_err(|e| sys::why(&e))?;
    Ok(to)
}

// ------------------------------------------------------------------ réseau

fn fetch() -> Option<Vec<u8>> {
    // Trois essais, le deuxième sans proxy automatique (certains Windows
    // allégés n'ont plus ce service).
    for access in [WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY] {
        if let Some(b) = unsafe { try_fetch(access) } {
            return Some(b);
        }
        std::thread::sleep(std::time::Duration::from_millis(600));
    }
    None
}

unsafe fn try_fetch(access: WINHTTP_ACCESS_TYPE) -> Option<Vec<u8>> {
    let check = |h: *mut core::ffi::c_void| (!h.is_null()).then(|| Handle(h));
    let net = check(WinHttpOpen(w!("Zonshot"), access, None, None, 0))?;
    WinHttpSetTimeouts(net.0, 8_000, 8_000, 30_000, 60_000).ok()?;
    let conn = check(WinHttpConnect(net.0, &HSTRING::from(HOST), 443, 0))?;
    let req = check(WinHttpOpenRequest(conn.0, w!("GET"), &HSTRING::from(archive()), None, None, std::ptr::null(), WINHTTP_FLAG_SECURE))?;
    WinHttpSendRequest(req.0, None, None, 0, 0, 0).ok()?;
    WinHttpReceiveResponse(req.0, std::ptr::null_mut()).ok()?;
    let (mut code, mut len) = (0u32, 4u32);
    let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
    WinHttpQueryHeaders(req.0, what, PCWSTR::null(), Some(&mut code as *mut _ as *mut _), &mut len, std::ptr::null_mut()).ok()?;
    if code != 200 {
        return None;
    }
    let (mut body, mut chunk) = (Vec::new(), vec![0u8; 131_072]);
    loop {
        let mut n = 0;
        WinHttpReadData(req.0, chunk.as_mut_ptr() as *mut _, chunk.len() as u32, &mut n).ok()?;
        if n == 0 {
            return (body.len() > 1_000_000).then_some(body);
        }
        body.extend_from_slice(&chunk[..n as usize]);
        // Garde-fou : une archive ffmpeg saine fait moins de 300 Mo.
        if body.len() > 300_000_000 {
            return None;
        }
    }
}

// ------------------------------------------------------------------ zip

fn u16le(z: &[u8], o: usize) -> Option<usize> {
    Some(u16::from_le_bytes(z.get(o..o + 2)?.try_into().ok()?) as usize)
}
fn u32le(z: &[u8], o: usize) -> Option<usize> {
    Some(u32::from_le_bytes(z.get(o..o + 4)?.try_into().ok()?) as usize)
}

/// Extrait de l'archive le fichier dont le nom finit par `suffix`, et vérifie
/// son CRC. Lecture du catalogue central du zip, aucune dépendance en plus.
pub(crate) fn extract(z: &[u8], suffix: &str) -> Result<Vec<u8>, String> {
    let bad = || "Archive ffmpeg invalide. Réessaie.".to_string();
    // Fin du catalogue central (EOCD), cherchée depuis la fin.
    let mut i = z.len().checked_sub(22).ok_or_else(bad)?;
    while &z[i..i + 4] != b"PK\x05\x06" {
        i = i.checked_sub(1).ok_or_else(bad)?;
    }
    let count = u16le(z, i + 10).ok_or_else(bad)?;
    let mut p = u32le(z, i + 16).ok_or_else(bad)?;
    for _ in 0..count {
        if z.get(p..p + 4) != Some(b"PK\x01\x02") {
            break;
        }
        let method = u16le(z, p + 10).ok_or_else(bad)?;
        let crc = u32le(z, p + 16).ok_or_else(bad)? as u32;
        let csize = u32le(z, p + 20).ok_or_else(bad)?;
        let usize_ = u32le(z, p + 24).ok_or_else(bad)?;
        let nlen = u16le(z, p + 28).ok_or_else(bad)?;
        let elen = u16le(z, p + 30).ok_or_else(bad)?;
        let clen = u16le(z, p + 32).ok_or_else(bad)?;
        let lho = u32le(z, p + 42).ok_or_else(bad)?;
        let name = z.get(p + 46..p + 46 + nlen).ok_or_else(bad)?;
        let name = String::from_utf8_lossy(name).replace('\\', "/");
        if name.ends_with(suffix) {
            if z.get(lho..lho + 4) != Some(b"PK\x03\x04") {
                return Err(bad());
            }
            let lnlen = u16le(z, lho + 26).ok_or_else(bad)?;
            let lelen = u16le(z, lho + 28).ok_or_else(bad)?;
            let start = lho + 30 + lnlen + lelen;
            let comp = z.get(start..start + csize).ok_or_else(bad)?;
            let raw = match method {
                0 => comp.to_vec(),
                8 => miniz_oxide::inflate::decompress_to_vec_with_limit(comp, usize_).map_err(|_| bad())?,
                _ => return Err("Format d'archive non géré.".into()),
            };
            if crc32(&raw) != crc {
                return Err("Fichier ffmpeg reçu corrompu. Réessaie.".into());
            }
            return Ok(raw);
        }
        p += 46 + nlen + elen + clen;
    }
    Err("ffmpeg.exe introuvable dans l'archive.".into())
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            let m = (c & 1).wrapping_neg();
            c = (c >> 1) ^ (0xEDB8_8320 & m);
        }
    }
    !c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_connu() {
        // CRC32 de "123456789" = 0xCBF43926, valeur de référence.
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn extrait_un_zip_stocke() {
        // Construit un petit zip (une entrée, sans compression) et vérifie
        // qu'on retrouve bien son contenu via le catalogue central.
        let data = b"bonjour ffmpeg";
        let name = b"x/bin/ffmpeg.exe";
        let crc = crc32(data);
        let sz = (data.len() as u32).to_le_bytes();
        let nl = (name.len() as u16).to_le_bytes();
        let mut z = Vec::new();
        // entête local : 30 octets fixes puis le nom.
        z.extend_from_slice(b"PK\x03\x04");
        z.extend_from_slice(&0u16.to_le_bytes()); // version nécessaire
        z.extend_from_slice(&0u16.to_le_bytes()); // drapeaux
        z.extend_from_slice(&0u16.to_le_bytes()); // méthode 0 = stocké
        z.extend_from_slice(&0u32.to_le_bytes()); // heure + date
        z.extend_from_slice(&crc.to_le_bytes());
        z.extend_from_slice(&sz); // taille compressée
        z.extend_from_slice(&sz); // taille réelle
        z.extend_from_slice(&nl); // longueur du nom
        z.extend_from_slice(&0u16.to_le_bytes()); // champ extra
        z.extend_from_slice(name);
        z.extend_from_slice(data);
        // catalogue central : 46 octets fixes puis le nom.
        let cd_at = z.len();
        z.extend_from_slice(b"PK\x01\x02");
        z.extend_from_slice(&0u16.to_le_bytes()); // version créatrice
        z.extend_from_slice(&0u16.to_le_bytes()); // version nécessaire
        z.extend_from_slice(&0u16.to_le_bytes()); // drapeaux
        z.extend_from_slice(&0u16.to_le_bytes()); // méthode
        z.extend_from_slice(&0u32.to_le_bytes()); // heure + date
        z.extend_from_slice(&crc.to_le_bytes());
        z.extend_from_slice(&sz); // taille compressée
        z.extend_from_slice(&sz); // taille réelle
        z.extend_from_slice(&nl); // longueur du nom
        z.extend_from_slice(&0u16.to_le_bytes()); // champ extra
        z.extend_from_slice(&0u16.to_le_bytes()); // commentaire
        z.extend_from_slice(&0u16.to_le_bytes()); // disque de départ
        z.extend_from_slice(&0u16.to_le_bytes()); // attributs internes
        z.extend_from_slice(&0u32.to_le_bytes()); // attributs externes
        z.extend_from_slice(&0u32.to_le_bytes()); // position de l'entête local : au début
        z.extend_from_slice(name);
        // fin du catalogue (EOCD) : 22 octets.
        z.extend_from_slice(b"PK\x05\x06");
        z.extend_from_slice(&0u16.to_le_bytes()); // numéro du disque
        z.extend_from_slice(&0u16.to_le_bytes()); // disque du catalogue
        z.extend_from_slice(&1u16.to_le_bytes()); // entrées sur ce disque
        z.extend_from_slice(&1u16.to_le_bytes()); // entrées au total
        z.extend_from_slice(&((z.len() - cd_at) as u32).to_le_bytes()); // taille du catalogue
        z.extend_from_slice(&(cd_at as u32).to_le_bytes()); // position du catalogue
        z.extend_from_slice(&0u16.to_le_bytes()); // commentaire

        let got = extract(&z, "bin/ffmpeg.exe").unwrap();
        assert_eq!(got, data);
        assert!(extract(&z, "bin/absent.exe").is_err());
    }

    // Vrai bout en bout : seulement sur le Windows de la CI (réseau ouvert).
    // Télécharge ffmpeg, extrait de l'archive réelle, convertit pour de vrai,
    // et pose puis retire le menu dans le registre. Ignoré ailleurs.
    #[test]
    fn bout_en_bout_sur_windows() {
        if std::env::var("GITHUB_ACTIONS").is_err() {
            return;
        }
        // 1. Téléchargement + extraction depuis la vraie archive ffmpeg.
        install().expect("téléchargement et extraction de ffmpeg");
        assert!(ready(), "ffmpeg absent après installation");
        let ff = path();
        let v = std::process::Command::new(&ff).arg("-version").output().expect("lancer ffmpeg");
        assert!(v.status.success(), "ffmpeg -version a échoué");

        let d = std::env::temp_dir().join("zconv_ci");
        let _ = std::fs::create_dir_all(&d);
        let run = |args: &[&str]| {
            let o = std::process::Command::new(&ff).args(args).output().expect("ffmpeg");
            assert!(o.status.success(), "ffmpeg {:?} : {}", args, String::from_utf8_lossy(&o.stderr));
        };
        let via_convert = |input: &std::path::Path, ext: &str| {
            let out = crate::convert::out_path(input, ext);
            let a = crate::convert::args(input, &out);
            let a: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
            run(&a);
            assert!(out.exists() && std::fs::metadata(&out).unwrap().len() > 0, "sortie .{ext} vide");
        };

        // 2. Image rouge puis conversion png vers jpg par notre logique.
        let png = d.join("in.png");
        run(&["-y", "-f", "lavfi", "-i", "color=c=red:s=16x16:d=1", "-frames:v", "1", png.to_str().unwrap()]);
        via_convert(&png, "jpg");

        // 3. Vidéo avec son puis extraction mp4 vers mp3 (la fonction phare).
        let mp4 = d.join("in.mp4");
        run(&["-y", "-f", "lavfi", "-i", "testsrc=d=1:s=32x32", "-f", "lavfi", "-i", "sine=d=1", "-shortest", mp4.to_str().unwrap()]);
        via_convert(&mp4, "mp3");

        // 4. Menu du clic droit : pose puis retrait dans le registre réel.
        crate::shellmenu::install(&ff).expect("registre install");
        assert!(crate::shellmenu::installed(), "menu absent après install");
        crate::shellmenu::uninstall().expect("registre uninstall");
        assert!(!crate::shellmenu::installed(), "menu encore là après retrait");

        let _ = std::fs::remove_dir_all(&d);
    }
}
