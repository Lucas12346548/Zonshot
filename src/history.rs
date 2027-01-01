//! Historique local. Le processus résident reçoit les événements Windows.
//! Les données complètes ne restent en mémoire que pendant leur traitement.
use crate::{
    app::{App, Cmd},
    config::Config,
    gfx::*,
    imaging, sys,
    ui::*,
};
use std::{
    fs,
    path::PathBuf,
    sync::{mpsc, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};
use windows::{
    core::w,
    Win32::{
        Foundation::*,
        System::{Com::*, DataExchange::*, Memory::*},
        UI::WindowsAndMessaging::*,
    },
};

pub const CLEAN: usize = 83;
pub const READY: u32 = WM_APP + 87;
pub const CHANGED: u32 = WM_APP + 86;
const LIMIT: usize = 500;
const MAX: usize = 96 * 1024 * 1024;
static QUEUE: OnceLock<mpsc::SyncSender<Job>> = OnceLock::new();

enum Job {
    Read(u32, bool, u32),
    Captured(Raw, bool, u32),
    Expire(u32),
}

fn dir() -> PathBuf {
    #[cfg(test)]
    if let Some(path) = TEST_DIR.get() {
        return path.clone();
    }
    sys::local_dir().join("Presse-papiers")
}

fn tell(hwnd: isize, msg: u32) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0));
    }
}

pub fn start(h: HWND) {
    let (tx, rx) = mpsc::sync_channel(32);
    let (writer, pending) = mpsc::sync_channel(12);
    let _ = QUEUE.set(tx);
    unsafe {
        let _ = AddClipboardFormatListener(h);
        SetTimer(Some(h), CLEAN, 3600000, None);
    }
    std::thread::spawn(move || {
        sys::background_thread();
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        for job in rx {
            let item = match job {
                Job::Read(seq, filter, days) => {
                    let Some(raw) = snapshot(seq) else { continue };
                    (Some((raw, filter)), days)
                }
                Job::Captured(raw, filter, days) => (Some((raw, filter)), days),
                Job::Expire(days) => (None, days),
            };
            if writer.send(item).is_err() {
                break;
            }
        }
        unsafe { CoUninitialize() }
    });
    std::thread::spawn(move || {
        sys::background_thread();
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        for (item, days) in pending {
            let changed = match item {
                Some((raw, filter)) => encode(raw, filter).is_some_and(|data| save(&data, days)),
                None => prune(days, LIMIT),
            };
            if changed {
                if let Some(ui) = unsafe { FindWindowW(crate::link::UI_CLASS, None).ok() } {
                    tell(ui.0 as isize, CHANGED);
                }
            }
        }
        unsafe { CoUninitialize() }
    });
}

pub fn expire(days: u32) {
    if let Some(q) = QUEUE.get() {
        let _ = q.try_send(Job::Expire(days));
    }
}

fn password_field() -> bool {
    unsafe {
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(0, &mut info).is_err() {
            return false;
        }
        let mut name = [0u16; 64];
        let n = GetClassNameW(info.hwndFocus, &mut name);
        n > 0
            && String::from_utf16_lossy(&name[..n as usize]).eq_ignore_ascii_case("Edit")
            && GetWindowLongW(info.hwndFocus, GWL_STYLE) & ES_PASSWORD != 0
    }
}

pub fn capture(cfg: &Config) {
    if !cfg.monitor || password_field() {
        return;
    }
    if let Some(q) = QUEUE.get() {
        let seq = unsafe { GetClipboardSequenceNumber() };
        // Lire avant que l'application source ne remplace le contenu. Aucun encodage sur ce fil.
        let job = if unsafe { OpenClipboard(None).is_ok() } {
            match snapshot_opened(seq) {
                Some(raw) => Job::Captured(raw, cfg.private_filter, cfg.retention),
                None => return,
            }
        } else {
            Job::Read(seq, cfg.private_filter, cfg.retention)
        };
        let _ = q.try_send(job);
    }
}

unsafe fn bytes(fmt: u32, limit: usize) -> Option<Vec<u8>> {
    let h = HGLOBAL(GetClipboardData(fmt).ok()?.0);
    let n = GlobalSize(h);
    if n == 0 || n > limit {
        return None;
    }
    let ptr = GlobalLock(h).cast::<u8>();
    if ptr.is_null() {
        return None;
    }
    let data = std::slice::from_raw_parts(ptr, n).to_vec();
    let _ = GlobalUnlock(h);
    Some(data)
}

fn sensitive(s: &str) -> bool {
    let t = s.trim();
    let lower = t.to_lowercase();
    let credential_label = ["password", "mot de passe", "api_key", "api key", "token", "otp"]
        .iter().any(|label| {
            lower.strip_prefix(label).is_some_and(|rest| {
                let rest = rest.trim_start();
                rest.starts_with(':') || rest.starts_with('=')
            })
        });
    let credential_prefix = ["ghp_", "github_pat_", "sk-", "bearer ", "-----begin private key-----"]
        .iter().any(|prefix| lower.starts_with(prefix));
    // Un mot de passe isolé peut ne porter aucun préfixe. Les phrases et URL
    // restent enregistrables, même lorsqu'elles parlent de secrets.
    let isolated_secret = t.len() >= 12 && !t.chars().any(char::is_whitespace)
        && !t.contains(['/', '\\', ':', '='])
        && t.bytes().any(|c| c.is_ascii_digit())
        && t.bytes().any(|c| c.is_ascii_alphabetic())
        && t.bytes().any(|c| c.is_ascii_punctuation());
    credential_label || credential_prefix || isolated_secret
        || (4..=8).contains(&t.len()) && t.bytes().all(|c| c.is_ascii_digit())
}

enum Raw {
    Image(Vec<u8>),
    Text(Vec<u8>),
    File(PathBuf),
}

fn snapshot(seq: u32) -> Option<Raw> {
    unsafe {
        for attempt in 0..12 {
            if GetClipboardSequenceNumber() != seq {
                return None;
            }
            if OpenClipboard(None).is_ok() {
                break;
            }
            if attempt == 11 {
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }
    snapshot_opened(seq)
}

// Le presse-papiers est déjà ouvert. Le garde le ferme même en cas d'erreur.
fn snapshot_opened(seq: u32) -> Option<Raw> {
    unsafe {
        let _guard = crate::clipboard::Clip;
        if GetClipboardSequenceNumber() != seq
            || IsClipboardFormatAvailable(RegisterClipboardFormatW(w!("ZonshotHistoryCopy")))
                .is_ok()
        {
            return None;
        }
        for (i, name) in [
            w!("ExcludeClipboardContentFromMonitorProcessing"),
            w!("CanIncludeInClipboardHistory"),
            w!("CanUploadToCloudClipboard"),
            w!("Clipboard Viewer Ignore"),
            w!("KeePass Clipboard"),
            w!("application/x-kde-passwordManagerHint"),
            w!("1Password Clipboard"),
        ]
        .into_iter()
        .enumerate()
        {
            let fmt = RegisterClipboardFormatW(name);
            if IsClipboardFormatAvailable(fmt).is_ok() {
                if i == 1 || i == 2 {
                    if bytes(fmt, 4).as_deref() == Some(&[1, 0, 0, 0]) {
                        continue;
                    }
                }
                return None;
            }
        }
        if IsClipboardFormatAvailable(15).is_ok() {
            let file = (|| {
                let files = crate::drop::dropped(windows::Win32::UI::Shell::HDROP(
                    GetClipboardData(15).ok()?.0,
                ));
                let path = files.first()?;
                if files.len() != 1 || !path.is_absolute() || path.to_string_lossy().starts_with("\\\\") {
                    return None;
                }
                if !matches!(path.extension()?.to_str()?.to_ascii_lowercase().as_str(),
                    "png" | "jpg" | "jpeg" | "bmp" | "webp") {
                    return None;
                }
                Some(Raw::File(path.clone()))
            })();
            if file.is_some() { return file; }
        }
        let png = RegisterClipboardFormatW(w!("PNG"));
        let image = bytes(png, MAX).or_else(|| {
            bytes(17, MAX)
                .or_else(|| bytes(8, MAX))
                .and_then(|b| crate::drop::bmp_file(&b))
        });
        if let Some(raw) = image {
            return Some(Raw::Image(raw));
        }
        bytes(13, 4 * 1024 * 1024).map(Raw::Text)
    }
}

fn encode(raw: Raw, filter: bool) -> Option<Vec<u8>> {
    let raw = match raw {
        Raw::Image(bytes) => {
            let mut data = vec![1];
            if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                imaging::decode_mem_fit(&bytes, (88, 48)).ok()?;
                data.extend(bytes);
            } else {
                let pixels = imaging::decode_mem(&bytes, None).ok()?;
                data.extend(imaging::encode_png(&pixels).ok()?);
            }
            return Some(data);
        }
        Raw::File(path) => {
            let root = path
                .components()
                .next()?
                .as_os_str()
                .to_string_lossy()
                .to_string()
                + "\\";
            let root = sys::wide(&root);
            if unsafe {
                windows::Win32::Storage::FileSystem::GetDriveTypeW(windows::core::PCWSTR(
                    root.as_ptr(),
                ))
            } != 3
            {
                return None;
            }
            if fs::metadata(&path).ok()?.len() > MAX as u64 {
                return None;
            }
            let pixels = imaging::decode_file(&path, None, true).ok()?;
            let mut data = vec![1];
            data.extend(imaging::encode_png(&pixels).ok()?);
            return Some(data);
        }
        Raw::Text(raw) => raw,
    };
    let text = String::from_utf16(
        &raw.chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .take_while(|c| *c != 0)
            .collect::<Vec<_>>(),
    )
    .ok()?;
    if text.trim().is_empty() || filter && sensitive(&text) {
        return None;
    }
    let mut data = vec![0];
    data.extend(text.as_bytes());
    Some(data)
}

#[derive(Clone)]
struct Entry {
    path: PathBuf,
    stamp: u64,
    pinned: bool,
}

fn entries() -> Vec<Entry> {
    let mut list = Vec::new();
    for file in fs::read_dir(dir()).into_iter().flatten().flatten() {
        let path = file.path();
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !matches!(ext, "pin" | "clip") {
            continue;
        }
        let Some(stamp) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.parse().ok())
        else {
            continue;
        };
        list.push(Entry {
            pinned: ext == "pin",
            path,
            stamp,
        });
    }
    list.sort_unstable_by_key(|e| std::cmp::Reverse(e.stamp));
    list
}

fn load(e: &Entry) -> Option<Vec<u8>> {
    let data = fs::read(&e.path).ok()?;
    crate::cloud::dpapi(&data, false)
}

fn prune(days: u32, max: usize) -> bool {
    let list = entries();
    let mut remaining = list.len();
    let cutoff = sys::now_unix() - days as i64 * 86400;
    let mut changed = false;
    for e in list.iter().rev() {
        if e.pinned {
            continue;
        }
        if remaining <= max && (days == 0 || (e.stamp / 1000000) as i64 >= cutoff) {
            break;
        }
        if fs::remove_file(&e.path).is_ok() {
            remaining -= 1;
            changed = true;
        }
    }
    changed
}

fn save(data: &[u8], days: u32) -> bool {
    let list = entries();
    if list.first().and_then(load).as_deref() == Some(data) {
        return false;
    }
    if list.len() >= LIMIT && list.iter().all(|e| e.pinned) {
        return false;
    }
    let Some(encrypted) = crate::cloud::dpapi(data, true) else {
        return false;
    };
    if fs::create_dir_all(dir()).is_err() {
        return false;
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros();
    let tmp = dir().join(format!("{stamp}.tmp"));
    if fs::write(&tmp, encrypted).is_err() {
        return false;
    }
    if sys::move_new(&tmp, &tmp.with_extension("clip")).is_err() {
        let _ = fs::remove_file(tmp);
        return false;
    }
    // Le cas courant ne nécessite pas une deuxième lecture de tout le dossier.
    if list.len() >= LIMIT || days > 0 {
        prune(days, LIMIT);
    }
    true
}

struct Row {
    entry: Entry,
    text: String,
    search: String,
    thumb: Option<imaging::Pixels>,
}

fn preview(entry: Entry) -> Option<Row> {
    let data = load(&entry)?;
    let (text, thumb) = match data.split_first()? {
        (0, bytes) => (std::str::from_utf8(bytes).ok()?.to_owned(), None),
        (1, bytes) => (
            "Image".into(),
            Some(imaging::decode_mem_fit(bytes, (88, 48)).ok()?),
        ),
        _ => return None,
    };
    let search = crate::library::fold(&format!(
        "{} {}",
        text.chars().take(16384).collect::<String>(),
        sys::pretty_date((entry.stamp / 1000000) as i64)
    ));
    let text = text
        .chars()
        .take(240)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    Some(Row {
        entry,
        text,
        search,
        thumb,
    })
}

#[derive(Default)]
pub struct Panel {
    pub dirty: bool,
    rows: Vec<Row>,
    pending: Option<mpsc::Receiver<Vec<Row>>>,
    query: Input,
    confirm: bool,
    message: &'static str,
}

impl Panel {
    pub fn release_cache(&mut self) {
        self.rows = Vec::new();
        self.pending = None;
        self.dirty = true;
    }
    fn refresh(&mut self, hwnd: HWND) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(rows) => self.rows = rows,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => self.message = "Lecture impossible",
            }
            self.pending = None;
        }
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        let old = std::mem::take(&mut self.rows);
        let hwnd = hwnd.0 as isize;
        std::thread::spawn(move || {
            sys::background_thread();
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let mut cache: std::collections::HashMap<_, _> = old
                .into_iter()
                .map(|row| (row.entry.path.clone(), row))
                .collect();
            let rows = entries()
                .into_iter()
                .take(LIMIT)
                .filter_map(|entry| cache.remove(&entry.path).or_else(|| preview(entry)))
                .collect();
            let _ = tx.send(rows);
            tell(hwnd, READY);
            unsafe { CoUninitialize() }
        });
    }
}

fn copy(hwnd: HWND, entry: &Entry) -> bool {
    let Some(data) = load(entry) else {
        return false;
    };
    match data.split_first() {
        Some((0, bytes)) => {
            std::str::from_utf8(bytes).is_ok_and(|s| crate::clipboard::restore_text(hwnd, s))
        }
        Some((1, bytes)) => imaging::decode_mem(bytes, None)
            .is_ok_and(|px| crate::clipboard::restore_image(hwnd, &px, bytes)),
        _ => false,
    }
}

impl App {
    pub fn history_page(&mut self, ui: &mut Ui, p: &mut P, area: R, oy: f32) {
        let x = area.x + 22.0;
        let w = area.w - 44.0;
        let y = area.y + 54.0 + oy;
        let right = x + w;
        self.history.refresh(self.hwnd);
        let rec = self.recording && self.rec_key == 5;
        let shortcut = if rec {
            "Choisis une touche".into()
        } else {
            self.cfg.history_key.label()
        };
        p.text(
            "Historique du presse-papiers",
            r(x, y, w - 175.0, 36.0),
            22.0,
            600,
            Al::L,
            fg(),
        );
        if ui.button(
            p,
            id("history-key"),
            r(right - 168.0, y, 168.0, 34.0),
            None,
            &shortcut,
            if rec { Btn::Main } else { Btn::Plain },
        ) && !self.recording
        {
            self.recording = true;
            self.rec_key = 5;
        }
        let status = if !self.key_ok[5] && !rec {
            "Raccourci déjà utilisé. Clique pour le changer."
        } else if self.cfg.monitor {
            "Surveillance active · 500 éléments maximum"
        } else {
            "Surveillance en pause · Active-la pour enregistrer tes copies"
        };
        p.text(
            status,
            r(x, y + 38.0, w - 55.0, 28.0),
            14.0,
            500,
            Al::L,
            if self.key_ok[5] { soft() } else { warn() },
        );
        if ui.toggle(p, id("monitor"), right - 44.0, y + 40.0, self.cfg.monitor) {
            self.cfg.monitor ^= true;
            self.cmds.push(Cmd::Save);
        }
        p.text(
            "Filtrer les secrets détectables",
            r(x, y + 72.0, w - 310.0, 28.0),
            13.0,
            500,
            Al::L,
            fg(),
        );
        if ui.toggle(
            p,
            id("private-filter"),
            right - 302.0,
            y + 74.0,
            self.cfg.private_filter,
        ) {
            self.cfg.private_filter ^= true;
            self.cmds.push(Cmd::Save);
        }
        let days = [0, 1, 7, 30];
        let current = days
            .iter()
            .position(|d| *d == self.cfg.retention)
            .unwrap_or(0);
        if let Some(i) = ui.segment(
            p,
            id("retention"),
            r(right - 244.0, y + 69.0, 244.0, 34.0),
            &["Toujours", "1 j", "7 j", "30 j"],
            current,
        ) {
            self.cfg.retention = days[i];
            self.cmds.push(Cmd::Save);
        }
        if ui.field(
            p,
            id("history-search"),
            r(x, y + 112.0, w - 186.0, 36.0),
            &mut self.history.query,
            "Rechercher un texte, une date ou une image",
            Some(Ic::Search),
            self.hwnd,
        ) {
            self.scroll[12] = Default::default();
        }
        let panel = &mut self.history;
        if ui.button(
            p,
            id("history-empty"),
            r(right - 176.0, y + 112.0, 176.0, 36.0),
            Some(Ic::Trash),
            if panel.confirm {
                "Tout supprimer ?"
            } else {
                "Vider l’historique"
            },
            Btn::Plain,
        ) {
            if panel.confirm {
                let mut failed = false;
                for item in entries() {
                    failed |= fs::remove_file(item.path).is_err();
                }
                panel.message = if failed {
                    "Suppression incomplète"
                } else {
                    "Historique vidé"
                };
                panel.rows.clear();
                panel.pending = None;
                panel.dirty = true;
            }
            panel.confirm ^= true;
        }
        if ui.key(0x1b, 0) {
            panel.confirm = false;
        }
        let query = crate::library::fold(&panel.query.text);
        let count = panel
            .rows
            .iter()
            .filter(|row| row.search.contains(&query))
            .count();
        let info = if panel.confirm {
            "Les éléments épinglés seront aussi supprimés. Échap pour annuler."
        } else if panel.pending.is_some() {
            "Chargement…"
        } else if !panel.message.is_empty() {
            panel.message
        } else if count == 0 {
            "Aucun élément"
        } else {
            "Les éléments épinglés sont conservés sans limite de durée."
        };
        p.text(info, r(x, y + 150.0, w, 26.0), 13.0, 400, Al::L, soft());
        let view = r(x, y + 180.0, w, (area.bottom() - area.y - 254.0).max(0.0));
        let offset = self.scroller(ui, p, 12, view, count as f32 * 76.0, true);
        let panel = &mut self.history;
        ui.set_clip(Some(view));
        p.clip(view, |p| {
            for (i, row) in panel
                .rows
                .iter()
                .filter(|row| row.search.contains(&query))
                .enumerate()
            {
                let b = r(x, view.y + i as f32 * 76.0 - offset, w - 10.0, 68.0);
                if b.bottom() < view.y || b.y > view.bottom() {
                    continue;
                }
                p.fill(b, 12.0, card());
                p.stroke(b, 12.0, 1.0, hair());
                let mut left = x + 14.0;
                if let Some(px) = &row.thumb {
                    if let Ok(bitmap) = p.bitmap(px) {
                        let box_ = r(left, b.y + 10.0, 88.0, 48.0);
                        let preview = r(
                            box_.mid().0 - px.w as f32 / 2.0,
                            box_.mid().1 - px.h as f32 / 2.0,
                            px.w as f32,
                            px.h as f32,
                        );
                        p.image(&bitmap, preview, box_, 6.0, 1.0);
                    }
                    left += 96.0;
                }
                let end = b.right() - 212.0;
                p.text(
                    &row.text,
                    r(left, b.y + 6.0, end - left - 8.0, 30.0),
                    15.0,
                    500,
                    Al::L,
                    fg(),
                );
                p.text(
                    &sys::pretty_date((row.entry.stamp / 1000000) as i64),
                    r(left, b.y + 35.0, end - left, 25.0),
                    13.0,
                    400,
                    Al::L,
                    soft(),
                );
                let key = sub(id("history-item"), row.entry.stamp);
                if ui.button(
                    p,
                    key,
                    r(end, b.y + 16.0, 104.0, 36.0),
                    Some(Ic::Copy),
                    "Copier",
                    Btn::Plain,
                ) {
                    panel.message = if copy(self.hwnd, &row.entry) {
                        "Copié"
                    } else {
                        "Copie impossible"
                    };
                }
                if ui.icon_button(
                    p,
                    sub(key, 1),
                    r(end + 110.0, b.y + 16.0, 36.0, 36.0),
                    Ic::Pin,
                    if row.entry.pinned { accent() } else { soft() },
                    row.entry.pinned,
                ) {
                    let target = row.entry.path.with_extension(if row.entry.pinned {
                        "clip"
                    } else {
                        "pin"
                    });
                    panel.dirty = true;
                    panel.message = if sys::move_new(&row.entry.path, &target).is_ok() {
                        ""
                    } else {
                        "Épinglage impossible"
                    };
                }
                if ui.icon_button(
                    p,
                    sub(key, 2),
                    r(end + 154.0, b.y + 16.0, 36.0, 36.0),
                    Ic::Trash,
                    soft(),
                    false,
                ) {
                    panel.dirty = true;
                    panel.message = if fs::remove_file(&row.entry.path).is_ok() {
                        ""
                    } else {
                        "Suppression impossible"
                    };
                }
            }
        });
        ui.set_clip(None);
        if panel.dirty {
            ui.moving = true;
        }
    }
}

#[cfg(test)]
static TEST_DIR: OnceLock<PathBuf> = OnceLock::new();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_fits_card() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        for (w, h) in [(640, 480), (200, 1400), (1920, 120), (32, 16)] {
            let px = imaging::Pixels {
                w,
                h,
                px: vec![255; (w * h * 4) as usize],
            };
            let png = imaging::encode_png(&px).unwrap();
            let thumb = imaging::decode_mem_fit(&png, (88, 48)).unwrap();
            assert!(thumb.w <= 88 && thumb.h <= 48);
            assert!(thumb.w <= w && thumb.h <= h);
            assert_eq!(encode(Raw::Image(png.clone()), true).unwrap()[1..], png);
        }
    }

    #[test]
    fn history_storage() {
        let path = std::env::temp_dir().join(format!("zonshot-history-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        TEST_DIR.set(path.clone()).unwrap();
        assert!(save(b"\0Bonjour", 0));
        assert!(!save(b"\0Bonjour", 0));
        let item = entries().pop().unwrap();
        assert_eq!(load(&item).unwrap(), b"\0Bonjour");
        assert!(!fs::read(&item.path)
            .unwrap()
            .windows(7)
            .any(|s| s == b"Bonjour"));
        fs::rename(&item.path, path.join("1.pin")).unwrap();
        fs::write(path.join("2.clip"), b"old").unwrap();
        assert!(prune(1, LIMIT));
        assert_eq!(entries().len(), 1);
        for n in 3..=502 {
            fs::write(path.join(format!("{n}.clip")), b"test").unwrap();
        }
        assert!(prune(0, LIMIT));
        assert_eq!(entries().len(), LIMIT);
        assert!(path.join("1.pin").exists());
        assert!(!path.join("3.clip").exists());
        fs::remove_dir_all(path).unwrap();
        assert!(sensitive("password: test"));
        assert!(sensitive("123456"));
        assert!(!sensitive("Bonjour à tous"));
        assert!(!sensitive("Comment gérer un token et un mot de passe dans le code ?"));
        assert!(!sensitive("https://example.com/abc123456789?test=1"));
        assert!(sensitive("ghp_abcdefghijklmnopqrstuvwxyz"));
        assert!(sensitive("mYp4ssw0rd!xyz"));
        let mut cfg = Config::default();
        cfg.monitor = true;
        cfg.retention = 7;
        cfg.private_filter = false;
        let restored = Config::parse(&cfg.serialize());
        assert!(restored.monitor && !restored.private_filter);
        assert_eq!(restored.retention, 7);
        assert_eq!(restored.history_key, cfg.history_key);
    }
    #[test]
    fn clipboard_burst_isolated() {
        const CHILD: &str = "ZONSHOT_CLIP_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let status=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","history::tests::clipboard_burst_isolated","--nocapture"])
                .env(CHILD,"1").status().unwrap();
            assert!(status.success()); return
        }
        #[link(name="user32")]
        unsafe extern "system" {
            fn CreateWindowStationW(name:*const u16,flags:u32,access:u32,attrs:*const u8)->isize;
            fn SetProcessWindowStation(station:isize)->i32;
            fn CreateDesktopW(name:*const u16,device:*const u16,mode:*const u16,flags:u32,access:u32,attrs:*const u8)->isize;
            fn SetThreadDesktop(desk:isize)->i32;
        }
        unsafe {
            let _=CoInitializeEx(None, COINIT_MULTITHREADED);
            let station=CreateWindowStationW(std::ptr::null(),0,0x37f,std::ptr::null());
            assert_ne!(station,0); assert_ne!(SetProcessWindowStation(station),0);
            let desk=CreateDesktopW(w!("ZonshotClipboardTest").0,std::ptr::null(),std::ptr::null(),0,0x1ff,std::ptr::null());
            assert_ne!(desk,0); assert_ne!(SetThreadDesktop(desk),0);
            let hwnd=CreateWindowExW(WINDOW_EX_STYLE(0),w!("STATIC"),w!("Test"),WINDOW_STYLE(0),0,0,1,1,None,None,None,None).unwrap();
            let _=CoInitializeEx(None, COINIT_MULTITHREADED);
            let mut captures=Vec::new();
            for n in 0..50 {
                let text=format!("Copie {n} 🌞");
                assert!(crate::clipboard::set_text(hwnd,&text));
                let seq=GetClipboardSequenceNumber();
                assert!(OpenClipboard(None).is_ok());
                captures.push((text,snapshot_opened(seq).unwrap()));
            }
            for (text,raw) in captures {
                let data=encode(raw,true).unwrap();
                assert_eq!(&data[1..],text.as_bytes());
            }
            let px=imaging::Pixels {w:2,h:2,px:vec![10,20,30,255].repeat(4)};
            let png=imaging::encode_png(&px).unwrap();
            for _ in 0..10 {
                assert!(crate::clipboard::set_image(hwnd,&px,&png));
                let raw=snapshot(GetClipboardSequenceNumber()).unwrap();
                let data=encode(raw,true).unwrap();
                assert_eq!(data[0],1);
                assert!(imaging::decode_mem(&data[1..],None).is_ok());
            }
            let _=DestroyWindow(hwnd);
        }
    }

}
