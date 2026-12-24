//! Définir une image en fond d'écran, sur un écran précis ou sur tous.
use std::path::Path;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
use windows::Win32::UI::Shell::{DesktopWallpaper, IDesktopWallpaper, DWPOS_FILL};

/// Les écrans : étiquette montrée, et identifiant Windows de l'écran (sert à poser le fond dessus).
pub fn monitors() -> Vec<(String, String)> {
    unsafe {
        let w: IDesktopWallpaper = match CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL) {
            Ok(w) => w,
            Err(_) => return Vec::new(),
        };
        let n = w.GetMonitorDevicePathCount().unwrap_or(0);
        (0..n)
            .filter_map(|i| {
                let id = w.GetMonitorDevicePathAt(i).ok()?;
                let s = id.to_string().ok();
                let label = w
                    .GetMonitorRECT(PCWSTR(id.0))
                    .ok()
                    .map(|r| format!("Écran {} ({} × {})", i + 1, r.right - r.left, r.bottom - r.top))
                    .unwrap_or_else(|| format!("Écran {}", i + 1));
                CoTaskMemFree(Some(id.0 as *const _));
                Some((label, s?))
            })
            .collect()
    }
}

/// Pose `path` en fond d'écran. `monitor` vaut None pour tous les écrans.
pub fn set(path: &Path, monitor: Option<&str>) -> bool {
    unsafe {
        let w: IDesktopWallpaper = match CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL) {
            Ok(w) => w,
            Err(_) => return false,
        };
        let _ = w.SetPosition(DWPOS_FILL);
        let img = HSTRING::from(path.as_os_str());
        let mon = monitor.map(HSTRING::from);
        let mid = mon.as_ref().map(|h| PCWSTR(h.as_ptr())).unwrap_or(PCWSTR::null());
        w.SetWallpaper(mid, PCWSTR(img.as_ptr())).is_ok()
    }
}
