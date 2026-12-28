//! Dropbox : connexion OAuth 2.0 (PKCE S256), jetons chiffrés par DPAPI,
//! envoi de fichiers dans un dossier « Zonshot » et liens partageables (Microsoft Graph pour OneDrive,
//! API Dropbox ici).
//!
//! Dropbox en PKCE est un client public : aucun « app secret » n'est utilisé, ni à l'échange du
//! code ni au renouvellement. Le secret de l'application n'est donc jamais dans le code ni dans le dépôt.
//! Dropbox exige une URI de redirection exacte (pas de port au hasard) : on utilise un port fixe,
//! à déclarer une fois dans la console Dropbox (Redirect URIs : http://localhost:52847).
#![allow(dead_code)]

use std::ffi::c_void;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static LIVE: Mutex<Option<Live>> = Mutex::new(None);
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCryptGenRandom, CryptProtectData, CryptUnprotectData, BCRYPT_USE_SYSTEM_PREFERRED_RNG, CRYPT_INTEGER_BLOB};

// Clé d'application Dropbox (publique : elle identifie l'appli, ce n'est pas un secret).
const APP_KEY: &str = "w8kjqww59be1xdn";
// Port fixe de la boucle locale, à déclarer dans la console Dropbox.
const PORT: u16 = 52847;
const AUTH_HOST: &str = "www.dropbox.com";
const AUTH_PATH: &str = "/oauth2/authorize";
const TOKEN_HOST: &str = "api.dropboxapi.com";
const TOKEN_PATH: &str = "/oauth2/token";
const API_HOST: &str = "api.dropboxapi.com";
const CONTENT_HOST: &str = "content.dropboxapi.com";
const FOLDER: &str = "Zonshot";
// Limite de l'envoi simple Dropbox : 150 Mo.
const MAX_SIMPLE: u64 = 150 * 1024 * 1024;

// --------------------------------------------------------------- erreurs

#[derive(Debug)]
pub enum Err_ {
    Net,
    Auth(String),
    Cancel,
    Store,
    TooBig,
}

impl Err_ {
    pub fn text(&self) -> String {
        match self {
            Err_::Net => "Problème réseau. Vérifie ta connexion.".into(),
            Err_::Auth(s) => format!("Connexion refusée par Dropbox : {s}"),
            Err_::Cancel => "Connexion annulée.".into(),
            Err_::Store => "Impossible d'enregistrer la connexion.".into(),
            Err_::TooBig => "Fichier trop lourd pour être transféré vers Dropbox (max 150 Mo).".into(),
        }
    }
}

type R<T> = Result<T, Err_>;

// --------------------------------------------------------------- jetons

#[derive(Default, Clone)]
pub struct Saved {
    pub refresh: String,
    pub email: String,
}

#[derive(Clone)]
pub struct Live {
    pub access: String,
    pub until: Instant,
    pub saved: Saved,
}

impl Live {
    fn fresh(&self) -> bool {
        self.until > Instant::now() + Duration::from_secs(60)
    }
}

// --------------------------------------------------------------- petits outils

fn b64url(data: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        let take = c.len() + 1;
        for i in 0..take {
            s.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    s
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn random(n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    unsafe {
        let _ = BCryptGenRandom(None, &mut v, BCRYPT_USE_SYSTEM_PREFERRED_RNG);
    }
    v
}

fn pkce() -> (String, String) {
    let verifier = b64url(&random(48));
    let challenge = crate::update::sha256(verifier.as_bytes()).map(|h| b64url(&h)).unwrap_or_default();
    (verifier, challenge)
}

fn json_str(json: &str, key: &str) -> Option<String> {
    let at = json.find(&format!("\"{key}\""))?;
    let rest = &json[at + key.len() + 2..];
    let q = rest.find('"')?;
    let after = &rest[q + 1..];
    let end = after.find('"')?;
    Some(after[..end].replace("\\/", "/"))
}

fn json_num(json: &str, key: &str) -> Option<u64> {
    let at = json.find(&format!("\"{key}\""))?;
    let rest = json[at + key.len() + 2..].trim_start_matches(|c| c == ':' || c == ' ');
    let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// JSON d'une valeur chaîne, échappé en ASCII pur (pour l'en-tête Dropbox-API-Arg, qui doit être ASCII).
fn json_ascii(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7E => {
                for u in c.encode_utf16(&mut [0u16; 2]) {
                    out.push_str(&format!("\\u{:04x}", u));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// --------------------------------------------------------------- réseau

struct H(*mut c_void);
impl Drop for H {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}
fn ok(h: *mut c_void) -> R<H> {
    (!h.is_null()).then_some(H(h)).ok_or(Err_::Net)
}

fn http(verb: PCWSTR, host: &str, path: &str, headers: &str, body: &[u8]) -> R<(u32, String)> {
    unsafe {
        let s = ok(WinHttpOpen(w!("Zonshot/1.0"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0))?;
        let _ = WinHttpSetTimeouts(s.0, 8_000, 8_000, 30_000, 120_000);
        let c = ok(WinHttpConnect(s.0, &HSTRING::from(host), 443, 0))?;
        let r = ok(WinHttpOpenRequest(c.0, verb, &HSTRING::from(path), None, None, std::ptr::null(), WINHTTP_FLAG_SECURE))?;
        let head: Vec<u16> = headers.encode_utf16().collect();
        let hopt = (!head.is_empty()).then_some(head.as_slice());
        WinHttpSendRequest(r.0, hopt, None, 0, body.len() as u32, 0).map_err(|_| Err_::Net)?;
        if !body.is_empty() {
            let mut sent = 0usize;
            while sent < body.len() {
                let mut n = 0u32;
                WinHttpWriteData(r.0, Some(body[sent..].as_ptr() as *const _), (body.len() - sent) as u32, &mut n).map_err(|_| Err_::Net)?;
                if n == 0 {
                    return Err(Err_::Net);
                }
                sent += n as usize;
            }
        }
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).map_err(|_| Err_::Net)?;
        let (mut code, mut len) = (0u32, 4u32);
        WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut code as *mut _ as *mut _), &mut len, std::ptr::null_mut()).map_err(|_| Err_::Net)?;
        let mut out = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            let mut n = 0u32;
            if WinHttpReadData(r.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut n).is_err() || n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n as usize]);
            if out.len() > 4 << 20 {
                break;
            }
        }
        Ok((code, String::from_utf8_lossy(&out).into_owned()))
    }
}

// --------------------------------------------------------------- connexion

pub fn connect() -> Result<(), String> {
    let live = do_connect().map_err(|e| e.text())?;
    *LIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some(live);
    Ok(())
}

pub fn resume_saved() -> Result<(), String> {
    let live = resume().map_err(|e| e.text())?;
    *LIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some(live);
    Ok(())
}

/// Envoie un fichier dans le dossier Zonshot (ou un sous-dossier), renvoie le lien partageable.
pub fn send(path: &Path) -> Result<String, String> {
    send_to(path, "")
}

/// Envoie un fichier dans Zonshot/<sous-dossier> (sous-dossier vide = racine Zonshot).
pub fn send_to(path: &Path, subfolder: &str) -> Result<String, String> {
    if !ready() && is_connected() {
        let _ = resume_saved();
    }
    let mut g = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(live) = g.as_mut() else { return Err("Dropbox n'est pas connecté.".into()) };
    let sent = upload(live, path, subfolder).map_err(|e| e.text())?;
    let saved = live.saved.clone();
    drop(g);
    let _ = store_save(&saved);
    Ok(sent.link)
}

pub fn disconnect() {
    *LIVE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    forget();
}

pub fn ready() -> bool {
    LIVE.lock().map(|g| g.is_some()).unwrap_or(false)
}

fn do_connect() -> R<Live> {
    let listener = TcpListener::bind(("127.0.0.1", PORT)).map_err(|_| Err_::Auth(format!("le port {PORT} est occupé, ferme l'appli qui l'utilise")))?;
    // Slash final inclus : doit correspondre exactement à l'URI déclarée dans la console Dropbox.
    let redirect = format!("http://localhost:{PORT}/");
    let (verifier, challenge) = pkce();
    let state = b64url(&random(12));

    let url = format!(
        "https://{AUTH_HOST}{AUTH_PATH}?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&token_access_type=offline&state={}",
        esc(APP_KEY),
        esc(&redirect),
        challenge,
        state
    );
    if !crate::sys::shell_open(&url) {
        return Err(Err_::Net);
    }

    let code = wait_code(&listener, &state)?;
    let body = format!(
        "code={}&grant_type=authorization_code&client_id={}&code_verifier={}&redirect_uri={}",
        esc(&code),
        esc(APP_KEY),
        esc(&verifier),
        esc(&redirect)
    );
    let (c, reply) = http(w!("POST"), TOKEN_HOST, TOKEN_PATH, "Content-Type: application/x-www-form-urlencoded\r\n", body.as_bytes())?;
    if c != 200 {
        return Err(Err_::Auth(json_str(&reply, "error_description").or_else(|| json_str(&reply, "error")).unwrap_or_else(|| format!("code {c}"))));
    }
    let access = json_str(&reply, "access_token").ok_or(Err_::Auth("pas de jeton".into()))?;
    let refresh = json_str(&reply, "refresh_token").ok_or(Err_::Auth("pas de jeton de renouvellement".into()))?;
    let secs = json_num(&reply, "expires_in").unwrap_or(14400);
    let saved = Saved { refresh, email: String::new() };
    let live = Live { access, until: Instant::now() + Duration::from_secs(secs), saved: saved.clone() };
    store_save(&saved)?;
    Ok(live)
}

fn wait_code(listener: &TcpListener, state: &str) -> R<String> {
    listener.set_nonblocking(true).ok();
    let deadline = Instant::now() + Duration::from_secs(180);
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let line = String::from_utf8_lossy(&buf[..n]);
                let got = line.lines().next().unwrap_or("");
                let page = "<html><body style='font-family:sans-serif;text-align:center;margin-top:80px'><h2>Zonshot</h2><p>C'est bon, tu peux fermer cet onglet et revenir à Zonshot.</p></body></html>";
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len()).as_bytes());
                if let Some(q) = got.split_whitespace().nth(1).and_then(|p| p.split_once('?')).map(|x| x.1) {
                    let pairs: std::collections::HashMap<_, _> = q.split('&').filter_map(|kv| kv.split_once('=')).collect();
                    if let Some(err) = pairs.get("error") {
                        return Err(Err_::Auth(unescape(err)));
                    }
                    if pairs.get("state").copied() != Some(state) {
                        continue;
                    }
                    if let Some(code) = pairs.get("code") {
                        return Ok(unescape(code));
                    }
                }
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(120));
            }
            Err(_) => return Err(Err_::Net),
        }
    }
    Err(Err_::Cancel)
}

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// --------------------------------------------------------------- jeton d'accès

pub fn access(live: &mut Live) -> R<String> {
    if live.fresh() {
        return Ok(live.access.clone());
    }
    // Renouvellement PKCE : pas de code_verifier, pas de secret.
    let body = format!("grant_type=refresh_token&refresh_token={}&client_id={}", esc(&live.saved.refresh), esc(APP_KEY));
    let (c, reply) = http(w!("POST"), TOKEN_HOST, TOKEN_PATH, "Content-Type: application/x-www-form-urlencoded\r\n", body.as_bytes())?;
    if c != 200 {
        return Err(Err_::Auth(json_str(&reply, "error_description").or_else(|| json_str(&reply, "error")).unwrap_or_else(|| format!("code {c}"))));
    }
    live.access = json_str(&reply, "access_token").ok_or(Err_::Auth("renouvellement".into()))?;
    live.until = Instant::now() + Duration::from_secs(json_num(&reply, "expires_in").unwrap_or(14400));
    Ok(live.access.clone())
}

pub fn resume() -> R<Live> {
    let saved = store_load().ok_or(Err_::Store)?;
    let mut live = Live { access: String::new(), until: Instant::now(), saved };
    access(&mut live)?;
    Ok(live)
}

// --------------------------------------------------------------- envoi

pub struct Sent {
    pub id: String,
    pub link: String,
}

/// Envoie un fichier (envoi simple, jusqu'à 150 Mo). `subfolder` vide = racine Zonshot.
pub fn upload(live: &mut Live, path: &Path, subfolder: &str) -> R<Sent> {
    let meta = std::fs::metadata(path).map_err(|_| Err_::Net)?;
    if meta.len() > MAX_SIMPLE {
        return Err(Err_::TooBig);
    }
    let token = access(live)?;
    let bytes = std::fs::read(path).map_err(|_| Err_::Net)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "capture".into());
    let dropbox_path = if subfolder.is_empty() {
        format!("/{FOLDER}/{name}")
    } else {
        format!("/{FOLDER}/{subfolder}/{name}")
    };
    let arg = format!("{{\"path\":{},\"mode\":\"add\",\"autorename\":true,\"mute\":true}}", json_ascii(&dropbox_path));
    let head = format!("Authorization: Bearer {token}\r\nDropbox-API-Arg: {arg}\r\nContent-Type: application/octet-stream\r\n");
    let (c, reply) = http(w!("POST"), CONTENT_HOST, "/2/files/upload", &head, &bytes)?;
    if c != 200 {
        return Err(Err_::Auth(json_str(&reply, "error_summary").unwrap_or_else(|| format!("code {c}"))));
    }
    let id = json_str(&reply, "id").unwrap_or_default();
    // Chemin réel (autorename a pu changer le nom), pour créer le lien.
    let real = json_str(&reply, "path_lower").unwrap_or(dropbox_path);
    let link = shared_link(&token, &real).unwrap_or_else(|| "https://www.dropbox.com/home/Zonshot".into());
    Ok(Sent { id, link })
}

/// Crée (ou retrouve) un lien de partage pour un chemin Dropbox.
fn shared_link(token: &str, path: &str) -> Option<String> {
    let body = format!("{{\"path\":{}}}", json_ascii(path));
    let head = format!("Authorization: Bearer {token}\r\nContent-Type: application/json\r\n");
    let (c, reply) = http(w!("POST"), API_HOST, "/2/sharing/create_shared_link_with_settings", &head, body.as_bytes()).ok()?;
    // 200 : nouveau lien. 409 : un lien existe déjà, il est dans la réponse (champ url).
    if c == 200 || c == 409 {
        return json_str(&reply, "url");
    }
    None
}

// --------------------------------------------------------------- stockage DPAPI

fn store_file() -> PathBuf {
    crate::sys::local_dir().join("dropbox.bin")
}

fn store_save(s: &Saved) -> R<()> {
    let plain = format!("{}\n{}", s.refresh, s.email);
    let enc = dpapi(plain.as_bytes(), true).ok_or(Err_::Store)?;
    let dir = crate::sys::local_dir();
    std::fs::create_dir_all(&dir).map_err(|_| Err_::Store)?;
    std::fs::write(store_file(), enc).map_err(|_| Err_::Store)
}

fn store_load() -> Option<Saved> {
    let enc = std::fs::read(store_file()).ok()?;
    let plain = dpapi(&enc, false)?;
    let text = String::from_utf8_lossy(&plain);
    let mut it = text.split('\n');
    let refresh = it.next()?.to_string();
    if refresh.is_empty() {
        return None;
    }
    Some(Saved {
        refresh,
        email: it.next().unwrap_or("").to_string(),
    })
}

pub fn forget() {
    let _ = std::fs::remove_file(store_file());
}

pub fn is_connected() -> bool {
    store_file().exists()
}

fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    unsafe {
        let mut input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        let done = if protect {
            CryptProtectData(&mut input, None, None, None, None, 0, &mut out)
        } else {
            CryptUnprotectData(&mut input, None, None, None, None, 0, &mut out)
        };
        done.ok()?;
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        Some(v)
    }
}
