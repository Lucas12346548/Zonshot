//! Outils communs aux services cloud (Google Drive, OneDrive, Dropbox) :
//! encodage, PKCE, requêtes HTTPS (WinHttp), petit lecteur JSON et chiffrement DPAPI.
//! Ces fonctions étaient copiées à l'identique dans chaque module ; elles vivent ici une seule fois.
#![allow(dead_code)]

use std::ffi::c_void;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCryptGenRandom, CryptProtectData, CryptUnprotectData, BCRYPT_USE_SYSTEM_PREFERRED_RNG, CRYPT_INTEGER_BLOB};

/// Base64 « URL », sans remplissage : l'alphabet qu'attend PKCE.
pub fn b64url(data: &[u8]) -> String {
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
pub fn esc(s: &str) -> String {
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
pub fn random(n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    unsafe {
        let _ = BCryptGenRandom(None, &mut v, BCRYPT_USE_SYSTEM_PREFERRED_RNG);
    }
    v
}

/// Vérificateur PKCE et son défi S256.
pub fn pkce() -> (String, String) {
    let verifier = b64url(&random(48));
    let challenge = crate::update::sha256(verifier.as_bytes()).map(|h| b64url(&h)).unwrap_or_default();
    (verifier, challenge)
}

/// Valeur d'une chaîne JSON `"clé":"valeur"` (sans gérer les échappements rares).
pub fn json_str(json: &str, key: &str) -> Option<String> {
    let at = json.find(&format!("\"{key}\""))?;
    let rest = &json[at + key.len() + 2..];
    let q = rest.find('"')?;
    let after = &rest[q + 1..];
    let end = after.find('"')?;
    Some(after[..end].replace("\\/", "/"))
}

/// Valeur d'un nombre JSON `"clé":valeur`.
pub fn json_num(json: &str, key: &str) -> Option<u64> {
    let at = json.find(&format!("\"{key}\""))?;
    let rest = json[at + key.len() + 2..].trim_start_matches(|c| c == ':' || c == ' ');
    let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// Décode les `%XX` d'un paramètre d'URL.
pub fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            // Sur les octets : couper le texte au milieu d'un accent arrêterait Zonshot.
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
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

/// Attend que le navigateur rappelle Zonshot après la connexion. `Err(Some)` : refusée. `Err(None)` : annulée.
pub fn wait_code(listener: &std::net::TcpListener, state: &str) -> Result<String, Option<String>> {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};
    listener.set_nonblocking(true).map_err(|_| None)?;
    let end = Instant::now() + Duration::from_secs(180);
    while Instant::now() < end {
        let Ok((mut s, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(120));
            continue;
        };
        // Les navigateurs ouvrent parfois une connexion d'avance, sans rien dire : on ne l'attend pas longtemps.
        let _ = s.set_nonblocking(false);
        let _ = s.set_read_timeout(Some(Duration::from_millis(1500)));
        let _ = s.set_write_timeout(Some(Duration::from_millis(1500)));
        let mut buf = [0u8; 4096];
        let n = s.read(&mut buf).unwrap_or(0);
        let answer = read_back(&String::from_utf8_lossy(&buf[..n]), state);
        let text = match &answer {
            Some(Ok(_)) => "C'est bon, tu peux fermer cet onglet et revenir à Zonshot.",
            Some(Err(_)) => "Connexion refusée. Tu peux fermer cet onglet.",
            None => "",
        };
        let page = format!("<html><body style='font-family:sans-serif;text-align:center;margin-top:80px'><h2>Zonshot</h2><p>{text}</p></body></html>");
        let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len()).as_bytes());
        match answer {
            Some(Ok(c)) => return Ok(c),
            Some(Err(e)) => return Err(Some(e)),
            None => {}
        }
    }
    Err(None)
}

/// Lit `GET /?code=…&state=…`. Sans le bon `state`, ce n'est pas notre connexion : n'importe quel site peut
/// appeler cette adresse, même pour faire croire à une erreur.
fn read_back(req: &str, state: &str) -> Option<Result<String, String>> {
    let q = req.lines().next()?.split_whitespace().nth(1)?.split_once('?')?.1;
    let get = |k: &str| q.split('&').filter_map(|p| p.split_once('=')).find(|p| p.0 == k).map(|p| p.1);
    if get("state").map(unescape).as_deref() != Some(state) {
        return None;
    }
    if let Some(e) = get("error") {
        return Some(Err(unescape(e)));
    }
    get("code").map(|c| Ok(unescape(c)))
}

/// Ferme une poignée WinHttp quand elle sort de portée.
struct H(*mut c_void);
impl Drop for H {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}
fn ok(h: *mut c_void) -> Result<H, ()> {
    (!h.is_null()).then_some(H(h)).ok_or(())
}

/// Requête HTTPS avec en-têtes libres. Renvoie (code, corps), ou `Err(())` en cas d'erreur réseau.
/// Le corps de la réponse tient en mémoire (coupé à 4 Mo).
pub fn http(verb: PCWSTR, host: &str, path: &str, headers: &str, body: &[u8]) -> Result<(u32, String), ()> {
    request(verb,host,path,headers,body,body.len() as u64,None,false)
}

/// Les sessions Google utilisent 308 pour signaler un envoi incomplet.
pub fn http_upload_chunk(verb: PCWSTR, host: &str, path: &str, headers: &str, body: &[u8]) -> Result<(u32, String), ()> {
    request(verb,host,path,headers,body,body.len() as u64,None,true)
}

/// Récupère aussi l'adresse de session retournée par Google Drive.
pub fn http_location(verb: PCWSTR, host: &str, path: &str, headers: &str, body: &[u8]) -> Result<(u32, String, String), ()> {
    let mut location = String::new();
    let (code, reply) = request(verb, host, path, headers, body, body.len() as u64, Some(&mut location), false)?;
    Ok((code, reply, location))
}

/// Lit les gros fichiers par fragments de taille fixe.
pub struct Chunks {
    file: std::fs::File,
    size: u64,
    offset: u64,
    chunk: usize,
}
pub fn chunks(path: &std::path::Path, chunk: usize) -> std::io::Result<Chunks> {
    let file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    Ok(Chunks { file, size, offset: 0, chunk: chunk.max(1) })
}
impl Iterator for Chunks {
    type Item = std::io::Result<(u64, u64, Vec<u8>)>;
    fn next(&mut self) -> Option<Self::Item> {
        use std::io::Read;
        if self.offset >= self.size { return None; }
        let n = (self.size - self.offset).min(self.chunk as u64) as usize;
        let mut bytes = vec![0; n];
        let offset = self.offset;
        self.offset = self.size.min(self.offset + n as u64);
        Some(self.file.read_exact(&mut bytes).map(|_| (offset, self.size, bytes)))
    }
}

/// Accepte uniquement une URL HTTPS de session fournie par le service attendu.
pub fn session_url(url: &str, domains: &[&str]) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    let host = host.to_ascii_lowercase();
    if !domains.iter().any(|d| host == *d || host.ends_with(&format!(".{d}"))) { return None; }
    if !host.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-') || path.contains(['\r', '\n']) { return None; }
    Some((host, format!("/{path}")))
}

pub fn upload_error(service: &str, code: u32, reply: &str) -> String {
    let s = reply.to_ascii_lowercase();
    let size_rejected = code == 413 || ["filetoolarge", "filetoobig", "too_large", "too large", "filesizelimitexceeded", "maximum file size", "maxfilesizeexceeded", "file_size_exceeded", "request entity too large"].iter().any(|v| s.contains(v))
        || ((s.contains("file size") || s.contains("file_size")) && (s.contains("exceed") || s.contains("limit")));
    if size_rejected {
        return format!("Fichier trop volumineux pour être transféré vers {service}.");
    }
    if code == 507 || ["storagequotaexceeded", "insufficient_space", "insufficientstorage", "quotalimitreached", "insufficient storage", "not_enough_space"].iter().any(|v| s.contains(v)) {
        return format!("Espace insuffisant sur {service}. Libère de la place puis réessaie.");
    }
    let detail = serde_json::from_str::<serde_json::Value>(reply).ok().and_then(|v| {
        v.pointer("/error/message").or_else(|| v.get("error_summary")).or_else(|| v.get("message"))
            .and_then(|s| s.as_str()).map(str::to_owned)
    });
    format!("Transfert vers {service} refusé (code {code}){}", detail.map(|s| format!(" : {s}")).unwrap_or_default())
}

pub fn upload_file(verb:PCWSTR, host:&str, route:&str, headers:&str, path:&std::path::Path, prefix:&[u8], suffix:&[u8], limit:u64)->Result<(u32,String),()> {
    use std::io::Read;
    let file=std::fs::File::open(path).map_err(|_|())?;
    let size=file.metadata().map_err(|_|())?.len();
    if size>limit{return Err(())}
    crate::transfers::begin(prefix.len() as u64,size);
    let body=prefix.chain(file.take(size)).chain(suffix);
    request(verb,host,route,headers,body,prefix.len() as u64+size+suffix.len() as u64,None,false)
}

fn pump(mut body:impl std::io::Read, size:u64,mut write:impl FnMut(&[u8])->Result<usize,()>)->Result<(),()> {
    let mut buffer=vec![0;size.min(128*1024) as usize];
    let mut sent=0;
    while sent<size {
        let n=(size-sent).min(buffer.len() as u64) as usize;
        body.read_exact(&mut buffer[..n]).map_err(|_|())?;
        let mut at=0;
        while at<n {
            let count=write(&buffer[at..n])?;
            if count==0 || count>n-at{return Err(())}
            at+=count;sent+=count as u64;
            crate::transfers::written(sent);
        }
    }
    Ok(())
}

fn request(verb:PCWSTR,host:&str,path:&str,headers:&str,body:impl std::io::Read,size:u64,location:Option<&mut String>,no_redirect:bool)->Result<(u32,String),()> {
    unsafe {
        let s = ok(WinHttpOpen(w!("Zonshot/1.0"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0))?;
        let _ = WinHttpSetTimeouts(s.0, 8_000, 8_000, 30_000, 120_000);
        let c = ok(WinHttpConnect(s.0, &HSTRING::from(host), 443, 0))?;
        let r = ok(WinHttpOpenRequest(c.0, verb, &HSTRING::from(path), None, None, std::ptr::null(), WINHTTP_FLAG_SECURE))?;
        if no_redirect {
            WinHttpSetOption(Some(r.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&WINHTTP_DISABLE_REDIRECTS.to_ne_bytes())).map_err(|_| ())?;
        }
        let head: Vec<u16> = headers.encode_utf16().collect();
        let hopt = (!head.is_empty()).then_some(head.as_slice());
        let size32=u32::try_from(size).map_err(|_|())?;
        WinHttpSendRequest(r.0,hopt,None,0,size32,0).map_err(|_|())?;
        pump(body,size,|chunk|{
            let mut n=0;
            WinHttpWriteData(r.0,Some(chunk.as_ptr().cast()),chunk.len() as u32,&mut n).map_err(|_|())?;
            Ok(n as usize)
        })?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).map_err(|_| ())?;
        if let Some(location) = location {
            let mut buf = vec![0u16; 32768];
            let mut bytes = (buf.len() * 2) as u32;
            if WinHttpQueryHeaders(r.0, WINHTTP_QUERY_LOCATION, PCWSTR::null(), Some(buf.as_mut_ptr().cast()), &mut bytes, std::ptr::null_mut()).is_ok() {
                *location = String::from_utf16_lossy(&buf[..(bytes as usize / 2).min(buf.len())]).trim_end_matches('\0').to_owned();
            }
        }
        let (mut code, mut len) = (0u32, 4u32);
        WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut code as *mut _ as *mut _), &mut len, std::ptr::null_mut()).map_err(|_| ())?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_https_et_erreurs_de_taille() {
        assert_eq!(session_url("https://sn.up.1drv.com/u?a=1", &["1drv.com"]).unwrap(), ("sn.up.1drv.com".into(), "/u?a=1".into()));
        for url in ["http://1drv.com/u", "https://1drv.com.evil.test/u", "https://user@1drv.com/u", "https://1drv.com/u\r\nX: y"] {
            assert!(session_url(url, &["1drv.com"]).is_none());
        }
        assert!(upload_error("Dropbox", 413, "").contains("trop volumineux"));
        assert!(upload_error("Google Drive", 403, r#"{"error":{"message":"File size exceeds the limit"}}"#).contains("trop volumineux"));
        assert!(upload_error("OneDrive", 400, r#"{"error":{"code":"maxFileSizeExceeded"}}"#).contains("trop volumineux"));
        assert!(!upload_error("Google Drive", 403, r#"{"reason":"storageQuotaExceeded"}"#).contains("trop volumineux"));
        assert!(upload_error("Google Drive", 403, r#"{"reason":"storageQuotaExceeded"}"#).contains("Espace insuffisant"));
        assert!(upload_error("OneDrive", 507, "").contains("Espace insuffisant"));
        assert!(upload_error("Dropbox", 401, "").contains("code 401"));
    }

    #[test]
    fn fragments_conservent_offsets_et_octets() {
        let p = std::env::temp_dir().join(format!("zonshot-chunks-{}.tmp", b64url(&random(12))));
        std::fs::write(&p, b"abcdefghij").unwrap();
        let parts: Vec<_> = chunks(&p, 4).unwrap().map(Result::unwrap).collect();
        std::fs::remove_file(p).unwrap();
        assert_eq!(parts, vec![(0, 10, b"abcd".to_vec()), (4, 10, b"efgh".to_vec()), (8, 10, b"ij".to_vec())]);
    }

    #[test]
    fn gros_fichier_lu_par_fragments_bornes() {
        let p = std::env::temp_dir().join(format!("zonshot-large-{}.tmp", b64url(&random(12))));
        let size = 17 * 1024 * 1024 + 7;
        std::fs::File::create(&p).unwrap().set_len(size).unwrap();
        let mut offsets = Vec::new();
        for part in chunks(&p, 8 * 1024 * 1024).unwrap() {
            let (offset, total, data) = part.unwrap();
            assert_eq!(total, size);
            assert!(data.len() <= 8 * 1024 * 1024);
            offsets.push((offset, data.len()));
        }
        std::fs::remove_file(p).unwrap();
        assert_eq!(offsets.len(), 3);
        assert_eq!(offsets[2], (16 * 1024 * 1024, 1024 * 1024 + 7));
    }

    #[test]
    fn concurrent_streams_preserve_bytes_and_bound_the_buffer() {
        use std::io::Read;
        std::thread::scope(|scope| {
            for seed in 0..3 {
                scope.spawn(move || {
                    let bytes:Vec<u8>=(0..1_000_000).map(|i|(i%251+seed) as u8).collect();
                    let expected=[b"prefix".as_slice(),&bytes,b"suffix"].concat();
                    let input=b"prefix".as_slice().chain(bytes.as_slice()).chain(b"suffix".as_slice());
                    let mut offset=0;
                    super::pump(input,expected.len() as u64,|part|{
                        assert!(part.len()<=128*1024);
                        let len=part.len().min(3001);
                        assert_eq!(&expected[offset..offset+len],&part[..len]);
                        offset+=len; Ok(len)
                    }).unwrap();
                    assert_eq!(offset,expected.len());
                });
            }
        });
        assert!(super::pump(&b"a"[..],2,|b|Ok(b.len())).is_err());
    }
    #[test]
    fn b64url_sans_remplissage() {
        assert_eq!(b64url(b""), "");
        assert_eq!(b64url(b"f"), "Zg");
        assert_eq!(b64url(b"fo"), "Zm8");
        assert_eq!(b64url(b"foo"), "Zm9v");
        assert_eq!(b64url(b"foob"), "Zm9vYg");
        // Alphabet URL : jamais de + / =, uniquement - et _.
        let s = b64url(&[251, 255, 191]);
        assert!(!s.contains('+') && !s.contains('/') && !s.contains('='));
    }

    #[test]
    fn esc_encode_le_necessaire() {
        assert_eq!(esc("abcXYZ019-_.~"), "abcXYZ019-_.~");
        assert_eq!(esc("a b"), "a%20b");
        assert_eq!(esc("a/b?c=d&e"), "a%2Fb%3Fc%3Dd%26e");
    }

    #[test]
    fn json_lecture() {
        let j = r#"{"access_token":"ab\/cd","expires_in":3600,"nested":{"url":"http://x"}}"#;
        assert_eq!(json_str(j, "access_token").as_deref(), Some("ab/cd"));
        assert_eq!(json_num(j, "expires_in"), Some(3600));
        assert_eq!(json_str(j, "url").as_deref(), Some("http://x"));
        assert_eq!(json_str(j, "absent"), None);
        assert_eq!(json_num(j, "absent"), None);
    }

    #[test]
    fn unescape_pourcent_et_plus() {
        assert_eq!(unescape("a%20b"), "a b");
        assert_eq!(unescape("a+b"), "a b");
        assert_eq!(unescape("%41%42C"), "ABC");
        assert_eq!(unescape("rien"), "rien");
    }

    #[test]
    fn unescape_ne_plante_jamais() {
        for t in ["%", "%4", "%é", "a%é%", "%C3%A9", "%zz", "%%41"] {
            unescape(t);
        }
        assert_eq!(unescape("%C3%A9"), "é");
        assert_eq!(unescape("%é"), "%é");
    }

    #[test]
    fn retour_de_connexion() {
        let r = |q: &str| read_back(&format!("GET /?{q} HTTP/1.1\r\nHost: x\r\n"), "abc");
        assert_eq!(r("code=4%2Fxy&state=abc"), Some(Ok("4/xy".into())));
        assert_eq!(r("error=access_denied&state=abc"), Some(Err("access_denied".into())));
        // Un site qui ne connaît pas `state` ne peut ni se connecter à notre place, ni annuler.
        assert_eq!(r("code=pirate"), None);
        assert_eq!(r("error=x"), None);
        assert_eq!(r("error=x&state=faux"), None);
        assert_eq!(read_back("", "abc"), None);
        assert_eq!(read_back("GET /favicon.ico HTTP/1.1", "abc"), None);
    }

    #[test]
    fn dpapi_aller_retour() {
        let c = dpapi(b"jeton", true).unwrap();
        assert_ne!(c, b"jeton");
        assert_eq!(dpapi(&c, false).unwrap(), b"jeton");
        assert!(dpapi(b"abime", false).is_none());
    }

    #[test]
    fn pkce_valide() {
        let (v, c) = pkce();
        assert!(v.len() >= 43, "le vérificateur doit faire au moins 43 caractères");
        assert!(!c.is_empty(), "le défi S256 ne doit pas être vide");
        // Deux appels donnent des valeurs différentes (aléatoire).
        let (v2, _) = pkce();
        assert_ne!(v, v2);
    }
}

/// Chiffre (`protect`) ou déchiffre un bloc avec DPAPI, lié à l'utilisateur Windows.
pub fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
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
        // Le bloc rendu par Windows contient le jeton en clair : on l'efface avant de le libérer.
        std::ptr::write_bytes(out.pbData, 0, out.cbData as usize);
        let _ = windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(out.pbData as *mut _)));
        Some(v)
    }
}
