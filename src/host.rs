//! Création de liens, sans compte ni clé, avec WinHTTP (le client HTTPS de Windows).
//!
//! L'utilisateur choisit l'hébergeur. S'il est en panne, les autres prennent le relais,
//! et l'interface indique la durée du lien.
use std::ffi::c_void;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Networking::WinHttp::*;

pub struct Host {
    pub name: &'static str,
    server: &'static str,
    path: &'static str,
    field: &'static str,
    extra: &'static [(&'static str, &'static str)],
    link_prefix: &'static str,
    json: bool,
    pub max: usize,
    /// Durée du lien en heures, 0 = permanent.
    pub hours: i64,
}

pub const HOSTS: [Host; 3] = [
    Host {
        name: "Catbox",
        server: "catbox.moe",
        path: "/user/api.php",
        field: "fileToUpload",
        extra: &[("reqtype", "fileupload")],
        link_prefix: "https://files.catbox.moe/",
        json: false,
        max: 200 << 20,
        hours: 0,
    },
    Host {
        name: "Litterbox",
        server: "litterbox.catbox.moe",
        path: "/resources/internals/api.php",
        field: "fileToUpload",
        extra: &[("reqtype", "fileupload"), ("time", "72h")],
        link_prefix: "https://",
        json: false,
        max: 1000 << 20,
        hours: 72,
    },
    Host {
        name: "Uguu",
        server: "uguu.se",
        path: "/upload",
        field: "files[]",
        extra: &[],
        link_prefix: "https://",
        json: true,
        max: 128 << 20,
        hours: 3,
    },
];

/// Morceau d'un envoi. Un fichier est lu au fur et à mesure : il n'entre jamais en entier en mémoire.
pub enum Part<'a> {
    Mem(&'a [u8]),
    /// Fichier, début, longueur.
    File(&'a Path, u64, u64),
}

impl Part<'_> {
    fn len(&self) -> u64 {
        match self {
            Part::Mem(b) => b.len() as u64,
            Part::File(_, _, n) => *n,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum NetError {
    /// Le fichier a changé ou disparu pendant l'envoi.
    File,
    Offline,
    Timeout,
    Status(u32),
    BadReply,
    TooBig,
}

impl Host {
    pub fn takes(&self, size: u64) -> bool {
        size <= self.max as u64
    }
}

impl NetError {
    pub fn text(&self) -> String {
        match self {
            NetError::Offline => "Vérifie ta connexion Internet.".into(),
            NetError::Timeout => "Le serveur met trop de temps à répondre.".into(),
            NetError::Status(429) => "Trop d'envois d'affilée. Attends une minute.".into(),
            NetError::Status(c) => format!("L'hébergeur a refusé l'envoi (code {c})."),
            NetError::BadReply => "L'hébergeur a envoyé une réponse inattendue.".into(),
            NetError::File => "Le fichier a changé ou disparu pendant l'envoi.".into(),
            NetError::TooBig => "Fichier trop lourd. Active le relais dans Paramètres, Liens, ou fais une vidéo plus courte.".into(),
        }
    }
}

struct H(*mut c_void);
impl Drop for H {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn last_error() -> NetError {
    match unsafe { GetLastError().0 } {
        12002 => NetError::Timeout,
        _ => NetError::Offline,
    }
}

fn check(h: *mut c_void) -> Result<H, NetError> {
    if h.is_null() {
        Err(last_error())
    } else {
        Ok(H(h))
    }
}

fn err<T>(r: windows::core::Result<T>) -> Result<T, NetError> {
    r.map_err(|e| if e.code().0 as u32 & 0xFFFF == 12002 { NetError::Timeout } else { NetError::Offline })
}

/// En mode test uniquement, tout part vers un serveur local.
fn route(server: &str) -> (String, u16, bool, String) {
    #[cfg(feature = "e2e")]
    if let Ok(p) = std::env::var("ZONSHOT_TEST_PORT") {
        return ("127.0.0.1".into(), p.parse().unwrap(), false, format!("/{server}"));
    }
    (server.to_string(), 443, true, String::new())
}

/// Les Windows allégés désactivent souvent le service de proxy automatique, et l'envoi échoue
/// alors avant même de commencer. Dans ce cas on refait la demande en connexion directe.
fn request(
    verb: PCWSTR,
    server: &str,
    path: &str,
    content_type: Option<&str>,
    body: &[Part],
    mut progress: impl FnMut(u64),
) -> Result<(u32, String), NetError> {
    let mut started = false;
    let auto = WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY;
    match request_via(auto, verb, server, path, content_type, body, &mut started, &mut progress) {
        Err(NetError::Offline) if !started => {}
        r => return r,
    }
    let direct = WINHTTP_ACCESS_TYPE_NO_PROXY;
    request_via(direct, verb, server, path, content_type, body, &mut started, &mut progress)
}

#[allow(clippy::too_many_arguments)]
fn request_via(
    access: WINHTTP_ACCESS_TYPE,
    verb: PCWSTR,
    server: &str,
    path: &str,
    content_type: Option<&str>,
    body: &[Part],
    started: &mut bool,
    progress: &mut dyn FnMut(u64),
) -> Result<(u32, String), NetError> {
    unsafe {
        let (host, port, tls, prefix) = route(server);
        let s = check(WinHttpOpen(w!("Zonshot/1.0"), access, None, None, 0))?;
        // Après un gros fichier, l'hébergeur met du temps à le ranger avant de répondre.
        let total: u64 = body.iter().map(|b| b.len()).sum();
        err(WinHttpSetTimeouts(s.0, 8_000, 8_000, 60_000, if total > 20 << 20 { 240_000 } else { 45_000 }))?;
        let c = check(WinHttpConnect(s.0, &HSTRING::from(host), port, 0))?;
        let flags = if tls { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let r = check(WinHttpOpenRequest(
            c.0,
            verb,
            &HSTRING::from(format!("{prefix}{path}")),
            None,
            None,
            std::ptr::null(),
            flags,
        ))?;
        let total = u32::try_from(total).map_err(|_| NetError::TooBig)?;
        let head: Option<Vec<u16>> =
            content_type.map(|t| format!("Content-Type: {t}").encode_utf16().collect());
        err(WinHttpSendRequest(r.0, head.as_deref(), None, 0, total, 0))?;
        *started = true;
        let mut sent = 0u64;
        let mut write = |chunk: &[u8]| -> Result<(), NetError> {
            let mut off = 0;
            while off < chunk.len() {
                let mut n = 0u32;
                err(WinHttpWriteData(r.0, Some(chunk[off..].as_ptr() as *const _), (chunk.len() - off) as u32, &mut n))?;
                if n == 0 {
                    return Err(NetError::Offline);
                }
                off += n as usize;
            }
            sent += chunk.len() as u64;
            progress(sent);
            Ok(())
        };
        for part in body {
            match part {
                Part::Mem(b) => b.chunks(32 * 1024).try_for_each(&mut write)?,
                Part::File(p, from, len) => {
                    let mut f = std::fs::File::open(p).map_err(|_| NetError::File)?;
                    f.seek(SeekFrom::Start(*from)).map_err(|_| NetError::File)?;
                    let mut buf = vec![0u8; 64 * 1024];
                    let mut left = *len;
                    while left > 0 {
                        let want = left.min(buf.len() as u64) as usize;
                        let n = f.read(&mut buf[..want]).map_err(|_| NetError::File)?;
                        if n == 0 {
                            return Err(NetError::File);
                        }
                        write(&buf[..n])?;
                        left -= n as u64;
                    }
                }
            }
        }
        err(WinHttpReceiveResponse(r.0, std::ptr::null_mut()))?;
        let (mut code, mut len) = (0u32, 4u32);
        err(WinHttpQueryHeaders(
            r.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut code as *mut _ as *mut _),
            &mut len,
            std::ptr::null_mut(),
        ))?;
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        while out.len() < 64 * 1024 {
            let mut n = 0u32;
            if WinHttpReadData(r.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut n).is_err() || n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n as usize]);
        }
        Ok((code, String::from_utf8_lossy(&out).into_owned()))
    }
}

/// Extrait le lien direct et vérifie qu'il ressemble bien à un lien d'image de cet hébergeur.
fn parse_link(h: &Host, reply: &str) -> Option<String> {
    let url = if h.json {
        let i = reply.find("\"url\"")? + 5;
        let rest = &reply[i..];
        let a = rest.find('"')? + 1;
        let b = rest[a..].find('"')? + a;
        rest[a..b].replace("\\/", "/")
    } else {
        reply.trim().to_string()
    };
    let clean = url.len() < 300 && url.bytes().all(|c| c.is_ascii_graphic() && c != b'"' && c != b'<');
    (clean && url.starts_with(h.link_prefix) && url.len() > h.link_prefix.len() + 3).then_some(url)
}

fn send(h: &Host, name: &str, data: &[Part], progress: &mut dyn FnMut(f32)) -> Result<String, NetError> {
    let size: u64 = data.iter().map(|d| d.len()).sum();
    if !h.takes(size) {
        return Err(NetError::TooBig);
    }
    let mut seed = crate::sys::now_unix() as u64 ^ size << 32 ^ 0x9E37_79B9_7F4A_7C15;
    let mut boundary = String::from("----Zonshot");
    for _ in 0..24 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        boundary.push((b'a' + (seed % 26) as u8) as char);
    }
    let safe: String =
        name.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    let mut head = String::new();
    for (k, v) in h.extra {
        head += &format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n");
    }
    head += &format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{safe}\"\r\nContent-Type: {}\r\n\r\n",
        h.field,
        if name.ends_with(".mp4") { "video/mp4" } else { crate::format::Format::of(std::path::Path::new(name)).map_or("image/png", |f| f.mime()) }
    );
    let tail = format!("\r\n--{boundary}--\r\n");
    let total = (head.len() as u64 + size + tail.len() as u64) as f32;
    let mut body = vec![Part::Mem(head.as_bytes())];
    body.extend(data.iter().map(|d| match d {
        Part::Mem(b) => Part::Mem(b),
        Part::File(p, a, n) => Part::File(p, *a, *n),
    }));
    body.push(Part::Mem(tail.as_bytes()));
    let (code, reply) = request(
        w!("POST"),
        h.server,
        h.path,
        Some(&format!("multipart/form-data; boundary={boundary}")),
        &body,
        |n| progress(n as f32 / total),
    )?;
    if !(200..300).contains(&code) {
        return Err(NetError::Status(code));
    }
    parse_link(h, &reply).ok_or(NetError::BadReply)
}

pub struct Uploaded {
    pub url: String,
    pub host: &'static str,
    pub hours: i64,
}

/// Ordre des essais : l'hébergeur choisi, puis les autres si les relais sont permis.
/// Qui choisit un lien court veut que l'image disparaisse : l'autre lien court passe avant Catbox.
pub fn order(first: usize, fallback: bool) -> Vec<usize> {
    let first = first.min(HOSTS.len() - 1);
    let mut rest: Vec<usize> = (0..HOSTS.len()).filter(|i| fallback && *i != first).collect();
    if HOSTS[first].hours != 0 {
        rest.sort_by_key(|i| HOSTS[*i].hours == 0);
    }
    rest.insert(0, first);
    rest
}

/// Essaie l'hébergeur choisi deux fois, puis les autres si l'option est active.
pub fn upload(name: &str, data: &[Part], first: usize, fallback: bool, mut progress: impl FnMut(f32)) -> Result<Uploaded, NetError> {
    let mut why = None;
    for (n, h) in order(first, fallback).into_iter().map(|i| &HOSTS[i]).enumerate() {
        for attempt in 0..if n == 0 { 2 } else { 1 } {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(800));
            }
            progress(0.0);
            match send(h, name, data, &mut progress) {
                Ok(url) => return Ok(Uploaded { url, host: h.name, hours: h.hours }),
                Err(e) => {
                    let again = matches!(e, NetError::Offline | NetError::Status(500..=599));
                    // Une vraie panne explique mieux l'échec qu'une limite de taille.
                    if why.as_ref().is_none_or(|w| *w == NetError::TooBig) {
                        why = Some(e);
                    }
                    if !again {
                        break;
                    }
                }
            }
        }
    }
    Err(why.unwrap_or(NetError::Offline))
}

/// `Some(false)` : l'image n'existe plus. `None` : impossible à dire (hors ligne, serveur en panne).
pub fn link_alive(url: &str) -> Option<bool> {
    let rest = url.strip_prefix("https://")?;
    let (server, path) = rest.split_at(rest.find('/')?);
    match request(w!("HEAD"), server, path, None, &[], |_| {}) {
        Ok((404 | 410, _)) => Some(false),
        Ok((200..=399, _)) => Some(true),
        _ => None,
    }
}

/// Teste chaque hébergeur sans rien envoyer.
pub fn ping(i: usize) -> bool {
    matches!(request(w!("HEAD"), HOSTS[i].server, "/", None, &[], |_| {}), Ok((200..=499, _)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chosen_host_goes_first() {
        assert_eq!(order(0, true), [0, 1, 2]);
        assert_eq!(order(2, true), [2, 1, 0]);
        assert_eq!(order(1, true), [1, 2, 0]);
        assert_eq!(order(1, false), [1]);
        assert_eq!(order(9, false), [2]);
    }

    #[test]
    fn replies() {
        let [c, l, u] = &HOSTS;
        assert_eq!(parse_link(c, "https://files.catbox.moe/ab12cd.png\n").as_deref(), Some("https://files.catbox.moe/ab12cd.png"));
        assert!(parse_link(c, "<html>erreur</html>").is_none());
        assert!(parse_link(c, "https://autre.site/a.png").is_none());
        assert!(parse_link(c, "").is_none());
        assert!(parse_link(c, "https://files.catbox.moe/ab12cd.mp4").is_some());
        assert!(c.takes(200 << 20) && !c.takes((200 << 20) + 1) && l.takes(900 << 20));
        assert!(parse_link(l, "https://litter.catbox.moe/zz99.png").is_some());
        let j = r#"{"success":true,"files":[{"hash":"x","filename":"a.png","url":"https:\/\/d.uguu.se\/abc.png","size":3}]}"#;
        assert_eq!(parse_link(u, j).as_deref(), Some("https://d.uguu.se/abc.png"));
        assert!(parse_link(u, r#"{"success":false}"#).is_none());
    }
}
