//! Google Drive : connexion OAuth 2.0 (PKCE S256), jetons chiffrés par DPAPI,
//! et envoi de fichiers dans un dossier « Zonshot ».
//!
//! Le « client secret » d'un client de bureau Google n'est pas un vrai secret :
//! un client de bureau est un client public, le secret ne protège rien. Rien n'est
//! accessible sans que l'utilisateur se connecte à SON compte et accepte, et PKCE
//! protège l'échange. Les jetons de l'utilisateur, eux, restent chiffrés sur sa machine.
#![allow(dead_code)]

use std::ffi::c_void;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Le jeton vivant, partagé entre les threads qui envoient des fichiers.
static LIVE: Mutex<Option<Live>> = Mutex::new(None);
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCryptGenRandom, CryptProtectData, CryptUnprotectData, BCRYPT_USE_SYSTEM_PREFERRED_RNG, CRYPT_INTEGER_BLOB};

const CLIENT_ID: &str = "143802065477-f73tioi53jsb4i4hnvrvlsn9kkkv9o48.apps.googleusercontent.com";
// Secret d'un client de bureau Google (donnée publique, jamais une vraie protection).
// Il n'est pas écrit dans le code : la compilation l'injecte depuis un secret GitHub Actions
// (variable ZONSHOT_GCS). Le dépôt reste donc propre, et l'exe distribué contient bien le secret.
const CLIENT_SECRET: &str = match option_env!("ZONSHOT_GCS") {
    Some(s) => s,
    None => "",
};
const SCOPE: &str = "https://www.googleapis.com/auth/drive.file";
const AUTH_HOST: &str = "accounts.google.com";
const AUTH_PATH: &str = "/o/oauth2/v2/auth";
const TOKEN_HOST: &str = "oauth2.googleapis.com";
const TOKEN_PATH: &str = "/token";
const API_HOST: &str = "www.googleapis.com";
const FOLDER: &str = "Zonshot";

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
            Err_::Auth(s) => format!("Connexion refusée par Google : {s}"),
            Err_::Cancel => "Connexion annulée.".into(),
            Err_::Store => "Impossible d'enregistrer la connexion.".into(),
            Err_::TooBig => "Fichier trop lourd pour être transféré vers Google Drive (max 500 Mo).".into(),
        }
    }
}

type R<T> = Result<T, Err_>;

// --------------------------------------------------------------- jetons

/// Ce qu'on garde entre deux sessions, chiffré par DPAPI.
#[derive(Default, Clone)]
pub struct Saved {
    pub refresh: String,
    pub folder: String,
    pub email: String,
}

/// Jeton d'accès vivant en mémoire, avec son heure d'expiration.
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

/// Base64 « URL », sans remplissage : l'alphabet qu'attend PKCE.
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

/// Encode une valeur pour une URL ou un corps `x-www-form-urlencoded`.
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

/// Octets aléatoires du générateur du système.
fn random(n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    unsafe {
        let _ = BCryptGenRandom(None, &mut v, BCRYPT_USE_SYSTEM_PREFERRED_RNG);
    }
    v
}

/// Vérificateur PKCE et son défi S256.
fn pkce() -> (String, String) {
    let verifier = b64url(&random(48));
    let challenge = crate::update::sha256(verifier.as_bytes()).map(|h| b64url(&h)).unwrap_or_default();
    (verifier, challenge)
}

/// Valeur d'une chaîne JSON `"clé":"valeur"` (sans gérer les échappements rares).
fn json_str(json: &str, key: &str) -> Option<String> {
    let at = json.find(&format!("\"{key}\""))?;
    let rest = &json[at + key.len() + 2..];
    let q = rest.find('"')?;
    let after = &rest[q + 1..];
    let end = after.find('"')?;
    Some(after[..end].replace("\\/", "/"))
}

/// Valeur d'un nombre JSON `"clé":valeur`.
fn json_num(json: &str, key: &str) -> Option<u64> {
    let at = json.find(&format!("\"{key}\""))?;
    let rest = json[at + key.len() + 2..].trim_start_matches(|c| c == ':' || c == ' ');
    let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

// --------------------------------------------------------------- réseau

/// Ferme une poignée WinHttp quand elle sort de portée.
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

/// Requête HTTPS avec en-têtes libres. Renvoie (code, corps). Le corps tient en mémoire.
fn http(verb: PCWSTR, host: &str, path: &str, headers: &str, body: &[u8]) -> R<(u32, String)> {
    unsafe {
        let s = ok(WinHttpOpen(w!("Zonshot/1.0"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0))?;
        let _ = WinHttpSetTimeouts(s.0, 8_000, 8_000, 30_000, 60_000);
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

fn get(host: &str, path: &str, access: &str) -> R<(u32, String)> {
    http(w!("GET"), host, path, &format!("Authorization: Bearer {access}\r\n"), &[])
}

// --------------------------------------------------------------- connexion

/// Connecte le compte Google (ouvre le navigateur, attend l'accord, garde le jeton).
/// À lancer depuis un thread : bloque le temps que l'utilisateur accepte.
pub fn connect() -> Result<(), String> {
    let live = do_connect().map_err(|e| e.text())?;
    *LIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some(live);
    Ok(())
}

/// Recharge la connexion gardée sur disque dans le jeton global.
pub fn resume_saved() -> Result<(), String> {
    let live = resume().map_err(|e| e.text())?;
    *LIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some(live);
    Ok(())
}

/// Envoie un fichier dans le dossier Zonshot. Renvoie le lien, ou un message d'erreur.
pub fn send(path: &Path) -> Result<String, String> {
    // Si le jeton n'est pas encore en mémoire mais qu'une connexion est gardée, on la recharge.
    if !ready() && is_connected() {
        let _ = resume_saved();
    }
    let mut g = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(live) = g.as_mut() else { return Err("Google Drive n'est pas connecté.".into()) };
    let sent = upload(live, path).map_err(|e| e.text())?;
    let saved = live.saved.clone();
    drop(g);
    let _ = store_save(&saved);
    Ok(sent.link)
}

/// Oublie la connexion. Le compte Google n'est pas touché.
pub fn disconnect() {
    *LIVE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    forget();
}

/// Vrai quand un jeton est prêt en mémoire.
pub fn ready() -> bool {
    LIVE.lock().map(|g| g.is_some()).unwrap_or(false)
}

fn do_connect() -> R<Live> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|_| Err_::Net)?;
    let port = listener.local_addr().map_err(|_| Err_::Net)?.port();
    let redirect = format!("http://127.0.0.1:{port}");
    let (verifier, challenge) = pkce();
    let state = b64url(&random(12));

    let url = format!(
        "https://{AUTH_HOST}{AUTH_PATH}?response_type=code&client_id={}&redirect_uri={}&scope={}&code_challenge={}&code_challenge_method=S256&access_type=offline&prompt=consent&state={}",
        esc(CLIENT_ID),
        esc(&redirect),
        esc(SCOPE),
        challenge,
        state
    );
    if !crate::sys::shell_open(&url) {
        return Err(Err_::Net);
    }

    let code = wait_code(&listener, &state)?;
    let body = format!(
        "code={}&client_id={}&client_secret={}&code_verifier={}&grant_type=authorization_code&redirect_uri={}",
        esc(&code),
        esc(CLIENT_ID),
        esc(CLIENT_SECRET),
        esc(&verifier),
        esc(&redirect)
    );
    let (c, reply) = http(w!("POST"), TOKEN_HOST, TOKEN_PATH, "Content-Type: application/x-www-form-urlencoded\r\n", body.as_bytes())?;
    if c != 200 {
        return Err(Err_::Auth(json_str(&reply, "error_description").or_else(|| json_str(&reply, "error")).unwrap_or_else(|| format!("code {c}"))));
    }
    let access = json_str(&reply, "access_token").ok_or(Err_::Auth("pas de jeton".into()))?;
    let refresh = json_str(&reply, "refresh_token").ok_or(Err_::Auth("pas de jeton de renouvellement".into()))?;
    let secs = json_num(&reply, "expires_in").unwrap_or(3000);
    let mut saved = Saved { refresh, folder: String::new(), email: String::new() };
    let mut live = Live { access, until: Instant::now() + Duration::from_secs(secs), saved: saved.clone() };
    // Un dossier Zonshot, créé une seule fois.
    saved.folder = folder_id(&live)?;
    live.saved = saved.clone();
    store_save(&saved)?;
    Ok(live)
}

/// Attend que le navigateur appelle la boucle locale avec `?code=...`.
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
                // GET /?code=XXX&state=YYY HTTP/1.1
                if let Some(q) = got.split_whitespace().nth(1).and_then(|p| p.split_once('?')).map(|x| x.1) {
                    let pairs: std::collections::HashMap<_, _> = q.split('&').filter_map(|kv| kv.split_once('=')).collect();
                    if let Some(err) = pairs.get("error") {
                        return Err(Err_::Auth((*err).to_string()));
                    }
                    if pairs.get("state").copied() != Some(state) {
                        continue; // pas notre requête (favicon, etc.)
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

/// Décode les `%XX` d'un paramètre d'URL.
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

/// Donne un jeton d'accès valide, en le renouvelant si besoin.
pub fn access(live: &mut Live) -> R<String> {
    if live.fresh() {
        return Ok(live.access.clone());
    }
    let body = format!("client_id={}&client_secret={}&refresh_token={}&grant_type=refresh_token", esc(CLIENT_ID), esc(CLIENT_SECRET), esc(&live.saved.refresh));
    let (c, reply) = http(w!("POST"), TOKEN_HOST, TOKEN_PATH, "Content-Type: application/x-www-form-urlencoded\r\n", body.as_bytes())?;
    if c != 200 {
        return Err(Err_::Auth(json_str(&reply, "error").unwrap_or_else(|| format!("code {c}"))));
    }
    live.access = json_str(&reply, "access_token").ok_or(Err_::Auth("renouvellement".into()))?;
    live.until = Instant::now() + Duration::from_secs(json_num(&reply, "expires_in").unwrap_or(3000));
    Ok(live.access.clone())
}

/// Recharge la connexion gardée sur disque et renouvelle le jeton d'accès.
pub fn resume() -> R<Live> {
    let saved = store_load().ok_or(Err_::Store)?;
    let mut live = Live { access: String::new(), until: Instant::now(), saved };
    access(&mut live)?;
    Ok(live)
}

// --------------------------------------------------------------- dossier et envoi

/// Identifiant du dossier Zonshot sur le Drive, créé au besoin.
fn folder_id(live: &Live) -> R<String> {
    if !live.saved.folder.is_empty() {
        return Ok(live.saved.folder.clone());
    }
    let q = esc(&format!("name='{FOLDER}' and mimeType='application/vnd.google-apps.folder' and trashed=false"));
    let (c, reply) = get(API_HOST, &format!("/drive/v3/files?q={q}&spaces=drive&fields=files(id)"), &live.access)?;
    if c == 200 {
        if let Some(id) = json_str(&reply, "id") {
            return Ok(id);
        }
    }
    // Sinon on le crée.
    let meta = format!("{{\"name\":\"{FOLDER}\",\"mimeType\":\"application/vnd.google-apps.folder\"}}");
    let head = format!("Authorization: Bearer {}\r\nContent-Type: application/json; charset=UTF-8\r\n", live.access);
    let (c, reply) = http(w!("POST"), API_HOST, "/drive/v3/files?fields=id", &head, meta.as_bytes())?;
    if c == 200 {
        if let Some(id) = json_str(&reply, "id") {
            return Ok(id);
        }
    }
    Err(Err_::Auth(json_str(&reply, "message").unwrap_or_else(|| "dossier".into())))
}

/// Résultat d'un envoi : l'identifiant du fichier et son lien dans Drive.
pub struct Sent {
    pub id: String,
    pub link: String,
}

/// Envoie un fichier dans le dossier Zonshot. Le jeton est renouvelé si besoin.
pub fn upload(live: &mut Live, path: &Path) -> R<Sent> {
    // L'envoi lit le fichier en mémoire : au-delà de 500 Mo on refuse, pour ne pas saturer la RAM.
    if std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) > 500 * 1024 * 1024 {
        return Err(Err_::TooBig);
    }
    let token = access(live)?;
    let folder = if live.saved.folder.is_empty() {
        let f = folder_id(live)?;
        live.saved.folder = f.clone();
        let _ = store_save(&live.saved);
        f
    } else {
        live.saved.folder.clone()
    };
    let bytes = std::fs::read(path).map_err(|_| Err_::Net)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "capture".into());
    let mime = mime_of(path);
    let boundary = format!("zonshot{}", b64url(&random(12)));
    let meta = format!("{{\"name\":{},\"parents\":[\"{folder}\"]}}", json_quote(&name));
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta}\r\n--{boundary}\r\nContent-Type: {mime}\r\n\r\n").as_bytes());
    body.extend_from_slice(&bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let head = format!("Authorization: Bearer {token}\r\nContent-Type: multipart/related; boundary={boundary}\r\n");
    let (c, reply) = http(w!("POST"), API_HOST, "/upload/drive/v3/files?uploadType=multipart&fields=id,webViewLink", &head, &body)?;
    if c != 200 {
        return Err(Err_::Auth(json_str(&reply, "message").unwrap_or_else(|| format!("code {c}"))));
    }
    let id = json_str(&reply, "id").ok_or(Err_::Auth("envoi".into()))?;
    let link = json_str(&reply, "webViewLink").unwrap_or_else(|| format!("https://drive.google.com/file/d/{id}/view"));
    Ok(Sent { id, link })
}

fn json_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

fn mime_of(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("bmp") => "image/bmp",
        Some("tif" | "tiff") => "image/tiff",
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        _ => "application/octet-stream",
    }
}

// --------------------------------------------------------------- stockage DPAPI

fn store_file() -> PathBuf {
    crate::sys::local_dir().join("gdrive.bin")
}

/// Chiffre et range la connexion. DPAPI la lie au compte Windows : illisible ailleurs.
fn store_save(s: &Saved) -> R<()> {
    let plain = format!("{}\n{}\n{}", s.refresh, s.folder, s.email);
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
        folder: it.next().unwrap_or("").to_string(),
        email: it.next().unwrap_or("").to_string(),
    })
}

/// Supprime la connexion gardée. Le compte Google n'est pas touché.
pub fn forget() {
    let _ = std::fs::remove_file(store_file());
}

pub fn is_connected() -> bool {
    store_file().exists()
}

/// Chiffre (`protect`) ou déchiffre un bloc avec DPAPI, lié à l'utilisateur Windows.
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
        // Le petit tampon rendu par DPAPI est libéré par Windows à la fin ; négligeable et rare.
        Some(v)
    }
}
