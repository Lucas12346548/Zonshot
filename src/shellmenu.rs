//! Menu « Zonshot » au clic droit de Windows, par le registre (HKCU, sans
//! droits admin). Un sous-menu par type de fichier grâce aux types perçus de
//! Windows : image, vidéo, audio. Chaque entrée lance la conversion sans
//! fenêtre. Sur Windows 11 il apparait sous « Afficher plus d'options ».
use crate::convert::{targets, Kind};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::System::Registry::*;

const TYPES: [(&str, Kind); 3] = [("image", Kind::Image), ("video", Kind::Video), ("audio", Kind::Audio)];

fn base(t: &str) -> String {
    format!("Software\\Classes\\SystemFileAssociations\\{t}\\shell\\Zonshot")
}

/// Installe le menu pour l'exécutable donné. Nettoie d'abord l'ancien.
pub fn install(exe: &std::path::Path) -> Result<(), String> {
    let _ = uninstall();
    let exe = exe.to_string_lossy().into_owned();
    for (t, k) in TYPES {
        let b = base(t);
        let top = create(&b).ok_or("registre")?;
        set(top, None, &format!("Zonshot ({t})"));
        set(top, Some("MUIVerb"), "Zonshot");
        set(top, Some("SubCommands"), ""); // vide : le sous-menu vient de la clé shell dessous
        close(top);
        for (i, ext) in targets(k).iter().enumerate() {
            let verb = format!("{b}\\shell\\{i:02}{ext}");
            let v = create(&verb).ok_or("registre")?;
            set(v, None, &ext.to_uppercase());
            close(v);
            let c = create(&format!("{verb}\\command")).ok_or("registre")?;
            set(c, None, &format!("\"{exe}\" --convertir {ext} \"%1\""));
            close(c);
        }
    }
    Ok(())
}

/// Retire entièrement le menu.
pub fn uninstall() -> Result<(), String> {
    for (t, _) in TYPES {
        let path = HSTRING::from(base(t));
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()));
        }
    }
    Ok(())
}

/// Le menu est-il installé (au moins la clé image) ?
pub fn installed() -> bool {
    let path = HSTRING::from(base("image"));
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), Some(0), KEY_READ, &mut k).is_ok() {
            let _ = RegCloseKey(k);
            return true;
        }
    }
    false
}

fn create(path: &str) -> Option<HKEY> {
    let p = HSTRING::from(path);
    let mut k = HKEY::default();
    unsafe {
        if RegCreateKeyExW(HKEY_CURRENT_USER, PCWSTR(p.as_ptr()), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut k, None).is_ok() {
            Some(k)
        } else {
            None
        }
    }
}

fn set(key: HKEY, name: Option<&str>, val: &str) {
    let v: Vec<u16> = val.encode_utf16().chain([0]).collect();
    let bytes = unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2) };
    let n = name.map(HSTRING::from);
    let np = n.as_ref().map(|h| PCWSTR(h.as_ptr())).unwrap_or(PCWSTR::null());
    unsafe {
        let _ = RegSetValueExW(key, np, Some(0), REG_SZ, Some(bytes));
    }
}

fn close(key: HKEY) {
    unsafe {
        let _ = RegCloseKey(key);
    }
}
