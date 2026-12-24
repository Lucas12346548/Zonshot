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

/// L'icône avec un point rouge : un enregistrement est en cours. Dessinée une fois, puis gardée.
fn icon_rec() -> HICON {
    use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
    use windows::Win32::Graphics::Gdi::*;
    static MADE: AtomicIsize = AtomicIsize::new(0);
    let old = MADE.load(Relaxed);
    if old != 0 {
        return HICON(old as *mut _);
    }
    unsafe {
        let n = GetSystemMetrics(SM_CXSMICON).max(16);
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: n, biHeight: -n, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let dc = CreateCompatibleDC(None);
        let Ok(color) = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) else { return icon(SM_CXSMICON) };
        let was = SelectObject(dc, color.into());
        let _ = DrawIconEx(dc, 0, 0, icon(SM_CXSMICON), n, n, 0, None, DI_NORMAL);
        let _ = GdiFlush();
        let px = std::slice::from_raw_parts_mut(bits as *mut [u8; 4], (n * n) as usize);
        let (rad, m) = (n as f32 * 0.28, n as f32 * 0.71);
        for (i, p) in px.iter_mut().enumerate() {
            let (x, y) = ((i as i32 % n) as f32 + 0.5 - m, (i as i32 / n) as f32 + 0.5 - m);
            // Bord adouci sur un pixel.
            let a = (rad + 0.5 - (x * x + y * y).sqrt()).clamp(0.0, 1.0);
            for (c, to) in p.iter_mut().zip([0x4Eu8, 0x3B, 0xFF, 0xFF]) {
                *c = (*c as f32 * (1.0 - a) + to as f32 * a) as u8;
            }
        }
        SelectObject(dc, was);
        let _ = DeleteDC(dc);
        let mask = CreateBitmap(n, n, 1, 1, None);
        let made = CreateIconIndirect(&ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: color, ..Default::default() }).unwrap_or(icon(SM_CXSMICON));
        let _ = DeleteObject(mask.into());
        let _ = DeleteObject(color.into());
        MADE.store(made.0 as isize, Relaxed);
        made
    }
}

pub fn add(hwnd: HWND, tip: &str, rec: bool) {
    let mut d = data(hwnd);
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    d.uCallbackMessage = WM_TRAY;
    d.hIcon = if rec { icon_rec() } else { icon(SM_CXSMICON) };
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
