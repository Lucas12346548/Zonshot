//! Images déposées dans la fenêtre ou collées avec Ctrl + V.
use crate::format;
use std::path::PathBuf;
use windows::core::{implement, w, Ref, Result, HSTRING};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::*;

pub const MAX_BYTES: u64 = 200 << 20;
/// Une vidéo plus lourde que ça n'a pas d'hébergeur sans compte.
pub const MAX_VIDEO: u64 = 1000 << 20;
/// Assez pour un dossier entier, sans noyer l'hébergeur.
pub const MAX_FILES: usize = 100;
const TEMP: &str = "zonshot-lien-";

pub enum Ev {
    /// `true` : il y a une image à déposer.
    Over(bool),
    Left,
    Dropped(Vec<PathBuf>),
}

#[implement(IDropTarget)]
struct Target {
    tell: fn(Ev) -> bool,
    ok: std::cell::Cell<bool>,
}

fn effect(ok: bool, e: *mut DROPEFFECT) {
    unsafe {
        let can = *e;
        *e = match () {
            _ if !ok => DROPEFFECT_NONE,
            _ if can & DROPEFFECT_COPY != DROPEFFECT_NONE => DROPEFFECT_COPY,
            _ => can & DROPEFFECT_LINK,
        }
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, d: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, _: &POINTL, e: *mut DROPEFFECT) -> Result<()> {
        let has = d.as_ref().is_some_and(offers);
        self.ok.set((self.tell)(Ev::Over(has)) && has);
        effect(self.ok.get(), e);
        Ok(())
    }
    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, _: &POINTL, e: *mut DROPEFFECT) -> Result<()> {
        effect(self.ok.get(), e);
        Ok(())
    }
    fn DragLeave(&self) -> Result<()> {
        (self.tell)(Ev::Left);
        Ok(())
    }
    fn Drop(&self, d: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, _: &POINTL, e: *mut DROPEFFECT) -> Result<()> {
        let ok = self.ok.replace(false);
        effect(ok, e);
        let v = if ok { d.as_ref().map(files).unwrap_or_default() } else { Vec::new() };
        (self.tell)(if ok { Ev::Dropped(v) } else { Ev::Left });
        Ok(())
    }
}

/// `tell` reçoit les évènements et répond si un dépôt est accepté maintenant.
pub fn attach(h: HWND, tell: fn(Ev) -> bool) {
    unsafe {
        let t: IDropTarget = Target { tell, ok: Default::default() }.into();
        let _ = RegisterDragDrop(h, &t);
    }
}

pub fn detach(h: HWND) {
    unsafe {
        let _ = RevokeDragDrop(h);
    }
}

fn fmt(cf: u32, i: i32, tymed: TYMED) -> FORMATETC {
    FORMATETC { cfFormat: cf as u16, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: i, tymed: tymed.0 as u32 }
}

const HDROP_CF: u32 = 15;

fn names() -> (u32, u32, u32) {
    unsafe {
        (RegisterClipboardFormatW(CFSTR_FILEDESCRIPTORW), RegisterClipboardFormatW(CFSTR_FILECONTENTS), RegisterClipboardFormatW(w!("PNG")))
    }
}

fn offers(d: &IDataObject) -> bool {
    if let Some(m) = get(d, &fmt(HDROP_CF, -1, TYMED_HGLOBAL)) {
        return dropped(HDROP(unsafe { m.0.u.hGlobal.0 })).iter().any(|p| format::Format::of(p).is_some());
    }
    unsafe { d.QueryGetData(&fmt(names().0, -1, TYMED_HGLOBAL)).is_ok() }
}

struct Medium(STGMEDIUM);
impl Drop for Medium {
    fn drop(&mut self) {
        unsafe { ReleaseStgMedium(&mut self.0) }
    }
}

fn get(d: &IDataObject, f: &FORMATETC) -> Option<Medium> {
    unsafe { d.GetData(f).ok().map(Medium) }
}

fn bytes(g: HGLOBAL) -> Option<Vec<u8>> {
    unsafe {
        let n = GlobalSize(g);
        let p = GlobalLock(g) as *const u8;
        if p.is_null() || n as u64 > MAX_BYTES * 4 {
            return None;
        }
        let v = std::slice::from_raw_parts(p, n).to_vec();
        let _ = GlobalUnlock(g);
        Some(v)
    }
}

/// Fichiers déposés. Une image qui vient d'un navigateur est d'abord écrite dans un fichier temporaire.
pub fn files(d: &IDataObject) -> Vec<PathBuf> {
    if let Some(m) = get(d, &fmt(HDROP_CF, -1, TYMED_HGLOBAL)) {
        let v = dropped(HDROP(unsafe { m.0.u.hGlobal.0 }));
        if !v.is_empty() {
            return v;
        }
    }
    virtuals(d)
}

pub(crate) fn dropped(h: HDROP) -> Vec<PathBuf> {
    unsafe {
        let n = DragQueryFileW(h, u32::MAX, None);
        (0..n.min(MAX_FILES as u32 + 1))
            .filter_map(|i| {
                let mut b = vec![0u16; DragQueryFileW(h, i, None) as usize + 1];
                let k = DragQueryFileW(h, i, Some(&mut b)) as usize;
                (k > 0).then(|| std::os::windows::ffi::OsStringExt::from_wide(&b[..k])).map(|s: std::ffi::OsString| s.into())
            })
            .collect()
    }
}

fn virtuals(d: &IDataObject) -> Vec<PathBuf> {
    let (desc, body, _) = names();
    let Some(m) = get(d, &fmt(desc, -1, TYMED_HGLOBAL)) else { return Vec::new() };
    let Some(b) = bytes(unsafe { m.0.u.hGlobal }) else { return Vec::new() };
    // Le nombre annoncé ne peut pas dépasser ce que contient vraiment le bloc.
    let room = b.len().saturating_sub(4) / std::mem::size_of::<FILEDESCRIPTORW>();
    let n = b.get(..4).map_or(0, |x| u32::from_le_bytes(x.try_into().unwrap()) as usize).min(room).min(MAX_FILES);
    (0..n)
        .filter_map(|i| {
            let m = get(d, &fmt(body, i as i32, TYMED(TYMED_ISTREAM.0 | TYMED_HGLOBAL.0)))?;
            let v = unsafe {
                if m.0.tymed == TYMED_ISTREAM.0 as u32 { stream(m.0.u.pstm.as_ref()?)? } else { bytes(m.0.u.hGlobal)? }
            };
            temp(&v)
        })
        .collect()
}

unsafe fn stream(s: &IStream) -> Option<Vec<u8>> {
    let _ = s.Seek(0, STREAM_SEEK_SET, None);
    let (mut v, mut buf) = (Vec::new(), vec![0u8; 64 * 1024]);
    loop {
        let mut n = 0u32;
        let r = s.Read(buf.as_mut_ptr() as *mut _, buf.len() as u32, Some(&mut n));
        if r.is_err() || v.len() as u64 > MAX_BYTES {
            return None;
        }
        if n == 0 {
            return Some(v);
        }
        v.extend_from_slice(&buf[..n as usize]);
    }
}

/// Écrit une image reçue sans fichier. Rien n'est écrit si ce n'est pas une image.
fn temp(v: &[u8]) -> Option<PathBuf> {
    let f = format::sniff(v)?;
    crate::store::save_unique(&std::env::temp_dir(), &format!("{TEMP}{}", std::process::id()), f.ext(), v).ok()
}

pub fn is_temp(p: &std::path::Path) -> bool {
    p.parent() == Some(std::env::temp_dir().as_path()) && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(TEMP))
}

/// Restes d'une session précédente, coupée pendant un envoi.
pub fn clean_temp() {
    for e in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        let old = || e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d.as_secs() > 86_400);
        if (n.starts_with(TEMP) || n.starts_with("zonshot-attente-")) && old() {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Image ou fichiers copiés.
pub fn pasted() -> Vec<PathBuf> {
    unsafe {
        let Ok(d) = OleGetClipboard() else { return Vec::new() };
        let v = files(&d);
        if !v.is_empty() {
            return v;
        }
        let png = get(&d, &fmt(names().2, -1, TYMED_HGLOBAL)).and_then(|m| bytes(m.0.u.hGlobal)).and_then(|b| temp(&b));
        let one = png.or_else(|| {
            let b = bytes(get(&d, &fmt(8, -1, TYMED_HGLOBAL))?.0.u.hGlobal)?;
            let px = crate::imaging::decode_mem(&bmp_file(&b)?, None).ok()?;
            temp(&crate::imaging::encode_png(&px).ok()?)
        });
        one.into_iter().collect()
    }
}

/// Un bitmap du presse-papiers est un fichier BMP sans ses 14 premiers octets.
pub fn bmp_file(d: &[u8]) -> Option<Vec<u8>> {
    let n = |i: usize| d.get(i..i + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let head = n(0).filter(|h| (40..=124).contains(h))?;
    let bits = d.get(14..16).map(|b| u16::from_le_bytes([b[0], b[1]]))?;
    let used = match (n(32)?, bits) {
        (0, 1..=8) => 1 << bits,
        (c, _) => c.min(256),
    };
    let masks = if head == 40 && n(16)? == 3 { 12 } else { 0 };
    let mut v = Vec::with_capacity(d.len() + 14);
    v.extend_from_slice(b"BM");
    v.extend_from_slice(&(d.len() as u32 + 14).to_le_bytes());
    v.extend_from_slice(&[0; 4]);
    v.extend_from_slice(&(14 + head + masks + used * 4).to_le_bytes());
    v.extend_from_slice(d);
    Some(v)
}

/// Choix d'images avec la fenêtre de Windows.
pub fn pick(h: HWND) -> Vec<PathBuf> {
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    let run = || -> Result<Vec<PathBuf>> {
        unsafe {
            let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dlg.SetOptions(dlg.GetOptions()? | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM)?;
            dlg.SetTitle(&HSTRING::from("Fichiers à mettre en ligne"))?;
            dlg.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: w!("Images et vidéos"), pszSpec: w!("*.mp4;*.png;*.webp;*.jpg;*.jpeg;*.jfif;*.gif;*.bmp;*.tif;*.tiff") }])?;
            dlg.Show(Some(h))?;
            let all = dlg.GetResults()?;
            (0..all.GetCount()?)
                .map(|i| {
                    let p = all.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                    let s = PathBuf::from(HSTRING::from_wide(p.as_wide()).to_os_string());
                    CoTaskMemFree(Some(p.0 as *const _));
                    Ok(s)
                })
                .collect()
        }
    };
    run().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::HRESULT;

    /// Imite un navigateur : l'image est donnée sans fichier, en flux.
    #[implement(IDataObject)]
    struct Browser {
        data: Vec<Vec<u8>>,
        claim: u32,
    }

    unsafe fn global(b: &[u8]) -> HGLOBAL {
        let g = GlobalAlloc(GMEM_MOVEABLE, b.len()).unwrap();
        std::ptr::copy_nonoverlapping(b.as_ptr(), GlobalLock(g) as *mut u8, b.len());
        let _ = GlobalUnlock(g);
        g
    }

    impl IDataObject_Impl for Browser_Impl {
        fn GetData(&self, f: *const FORMATETC) -> Result<STGMEDIUM> {
            unsafe {
                let (desc, body, _) = names();
                let f = &*f;
                let mut m = STGMEDIUM::default();
                if f.cfFormat as u32 == desc {
                    let mut b = self.claim.to_le_bytes().to_vec();
                    b.resize(4 + self.data.len() * std::mem::size_of::<FILEDESCRIPTORW>(), 0);
                    m.tymed = TYMED_HGLOBAL.0 as u32;
                    m.u.hGlobal = global(&b);
                } else if f.cfFormat as u32 == body && (f.lindex as usize) < self.data.len() {
                    let s = SHCreateMemStream(Some(&self.data[f.lindex as usize])).ok_or(E_FAIL)?;
                    m.tymed = TYMED_ISTREAM.0 as u32;
                    m.u.pstm = std::mem::ManuallyDrop::new(Some(s));
                } else {
                    return Err(DV_E_FORMATETC.into());
                }
                Ok(m)
            }
        }
        fn QueryGetData(&self, f: *const FORMATETC) -> HRESULT {
            if unsafe { (*f).cfFormat as u32 } == names().0 { S_OK } else { DV_E_FORMATETC }
        }
        fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> Result<()> {
            Err(E_NOTIMPL.into())
        }
        fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, _: *mut FORMATETC) -> HRESULT {
            E_NOTIMPL
        }
        fn SetData(&self, _: *const FORMATETC, _: *const STGMEDIUM, _: windows::core::BOOL) -> Result<()> {
            Err(E_NOTIMPL.into())
        }
        fn EnumFormatEtc(&self, _: u32) -> Result<IEnumFORMATETC> {
            Err(E_NOTIMPL.into())
        }
        fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<IAdviseSink>) -> Result<u32> {
            Err(E_NOTIMPL.into())
        }
        fn DUnadvise(&self, _: u32) -> Result<()> {
            Err(E_NOTIMPL.into())
        }
        fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
            Err(E_NOTIMPL.into())
        }
    }

    #[test]
    fn images_from_a_browser() {
        unsafe {
            let _ = OleInitialize(None);
        }
        let px = crate::imaging::Pixels { w: 90, h: 40, px: [9, 80, 200, 255].repeat(3600) };
        let png = crate::imaging::encode_png(&px).unwrap();
        // Deux images, un fichier qui n'en est pas une, et un nombre annoncé absurde.
        let d: IDataObject = Browser { data: vec![png.clone(), b"MZ programme".to_vec(), png.clone()], claim: u32::MAX }.into();
        assert!(offers(&d));
        let v = files(&d);
        assert_eq!(v.len(), 2);
        for p in v {
            assert!(is_temp(&p));
            assert_eq!(std::fs::read(&p).unwrap(), png);
            std::fs::remove_file(p).unwrap();
        }
        assert!(!is_temp(std::path::Path::new("C:\\zonshot-lien-1.png")));
    }

    #[test]
    fn clipboard_bitmaps() {
        unsafe {
            let _ = OleInitialize(None);
        }
        let px = crate::imaging::Pixels { w: 5, h: 3, px: (0..15u8).flat_map(|i| [i, i * 2, i * 3, 255]).collect() };
        let file = format::encode(&px, format::Format::Bmp, 0).unwrap();
        assert_eq!(bmp_file(&file[14..]).unwrap(), file);
        for bad in [&b""[..], b"\x28\0\0\0", &[255; 60]] {
            assert!(bmp_file(bad).is_none());
        }
    }
}
