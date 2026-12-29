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

#[cfg(test)]
mod tests {
    // Vrai test du shell : seulement sur le Windows de la CI. On installe le
    // menu, puis on demande à Windows de construire le menu clic droit d'un
    // vrai fichier image et on vérifie que l'entrée Zonshot y est. C'est le
    // chemin « Afficher plus d'options ». Ignoré ailleurs (Wine, local).
    #[test]
    fn menu_present_dans_le_shell() {
        if std::env::var("GITHUB_ACTIONS").is_err() {
            return;
        }
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::HWND;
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

            let mut found = false;
            for i in 0..GetMenuItemCount(Some(hmenu)) {
                let mut buf = [0u16; 260];
                let len = GetMenuStringW(hmenu, i as u32, Some(&mut buf), MF_BYPOSITION);
                if len > 0 && String::from_utf16_lossy(&buf[..len as usize]).to_lowercase().contains("zonshot") {
                    found = true;
                    break;
                }
            }

            let _ = DestroyMenu(hmenu);
            let _ = super::uninstall();
            let _ = std::fs::remove_dir_all(&d);
            assert!(found, "l'entrée Zonshot n'apparait pas dans le menu du shell");
        }
    }
}
