//! Dropbox : connexion OAuth 2.0 (PKCE S256), jetons chiffrés par DPAPI,
//! envoi de fichiers dans un dossier « Zonshot » et liens partageables (Microsoft Graph pour OneDrive,
//! API Dropbox ici).
//!
//! Dropbox en PKCE est un client public : aucun « app secret » n'est utilisé, ni à l'échange du
//! code ni au renouvellement. Le secret de l'application n'est donc jamais dans le code ni dans le dépôt.
//! Dropbox exige une URI de redirection exacte (pas de port au hasard) : on utilise un port fixe,
//! à déclarer une fois dans la console Dropbox (Redirect URIs : http://localhost:52847).
#![allow(dead_code)]

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static LIVE: Mutex<Option<Live>> = Mutex::new(None);
use windows::core::{w, PCWSTR};
use crate::cloud::{b64url, dpapi, esc, json_num, json_str, pkce, random};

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
    Upload(String),
}

impl Err_ {
    pub fn text(&self) -> String {
        match self {
            Err_::Net => "Problème réseau. Vérifie ta connexion.".into(),
            Err_::Auth(s) => format!("Connexion refusée par Dropbox : {s}"),
            Err_::Cancel => "Connexion annulée.".into(),
            Err_::Store => "Impossible d'enregistrer la connexion.".into(),
            Err_::TooBig => "Fichier trop volumineux pour être transféré vers Dropbox.".into(),
            Err_::Upload(s) => s.clone(),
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


/// Requête HTTPS : délègue au module commun, erreur réseau traduite.
fn http(verb: PCWSTR, host: &str, path: &str, headers: &str, body: &[u8]) -> R<(u32, String)> {
    crate::cloud::http(verb, host, path, headers, body).map_err(|_| Err_::Net)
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
    crate::cloud::wait_code(listener, state).map_err(|e| e.map_or(Err_::Cancel, Err_::Auth))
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
    if meta.len() > 350 * 1024 * 1024 * 1024 {
        return Err(Err_::TooBig);
    }
    let token = access(live)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "capture".into());
    let dropbox_path = if subfolder.is_empty() {
        format!("/{FOLDER}/{name}")
    } else {
        format!("/{FOLDER}/{subfolder}/{name}")
    };
    let arg = format!("{{\"path\":{},\"mode\":\"add\",\"autorename\":true,\"mute\":true}}", json_ascii(&dropbox_path));
    if meta.len() > 8 * 1024 * 1024 {
        let head = format!("Authorization: Bearer {token}\r\nDropbox-API-Arg: {{\"close\":false}}\r\nContent-Type: application/octet-stream\r\n");
        let (code, reply) = http(w!("POST"), CONTENT_HOST, "/2/files/upload_session/start", &head, &[])?;
        if code != 200 { return Err(Err_::Upload(crate::cloud::upload_error("Dropbox", code, &reply))); }
        let session = json_str(&reply, "session_id").ok_or(Err_::Net)?;
        let mut final_reply = None;
        for part in crate::cloud::chunks(path, 8 * 1024 * 1024).map_err(|_| Err_::Net)? {
            let (offset, total, bytes) = part.map_err(|_| Err_::Net)?;
            let last = offset + bytes.len() as u64 == total;
            let cursor = format!("{{\"session_id\":{},\"offset\":{offset}}}", json_ascii(&session));
            let arg = if last { format!("{{\"cursor\":{cursor},\"commit\":{arg}}}") } else { format!("{{\"cursor\":{cursor},\"close\":false}}") };
            let head = format!("Authorization: Bearer {token}\r\nDropbox-API-Arg: {arg}\r\nContent-Type: application/octet-stream\r\n");
            crate::transfers::chunk(offset, total);
            let route = if last { "/2/files/upload_session/finish" } else { "/2/files/upload_session/append_v2" };
            let (code, reply) = crate::cloud::http(w!("POST"), CONTENT_HOST, route, &head, &bytes).map_err(|_| Err_::Net)?;
            if code != 200 { return Err(Err_::Upload(crate::cloud::upload_error("Dropbox", code, &reply))); }
            if last { final_reply = Some(reply); }
        }
        let reply = final_reply.ok_or(Err_::Net)?;
        let id = json_str(&reply, "id").unwrap_or_default();
        let real = json_str(&reply, "path_lower").unwrap_or(dropbox_path);
        let link = shared_link(&token, &real).unwrap_or_else(|| "https://www.dropbox.com/home/Zonshot".into());
        return Ok(Sent { id, link });
    }
    let head = format!("Authorization: Bearer {token}\r\nDropbox-API-Arg: {arg}\r\nContent-Type: application/octet-stream\r\n");
    let (c, reply) = crate::cloud::upload_file(w!("POST"), CONTENT_HOST, "/2/files/upload", &head,path,&[],&[],MAX_SIMPLE).map_err(|_|Err_::Net)?;
    if c != 200 {
        return Err(Err_::Upload(crate::cloud::upload_error("Dropbox", c, &reply)));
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
