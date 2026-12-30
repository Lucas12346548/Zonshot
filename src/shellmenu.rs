//! Menu « Zonshot » au clic droit de Windows, par le registre (HKCU, sans
//! droits admin). Un sous-menu par type de fichier grâce aux types perçus de
//! Windows : image, vidéo, audio. Chaque entrée lance la conversion sans
//! fenêtre. Sur Windows 11 il apparait sous « Afficher plus d'options ».
use crate::convert::{targets, Kind};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::System::Registry::*;

const TYPES: [(&str, Kind); 3] = [("image", Kind::Image), ("video", Kind::Video), ("audio", Kind::Audio)];

/// La clé de l'entrée « Zonshot » dans le menu clic droit d'un type de fichier.
fn parent(t: &str) -> String {
    format!("Software\\Classes\\SystemFileAssociations\\{t}\\shell\\Zonshot")
}

/// La boutique de commandes qui remplit le sous-menu. Sous Software\Classes,
/// donc visible via HKEY_CLASSES_ROOT, ce que pointe ExtendedSubCommandsKey.
fn store(t: &str) -> String {
    format!("Software\\Classes\\Zonshot.Conv.{t}")
}

/// Installe le menu pour l'exécutable donné. Nettoie d'abord l'ancien.
///
/// Sous-menu par ExtendedSubCommandsKey : l'entrée pointe vers une boutique de
/// commandes séparée. C'est la façon fiable d'avoir un sous-menu en cascade
/// sans droits admin ; le vieux « SubCommands vide » donnait un sous-menu vide,
/// y compris dans les explorateurs tiers qui lisent le menu classique.
pub fn install(exe: &std::path::Path) -> Result<(), String> {
    let _ = uninstall();
    let exe = exe.to_string_lossy().into_owned();
    for (t, k) in TYPES {
        let top = create(&parent(t)).ok_or("registre")?;
        set(top, Some("MUIVerb"), "Zonshot");
        set(top, Some("ExtendedSubCommandsKey"), &format!("Zonshot.Conv.{t}"));
        close(top);
        for (i, ext) in targets(k).iter().enumerate() {
            let verb = format!("{}\\shell\\{i:02}{ext}", store(t));
            let v = create(&verb).ok_or("registre")?;
            set(v, Some("MUIVerb"), &ext.to_uppercase());
            close(v);
            let c = create(&format!("{verb}\\command")).ok_or("registre")?;
            set(c, None, &format!("\"{exe}\" --convertir {ext} \"%1\""));
            close(c);
        }
    }
    Ok(())
}

/// Retire entièrement le menu et sa boutique de commandes.
pub fn uninstall() -> Result<(), String> {
    for (t, _) in TYPES {
        for path in [parent(t), store(t)] {
            let p = HSTRING::from(path);
            unsafe {
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(p.as_ptr()));
            }
        }
    }
    Ok(())
}

/// Le menu est-il installé (au moins la clé image) ?
pub fn installed() -> bool {
    let path = HSTRING::from(parent("image"));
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

/// Lit une valeur chaîne du registre (HKCU). Pour les tests.
#[cfg(test)]
fn read(path: &str, name: Option<&str>) -> Option<String> {
    let p = HSTRING::from(path);
    let n = name.map(HSTRING::from);
    let np = n.as_ref().map(|h| PCWSTR(h.as_ptr())).unwrap_or(PCWSTR::null());
    let mut buf = [0u16; 512];
    let mut len = (buf.len() * 2) as u32;
    unsafe {
        let r = RegGetValueW(HKEY_CURRENT_USER, PCWSTR(p.as_ptr()), np, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len));
        if r.is_err() {
            return None;
        }
    }
    let chars = (len as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buf[..chars]))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Déterministe, tourne aussi sous Wine : installe le menu, relit le
    // registre et vérifie l'entrée, le pointeur de sous-menu et une commande.
    #[test]
    fn structure_registre() {
        let exe = std::path::Path::new("C:\\Zonshot\\zonshot.exe");
        install(exe).expect("install");
        // L'entrée pointe vers sa boutique de commandes.
        assert_eq!(read(&parent("image"), Some("MUIVerb")).as_deref(), Some("Zonshot"));
        assert_eq!(read(&parent("image"), Some("ExtendedSubCommandsKey")).as_deref(), Some("Zonshot.Conv.image"));
        // La première commande image convertit vers PNG, sans fenêtre.
        let cmd = read(&format!("{}\\shell\\00png\\command", store("image")), None).unwrap_or_default();
        assert!(cmd.contains("--convertir png"), "commande: {cmd}");
        assert!(cmd.contains("%1"));
        // La vidéo a aussi sa boutique.
        assert_eq!(read(&parent("video"), Some("ExtendedSubCommandsKey")).as_deref(), Some("Zonshot.Conv.video"));
        assert!(installed());
        // Nettoyage complet : plus rien après désinstallation.
        uninstall().expect("uninstall");
        assert!(read(&parent("image"), Some("MUIVerb")).is_none());
        assert!(read(&format!("{}\\shell\\00png\\command", store("image")), None).is_none());
        assert!(!installed());
    }

    // Vrai test du shell : seulement sur le Windows de la CI. On installe le
    // menu, puis on demande à Windows de construire le menu clic droit d'un
    // vrai fichier image et on vérifie que l'entrée Zonshot y est. C'est le
    // chemin « Afficher plus d'options ». Ignoré ailleurs (Wine, local).
    #[test]
    fn menu_present_dans_le_shell() {
        if std::env::var("GITHUB_ACTIONS").is_err() {
            return;
        }
        use windows::core::{Interface, PCWSTR};
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::System::Com::*;
        use windows::Win32::UI::Shell::Common::ITEMIDLIST;
        use windows::Win32::UI::Shell::*;
        use windows::Win32::UI::WindowsAndMessaging::*;

        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

            let d = std::env::temp_dir().join("zmenu_ci");
            let _ = std::fs::create_dir_all(&d);
            let f = d.join("echantillon.png");
            std::fs::write(&f, b"x").unwrap();

            let exe = std::env::current_exe().unwrap();
            super::install(&exe).expect("install menu");

            let wide: Vec<u16> = f.to_string_lossy().encode_utf16().chain([0]).collect();
            let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None).expect("pidl");
            let mut child: *mut ITEMIDLIST = std::ptr::null_mut();
            let folder: IShellFolder = SHBindToParent(pidl, Some(&mut child)).expect("parent");
            let menu: IContextMenu = folder.GetUIObjectOf(HWND::default(), &[child as *const _], None).expect("contextmenu");

            let hmenu = CreatePopupMenu().expect("menu");
            const CMF_NORMAL: u32 = 0;
            let _ = menu.QueryContextMenu(hmenu, 0, 1, 0x7FFF, CMF_NORMAL);

            let (mut found, mut formats) = (false, Vec::new());
            for i in 0..GetMenuItemCount(Some(hmenu)) {
                let mut buf = [0u16; 260];
                let len = GetMenuStringW(hmenu, i as u32, Some(&mut buf), MF_BYPOSITION);
                if len > 0 && String::from_utf16_lossy(&buf[..len as usize]).to_lowercase().contains("zonshot") {
                    found = true;
                    // Le sous-menu se remplit à l'ouverture, comme sous la souris.
                    let sub = GetSubMenu(hmenu, i);
                    if let Ok(m2) = menu.cast::<IContextMenu2>() {
                        let _ = m2.HandleMenuMsg(WM_INITMENUPOPUP, WPARAM(sub.0 as usize), LPARAM(i as isize));
                    }
                    for j in 0..GetMenuItemCount(Some(sub)) {
                        let mut b = [0u16; 64];
                        let n = GetMenuStringW(sub, j as u32, Some(&mut b), MF_BYPOSITION);
                        formats.push(String::from_utf16_lossy(&b[..n.max(0) as usize]));
                    }
                    break;
                }
            }

            let _ = DestroyMenu(hmenu);
            let _ = super::uninstall();
            let _ = std::fs::remove_dir_all(&d);
            assert!(found, "l'entrée Zonshot n'apparait pas dans le menu du shell");
            assert_eq!(formats, ["PNG", "JPG", "WEBP", "BMP", "GIF"], "contenu du sous-menu");
        }
    }
}
