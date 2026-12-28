//! OneDrive : connexion OAuth 2.0 (PKCE S256) via Microsoft Identity Platform,
//! jetons chiffrés par DPAPI, et envoi de fichiers dans un dossier « Zonshot »
//! sur le OneDrive de l'utilisateur (Microsoft Graph).
//!
//! Une appli de bureau Microsoft est un client public : pas de « client secret ».
//! PKCE protège l'échange, l'utilisateur se connecte à SON compte et accepte,
//! et ses jetons restent chiffrés sur sa machine (DPAPI).
#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Le jeton vivant, partagé entre les threads qui envoient des fichiers.
static LIVE: Mutex<Option<Live>> = Mutex::new(None);
use windows::core::{w, PCWSTR};
use crate::cloud::{b64url, dpapi, esc, json_num, json_str, pkce, random, unescape};

// Client public Microsoft (appli de bureau « Zonshot »). L'ID d'application n'est
// pas un secret : il identifie l'appli, rien de plus. Aucun « client secret ».
const CLIENT_ID: &str = "d2c74f19-034c-4ffd-b8d1-a19e7263a6bd";
// Scopes : accès aux fichiers OneDrive + renouvellement hors-ligne.
const SCOPE: &str = "Files.ReadWrite offline_access openid profile";
const AUTH_HOST: &str = "login.microsoftonline.com";
const AUTH_PATH: &str = "/consumers/oauth2/v2.0/authorize";
const TOKEN_HOST: &str = "login.microsoftonline.com";
const TOKEN_PATH: &str = "/consumers/oauth2/v2.0/token";
const API_HOST: &str = "graph.microsoft.com";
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
            Err_::Auth(s) => format!("Connexion refusée par Microsoft : {s}"),
            Err_::Cancel => "Connexion annulée.".into(),
            Err_::Store => "Impossible d'enregistrer la connexion.".into(),
            Err_::TooBig => "Fichier trop lourd pour être transféré vers OneDrive (max 250 Mo).".into(),
        }
    }
}

type R<T> = Result<T, Err_>;

// --------------------------------------------------------------- jetons

/// Ce qu'on garde entre deux sessions, chiffré par DPAPI.
#[derive(Default, Clone)]
pub struct Saved {
    pub refresh: String,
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







// --------------------------------------------------------------- réseau


/// Requête HTTPS avec en-têtes libres. Renvoie (code, corps). Le corps tient en mémoire.
/// Requête HTTPS : délègue au module commun, erreur réseau traduite.
fn http(verb: PCWSTR, host: &str, path: &str, headers: &str, body: &[u8]) -> R<(u32, String)> {
    crate::cloud::http(verb, host, path, headers, body).map_err(|_| Err_::Net)
}

// --------------------------------------------------------------- connexion

/// Connecte le compte Microsoft (ouvre le navigateur, attend l'accord, garde le jeton).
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
    if !ready() && is_connected() {
        let _ = resume_saved();
    }
    let mut g = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(live) = g.as_mut() else { return Err("OneDrive n'est pas connecté.".into()) };
    let sent = upload(live, path).map_err(|e| e.text())?;
    let saved = live.saved.clone();
    drop(g);
    let _ = store_save(&saved);
    Ok(sent.link)
}

/// Oublie la connexion. Le compte Microsoft n'est pas touché.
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
    // Microsoft accepte http://localhost avec n'importe quel port pour un client public.
    let redirect = format!("http://localhost:{port}");
    let (verifier, challenge) = pkce();
    let state = b64url(&random(12));

    let url = format!(
        "https://{AUTH_HOST}{AUTH_PATH}?response_type=code&client_id={}&redirect_uri={}&scope={}&code_challenge={}&code_challenge_method=S256&response_mode=query&prompt=select_account&state={}",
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
        "code={}&client_id={}&code_verifier={}&grant_type=authorization_code&redirect_uri={}&scope={}",
        esc(&code),
        esc(CLIENT_ID),
        esc(&verifier),
        esc(&redirect),
        esc(SCOPE)
    );
    let (c, reply) = http(w!("POST"), TOKEN_HOST, TOKEN_PATH, "Content-Type: application/x-www-form-urlencoded\r\n", body.as_bytes())?;
    if c != 200 {
        return Err(Err_::Auth(json_str(&reply, "error_description").or_else(|| json_str(&reply, "error")).unwrap_or_else(|| format!("code {c}"))));
    }
    let access = json_str(&reply, "access_token").ok_or(Err_::Auth("pas de jeton".into()))?;
    let refresh = json_str(&reply, "refresh_token").ok_or(Err_::Auth("pas de jeton de renouvellement".into()))?;
    let secs = json_num(&reply, "expires_in").unwrap_or(3600);
    let saved = Saved { refresh, email: String::new() };
    let live = Live { access, until: Instant::now() + Duration::from_secs(secs), saved: saved.clone() };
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


// --------------------------------------------------------------- jeton d'accès

/// Donne un jeton d'accès valide, en le renouvelant si besoin.
pub fn access(live: &mut Live) -> R<String> {
    if live.fresh() {
        return Ok(live.access.clone());
    }
    let body = format!(
        "client_id={}&refresh_token={}&grant_type=refresh_token&scope={}",
        esc(CLIENT_ID),
        esc(&live.saved.refresh),
        esc(SCOPE)
    );
    let (c, reply) = http(w!("POST"), TOKEN_HOST, TOKEN_PATH, "Content-Type: application/x-www-form-urlencoded\r\n", body.as_bytes())?;
    if c != 200 {
        return Err(Err_::Auth(json_str(&reply, "error_description").or_else(|| json_str(&reply, "error")).unwrap_or_else(|| format!("code {c}"))));
    }
    live.access = json_str(&reply, "access_token").ok_or(Err_::Auth("renouvellement".into()))?;
    live.until = Instant::now() + Duration::from_secs(json_num(&reply, "expires_in").unwrap_or(3600));
    // Microsoft fait tourner le jeton de renouvellement : on garde le nouveau.
    if let Some(nr) = json_str(&reply, "refresh_token") {
        if !nr.is_empty() && nr != live.saved.refresh {
            live.saved.refresh = nr;
            let _ = store_save(&live.saved);
        }
    }
    Ok(live.access.clone())
}

/// Recharge la connexion gardée sur disque et renouvelle le jeton d'accès.
pub fn resume() -> R<Live> {
    let saved = store_load().ok_or(Err_::Store)?;
    let mut live = Live { access: String::new(), until: Instant::now(), saved };
    access(&mut live)?;
    Ok(live)
}

// --------------------------------------------------------------- envoi

/// Résultat d'un envoi : l'identifiant du fichier et son lien dans OneDrive.
pub struct Sent {
    pub id: String,
    pub link: String,
}

/// Envoie un fichier dans le dossier Zonshot. Le jeton est renouvelé si besoin.
/// L'adressage par chemin de Graph crée le dossier Zonshot au besoin.
pub fn upload(live: &mut Live, path: &Path) -> R<Sent> {
    // Envoi simple Graph : jusqu'à 250 Mo. Au-delà, on refuse proprement plutôt que de saturer la mémoire.
    if std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) > 250 * 1024 * 1024 {
        return Err(Err_::TooBig);
    }
    let token = access(live)?;
    let bytes = std::fs::read(path).map_err(|_| Err_::Net)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "capture".into());
    let mime = mime_of(path);
    // PUT simple (jusqu'à 250 Mo) : /me/drive/root:/Zonshot/<nom>:/content
    let api = format!("/v1.0/me/drive/root:/{}/{}:/content", esc(FOLDER), esc(&name));
    let head = format!("Authorization: Bearer {token}\r\nContent-Type: {mime}\r\n");
    let (c, reply) = http(w!("PUT"), API_HOST, &api, &head, &bytes)?;
    if c != 200 && c != 201 {
        return Err(Err_::Auth(json_str(&reply, "message").unwrap_or_else(|| format!("code {c}"))));
    }
    let id = json_str(&reply, "id").unwrap_or_default();
    let link = json_str(&reply, "webUrl").unwrap_or_else(|| "https://onedrive.live.com".into());
    Ok(Sent { id, link })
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
    crate::sys::local_dir().join("onedrive.bin")
}

/// Chiffre et range la connexion. DPAPI la lie au compte Windows : illisible ailleurs.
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

/// Supprime la connexion gardée. Le compte Microsoft n'est pas touché.
pub fn forget() {
    let _ = std::fs::remove_file(store_file());
}

pub fn is_connected() -> bool {
    store_file().exists()
}

