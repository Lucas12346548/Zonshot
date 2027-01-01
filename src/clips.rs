//! Page Vidéos et réglages de la vidéo.
use crate::app::{App, Cmd, Page, PAD};
use crate::config::{CUSTOM_PRESET, FPS, HEIGHTS, PRESETS, SECS};
use crate::gfx::*;
use crate::monteur;
use crate::moteur;
use crate::panels::{Dialog, Of};
use crate::screens::{self, Screen};
use crate::store::Shot;
use crate::sys;
use crate::ui::*;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Action de la vidéo, exécutée hors du dessin.
#[derive(Clone, PartialEq, Debug)]
pub enum Do {
    Record,
    Clip,
    /// Relit les écrans, les micros, le moteur et la liste des vidéos.
    Refresh,
    Install,
    Remove,
    Test,
    Runtime,
    Browse,
    /// Choisir le dossier montré par l'onglet Vidéos.
    PickGallery,
    Play(PathBuf),
    CopyFile(PathBuf),
    Trash(PathBuf),
}

#[derive(Clone)]
pub struct Clip {
    pub shot: Shot,
    pub secs: u32,
    /// Vient du replay.
    pub replay: bool,
    pub mtime: i64,
}

/// Ce que le PC sait faire, lu en arrière-plan.
#[derive(Default)]
pub struct Info {
    pub engine: bool,
    pub runtime: bool,
    pub disk: u64,
    pub screens: Vec<Screen>,
    pub mics: Vec<(String, String)>,
    /// Les captures de Zonshot (onglet Clips).
    pub list: Vec<Clip>,
    /// Les vidéos du dossier choisi (onglet Vidéos).
    pub gallery: Vec<Clip>,
}

pub struct Video {
    /// L'onglet Vidéo des paramètres est ouvert.
    pub tab: bool,
    /// Sur la page Vidéos : vrai pour l'onglet Clips, faux pour l'onglet Vidéos (dossier choisi).
    pub clips_tab: bool,
    pub info: Option<Info>,
    /// Téléchargement du moteur : fait, total.
    pub load: Option<(u64, u64)>,
    pub fail: String,
    pub testing: bool,
    pub test: Option<Result<String, String>>,
    /// Réponse du gardien (voir `CORE_VIDEO_STATE`), et quand elle est arrivée.
    pub state: usize,
    pub at: Instant,
}

impl Default for Video {
    fn default() -> Self {
        Video { tab: false, clips_tab: true, info: None, load: None, fail: String::new(), testing: false, test: None, state: 0, at: Instant::now() }
    }
}

impl Video {
    pub fn filming(&self) -> bool {
        self.state & 4 != 0
    }
    pub fn replaying(&self) -> bool {
        self.state & 2 != 0
    }
    pub fn starting(&self) -> bool {
        self.state & 8 != 0
    }
    pub fn secs(&self) -> u64 {
        (self.state >> 8) as u64 + self.at.elapsed().as_secs()
    }
    pub fn ready(&self) -> bool {
        self.info.as_ref().is_some_and(|i| i.engine)
    }
}

pub fn clock(s: u64) -> String {
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

pub fn span(s: u32) -> String {
    match s {
        60 => "1 min".into(),
        s if s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

/// Durée écrite dans un fichier MP4, sans lire les images.
fn mp4_duration(p: &Path) -> Option<u32> {
    let mut f = std::fs::File::open(p).ok()?;
    let len = f.metadata().ok()?.len();
    let (mut at, mut end) = (0u64, len);
    for _ in 0..4096 {
        if at + 8 > end {
            return None;
        }
        f.seek(SeekFrom::Start(at)).ok()?;
        let mut h = [0u8; 16];
        f.read_exact(&mut h[..8]).ok()?;
        let mut size = u32::from_be_bytes(h[..4].try_into().ok()?) as u64;
        let mut head = 8;
        if size == 1 {
            f.read_exact(&mut h[8..]).ok()?;
            size = u64::from_be_bytes(h[8..].try_into().ok()?);
            head = 16;
        }
        if size == 0 {
            size = end - at;
        }
        if size < head {
            return None;
        }
        match &h[4..8] {
            b"moov" => {
                end = (at + size).min(end);
                at += head;
            }
            b"mvhd" => {
                let mut b = [0u8; 32];
                f.read_exact(&mut b).ok()?;
                let n = |i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as u64;
                let (scale, time) = if b[0] == 1 { (n(20), n(24) << 32 | n(28)) } else { (n(12), n(16)) };
                return (time + scale / 2).checked_div(scale).map(|s| s as u32);
            }
            _ => at += size,
        }
    }
    None
}

/// Durée des autres conteneurs via les propriétés Windows, avec ffmpeg en dernier recours.
pub(crate) fn duration(p: &Path) -> Option<u32> {
    if let Some(n) = mp4_duration(p) { return Some(n); }
    use windows::{core::{GUID,HSTRING}, Win32::{Foundation::PROPERTYKEY,
        System::Com::StructuredStorage::{PropVariantToUInt64,PropVariantClear},
        UI::Shell::PropertiesSystem::{SHGetPropertyStoreFromParsingName,IPropertyStore,GPS_DEFAULT}}};
    let shell = unsafe {
        let store: windows::core::Result<IPropertyStore> =
            SHGetPropertyStoreFromParsingName(&HSTRING::from(p.as_os_str()),None,GPS_DEFAULT);
        store.ok().and_then(|store| {
            let key=PROPERTYKEY { fmtid: GUID::from_u128(0x64440490_4c8b_11d1_8b70_080036b11a03), pid:3 };
            let mut value=store.GetValue(&key).ok()?;
            let n=PropVariantToUInt64(&value).ok();
            let _=PropVariantClear(&mut value);
            n.filter(|n|*n>0).map(|n|((n+5_000_000)/10_000_000).max(1) as u32)
        })
    };
    if shell.is_some() {return shell}
    if !crate::ffmpeg::ready() {return None}
    use std::os::windows::process::CommandExt;
    let o=std::process::Command::new(crate::ffmpeg::path()).args(["-hide_banner","-i"]).arg(p)
        .creation_flags(0x0800_0000).output().ok()?;
    let info=String::from_utf8_lossy(&o.stderr);
    let time=info.split("Duration: ").nth(1)?.split(',').next()?;
    let parts:Vec<f64>=time.trim().split(':').filter_map(|s|s.parse().ok()).collect();
    if let [h,m,s]=parts.as_slice() {Some((h*3600.0+m*60.0+s).round().max(1.0) as u32)} else {None}
}

/// Les extensions vidéo que le lecteur sait lire (libmpv les décode toutes).
pub const VIDEO_EXT: &[&str] = &[
    "mp4", "m4v", "mkv", "webm", "mov", "qt", "avi", "wmv", "asf", "flv", "mpg", "mpeg", "ts", "m2ts", "mts", "m2t", "vob", "3gp", "3g2", "ogv", "ogm", "mxf", "nut", "dv", "divx", "nsv", "nsc", "rm", "rmvb", "f4v", "mpv", "m2v",
];

/// Une vidéo que Zonshot sait lire et mettre en ligne.
pub fn is_video(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| VIDEO_EXT.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Prépare une vidéo pour le web : son sommaire (`moov`) passe devant les images.
/// Le lecteur du navigateur ou de Discord démarre alors tout de suite, sans tout télécharger.
/// Renvoie le début du fichier refait en mémoire, puis les deux morceaux à envoyer tels quels. `None` : rien à changer.
pub fn web_ready(p: &Path) -> Option<(Vec<u8>, [(u64, u64); 2])> {
    const MOOV_MAX: u64 = 64 << 20;
    let mut f = std::fs::File::open(p).ok()?;
    let len = f.metadata().ok()?.len();
    let mut at = 0u64;
    let (mut ftyp, mut moov, mut data) = (0u64, None, None);
    while at + 8 <= len {
        let mut h = [0u8; 16];
        f.seek(SeekFrom::Start(at)).ok()?;
        f.read_exact(&mut h[..8]).ok()?;
        let mut size = u32::from_be_bytes(h[..4].try_into().ok()?) as u64;
        if size == 1 {
            f.read_exact(&mut h[8..]).ok()?;
            size = u64::from_be_bytes(h[8..].try_into().ok()?);
        } else if size == 0 {
            size = len - at;
        }
        if size < 8 || at + size > len {
            return None;
        }
        match &h[4..8] {
            b"ftyp" if at == 0 => ftyp = size,
            b"moov" => moov = Some((at, size)),
            b"mdat" if data.is_none() => data = Some(at),
            // Fichier en fragments : le sommaire est déjà réparti dans la vidéo.
            b"moof" => return None,
            _ => {}
        }
        at += size;
    }
    let ((start, size), first) = (moov?, data?);
    if start < first || ftyp == 0 || ftyp > 4096 || size > MOOV_MAX {
        return None;
    }
    let mut head = vec![0u8; (ftyp + size) as usize];
    f.seek(SeekFrom::Start(0)).ok()?;
    f.read_exact(&mut head[..ftyp as usize]).ok()?;
    f.seek(SeekFrom::Start(start)).ok()?;
    f.read_exact(&mut head[ftyp as usize..]).ok()?;
    // Les images reculent toutes de la taille du sommaire : leurs adresses aussi.
    shift(&mut head[ftyp as usize + 8..], size, start, 0)?;
    Some((head, [(ftyp, start - ftyp), (start + size, len - start - size)]))
}

/// Décale les adresses des images dans un sommaire. `None` : sommaire inattendu, on n'y touche pas.
fn shift(b: &mut [u8], by: u64, limit: u64, depth: u32) -> Option<()> {
    let mut at = 0;
    while at + 8 <= b.len() {
        let size = u32::from_be_bytes(b[at..at + 4].try_into().ok()?) as usize;
        let kind: [u8; 4] = b[at + 4..at + 8].try_into().ok()?;
        if size < 8 || at + size > b.len() {
            return None;
        }
        let body = &mut b[at + 8..at + size];
        let wide = &kind == b"co64";
        match &kind {
            b"trak" | b"mdia" | b"minf" | b"stbl" if depth < 6 => shift(body, by, limit, depth + 1)?,
            b"stco" | b"co64" => {
                let step = if wide { 8 } else { 4 };
                let n = u32::from_be_bytes(body.get(4..8)?.try_into().ok()?) as usize;
                for c in body.get_mut(8..8 + n.checked_mul(step)?)?.chunks_exact_mut(step) {
                    let old = c.iter().fold(0u64, |v, x| v << 8 | *x as u64);
                    // Des images après le sommaire ne bougeraient pas de la même façon.
                    if old >= limit {
                        return None;
                    }
                    let new = old + by;
                    if !wide && new > u32::MAX as u64 {
                        return None;
                    }
                    c.copy_from_slice(&new.to_be_bytes()[8 - step..]);
                }
            }
            _ => {}
        }
        at += size;
    }
    Some(())
}

/// Les vidéos du dossier, les plus récentes d'abord.
pub fn scan(dir: &Path) -> Vec<Clip> {
    let mut v: Vec<Clip> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if !is_video(&path) {
                return None;
            }
            let m = e.metadata().ok().filter(|m| m.is_file() && m.len() > 0)?;
            let d = m.created().or_else(|_| m.modified()).ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
            let name = path.file_name()?.to_string_lossy().into_owned();
            Some(Clip {
                secs: 0,
                mtime: crate::store::mtime(&m),
                replay: name.starts_with("Zonshot_clip_"),
                // Dimensions fictives : la miniature de Windows remplit toujours la carte.
                shot: Shot { name, path, created: d.as_secs() as i64, order: d.as_nanos(), mtime: 0, size: m.len(), w: 9600, h: 5400 },
            })
        })
        .collect();
    v.sort_by(|a, b| b.shot.order.cmp(&a.shot.order));
    // Un dossier rempli depuis des mois ne doit pas prendre de RAM.
    v.truncate(200);
    v.iter_mut().for_each(|c| c.secs = duration(&c.shot.path).unwrap_or(0));
    v
}

/// À appeler dans un fil où COM est démarré.
pub fn look(dir: &Path, gallery: &Path) -> Info {
    let engine = moteur::ready();
    Info { engine, runtime: moteur::runtime_ok(), disk: if engine { moteur::disk() } else { 0 }, screens: screens::screens(), mics: screens::mics(), list: scan(dir), gallery: scan(gallery) }
}

/// Miniature d'une vidéo, faite par Windows.
pub fn thumb(p: &Path, max: (u32, u32)) -> windows::core::Result<crate::imaging::Pixels> {
    let scale = (512.0 / max.0.max(max.1).max(1) as f32).min(1.0);
    let max = ((max.0 as f32 * scale).max(1.0) as u32, (max.1 as f32 * scale).max(1.0) as u32);
    let cache = thumb_cache_path(p, max);
    if let Some(px) = cache.as_deref().and_then(read_thumb_cache) {
        return Ok(px);
    }
    let px = shell_thumb(p, max, true).or_else(|_| {
        video_thumb(p, max).ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))
    }).or_else(|_| shell_thumb(p, max, false))?;
    // Un fichier en cours d'enregistrement ne doit pas laisser une miniature périmée.
    if cache == thumb_cache_path(p, max) {
        if let Some(cache) = cache { save_thumb_cache(&cache, &px); }
    }
    Ok(px)
}

fn thumb_cache_path(p: &Path, size: (u32, u32)) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let metadata = p.metadata().ok()?;
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    p.hash(&mut hash);
    metadata.len().hash(&mut hash);
    metadata.modified().ok()?.hash(&mut hash);
    size.hash(&mut hash);
    Some(crate::sys::local_dir().join("miniatures-video-v1").join(format!("{:016x}.bgra", hash.finish())))
}

fn read_thumb_cache(p: &Path) -> Option<crate::imaging::Pixels> {
    use std::io::Read;
    let mut f = std::fs::File::open(p).ok()?;
    let mut header = [0; 8];
    f.read_exact(&mut header).ok()?;
    let w = u32::from_le_bytes(header[..4].try_into().ok()?);
    let h = u32::from_le_bytes(header[4..].try_into().ok()?);
    if w == 0 || h == 0 || w > 1024 || h > 1024 { return None; }
    let len = (w * h * 4) as usize;
    if f.metadata().ok()?.len() != len as u64 + 8 { return None; }
    let mut px = vec![0; len];
    f.read_exact(&mut px).ok()?;
    Some(crate::imaging::Pixels { w, h, px })
}

fn save_thumb_cache(p: &Path, px: &crate::imaging::Pixels) {
    use std::io::Write;
    let Some(dir) = p.parent() else { return };
    if px.w > 1024 || px.h > 1024 || std::fs::create_dir_all(dir).is_err() { return; }
    let tmp = p.with_extension("tmp");
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&px.w.to_le_bytes())?;
        f.write_all(&px.h.to_le_bytes())?;
        f.write_all(&px.px)?;
        drop(f);
        std::fs::rename(&tmp, p)
    };
    if write().is_err() { let _ = std::fs::remove_file(&tmp); }
    // Seules nos miniatures sont supprimées, des plus anciennes aux plus récentes.
    let mut files: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "bgra"))
        .filter_map(|e| { let m = e.metadata().ok()?; Some((m.modified().ok()?, m.len(), e.path())) }).collect();
    files.sort_by_key(|e| e.0);
    let mut bytes: u64 = files.iter().map(|e| e.1).sum();
    let mut count = files.len();
    for (_, size, path) in files {
        if count <= 256 && bytes <= 64 * 1024 * 1024 { break; }
        if std::fs::remove_file(path).is_ok() { count -= 1; bytes = bytes.saturating_sub(size); }
    }
}

fn video_thumb(p: &Path, max: (u32, u32)) -> Option<crate::imaging::Pixels> {
    if !crate::ffmpeg::ready() || max.0 == 0 || max.1 == 0 || max.0 > 512 || max.1 > 512 {
        return None;
    }
    extract_thumb(p, max, &crate::ffmpeg::path())
}

fn extract_thumb(p: &Path, max: (u32, u32), ffmpeg: &Path) -> Option<crate::imaging::Pixels> {
    use std::os::windows::process::CommandExt;
    let (w, h) = max;
    let filter = format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}");
    for seek in ["1", "0"] {
        let out = std::process::Command::new(ffmpeg)
            .args(["-v", "error", "-nostdin", "-threads", "1", "-ss", seek, "-i"])
            .arg(p)
            .args(["-frames:v", "1", "-vf", &filter, "-threads", "1", "-f", "rawvideo", "-pix_fmt", "bgra", "pipe:1"])
            .creation_flags(0x0800_0000)
            .output().ok()?;
        if out.status.success() && out.stdout.len() == (w * h * 4) as usize {
            let mut px = out.stdout;
            px.chunks_exact_mut(4).for_each(|c| c[3] = 255);
            return Some(crate::imaging::Pixels { w, h, px });
        }
    }
    None
}

fn shell_thumb(p: &Path, max: (u32, u32), cached: bool) -> windows::core::Result<crate::imaging::Pixels> {
    use windows::Win32::Foundation::{E_FAIL, SIZE};
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::Shell::*;
    // Essais sous Linux : Windows n'est pas là pour faire la miniature.
    #[cfg(feature = "e2e")]
    if let Ok(px) = crate::imaging::decode_file(&p.with_extension("jpg"), Some(max), true) {
        return Ok(px);
    }
    unsafe {
        let f: IShellItemImageFactory = SHCreateItemFromParsingName(&windows::core::HSTRING::from(p.as_os_str()), None)?;
        // Assez grand pour remplir la carte, quel que soit le format de l'écran filmé.
        let side = max.0.max(max.1 * 16 / 9) as i32;
        let flags = SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK;
        let h = f.GetImage(SIZE { cx: side, cy: side }, if cached { flags | SIIGBF_INCACHEONLY } else { flags })?;
        let mut b = BITMAP::default();
        GetObjectW(h.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut b as *mut _ as *mut _));
        let (w, z) = (b.bmWidth, b.bmHeight.abs());
        if w <= 0 || z <= 0 || w > 1024 || z > 1024 {
            let _ = DeleteObject(h.into());
            return Err(E_FAIL.into());
        }
        let mut px = vec![0u8; (w.max(0) * z * 4) as usize];
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -z, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(None);
        let n = GetDIBits(dc, h, 0, z as u32, Some(px.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(h.into());
        if n == 0 || w <= 0 || z <= 0 {
            return Err(E_FAIL.into());
        }
        px.chunks_exact_mut(4).for_each(|c| c[3] = 255);
        Ok(crate::imaging::Pixels { w: w as u32, h: z as u32, px })
    }
}

const RED: u32 = 0xFF3B4E;

impl App {
    pub(crate) fn video_ready(&self) -> bool {
        self.video.ready() && self.cfg.video.on
    }

    /// Écran retenu par les réglages.
    fn video_screen(&self) -> Screen {
        let v = self.video.info.as_ref().map(|i| i.screens.as_slice()).unwrap_or(&[]);
        let id = &self.cfg.video.screen;
        v.iter().find(|s| !id.is_empty() && s.id == *id).or(v.first()).cloned().unwrap_or(Screen { id: String::new(), name: "Écran principal".into(), size: (1920, 1080), at: (0, 0), main: true })
    }

    fn plan_text(&self) -> String {
        let s = self.video_screen();
        let (h, fps) = (self.cfg.video.size(s.size).1, self.cfg.video.plan().1);
        format!("{h}p, {fps} images par seconde, {}", s.name)
    }

    pub(crate) fn video_do(&mut self, d: Do) {
        self.cmds.push(Cmd::Video(d));
    }

    pub(crate) fn open_video_settings(&mut self) {
        self.set_page(Page::Settings);
        self.video.tab = true;
        self.scroll[10] = Default::default();
        self.video_do(Do::Refresh);
    }

    // ---------------------------------------------------------------- page Vidéos

    pub(crate) fn videos_page(&mut self, ui: &mut Ui, p: &mut P, a: R, oy: f32) {
        let x = a.x + PAD;
        let w = (a.w - 2.0 * PAD).max(1.0);
        p.text("Vidéos", r(x, 50.0, (w - 310.0).clamp(100.0, 300.0), 40.0), 28.0, 700, Al::L, fg());
        if self.video_ready() && ui.button(p, id("v-set"), r(x + w - 120.0, 52.0, 120.0, 38.0), Some(Ic::Sliders), "Réglages", Btn::Plain) {
            self.open_video_settings();
        }
        let view = r(a.x, 112.0, a.w, a.h - 112.0);
        if self.video.info.is_none() {
            return;
        }
        if !self.video_ready() {
            let c = r(x, view.y + oy, w, 0.0);
            self.video_setup(ui, p, c);
            return;
        }
        // Onglets : Clips (captures de Zonshot) ou Vidéos (dossier choisi).
        let cur = if self.video.clips_tab { 0 } else { 1 };
        if let Some(k) = ui.segment(p, id("v-tab"), r(x, 52.0, 220.0, 38.0), &["Clips", "Vidéos"], cur) {
            self.video.clips_tab = k == 0;
            self.scroll[11] = Default::default();
        }
        let clips = self.video.clips_tab;
        let list: Vec<Clip> = self.video.info.as_ref().map(|i| if clips { i.list.clone() } else { i.gallery.clone() }).unwrap_or_default();
        let cols = ((w + 16.0) / 300.0).floor().max(2.0);
        let cw = (w - (cols - 1.0) * 16.0) / cols;
        let ch = (cw - 14.0) * 9.0 / 16.0 + 7.0 + 58.0;
        let rows = (list.len() as f32 / cols).ceil();
        // Le bandeau d'enregistrement n'apparaît que sur l'onglet Clips ; l'onglet Vidéos garde une ligne pour les boutons.
        let top = if clips { 168.0 } else { 46.0 };
        let content = top + if list.is_empty() { 256.0 } else { 40.0 + rows * (ch + 16.0) } + 10.0;
        let free = self.dialog.is_none() && self.menu.is_none();
        ui.set_clip(Some(view));
        p.clip(view, |p| {
            let s = self.scroller(ui, p, 11, view, content, free);
            let y0 = view.y - s + oy;
            if clips {
                self.deck(ui, p, r(x, y0 + 4.0, w, 140.0));
            }
            let y = y0 + top;
            if list.is_empty() {
                let b = r(x, y + 36.0, w, 190.0);
                p.fill(b, 16.0, card());
                p.stroke(b, 16.0, 1.0, hair());
                p.icon(Ic::Film, (b.mid().0, b.y + 58.0), 34.0, soft());
                if clips {
                    p.text("Aucune vidéo pour l'instant", r(b.x, b.y + 84.0, b.w, 28.0), 17.0, 600, Al::M, fg());
                    let t = format!("Appuie sur {} pour filmer ton écran.", self.cfg.video.rec_key.label());
                    p.text(&t, r(b.x, b.y + 113.0, b.w, 24.0), 13.5, 400, Al::M, soft());
                } else {
                    p.text("Aucune vidéo dans ce dossier", r(b.x, b.y + 84.0, b.w, 28.0), 17.0, 600, Al::M, fg());
                    p.text("Choisis le dossier de tes vidéos avec le bouton à droite.", r(b.x, b.y + 113.0, b.w, 24.0), 13.5, 400, Al::M, soft());
                }
                // Le bouton de dossier reste visible même sans vidéo.
                self.videos_folder_button(ui, p, r(x, y - 8.0, w, 34.0), clips);
                return;
            }
            let n = list.len();
            p.text(&if n == 1 { "1 vidéo".to_string() } else { format!("{n} vidéos") }, r(x, y - 4.0, 300.0, 30.0), 15.0, 600, Al::L, soft());
            self.videos_folder_button(ui, p, r(x, y - 8.0, w, 34.0), clips);
            for (i, c) in list.iter().enumerate() {
                let b = r(x + (i as f32 % cols).floor() * (cw + 16.0), y + 36.0 + (i as f32 / cols).floor() * (ch + 16.0), cw, ch);
                if b.bottom() > view.y && b.y < view.bottom() {
                    self.clip_card(ui, p, c, b, i);
                }
            }
        });
        ui.set_clip(None);
    }

    /// Bouton de dossier, à droite de la liste. Sur l'onglet Vidéos, on peut changer de dossier.
    fn videos_folder_button(&mut self, ui: &mut Ui, p: &mut P, band: R, clips: bool) {
        if clips {
            if ui.button(p, id("v-dir"), r(band.right() - 118.0, band.y, 118.0, 34.0), Some(Ic::Folder), "Dossier", Btn::Plain) {
                self.cmds.push(Cmd::Reveal(self.cfg.video.dir.clone()));
            }
            return;
        }
        if ui.button(p, id("v-open"), r(band.right() - 108.0, band.y, 108.0, 34.0), Some(Ic::Open), "Ouvrir", Btn::Plain) {
            self.cmds.push(Cmd::Reveal(self.cfg.video.gallery.clone()));
        }
        if ui.button(p, id("v-pick"), r(band.right() - 108.0 - 194.0, band.y, 186.0, 34.0), Some(Ic::Folder), "Choisir le dossier", Btn::Plain) {
            self.video_do(Do::PickGallery);
        }
    }

    /// Commandes : filmer, garder un clip, état du replay.
    fn deck(&mut self, ui: &mut Ui, p: &mut P, b: R) {
        let (rec, wait) = (self.video.filming(), self.video.starting());
        p.fill(b, 18.0, card());
        let hot = ui.anim(id("deck"), rec as u8 as f32, 300.0);
        p.fill(b, 18.0, fade(rgb(RED), 0.10 * hot));
        p.stroke(b, 18.0, 1.0, blend(hair(), fade(rgb(RED), 0.6), hot));

        // Le gros bouton : un rond qui devient un carré pendant le film.
        let me = id("v-rec");
        let m = (b.x + 70.0, b.mid().1);
        let q = ui.zone(r(m.0 - 40.0, m.1 - 40.0, 80.0, 80.0), me, true);
        let (hv, dn) = (ui.anim(sub(me, 1), q.hover as u8 as f32, 140.0), ui.anim(sub(me, 2), q.down as u8 as f32, 70.0));
        p.circle(m, 36.0 + 2.0 * hv - 2.0 * dn, Some(3.0), blend(veil(0.35), rgb(RED), hv.max(hot)));
        let k = 27.0 - 13.0 * hot - 2.0 * dn;
        p.fill_plain(r(m.0 - k, m.1 - k, 2.0 * k, 2.0 * k), 27.0 - 21.0 * hot - 2.0 * dn, rgb(RED));
        if ui.focused(me) {
            p.circle(m, 43.0, Some(2.0), accent());
        }
        if q.clicked && !wait {
            self.video_do(Do::Record);
        }

        // À droite : le replay.
        let v = self.cfg.video.clone();
        let rw = 268.0f32.min(b.w * 0.42);
        let rx = b.right() - rw - 22.0;
        let tx = b.x + 130.0;
        let tw = rx - tx - 24.0;
        let (t, d) = match (rec, wait) {
            (true, _) => (clock(self.video.secs()), "Enregistrement en cours".to_string()),
            (_, true) => ("Démarrage".into(), "Le moteur vidéo se prépare.".into()),
            _ => ("Filmer l'écran".into(), self.plan_text()),
        };
        p.text(&t, r(tx, b.y + 30.0, tw, 32.0), 22.0, 700, Al::L, fg());
        p.para(&d, tx, b.y + 64.0, tw, 13.5, soft());
        p.text(&format!("Raccourci : {}", v.rec_key.label()), r(tx, b.bottom() - 36.0, tw, 20.0), 12.5, 400, Al::L, if self.key_ok[2] { soft() } else { warn() });

        p.fill(r(rx - 12.0, b.y + 24.0, 1.0, b.h - 48.0), 0.0, hair());
        let on = self.video.replaying();
        p.icon(Ic::Clip, (rx + 18.0, b.y + 38.0), 21.0, if on { accent() } else { soft() });
        p.text("Replay", r(rx + 38.0, b.y + 25.0, 120.0, 26.0), 16.0, 600, Al::L, fg());
        if ui.toggle(p, id("v-replay"), rx + rw - 44.0, b.y + 26.0, v.replay) {
            self.cfg.video.replay ^= true;
            self.cmds.push(Cmd::Save);
        }
        let d = match (v.replay, on) {
            (false, _) => "Garde en continu les dernières secondes.".to_string(),
            (_, true) => format!("Les {} dernières sont prêtes.", if v.secs < 60 { format!("{} secondes", v.secs) } else { span(v.secs).replace("min", "minutes").replace("1 minutes", "60 secondes") }),
            _ if v.games => "Attend un programme en plein écran.".into(),
            _ => "Démarrage…".into(),
        };
        p.para(&d, rx + 4.0, b.y + 56.0, rw - 4.0, 12.5, soft());
        let c = r(rx, b.bottom() - 54.0, rw, 38.0);
        let label = format!("Garder le clip, {}", v.clip_key.label());
        if on {
            if ui.button(p, id("v-clip"), c, None, &label, Btn::Plain) {
                self.video_do(Do::Clip);
            }
        } else {
            p.with(0.45, |p| {
                p.fill(c, 10.0, card_hi());
                p.text(&label, c, 14.0, 600, Al::M, soft());
            });
        }
        if rec {
            // L'heure avance d'une seconde à la fois : pas besoin de dessiner entre deux.
            self.play_wait = Some(1000 - (self.video.at.elapsed().as_millis() % 1000) as u32);
        }
    }

    fn clip_card(&mut self, ui: &mut Ui, p: &mut P, c: &Clip, b: R, i: usize) {
        let me = sub(id("clip"), id(&c.shot.path.to_string_lossy()));
        let online = self.links.live_at(&c.shot.path, c.shot.size, c.mtime).is_some();
        let e = ui.since(self.page_t0, 40.0 + (i.min(9)) as f32 * 28.0, 260.0);
        let b = b.dy((1.0 - e) * 11.0);
        let q = ui.zone(b, me, true);
        // Sur un de ses boutons, la souris reste sur la carte : sinon ils clignotent.
        let over = b.has(ui.mouse) && ui.hot != 0 && !self.overlay_open() && self.page_area().has(ui.mouse);
        let hv = ui.anim(sub(me, 1), (over || ui.focused(me)) as u8 as f32, 150.0);
        let b = b.dy(-2.0 * hv);
        p.with(e, |p| {
            p.fill(b, 14.0, blend(card(), card_hi(), hv));
            p.stroke(b, 14.0, 1.0 + 0.6 * hv, blend(hair(), accent(), 0.6 * hv));
            let t = r(b.x + 7.0, b.y + 7.0, b.w - 14.0, b.h - 7.0 - 58.0);
            self.thumb(ui, p, &c.shot, t, 9.0);
            // Le bouton lecture apparaît au survol.
            p.with(hv, |p| {
                p.fill(t, 9.0, rgba(0x000000, 0.28));
                p.circle(t.mid(), 23.0, None, rgba(0x000000, 0.55));
                p.icon(Ic::Play, (t.mid().0 + 1.5, t.mid().1), 24.0, white());
            });
            if c.secs > 0 {
                let s = clock(c.secs as u64);
                let sw = p.width(&s, 11.5, 600) + 14.0;
                let k = r(t.right() - sw - 7.0, t.bottom() - 27.0, sw, 20.0);
                p.fill(k, 6.0, rgba(0x000000, 0.68));
                p.text(&s, k, 11.5, 600, Al::M, white());
            }
            let tag = r(t.x + 7.0, t.y + 7.0, if c.replay { 48.0 } else { 54.0 }, 20.0);
            p.fill(tag, 6.0, rgba(0x000000, 0.68));
            p.text(if c.replay { "Clip" } else { "Vidéo" }, tag, 11.5, 600, Al::M, white());
            let name = c.shot.name.rsplit_once('.').map_or(c.shot.name.as_str(), |n| n.0);
            p.text(name, r(b.x + 14.0, b.bottom() - 51.0, b.w - 28.0, 22.0), 13.5, 600, Al::L, fg());
            let monte = monteur::is_montage(&c.shot.path);
            let date_w = if monte { b.w - 128.0 } else { b.w - 50.0 };
            p.text(&format!("{}, {}", sys::pretty_date(c.shot.created), sys::pretty_size(c.shot.size)), r(b.x + 14.0, b.bottom() - 30.0, date_w.max(60.0), 18.0), 12.0, 400, Al::L, soft());
            // Badge rouge : cette vidéo est un montage.
            if monte {
                let bw = 62.0;
                let mb = r(b.right() - 14.0 - bw - if online { 20.0 } else { 0.0 }, b.bottom() - 31.0, bw, 18.0);
                p.fill(mb, 5.0, danger());
                p.text("Montage", mb, 10.5, 700, Al::M, white());
            }
            if online {
                p.icon(Ic::Link, (b.right() - 22.0, b.bottom() - 21.0), 15.0, accent());
            }
            self.progress(ui, p, &c.shot.path, t, 9.0);
        });
        if hv > 0.05 {
            let k = r(b.right() - 14.0 - 5.0 * 32.0, b.y + 14.0, 5.0 * 32.0, 32.0);
            let mut act: Option<u8> = None;
            p.with(hv, |p| {
                p.fill(k, 8.0, pop());
                // Clap : ouvre le monteur. Puis lien, copie, dossier, corbeille.
                for (j, ic) in [Ic::Clapper, Ic::Link, Ic::Copy, Ic::Folder, Ic::Trash].into_iter().enumerate() {
                    let col = match j {
                        0 => accent(),
                        1 if online => accent(),
                        4 => danger(),
                        _ => soft(),
                    };
                    if ui.icon_button(p, sub(me, 10 + j as u64), r(k.x + j as f32 * 32.0, k.y, 32.0, 32.0), ic, col, false) {
                        act = Some(j as u8);
                    }
                }
            });
            match act {
                Some(0) => self.cmds.push(Cmd::Montage(c.shot.path.clone())),
                Some(1) => self.link_action(c.shot.path.clone()),
                Some(2) => self.video_do(Do::CopyFile(c.shot.path.clone())),
                Some(3) => self.cmds.push(Cmd::Reveal(c.shot.path.clone())),
                Some(4) => self.video_do(Do::Trash(c.shot.path.clone())),
                _ => {}
            }
        }
        if q.clicked {
            self.video_do(Do::Play(c.shot.path.clone()));
        }
        if q.right {
            self.open_menu(ui.mouse, crate::panels::Of::Clip(c.shot.path.clone()));
        }
    }

    // ---------------------------------------------------------------- installation

    /// Première fois : ce que fait la vidéo, et le bouton qui télécharge le moteur.
    fn video_setup(&mut self, ui: &mut Ui, p: &mut P, at: R) {
        let ready = self.video.ready();
        let b = r(at.x, at.y + 4.0, at.w, 412.0);
        p.fill(b, 18.0, card());
        p.with(0.08, |p| p.fill_brand(b, 18.0));
        p.stroke(b, 18.0, 1.0, hair());
        let x = b.x + 34.0;
        let w = b.w - 68.0;
        let k = r(x, b.y + 34.0, 56.0, 56.0);
        p.fill_brand(k, 14.0);
        p.icon(Ic::Film, k.mid(), 30.0, on_brand());
        p.text("Filme ton écran", r(x + 76.0, b.y + 32.0, w - 80.0, 34.0), 25.0, 700, Al::L, fg());
        p.text("Avec le moteur d'OBS Studio. OBS n'est jamais ouvert, tout se règle ici.", r(x + 76.0, b.y + 66.0, w - 80.0, 24.0), 14.0, 400, Al::L, soft());
        let mo = moteur::weight().div_ceil(1_000_000);
        let rows = [
            (Ic::Rec, "Enregistrement", "Écran entier, son du PC et micro, dans un fichier MP4.".to_string()),
            (Ic::Clip, "Replay", "Un raccourci garde les dernières secondes, jusqu'à 5 minutes.".to_string()),
            (Ic::Bolt, "Rien en réserve", "Le moteur tourne à part et se ferme dès qu'il ne filme plus.".to_string()),
        ];
        for (i, (ic, t, d)) in rows.into_iter().enumerate() {
            let e = ui.since(self.page_t0, 60.0 + i as f32 * 45.0, 260.0);
            let y = b.y + 122.0 + i as f32 * 58.0 + (1.0 - e) * 12.0;
            p.with(e, |p| {
                let c = r(x, y, 42.0, 42.0);
                p.with(0.22, |p| p.fill_brand(c, 10.0));
                p.icon(ic, c.mid(), 21.0, accent());
                p.text(t, r(x + 58.0, y + 1.0, w - 60.0, 22.0), 14.5, 600, Al::L, fg());
                p.text(&d, r(x + 58.0, y + 21.0, w - 60.0, 20.0), 13.0, 400, Al::L, soft());
            });
        }
        let y = b.bottom() - 96.0;
        if let Some((done, all)) = self.video.load {
            let f = if all == 0 { 0.0 } else { done as f32 / all as f32 };
            let f = ui.anim_from(id("v-load"), 0.0, f, 220.0);
            p.text("Téléchargement du moteur", r(x, y, w - 160.0, 22.0), 14.0, 600, Al::L, fg());
            let t = if all == 0 { "Vérification des fichiers".into() } else { format!("{} sur {}", sys::pretty_size(done), sys::pretty_size(all)) };
            p.text(&t, r(x + w - 200.0, y, 200.0, 22.0), 13.0, 400, Al::Rt, soft());
            p.fill(r(x, y + 32.0, w, 8.0), 4.0, track());
            p.fill_brand(r(x, y + 32.0, (w * f).max(8.0), 8.0), 4.0);
            return;
        }
        let label = if ready { "Activer la vidéo".to_string() } else { format!("Installer le moteur, {mo} Mo") };
        if ui.button(p, id("v-install"), r(x, y, 262.0, 50.0), Some(if ready { Ic::Check } else { Ic::Up }), &label, Btn::Main) {
            if ready {
                self.cfg.video.on = true;
                self.cmds.push(Cmd::Save);
            } else {
                self.video.fail.clear();
                self.video.load = Some((0, 0));
                self.video_do(Do::Install);
            }
        }
        let (t, c) = if self.video.fail.is_empty() {
            ("Pris sur la page officielle d'OBS Studio, puis vérifié. Logiciel libre, licence GPL.", soft())
        } else {
            (self.video.fail.as_str(), warn())
        };
        p.para(t, x + 282.0, y + 5.0, w - 286.0, 12.5, c);
    }

    // ---------------------------------------------------------------- réglages

    pub(crate) fn video_settings(&mut self, ui: &mut Ui, p: &mut P, a: R, oy: f32) {
        let view = r(a.x, 112.0, a.w, a.h - 112.0);
        let w = (a.w - 2.0 * PAD).max(1.0);
        let x = a.x + PAD;
        let Some(info) = self.video.info.take() else { return };
        self.video.info = Some(info);
        if !self.video_ready() {
            self.video_setup(ui, p, r(x, view.y + oy, w, 0.0));
            return;
        }
        const RH: f32 = 66.0;
        let v = self.cfg.video.clone();
        let custom = v.preset == CUSTOM_PRESET;
        let screen_h = self.video_screen().size.1;
        // Une vidéo plus grande que l'écran : à dire, elle ne montre pas plus de détails.
        let grown = v.plan().0 > screen_h.max(1080);
        let bad = !self.video.info.as_ref().is_some_and(|i| i.runtime);
        let free = self.dialog.is_none() && self.menu.is_none();
        // Titre et hauteur de chaque groupe.
        let groups: [(&str, f32); 8] = [
            ("Qualité", 226.0 + if grown { 26.0 } else { 0.0 } + if custom { 3.0 * RH } else { 0.0 }),
            ("Écran", 2.0 * RH),
            ("Son", (2.0 + v.desk as u8 as f32 + 3.0 * v.mic as u8 as f32 + (v.mic && v.desk) as u8 as f32) * RH),
            ("Replay", if v.replay { 3.0 * RH } else { RH }),
            ("Raccourcis et dossier", 3.0 * RH),
            ("Moteur", (2.0 + bad as u8 as f32) * RH),
            ("Visualiseur de frappe", 3.0 * RH),
            ("Notification", 3.0 * RH),
        ];
        let content: f32 = groups.iter().map(|g| 40.0 + g.1 + 26.0).sum::<f32>() + 10.0;
        ui.set_clip(Some(view));
        p.clip(view, |p| {
            let s = self.scroller(ui, p, 10, view, content, free && !self.recording);
            let mut y = view.y - s + oy;
            let mut save = false;
            let mut open = |p: &mut P, i: usize| -> f32 {
                let (name, h) = groups[i];
                p.text(name, r(x, y, w, 30.0), 16.0, 600, Al::L, fg());
                let b = r(x, y + 38.0, w, h);
                p.fill(b, 14.0, card());
                p.stroke(b, 14.0, 1.0, hair());
                y += 40.0 + h + 26.0;
                b.y
            };
            let rx = x + w - 20.0;
            let row = |p: &mut P, y: f32, first: bool, t: &str, d: &str, room: f32, c: C| {
                if !first {
                    p.fill(r(x + 20.0, y, w - 40.0, 1.0), 0.0, hair());
                }
                p.text(t, r(x + 20.0, y + 11.0, w - room - 50.0, 22.0), 14.0, 600, Al::L, fg());
                p.text(d, r(x + 20.0, y + 33.0, w - room - 50.0, 20.0), 12.5, 400, Al::L, c);
            };
            let scr = self.video_screen();

            // Qualité
            let g = open(p, 0);
            let tw = (w - 40.0 - 2.0 * 10.0) / 3.0;
            for (n, i) in crate::config::PRESET_ORDER.into_iter().enumerate() {
                let one = crate::config::Video { preset: i, ..v.clone() };
                let (_, fps, _) = one.plan();
                let me = sub(id("v-preset"), i as u64);
                let c = r(x + 20.0 + (n % 3) as f32 * (tw + 10.0), g + 16.0 + (n / 3) as f32 * 102.0, tw, 92.0);
                let q = ui.zone(c, me, true);
                let on = ui.anim(sub(me, 1), (v.preset == i) as u8 as f32, 200.0);
                let hv = ui.anim(sub(me, 2), q.hover as u8 as f32, 130.0);
                p.fill(c, 11.0, blend(card_hi(), fg(), 0.05 * hv));
                p.with(0.2 * on, |p| p.fill_brand(c, 11.0));
                p.stroke(c, 11.0, 1.0, hair());
                p.with(on, |p| p.stroke_brand(c, 11.0, 2.0));
                p.text(PRESETS[i].0, r(c.x, c.y + 13.0, c.w, 22.0), 14.5, 600, Al::M, fg());
                p.text(&format!("{}p, {fps} i/s", one.size(scr.size).1), r(c.x, c.y + 37.0, c.w, 20.0), 12.5, 400, Al::M, soft());
                p.text(&format!("{} Mo/min max.", (one.kbps(scr.size) as f32 * 60.0 / 8000.0).round()), r(c.x, c.y + 58.0, c.w, 18.0), 11.5, 400, Al::M, soft());
                if ui.focused(me) {
                    p.stroke(c.grow(3.0), 13.0, 2.0, accent());
                }
                if q.clicked && v.preset != i {
                    if i == CUSTOM_PRESET {
                        // On part du préréglage qu'on quitte.
                        (self.cfg.video.height, self.cfg.video.fps, self.cfg.video.quality) = v.plan();
                    }
                    self.cfg.video.preset = i;
                    save = true;
                }
            }
            if grown {
                let t = format!("Ton écran fait {screen_h}p : l'image est agrandie. Utile pour YouTube, plus lourd pour le PC.");
                p.text(&t, r(x + 20.0, g + 218.0, w - 40.0, 22.0), 12.5, 400, Al::L, soft());
            }
            if custom {
                let g = g + 226.0 + if grown { 26.0 } else { 0.0 };
                let vv = &mut self.cfg.video;
                row(p, g, false, "Définition", "1440p et 4K demandent une bonne carte graphique.", 400.0, soft());
                let cur = HEIGHTS.iter().position(|n| *n == v.height).unwrap_or(1);
                if let Some(i) = ui.segment(p, id("v-h"), r(rx - 400.0, g + 14.0, 400.0, 38.0), &["480p", "720p", "1080p", "1440p", "4K", "Écran"], cur) {
                    vv.height = HEIGHTS[i];
                    save = true;
                }
                row(p, g + RH, false, "Images par seconde", "60 pour les jeux. 30 pour un PC peu puissant.", 210.0, soft());
                let cur = FPS.iter().position(|n| *n == v.fps).unwrap_or(1);
                if let Some(i) = ui.segment(p, id("v-fps"), r(rx - 210.0, g + RH + 14.0, 210.0, 38.0), &["30", "60", "120"], cur) {
                    vv.fps = FPS[i];
                    save = true;
                }
                row(p, g + 2.0 * RH, false, "Finesse de l'image", "Plus fine : plus lourde sur le disque et en RAM.", 270.0, soft());
                if let Some(i) = ui.segment(p, id("v-q"), r(rx - 270.0, g + 2.0 * RH + 14.0, 270.0, 38.0), &["Légère", "Normale", "Haute", "Max."], v.quality) {
                    vv.quality = i;
                    save = true;
                }
            }

            // Écran
            let g = open(p, 1);
            let d = format!("{} × {} pixels{}", scr.size.0, scr.size.1, if scr.main { ", écran principal" } else { "" });
            let bw = (p.width(&scr.name, 14.0, 600) + 62.0).clamp(130.0, 300.0);
            row(p, g, true, "Écran à filmer", &d, bw, soft());
            let b = r(rx - bw, g + 14.0, bw, 38.0);
            if ui.button(p, id("v-screen"), b, Some(Ic::Down), &scr.name, Btn::Plain) {
                self.open_menu((b.x, b.bottom() + 4.0), Of::Screens);
            }
            row(p, g + RH, false, "Montrer la souris", "Le curseur apparaît dans la vidéo.", 44.0, soft());
            if ui.toggle(p, id("v-cur"), rx - 44.0, g + RH + 21.0, v.cursor) {
                self.cfg.video.cursor ^= true;
                save = true;
            }

            // Son
            let mut g = open(p, 2);
            let volume = |ui: &mut Ui, p: &mut P, key: &str, g: f32, now: u32, hi: u32| -> Option<u32> {
                p.text(&format!("{now} %"), r(rx - 230.0, g, 46.0, RH), 13.0, 600, Al::Rt, soft());
                ui.slider(p, id(key), r(rx - 170.0, g + 23.0, 170.0, 20.0), now, 0, hi)
            };
            row(p, g, true, "Son du PC", "Jeux, musique et voix des autres.", 44.0, soft());
            if ui.toggle(p, id("v-desk"), rx - 44.0, g + 21.0, v.desk) {
                self.cfg.video.desk ^= true;
                save = true;
            }
            g += RH;
            if v.desk {
                row(p, g, false, "Volume du PC", "Change aussi pendant un enregistrement.", 230.0, soft());
                if let Some(n) = volume(ui, p, "v-dvol", g, v.desk_vol, 100) {
                    self.cfg.video.desk_vol = n;
                    save = true;
                }
                g += RH;
            }
            row(p, g, false, "Micro", "Ta voix dans la vidéo.", 44.0, soft());
            if ui.toggle(p, id("v-mic"), rx - 44.0, g + 21.0, v.mic) {
                self.cfg.video.mic ^= true;
                save = true;
            }
            g += RH;
            if v.mic {
                let mics = self.video.info.as_ref().map(|i| i.mics.as_slice()).unwrap_or(&[]);
                let name = match mics.iter().find(|m| m.0 == v.mic_id) {
                    Some(m) => m.1.clone(),
                    None => "Celui de Windows".to_string(),
                };
                let none = mics.is_empty();
                let bw = (p.width(&name, 14.0, 600) + 62.0).clamp(130.0, 340.0);
                row(p, g, false, "Micro utilisé", if none { "Aucun micro branché." } else { "Clique pour changer." }, bw, if none { warn() } else { soft() });
                let b = r(rx - bw, g + 14.0, bw, 38.0);
                if ui.button(p, id("v-micid"), b, Some(Ic::Down), &name, Btn::Plain) {
                    self.open_menu((b.x, b.bottom() + 4.0), Of::Mics);
                }
                g += RH;
                row(p, g, false, "Volume du micro", "Au-dessus de 100 %, ta voix est amplifiée.", 230.0, soft());
                if let Some(n) = volume(ui, p, "v-mvol", g, v.mic_vol, 200) {
                    self.cfg.video.mic_vol = n;
                    save = true;
                }
                g += RH;
                row(p, g, false, "Réduction de bruit", "Enlève le ventilateur et le clavier.", 44.0, soft());
                if ui.toggle(p, id("v-noise"), rx - 44.0, g + 21.0, v.denoise) {
                    self.cfg.video.denoise ^= true;
                    save = true;
                }
                g += RH;
            }
            if v.mic && v.desk {
                row(p, g, false, "Pistes séparées", "Ajoute une piste pour le PC et une pour le micro, utiles au montage.", 44.0, soft());
                if ui.toggle(p, id("v-tracks"), rx - 44.0, g + 21.0, v.tracks) {
                    self.cfg.video.tracks ^= true;
                    save = true;
                }
            }

            // Replay
            let g = open(p, 3);
            let d = format!("{} garde ce qui vient de se passer.", v.clip_key.label());
            row(p, g, true, "Garder les dernières secondes", &d, 44.0, soft());
            if ui.toggle(p, id("v-replay2"), rx - 44.0, g + 21.0, v.replay) {
                self.cfg.video.replay ^= true;
                save = true;
            }
            if v.replay {
                // Le chiffre utile avant de choisir : la RAM que ça peut prendre.
                let d = format!("RAM : jusqu'à {} Mo en plus.", v.replay_mb(scr.size));
                row(p, g + RH, false, "Durée gardée", &d, 340.0, soft());
                let names = SECS.map(span);
                let cur = SECS.iter().position(|n| *n == v.secs).unwrap_or(1);
                if let Some(i) = ui.segment(p, id("v-secs"), r(rx - 340.0, g + RH + 14.0, 340.0, 38.0), &[&names[0], &names[1], &names[2], &names[3], &names[4]], cur) {
                    self.cfg.video.secs = SECS[i];
                    save = true;
                }
                let d = if v.games { "Rien ne tourne le reste du temps." } else { "Le replay tourne tout le temps, même sur le bureau." };
                row(p, g + 2.0 * RH, false, "Seulement en plein écran", d, 44.0, soft());
                if ui.toggle(p, id("v-games"), rx - 44.0, g + 2.0 * RH + 21.0, v.games) {
                    self.cfg.video.games ^= true;
                    save = true;
                }
            }

            // Raccourcis et dossier
            let g = open(p, 4);
            for (i, (t, d)) in [("Commencer ou arrêter", "Une fois pour filmer, une deuxième fois pour terminer."), ("Garder le clip", "Enregistre les dernières secondes du replay.")].into_iter().enumerate() {
                let (n, y) = (2 + i, g + i as f32 * RH);
                let rec = self.recording && self.rec_key == n;
                let key = if i == 0 { v.rec_key } else { v.clip_key };
                let label = if rec { "Appuie sur une touche".into() } else { key.label() };
                let bw = (p.width(&label, 14.0, 600) + 40.0).max(110.0);
                let (d, c) = match (rec, self.key_ok[n]) {
                    (true, _) => ("Échap pour garder le raccourci actuel.", soft()),
                    (_, false) => ("Déjà pris par une autre application. Choisis une autre touche.", warn()),
                    _ => (d, soft()),
                };
                row(p, y, i == 0, t, d, bw, c);
                let me = sub(id("v-key"), n as u64);
                if ui.button(p, me, r(rx - bw, y + 14.0, bw, 38.0), None, &label, if rec { Btn::Main } else { Btn::Plain }) && !self.recording {
                    self.recording = true;
                    self.rec_key = n;
                    ui.focus = me;
                    ui.keys.clear();
                }
            }
            let y = g + 2.0 * RH;
            row(p, y, false, "Dossier des vidéos", &v.dir.display().to_string(), 230.0, soft());
            if ui.button(p, id("v-browse"), r(rx - 110.0, y + 14.0, 110.0, 38.0), None, "Parcourir", Btn::Plain) {
                self.video_do(Do::Browse);
            }
            if ui.button(p, id("v-open"), r(rx - 222.0, y + 14.0, 102.0, 38.0), None, "Ouvrir", Btn::Plain) {
                self.cmds.push(Cmd::Reveal(v.dir.clone()));
            }

            // Moteur
            let mut g = open(p, 5);
            let d = match (&self.video.test, self.video.testing) {
                (_, true) => ("Il filme trois secondes, puis efface la vidéo.".to_string(), soft()),
                (Some(Ok(s)), _) => (s.clone(), accent()),
                (Some(Err(s)), _) => (s.clone(), warn()),
                _ => (format!("Installé, {} sur le disque.", sys::pretty_size(self.video.info.as_ref().map_or(0, |i| i.disk))), soft()),
            };
            row(p, g, true, &format!("OBS Studio {}", moteur::VERSION), &d.0, 250.0, d.1);
            let l = if self.video.testing { "Test en cours" } else { "Tester" };
            let busy = self.video.testing || self.video.state & 1 != 0;
            if ui.button(p, id("v-test"), r(rx - 240.0, g + 14.0, 124.0, 38.0), None, l, Btn::Plain) && !self.video.testing {
                if busy {
                    self.video.test = Some(Ok("Le moteur tourne déjà : il marche.".into()));
                } else {
                    self.video.testing = true;
                    self.video.test = None;
                    self.video_do(Do::Test);
                }
            }
            if ui.button(p, id("v-del"), r(rx - 106.0, g + 14.0, 106.0, 38.0), None, "Supprimer", Btn::Plain) && !self.video.testing {
                self.ask(ui, Dialog::DropEngine);
            }
            g += RH;
            if bad {
                row(p, g, false, "Visual C++ manque", "Ce composant de Microsoft est nécessaire au moteur.", 130.0, warn());
                if ui.button(p, id("v-rt"), r(rx - 130.0, g + 14.0, 130.0, 38.0), None, "Télécharger", Btn::Main) {
                    self.video_do(Do::Runtime);
                }
                g += RH;
            }
            row(p, g, false, "Vidéo activée", "Coupée, elle ne prend ni RAM ni raccourci. Le moteur reste installé.", 44.0, soft());
            if ui.toggle(p, id("v-on"), rx - 44.0, g + 21.0, true) {
                self.cfg.video.on = false;
                save = true;
            }

            // Visualiseur de frappe : clavier et souris dans un coin du clip.
            let g = open(p, 6);
            let bw = 180.0;
            let kv = self.cfg.keyviz as usize;
            let lay = if kv == 0 { "Désactivé".to_string() } else { crate::keyviz::LAYOUTS[(kv - 1).min(9)].0.to_string() };
            row(p, g, true, "Visualiseur de frappe", "Dans les clips et les vidéos seulement, rien à l'écran. Clique pour choisir la disposition.", bw, soft());
            if ui.button(p, id("kv"), r(rx - bw, g + 14.0, bw, 38.0), None, &lay, Btn::Plain) {
                self.cfg.keyviz = ((self.cfg.keyviz as usize + 1) % 11) as u8;
                save = true;
            }
            let corners = ["Haut gauche", "Haut droite", "Bas gauche", "Bas droite"];
            row(p, g + RH, false, "Coin de l'écran", "Où le poser dans la vidéo.", bw, soft());
            if ui.button(p, id("kvc"), r(rx - bw, g + RH + 14.0, bw, 38.0), None, corners[(self.cfg.keyviz_corner as usize).min(3)], Btn::Plain) {
                self.cfg.keyviz_corner = (self.cfg.keyviz_corner + 1) % 4;
                save = true;
            }
            row(p, g + 2.0 * RH, false, "Montrer la souris", "Ajoute une souris à côté du clavier.", 44.0, soft());
            if ui.toggle(p, id("kvm"), rx - 44.0, g + 2.0 * RH + 21.0, self.cfg.keyviz_mouse) {
                self.cfg.keyviz_mouse ^= true;
                save = true;
            }

            // Carte et son quand un clip ou une vidéo est enregistré.
            let g = open(p, 7);
            row(p, g, true, "Carte en haut à gauche", "Même si les autres notifications sont coupées. Jamais dans la vidéo.", 44.0, soft());
            if ui.toggle(p, id("v-card"), rx - 44.0, g + 21.0, self.cfg.film_card) {
                self.cfg.film_card ^= true;
                save = true;
            }
            row(p, g + RH, false, "Son", "Clique pour l'écouter.", 400.0, soft());
            let list = self.video.info.as_ref().map(|i| i.screens.as_slice()).unwrap_or(&[]);
            let (name, d) = match list.iter().find(|s| s.id == self.cfg.film_screen) {
                Some(s) => (s.name.clone(), "Toujours sur cet écran, où que tu joues."),
                None if self.cfg.film_screen.is_empty() || list.is_empty() => ("Où je joue".into(), "Elle suit l'écran du jeu ou du programme ouvert devant."),
                None => ("Où je joue".into(), "L'écran choisi est débranché. Elle suit ton jeu en attendant."),
            };
            let bw = (p.width(&name, 14.0, 600) + 62.0).clamp(130.0, 300.0);
            row(p, g + 2.0 * RH, false, "Écran de la notification", d, bw, soft());
            let b = r(rx - bw, g + 2.0 * RH + 14.0, bw, 38.0);
            if ui.button(p, id("v-card-screen"), b, Some(Ic::Down), &name, Btn::Plain) {
                self.open_menu((b.x, b.bottom() + 4.0), Of::CardScreen);
            }
            let mut names = vec!["Aucun"];
            names.extend(crate::son::NAMES);
            if let Some(i) = ui.segment(p, id("v-ding"), r(rx - 400.0, g + RH + 14.0, 400.0, 38.0), &names, self.cfg.film_sound as usize) {
                self.cfg.film_sound = i as u8;
                crate::son::play(i as u8, true);
                save = true;
            }

            if save {
                self.cmds.push(Cmd::Save);
            }
        });
        ui.set_clip(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn miniature_video_reelle_et_relecture() {
        let ff = std::env::var_os("ZONSHOT_TEST_FFMPEG").map(PathBuf::from).unwrap_or_else(crate::ffmpeg::path);
        assert!(ff.is_file(), "Définir ZONSHOT_TEST_FFMPEG pour le test vidéo");
        let dir = std::env::temp_dir().join(format!("zonshot-thumb-video-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("video.mp4");
        assert!(std::process::Command::new(&ff).args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=5:duration=2", "-c:v", "libx264"]).arg(&source).status().unwrap().success());
        let started = Instant::now();
        let px = extract_thumb(&source, (340, 210), &ff).unwrap();
        let cold = started.elapsed();
        assert_eq!((px.w, px.h, px.px.len()), (340, 210, 340 * 210 * 4));
        assert!(px.px.chunks_exact(4).any(|p| p[0] > 100));
        let cached = dir.join("thumb.bgra");
        save_thumb_cache(&cached, &px);
        let started = Instant::now();
        for _ in 0..10 { assert_eq!(read_thumb_cache(&cached).unwrap().px, px.px); }
        eprintln!("Miniature 340x210, génération {:?}, cache moyen {:?}", cold, started.elapsed() / 10);
        std::fs::remove_file(cached).unwrap();
        std::fs::remove_file(source).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn miniature_cache_persistant_et_invalidation() {
        let dir = std::env::temp_dir().join(format!("zonshot-thumb-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("video.mp4");
        let cached = dir.join("thumb.bgra");
        std::fs::write(&source, b"source").unwrap();
        let key = thumb_cache_path(&source, (340, 210)).unwrap();
        assert_ne!(Some(key.clone()), thumb_cache_path(&source, (512, 316)));
        std::fs::write(&source, b"source modifiee").unwrap();
        assert_ne!(Some(key), thumb_cache_path(&source, (340, 210)));
        let px = crate::imaging::Pixels { w: 2, h: 1, px: vec![10, 20, 30, 255, 40, 50, 60, 255] };
        save_thumb_cache(&cached, &px);
        assert_eq!(read_thumb_cache(&cached).unwrap().px, px.px);
        std::fs::write(&cached, [255; 8]).unwrap();
        assert!(read_thumb_cache(&cached).is_none());
        std::fs::write(&cached, [2, 0, 0, 0, 1, 0, 0, 0]).unwrap();
        assert!(read_thumb_cache(&cached).is_none());
        std::fs::remove_file(cached).unwrap();
        std::fs::remove_file(source).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn reads_length() {
        let bx = |t: &[u8; 4], d: Vec<u8>| [&(d.len() as u32 + 8).to_be_bytes()[..], t, &d].concat();
        let mut m = vec![0u8; 100];
        m[12..16].copy_from_slice(&1000u32.to_be_bytes());
        m[16..20].copy_from_slice(&95_500u32.to_be_bytes());
        let file = [bx(b"ftyp", vec![0; 16]), bx(b"mdat", vec![7; 5000]), bx(b"moov", [bx(b"udta", vec![1; 9]), bx(b"mvhd", m)].concat())].concat();
        let p = std::env::temp_dir().join(format!("zclip{}.mp4", std::process::id()));
        std::fs::write(&p, &file).unwrap();
        assert_eq!(duration(&p), Some(96)); // 95,5 s, arrondi
        // Coupé au milieu : pas de durée, et pas de boucle.
        std::fs::write(&p, &file[..3000]).unwrap();
        assert_eq!(duration(&p), None);
        std::fs::write(&p, [0u8; 64]).unwrap();
        assert_eq!(duration(&p), None);
        std::fs::remove_file(&p).unwrap();
    }
    #[test]
    fn summary_goes_first() {
        let bx = |t: &[u8; 4], d: &[u8]| [&(d.len() as u32 + 8).to_be_bytes()[..], t, d].concat();
        let be = |v: &[u32]| v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        let ftyp = bx(b"ftyp", b"isom0000mp42");
        let data: Vec<u8> = (0..4000u32).map(|i| (i * 7) as u8).collect();
        let first = ftyp.len() as u32 + 8;
        // Deux pistes : adresses courtes, puis longues.
        let short = bx(b"stco", &be(&[0, 2, first, first + 1500]));
        let long = bx(b"co64", &[be(&[0, 1]), ((first + 3000) as u64).to_be_bytes().to_vec()].concat());
        let track = |t: &[u8]| bx(b"trak", &bx(b"mdia", &bx(b"minf", &bx(b"stbl", t))));
        let moov = bx(b"moov", &[bx(b"mvhd", &[0; 100]), track(&short), track(&long)].concat());
        let file = [ftyp.clone(), bx(b"mdat", &data), moov.clone(), bx(b"free", &[0; 5])].concat();
        let p = std::env::temp_dir().join(format!("zweb{}.mp4", std::process::id()));
        std::fs::write(&p, &file).unwrap();
        let (mut out, rest) = web_ready(&p).unwrap();
        rest.iter().for_each(|(a, n)| out.extend(&file[*a as usize..(*a + *n) as usize]));
        assert_eq!(out.len(), file.len());
        assert_eq!(&out[ftyp.len() + 4..ftyp.len() + 8], b"moov");
        // Chaque adresse désigne les mêmes octets qu'avant.
        let find = |t: &[u8]| out.windows(4).position(|w| w == t).unwrap();
        let (s, l) = (find(b"stco") + 12, find(b"co64") + 12);
        let n = |i: usize| u32::from_be_bytes(out[i..i + 4].try_into().unwrap()) as usize;
        for (now, was) in [(n(s), 0), (n(s + 4), 1500), (n(l + 4), 3000)] {
            assert_eq!(out[now..now + 50], data[was..was + 50]);
        }
        // Déjà prêt, coupé ou inconnu : envoyé tel quel.
        std::fs::write(&p, &out).unwrap();
        assert!(web_ready(&p).is_none());
        for n in [0, 3, 30, 2000, file.len() - 60] {
            std::fs::write(&p, &file[..n]).unwrap();
            assert!(web_ready(&p).is_none(), "{n}");
        }
        std::fs::remove_file(&p).unwrap();
    }
    #[test]
    fn words() {
        assert_eq!((clock(7), clock(75), clock(3661)), ("0:07".into(), "1:15".into(), "1:01:01".into()));
        assert_eq!((span(15), span(60), span(300)), ("15 s".into(), "1 min".into(), "5 min".into()));
    }
}
