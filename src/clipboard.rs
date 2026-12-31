//! Presse-papiers : vraie image (PNG pour Discord et les navigateurs, bitmap pour Paint) et texte.
use crate::imaging::Pixels;
use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows::Win32::Graphics::Gdi::{BITMAPV5HEADER, BI_BITFIELDS};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;

const CF_DIBV5: u32 = 17;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;

pub struct Clip;
impl Clip {
    /// Une autre application peut tenir le presse-papiers un court instant : on réessaie brièvement.
    fn open(hwnd: HWND) -> Option<Clip> {
        for i in 0..8 {
            if unsafe { OpenClipboard(Some(hwnd)) }.is_ok() {
                unsafe { EmptyClipboard().ok()? };
                return Some(Clip);
            }
            std::thread::sleep(std::time::Duration::from_millis(5 << i.min(4)));
        }
        None
    }
}
impl Drop for Clip {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

unsafe fn put(fmt: u32, len: usize, fill: impl FnOnce(&mut [u8])) -> bool {
    let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, len) else { return false };
    let p = GlobalLock(h) as *mut u8;
    if p.is_null() {
        let _ = GlobalFree(Some(h));
        return false;
    }
    fill(std::slice::from_raw_parts_mut(p, len));
    let _ = GlobalUnlock(h);
    if SetClipboardData(fmt, Some(HANDLE(h.0))).is_err() {
        let _ = GlobalFree(Some(h));
        return false;
    }
    true
}

pub fn set_text(hwnd: HWND, s: &str) -> bool {
    write_text(hwnd, s, false)
}

pub fn restore_text(hwnd: HWND, s: &str) -> bool {
    write_text(hwnd, s, true)
}

unsafe fn private_copy() -> bool {
    [w!("ZonshotHistoryCopy"), w!("CanIncludeInClipboardHistory"), w!("CanUploadToCloudClipboard")].iter().all(|name| {
        let fmt = RegisterClipboardFormatW(*name);
        fmt != 0 && put(fmt, 4, |d| d.fill(0))
    })
}

fn write_text(hwnd: HWND, s: &str, private: bool) -> bool {
    let Some(_c) = Clip::open(hwnd) else { return false };
    if private && !unsafe { private_copy() } { return false }
    let v = crate::sys::wide(s);
    unsafe {
        put(CF_UNICODETEXT, v.len() * 2, |d| {
            for (o, c) in d.chunks_exact_mut(2).zip(&v) {
                o.copy_from_slice(&c.to_le_bytes());
            }
        })
    }
}

pub fn get_text(hwnd: HWND) -> Option<String> {
    unsafe {
        OpenClipboard(Some(hwnd)).ok()?;
        let _c = Clip;
        let h = GetClipboardData(CF_UNICODETEXT).ok()?;
        let g = windows::Win32::Foundation::HGLOBAL(h.0);
        let p = GlobalLock(g) as *const u16;
        if p.is_null() {
            return None;
        }
        let max = GlobalSize(g) / 2;
        let s = std::slice::from_raw_parts(p, max);
        let n = s.iter().position(|&c| c == 0).unwrap_or(max);
        let out = String::from_utf16_lossy(&s[..n]);
        let _ = GlobalUnlock(g);
        Some(out)
    }
}

/// Le PNG d'abord, puis un bitmap DIBV5, comme Chrome quand il copie une image.
/// Avec un bitmap simple en premier, Discord collait l'image deux fois, dont une en « image.bmp ».
/// Windows fabrique tout seul les anciens formats pour Paint et les autres.
pub fn set_image(hwnd: HWND, p: &Pixels, png: &[u8]) -> bool {
    write_image(hwnd, p, png, false)
}

pub fn restore_image(hwnd: HWND, p: &Pixels, png: &[u8]) -> bool {
    write_image(hwnd, p, png, true)
}

fn write_image(hwnd: HWND, p: &Pixels, png: &[u8], private: bool) -> bool {
    let Some(_c) = Clip::open(hwnd) else { return false };
    if private && !unsafe { private_copy() } { return false }
    unsafe {
        let f = RegisterClipboardFormatW(w!("PNG"));
        let ok = f != 0 && put(f, png.len(), |d| d.copy_from_slice(png));
        let stride = p.w as usize * 4;
        let hs = std::mem::size_of::<BITMAPV5HEADER>();
        let ok2 = put(CF_DIBV5, hs + stride * p.h as usize, |d| {
            let bi = BITMAPV5HEADER {
                bV5Size: hs as u32,
                bV5Width: p.w as i32,
                bV5Height: p.h as i32,
                bV5Planes: 1,
                bV5BitCount: 32,
                bV5Compression: BI_BITFIELDS,
                bV5SizeImage: (stride * p.h as usize) as u32,
                bV5RedMask: 0x00FF_0000,
                bV5GreenMask: 0x0000_FF00,
                bV5BlueMask: 0x0000_00FF,
                bV5AlphaMask: 0xFF00_0000,
                bV5CSType: 0x7352_4742, // sRGB
                bV5Intent: 4,
                ..Default::default()
            };
            d[..hs].copy_from_slice(std::slice::from_raw_parts(&bi as *const _ as *const u8, hs));
            // Un bitmap se range de bas en haut.
            for (o, s) in d[hs..].chunks_exact_mut(stride).zip(p.px.chunks_exact(stride).rev()) {
                o.copy_from_slice(s);
            }
        });
        ok || ok2
    }
}

/// Copie le fichier lui-même : un GIF collé dans Discord reste animé.
pub fn set_file(hwnd: HWND, p: &std::path::Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let mut name: Vec<u16> = p.as_os_str().encode_wide().collect();
    // Fin du nom, puis fin de la liste.
    name.extend([0, 0]);
    let Some(_c) = Clip::open(hwnd) else { return false };
    unsafe {
        put(CF_HDROP, 20 + name.len() * 2, |d| {
            // En-tête DROPFILES : place des noms, puis noms en UTF-16.
            d[..20].fill(0);
            d[0] = 20;
            d[16] = 1;
            for (o, c) in d[20..].chunks_exact_mut(2).zip(&name) {
                o.copy_from_slice(&c.to_le_bytes());
            }
        })
    }
}
