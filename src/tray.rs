//! Icône près de l'horloge.
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_TRAY: u32 = WM_APP + 2;

pub fn icon(size: SYSTEM_METRICS_INDEX) -> HICON {
    unsafe {
        let n = GetSystemMetrics(size);
        GetModuleHandleW(None)
            .and_then(|m| LoadImageW(Some(m.into()), PCWSTR(std::ptr::without_provenance(1)), IMAGE_ICON, n, n, LR_SHARED))
            .map(|h| HICON(h.0))
            .unwrap_or_default()
    }
}

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() }
}

pub fn add(hwnd: HWND, tip: &str) {
    let mut d = data(hwnd);
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    d.uCallbackMessage = WM_TRAY;
    d.hIcon = icon(SM_CXSMICON);
    for (o, c) in d.szTip.iter_mut().zip(format!("Zonshot\n{tip}").encode_utf16().take(127)) {
        *o = c;
    }
    unsafe {
        if !Shell_NotifyIconW(NIM_MODIFY, &d).as_bool() {
            let _ = Shell_NotifyIconW(NIM_ADD, &d);
        }
    }
}

pub fn remove(hwnd: HWND) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &data(hwnd));
    }
}

/// Menu simple de Windows, si le menu de Zonshot ne peut pas s'ouvrir. Renvoie le numéro choisi, 0 si rien.
pub fn menu(hwnd: HWND, hotkey: &str, gif: &str, update: Option<&str>) -> i32 {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        let cap = crate::sys::wide(&format!("Faire une capture\t{hotkey}"));
        let _ = AppendMenuW(m, MF_STRING, 1, PCWSTR(cap.as_ptr()));
        let film = crate::sys::wide(&format!("Filmer une zone en GIF\t{gif}"));
        let _ = AppendMenuW(m, MF_STRING, 6, PCWSTR(film.as_ptr()));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(m, MF_STRING, 2, w!("Ouvrir Zonshot"));
        let _ = AppendMenuW(m, MF_STRING, 3, w!("Galerie"));
        let _ = AppendMenuW(m, MF_STRING, 4, w!("Paramètres"));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        if let Some(text) = update {
            let text = crate::sys::wide(text);
            let _ = AppendMenuW(m, MF_STRING, 7, PCWSTR(text.as_ptr()));
        }
        let _ = AppendMenuW(m, MF_STRING, 5, w!("Quitter"));
        let _ = SetMenuDefaultItem(m, 2, 0);
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        // Nécessaire pour que le menu se ferme quand on clique ailleurs.
        let _ = SetForegroundWindow(hwnd);
        let c = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, p.x, p.y, None, hwnd, None).0;
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        c
    }
}
