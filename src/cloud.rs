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
    unsafe {
        let s = ok(WinHttpOpen(w!("Zonshot/1.0"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0))?;
        let _ = WinHttpSetTimeouts(s.0, 8_000, 8_000, 30_000, 120_000);
        let c = ok(WinHttpConnect(s.0, &HSTRING::from(host), 443, 0))?;
        let r = ok(WinHttpOpenRequest(c.0, verb, &HSTRING::from(path), None, None, std::ptr::null(), WINHTTP_FLAG_SECURE))?;
        let head: Vec<u16> = headers.encode_utf16().collect();
        let hopt = (!head.is_empty()).then_some(head.as_slice());
        WinHttpSendRequest(r.0, hopt, None, 0, body.len() as u32, 0).map_err(|_| ())?;
        if !body.is_empty() {
            let mut sent = 0usize;
            while sent < body.len() {
                let mut n = 0u32;
                WinHttpWriteData(r.0, Some(body[sent..].as_ptr() as *const _), (body.len() - sent) as u32, &mut n).map_err(|_| ())?;
                if n == 0 {
                    return Err(());
                }
                sent += n as usize;
            }
        }
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).map_err(|_| ())?;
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
        Some(v)
    }
}
