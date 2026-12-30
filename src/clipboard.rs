//! Presse-papiers : vraie image (PNG pour Discord et les navigateurs, bitmap pour Paint) et texte.
use crate::imaging::Pixels;
use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows::Win32::Graphics::Gdi::{BITMAPV5HEADER, BI_BITFIELDS};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;

const CF_DIB: u32 = 8;
const CF_DIBV5: u32 = 17;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;

struct Clip;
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

/// Marque ce que l'historique remet lui-même dans le presse-papiers : ce n'est pas une nouvelle copie.
const MARK: windows::core::PCWSTR = w!("Zonshot Historique");

pub fn set_text(hwnd: HWND, s: &str) -> bool {
    text(hwnd, s, false)
}

/// Ce qui repart de l'historique vers le presse-papiers.
pub enum Back {
    Text(String),
    Image(Pixels, Vec<u8>),
}

/// Remet un élément de l'historique.
pub fn give_back(hwnd: HWND, b: &Back) -> bool {
    match b {
        Back::Text(s) => text(hwnd, s, true),
        Back::Image(p, png) => image(hwnd, p, png, true),
    }
}

unsafe fn mark(on: bool) {
    if on {
        put(RegisterClipboardFormatW(MARK), 1, |d| d[0] = 1);
    }
}

/// Une copie faite par une autre application.
pub enum Grab {
    /// Rien à garder : fichiers, contenu marqué privé, ou copie venant de l'historique.
    Nothing,
    Text(String),
    Png(Vec<u8>),
    /// Fichier BMP complet.
    Bitmap(Vec<u8>),
}

/// Ce que le presse-papiers contient, sans rien y changer.
pub fn grab() -> Grab {
    unsafe {
        // Formats par lesquels une application demande à ne pas être retenue.
        let has = |f: windows::core::PCWSTR| IsClipboardFormatAvailable(RegisterClipboardFormatW(f)).is_ok();
        if [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("Clipboard Viewer Ignore"), MARK].into_iter().any(has) {
            return Grab::Nothing;
        }
        if !(0..7).any(|i| OpenClipboard(None).is_ok() || { std::thread::sleep(std::time::Duration::from_millis(10 << i)); false }) {
            return Grab::Nothing;
        }
        let _c = Clip;
        let allowed = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
        if IsClipboardFormatAvailable(allowed).is_ok() && bytes(allowed, 64).is_none_or(|b| b.iter().take(4).all(|c| *c == 0)) {
            return Grab::Nothing;
        }
        // Un tableur donne le texte et son image : le texte est plus utile.
        if IsClipboardFormatAvailable(CF_UNICODETEXT).is_ok() {
            if let Some(t) = read_unicode().filter(|t| !t.trim().is_empty()) {
                return Grab::Text(t);
            }
        }
        if let Some(b) = bytes(RegisterClipboardFormatW(w!("PNG")), 80 << 20).filter(|b| b.starts_with(b"\x89PNG")) {
            return Grab::Png(b);
        }
        match IsClipboardFormatAvailable(CF_DIB).is_ok().then(|| bytes(CF_DIB, 300 << 20)).flatten().and_then(bmp) {
            Some(b) => Grab::Bitmap(b),
            None => Grab::Nothing,
        }
    }
}

/// Le presse-papiers doit être ouvert.
unsafe fn bytes(fmt: u32, max: usize) -> Option<Vec<u8>> {
    let g = windows::Win32::Foundation::HGLOBAL(GetClipboardData(fmt).ok()?.0);
    let n = GlobalSize(g);
    let p = GlobalLock(g) as *const u8;
    if p.is_null() {
        return None;
    }
    let v = (n > 0 && n <= max).then(|| std::slice::from_raw_parts(p, n).to_vec());
    let _ = GlobalUnlock(g);
    v
}

/// Ajoute l'en-tête de fichier à un bitmap du presse-papiers, pour le lire comme un fichier BMP.
fn bmp(d: Vec<u8>) -> Option<Vec<u8>> {
    let n = |i: usize| d.get(i..i + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let (head, w, h) = (n(0)?, n(4)? as i32, n(8)? as i32);
    let (bits, how, used) = (n(12)? >> 16, n(16)?, n(32)?);
    if !(40..=256).contains(&head) || w <= 0 || h == 0 || h == i32::MIN || used > 256 || w as u64 * h.unsigned_abs() as u64 > 120_000_000 {
        return None;
    }
    let colors = if bits <= 8 { if used == 0 { 1 << bits } else { used } } else { used };
    // Les masques de couleur suivent l'en-tête court, et parfois aussi l'en-tête long.
    let masks = if how == 3 && head == 40 { 12 } else if how == 6 && head == 40 { 16 } else { 0 };
    let mut at = head as usize + masks + colors as usize * 4;
    if how == 0 || how == 3 {
        let size = (w as usize * bits as usize).div_ceil(32) * 4 * h.unsigned_abs() as usize;
        if head > 40 && how == 3 && d.len() == at + 12 + size {
            at += 12;
        }
        if d.len() < at + size {
            return None;
        }
    }
    let mut v = Vec::with_capacity(d.len() + 14);
    v.extend(b"BM");
    v.extend((d.len() as u32 + 14).to_le_bytes());
    v.extend([0; 4]);
    v.extend((at as u32 + 14).to_le_bytes());
    v.extend(d);
    Some(v)
}

fn text(hwnd: HWND, s: &str, ours: bool) -> bool {
    let Some(_c) = Clip::open(hwnd) else { return false };
    let v = crate::sys::wide(s);
    unsafe {
        mark(ours);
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
        read_unicode()
    }
}

/// Le presse-papiers doit être ouvert.
unsafe fn read_unicode() -> Option<String> {
    unsafe {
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
    image(hwnd, p, png, false)
}

fn image(hwnd: HWND, p: &Pixels, png: &[u8], ours: bool) -> bool {
    let Some(_c) = Clip::open(hwnd) else { return false };
    unsafe {
        mark(ours);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitmaps_du_presse_papiers() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        // 2 x 2, bleu en bas à gauche, rouge en haut à droite, dans les écritures qu'on rencontre.
        let head = |size: u32, bits: u32, how: u32| -> Vec<u8> {
            let mut v: Vec<u8> = [size, 2, 2, 1 | bits << 16, how, 0, 0, 0, 0, 0].iter().flat_map(|n: &u32| n.to_le_bytes()).collect();
            if size > 40 {
                v.extend([0xFF0000u32, 0xFF00, 0xFF, 0].iter().flat_map(|n| n.to_le_bytes()));
                v.resize(size as usize, 0);
            }
            v
        };
        let px32: Vec<u8> = [[255, 0, 0, 0], [9, 9, 9, 0], [9, 9, 9, 0], [0, 0, 255, 0]].concat();
        let px24: Vec<u8> = [255, 0, 0, 9, 9, 9, 0, 0, 9, 9, 9, 0, 0, 255, 0, 0].to_vec();
        let masks: Vec<u8> = [0xFF0000u32, 0xFF00, 0xFF].iter().flat_map(|n| n.to_le_bytes()).collect();
        for (name, d) in [
            ("32", [head(40, 32, 0), px32.clone()].concat()),
            ("24", [head(40, 24, 0), px24].concat()),
            ("masques", [head(40, 32, 3), masks.clone(), px32.clone()].concat()),
            ("v5", [head(124, 32, 3), px32.clone()].concat()),
            ("v5 et masques", [head(124, 32, 3), masks, px32.clone()].concat()),
        ] {
            let p = crate::imaging::decode_mem(&bmp(d).expect(name), None).expect(name);
            assert_eq!((p.w, p.h), (2, 2), "{name}");
            assert_eq!((&p.px[4..7], &p.px[8..11]), (&[0u8, 0, 255][..], &[255u8, 0, 0][..]), "{name}");
        }
        // Tronqué ou absurde : refusé.
        assert!(bmp([head(40, 32, 0), px32[..12].to_vec()].concat()).is_none());
        assert!(bmp(vec![0; 60]).is_none() && bmp(vec![1; 3]).is_none());
    }
}
