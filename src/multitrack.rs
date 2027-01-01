//! Montage multipiste non destructif. Les projets référencent les médias originaux.
use crate::{gfx::*, ui::*};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, BufReader, Read},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc, Arc,
    },
    time::Instant,
};
use windows::Win32::Foundation::{HWND, RECT};

const HIDDEN: u32 = 0x0800_0000;

fn tool_button(ui: &mut Ui, p: &mut P, idn: Id, b: R, icon: Ic, label: &str, enabled: bool) -> bool {
    if enabled { return ui.button(p, idn, b, Some(icon), label, Btn::Plain); }
    p.fill(b, 10.0, well());
    p.stroke(b, 10.0, 1.0, hair());
    let tw = p.width(label, 14.0, 600);
    let x = b.mid().0 - (tw + 28.0) / 2.0;
    p.icon(icon, (if label.is_empty() { b.mid().0 } else { x + 8.0 }, b.mid().1), 17.0, soft());
    if !label.is_empty() { p.text(label, r(x + 24.0, b.y, tw + 4.0, b.h), 14.0, 600, Al::L, soft()); }
    false
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Debug)]
pub enum Kind {
    Video,
    Audio,
    Image,
    Text,
}
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Item {
    pub id: u64,
    pub path: PathBuf,
    pub kind: Kind,
    pub track: usize,
    pub start: f64,
    pub offset: f64,
    pub length: f64,
    pub source_length: f64,
    pub speed: f64,
    pub volume: f64,
    pub fade_in: f64,
    pub fade_out: f64,
    pub text: String,
}
impl Item {
    fn end(&self) -> f64 {
        self.start + self.length
    }
    fn new(id: u64, path: PathBuf, kind: Kind, track: usize, start: f64, duration: f64) -> Self {
        Self {
            id,
            path,
            kind,
            track,
            start: start.max(0.0),
            offset: 0.0,
            length: duration.max(0.04),
            source_length: if matches!(kind, Kind::Image | Kind::Text) {
                86400.0
            } else {
                duration.max(0.04)
            },
            speed: 1.0,
            volume: 1.0,
            fade_in: 0.0,
            fade_out: 0.0,
            text: String::new(),
        }
    }
    fn trim(&mut self, start: f64, offset: f64, length: f64) {
        self.offset = offset.clamp(0.0, (self.source_length - 0.04).max(0.0));
        self.length = length.clamp(
            0.04,
            ((self.source_length - self.offset) / self.speed).max(0.04),
        );
        self.start = start.max(0.0);
    }
}
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Project {
    pub name: String,
    pub fps: u32,
    pub height: u32,
    pub aspect: usize,
    #[serde(default)]
    pub codec: usize,
    #[serde(default = "two_tracks")]
    pub video_tracks: usize,
    #[serde(default = "two_tracks")]
    pub audio_tracks: usize,
    pub items: Vec<Item>,
    #[serde(skip)]
    preview_length: Option<f64>,
}
fn two_tracks() -> usize { 2 }
impl Default for Project {
    fn default() -> Self {
        Self {
            name: "Montage".into(),
            fps: 30,
            height: 1080,
            aspect: 0,
            codec: 0,
            video_tracks: 2,
            audio_tracks: 2,
            items: Vec::new(),
            preview_length: None,
        }
    }
}
impl Project {
    /// Extrait une fenêtre de lecture sans modifier le projet original.
    fn window(&self, start: f64, end: f64) -> Self {
        let mut p = self.clone();
        p.preview_length = Some((end.min(self.duration()) - start).max(0.04));
        p.items = self.items.iter().filter_map(|item| {
            let a = item.start.max(start);
            let b = item.end().min(end);
            if b - a < 0.04 { return None; }
            let mut i = item.clone();
            let skipped = a - item.start;
            i.offset += skipped * i.speed;
            i.start = a - start;
            i.length = b - a;
            i.fade_in = (item.fade_in - skipped).clamp(0.0, i.length / 2.0);
            i.fade_out = (item.fade_out - (item.end() - b)).clamp(0.0, i.length / 2.0);
            Some(i)
        }).collect();
        p
    }
    fn duration(&self) -> f64 {
        self.items.iter().map(Item::end).fold(self.preview_length.unwrap_or(0.0), f64::max)
    }
    fn size(&self, h: u32) -> (u32, u32) {
        let (a, b) = match self.aspect {
            1 => (9, 16),
            2 => (1, 1),
            _ => (16, 9),
        };
        let even = |n: u32| (n / 2 * 2).max(2);
        if a < b {
            (even(h), even(h * b / a))
        } else {
            (even(h * a / b), even(h))
        }
    }
    fn split(&mut self, id: u64, at: f64, next: u64) -> bool {
        let Some(i) = self.items.iter().position(|v| v.id == id) else {
            return false;
        };
        let a = &self.items[i];
        let delta = at - a.start;
        if delta < 0.04 || a.length - delta < 0.04 {
            return false;
        }
        let mut b = a.clone();
        b.id = next;
        b.start = at;
        b.offset += delta * b.speed;
        b.length -= delta;
        b.fade_in = 0.0;
        self.items[i].length = delta;
        self.items[i].fade_out = 0.0;
        self.items.push(b);
        true
    }
}
fn root() -> PathBuf {
    crate::sys::local_dir().join("Montages")
}
fn save(project: &Project, path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path.parent().ok_or("Dossier invalide")?).map_err(|e| e.to_string())?;
    let data = serde_json::to_vec_pretty(project).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    // Remplacement atomique sur Windows, conserve le projet précédent si l'écriture échoue.
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };
    let from = crate::sys::wide(&tmp.to_string_lossy());
    let to = crate::sys::wide(&path.to_string_lossy());
    unsafe {
        MoveFileExW(
            windows::core::PCWSTR(from.as_ptr()),
            windows::core::PCWSTR(to.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|e| e.to_string())
}
fn load(path: &Path) -> Result<Project, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let p: Project = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if p.aspect > 2
        || ![24, 25, 30, 50, 60].contains(&p.fps)
        || ![720, 1080, 1440, 2160].contains(&p.height)
        || p.items.iter().any(|i| {
            !i.start.is_finite()
                || !i.length.is_finite()
                || !i.offset.is_finite()
                || !i.speed.is_finite()
                || i.speed < 0.25
                || i.speed > 4.0
                || i.length <= 0.0
                || i.start < 0.0
                || i.track > 63
        })
    {
        return Err("Projet invalide.".into());
    }
    Ok(p)
}
fn probe_audio(ff: &Path, path: &Path) -> bool {
    Command::new(ff)
        .args(["-hide_banner", "-i"])
        .arg(path)
        .creation_flags(HIDDEN)
        .output()
        .is_ok_and(|o| {
            String::from_utf8_lossy(&o.stderr)
                .lines()
                .any(|l| l.contains("Audio:"))
        })
}
fn tempo(speed: f64) -> String {
    let mut s = speed.clamp(0.25, 4.0);
    let mut parts = Vec::new();
    while s < 0.5 {
        parts.push("atempo=0.5".to_string());
        s /= 0.5;
    }
    while s > 2.0 {
        parts.push("atempo=2".to_string());
        s /= 2.0;
    }
    parts.push(format!("atempo={s:.6}"));
    parts.join(",")
}
fn args(
    ff: &Path,
    p: &Project,
    out: &Path,
    scratch: &Path,
    preview: bool,
    codec: &str,
) -> Result<Vec<String>, String> {
    if p.items.is_empty() && p.preview_length.is_none() || p.duration() <= 0.0 {
        return Err("Ajoute un média à la timeline.".into());
    }
    let h = if preview { 360 } else { p.height };
    let (w, h) = p.size(h);
    let duration = p.duration();
    let mut a: Vec<String> = [
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-nostats",
        "-progress",
        "pipe:1",
        "-y",
        "-filter_complex_threads",
        "1",
        "-f",
        "lavfi",
        "-i",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.push(format!(
        "color=c=black:s={w}x{h}:r={}:d={duration:.6}",
        p.fps
    ));
    let mut graph = vec!["[0:v]setsar=1[base]".to_string()];
    let mut video = "base".to_string();
    let mut audio = Vec::new();
    let mut input = 0;
    let mut items: Vec<_> = p.items.iter().collect();
    items.sort_by_key(|i| (i.track, i.id));
    for (n, i) in items.into_iter().enumerate() {
        let mut stream = None;
        if i.kind != Kind::Text {
            if !i.path.is_file() {
                return Err(format!("Média introuvable : {}", i.path.display()));
            }
            input += 1;
            if i.kind == Kind::Image {
                a.extend(["-loop".into(), "1".into()]);
            }
            a.extend(["-i".into(), i.path.to_string_lossy().into_owned()]);
            stream = Some(input);
        }
        let dur = i.length.max(0.04);
        let fade_in = i.fade_in.clamp(0.0, dur / 2.0);
        let fade_out = i.fade_out.clamp(0.0, dur / 2.0);
        if matches!(i.kind, Kind::Video | Kind::Image | Kind::Text) {
            let label = format!("v{n}");
            if i.kind == Kind::Text {
                let file = scratch.join(format!("text-{n}.txt"));
                std::fs::write(&file, &i.text).map_err(|e| e.to_string())?;
                graph.push(format!("color=c=black@0.0:s={w}x{h}:r={}:d={dur:.6},format=rgba,drawtext=fontfile='C\\:/Windows/Fonts/segoeui.ttf':textfile=text-{n}.txt:expansion=none:fontsize={}:fontcolor=white:x=(w-tw)/2:y=(h-th)/2[{label}raw]",p.fps,(h/16).max(12)));
            } else {
                let k = stream.unwrap();
                let trim = if i.kind == Kind::Image {
                    format!("trim=duration={dur:.6},setpts=PTS-STARTPTS")
                } else {
                    format!(
                        "trim=start={:.6}:duration={:.6},setpts=(PTS-STARTPTS)/{:.6}",
                        i.offset,
                        dur * i.speed,
                        i.speed
                    )
                };
                graph.push(format!("[{k}:v]{trim},scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,format=rgba[{label}raw]"));
            }
            let mut f = format!("[{label}raw]null");
            if fade_in > 0.0 {
                f += &format!(",fade=t=in:st=0:d={fade_in:.6}:alpha=1");
            }
            if fade_out > 0.0 {
                f += &format!(
                    ",fade=t=out:st={:.6}:d={fade_out:.6}:alpha=1",
                    dur - fade_out
                );
            }
            f += &format!(",setpts=PTS+{:.6}/TB[{label}]", i.start);
            graph.push(f);
            let mixed = format!("mix{n}");
            graph.push(format!("[{video}][{label}]overlay=eof_action=pass:repeatlast=0:enable='between(t,{:.6},{:.6})'[{mixed}]",i.start,i.end()));
            video = mixed;
        }
        if matches!(i.kind, Kind::Audio | Kind::Video)
            && i.volume > 0.0
            && (i.kind == Kind::Audio || probe_audio(ff, &i.path))
        {
            let k = stream.unwrap();
            let label = format!("a{n}");
            let mut f = format!(
                "[{k}:a:0]atrim=start={:.6}:duration={:.6},asetpts=PTS-STARTPTS,{},volume={:.6}",
                i.offset,
                dur * i.speed,
                tempo(i.speed),
                i.volume.clamp(0.0, 2.0)
            );
            if fade_in > 0.0 {
                f += &format!(",afade=t=in:st=0:d={fade_in:.6}");
            }
            if fade_out > 0.0 {
                f += &format!(",afade=t=out:st={:.6}:d={fade_out:.6}", dur - fade_out);
            }
            f += &format!(
                ",adelay={}:all=1[{label}]",
                (i.start * 1000.0).round() as u64
            );
            graph.push(f);
            audio.push(label);
        }
    }
    graph.push(format!("[{video}]format=yuv420p[vout]"));
    if !audio.is_empty() {
        graph.push(format!(
            "{}amix=inputs={}:duration=longest:normalize=0[aout]",
            audio.iter().map(|s| format!("[{s}]")).collect::<String>(),
            audio.len()
        ));
    }
    a.extend([
        "-filter_complex".into(),
        graph.join(";"),
        "-map".into(),
        "[vout]".into(),
    ]);
    if !audio.is_empty() {
        a.extend([
            "-map".into(),
            "[aout]".into(),
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            "192k".into(),
        ]);
    }
    a.extend([
        "-t".into(),
        format!("{duration:.6}"),
        "-r".into(),
        p.fps.to_string(),
        "-c:v".into(),
        codec.into(),
    ]);
    if codec == "libx264" || codec == "libx265" {
        a.extend([
            "-preset".into(),
            if preview { "ultrafast" } else { "veryfast" }.into(),
            "-crf".into(),
            "22".into(),
            "-threads".into(),
            "2".into(),
        ]);
    } else {
        a.extend(["-preset".into(), "p5".into(), "-cq".into(), "23".into()]);
    }
    a.extend([
        "-movflags".into(),
        "+faststart".into(),
        out.to_string_lossy().into_owned(),
    ]);
    Ok(a)
}
fn allow_ffmpeg(hwnd: HWND) -> bool {
    if crate::ffmpeg::ready() {
        return true;
    }
    use windows::{core::w, Win32::UI::WindowsAndMessaging::*};
    unsafe {
        MessageBoxW(
            Some(hwnd),
            w!("Télécharger FFmpeg une fois pour créer les aperçus et exporter ?"),
            w!("Montage ZonShot"),
            MB_YESNO | MB_ICONQUESTION,
        ) == IDYES
    }
}
fn available(ff: &Path, codec: &str) -> bool {
    Command::new(ff)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "color=s=128x128:r=1",
            "-frames:v",
            "1",
            "-c:v",
            codec,
            "-f",
            "null",
            "-",
        ])
        .creation_flags(HIDDEN)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}
fn render(
    p: Project,
    out: PathBuf,
    preview: bool,
    codec: String,
    progress: Arc<AtomicU32>,
) -> Result<PathBuf, String> {
    let ff = crate::ffmpeg::path();
    if !crate::ffmpeg::ready() {
        return Err("Installe ffmpeg depuis les paramètres vidéo.".into());
    }
    let scratch = root().join(format!("render-{}-{}", std::process::id(), now_id()));
    std::fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
    let result = (|| {
        let a = args(&ff, &p, &out, &scratch, preview, &codec)?;
        let mut child = Command::new(&ff)
            .args(a)
            .current_dir(&scratch)
            .creation_flags(HIDDEN)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut stderr = child.stderr.take().unwrap();
        let err = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf);
            buf
        });
        let stdout = child.stdout.take().unwrap();
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(us) = line
                .strip_prefix("out_time_us=")
                .and_then(|v| v.parse::<u64>().ok())
            {
                progress.store(
                    ((us as f64 / 1_000_000.0 / p.duration()) * 100.0).clamp(0.0, 99.0) as u32,
                    Ordering::Relaxed,
                );
            }
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        let error = err.join().unwrap_or_default();
        if !status.success() {
            let _ = std::fs::remove_file(&out);
            return Err(String::from_utf8_lossy(&error).chars().take(500).collect());
        }
        progress.store(100, Ordering::Relaxed);
        Ok(out)
    })();
    let _ = std::fs::remove_dir_all(scratch);
    result
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Media {
    pub path: PathBuf,
    pub kind: Kind,
    pub duration: f64,
    pub date: i64,
}
impl Media {
    fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
}

/// Garde le nom sur une ligne, avec de la place pour le bouton d'ajout.
fn short_name(name: &str, width: f32) -> String {
    let advance = |c: char| if c.is_ascii() { 8.0 } else { 14.0 };
    if name.chars().map(advance).sum::<f32>() <= width {
        return name.to_owned();
    }
    let mut used = 14.0;
    let mut out = String::new();
    for c in name.chars() {
        if used + advance(c) > width { break; }
        used += advance(c);
        out.push(c);
    }
    out.push('…');
    out
}
fn now_id() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64
}
fn projects() -> Vec<PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(root())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    v.sort_by(|a, b| b.cmp(a));
    v
}
fn media_kind(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "mkv" | "mov" | "webm" | "avi" | "m4v" | "wmv" | "flv" | "ts" => Some(Kind::Video),
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "tif" | "tiff" => Some(Kind::Image),
        "mp3" | "wav" | "m4a" | "aac" | "flac" | "ogg" | "opus" | "wma" => Some(Kind::Audio),
        _ => None,
    }
}

fn media_pick(hwnd: HWND) -> Option<Vec<PathBuf>> {
    use windows::{
        core::*,
        Win32::{
            System::Com::*,
            UI::Shell::{Common::COMDLG_FILTERSPEC, *},
        },
    };
    unsafe {
        let d: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        d.SetOptions(d.GetOptions().ok()? | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM | FOS_ALLOWMULTISELECT)
            .ok()?;
        d.SetTitle(&HSTRING::from("Importer des médias")).ok()?;
        d.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: w!("Vidéos, images et sons"),
            pszSpec: w!("*.mp4;*.mkv;*.mov;*.webm;*.avi;*.m4v;*.wmv;*.flv;*.ts;*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif;*.tif;*.tiff;*.mp3;*.wav;*.m4a;*.aac;*.flac;*.ogg;*.opus;*.wma"),
        }, COMDLG_FILTERSPEC { pszName: w!("Tous les fichiers"), pszSpec: w!("*.*") }])
        .ok()?;
        d.Show(Some(hwnd)).ok()?;
        let results = d.GetResults().ok()?;
        let mut paths = Vec::new();
        for i in 0..results.GetCount().ok()? {
            let p = results.GetItemAt(i).ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = PathBuf::from(HSTRING::from_wide(p.as_wide()).to_os_string());
            CoTaskMemFree(Some(p.0 as *const _));
            paths.push(path);
        }
        Some(paths)
    }
}
fn media_duration(path: &Path) -> Option<f64> {
    if let Some(n) = crate::clips::duration(path) {
        return Some((n as f64).max(0.04));
    }
    if crate::ffmpeg::ready() {
        let o = Command::new(crate::ffmpeg::path())
            .args(["-hide_banner", "-i"])
            .arg(path)
            .creation_flags(HIDDEN)
            .output();
        if let Ok(o) = o {
            let s = String::from_utf8_lossy(&o.stderr);
            if let Some(t) = s
                .split("Duration: ")
                .nth(1)
                .and_then(|v| v.split(',').next())
            {
                let v: Vec<_> = t
                    .trim()
                    .split(':')
                    .filter_map(|x| x.parse::<f64>().ok())
                    .collect();
                if let [h, m, s] = v.as_slice() {
                    return Some((h * 3600.0 + m * 60.0 + s).max(0.04));
                }
            }
        }
    }
    None
}
struct Drag {
    id: u64,
    original: Item,
    before: Project,
    x: f32,
    y: f32,
    edge: i8,
}
struct RenderJob {
    rx: mpsc::Receiver<Result<PathBuf, String>>,
    progress: Arc<AtomicU32>,
    revision: u64,
    start: f64,
    end: f64,
}
pub struct Panel {
    pub media: Vec<Media>,
    imported: Vec<Media>,
    imports: Option<mpsc::Receiver<(Vec<Media>, usize)>>,
    project: Project,
    path: PathBuf,
    files: Vec<PathBuf>,
    selected: Option<u64>,
    next: u64,
    undo: Vec<Project>,
    redo: Vec<Project>,
    query: Input,
    text: Input,
    project_name: Input,
    project_menu: bool,
    export_menu: bool,
    project_scroll: f32,
    prop_scroll: f32,
    track_scroll: usize,
    filter: usize,
    scroll: f32,
    time_scroll: f64,
    zoom: u32,
    playhead: f64,
    snap: bool,
    drag: Option<Drag>,
    media_drag: Option<usize>,
    video_tracks: usize,
    audio_tracks: usize,
    codec: usize,
    property_before: Option<Project>,
    message: String,
    revision: u64,
    preview_enabled: bool,
    library_preview: bool,
    changed: Option<Instant>,
    preview: Option<RenderJob>,
    export: Option<RenderJob>,
    player: Option<crate::player::Player>,
    initial_preview: Option<PathBuf>,
    preview_path: Option<PathBuf>,
    preview_offset: f64,
    preview_end: Option<f64>,
    fullscreen: bool,
    playing: bool,
    autoplay: bool,
    thumbs: std::collections::HashMap<PathBuf, windows::Win32::Graphics::Direct2D::ID2D1Bitmap>,
    thumb_tx: mpsc::Sender<(PathBuf, Option<crate::imaging::Pixels>)>,
    thumb_rx: mpsc::Receiver<(PathBuf, Option<crate::imaging::Pixels>)>,
    thumb_pending: std::collections::HashSet<PathBuf>,
    bad_thumbs: std::collections::HashSet<PathBuf>,
}
impl Panel {
    #[cfg(feature = "e2e")]
    fn trace(&self) {
        let Some(path) = std::env::var_os("ZONSHOT_MULTITRACK_TRACE") else { return };
        let state = serde_json::json!({
            "project": self.project, "selected": self.selected,
            "playhead": self.playhead, "playing": self.playing,
            "fullscreen": self.fullscreen, "snap": self.snap, "zoom": self.zoom,
            "export_menu": self.export_menu,
            "media": self.media.len(), "menu": self.project_menu,
            "thumbnails": self.thumbs.len(),
            "thumbnail_paths": self.thumbs.keys().collect::<Vec<_>>(),
            "media_paths": self.media.iter().map(|m| &m.path).collect::<Vec<_>>(),
            "preview": self.player.is_some(), "export": self.export.is_some(),
            "preview_end": self.preview_end,
            "message": self.message, "path": self.path
        }).to_string();
        thread_local! { static LAST: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) }; }
        LAST.with(|last| {
            if *last.borrow() != state {
                if std::fs::write(&path, &state).is_ok() { *last.borrow_mut() = state; }
            }
        });
    }
    fn import_media(&mut self, hwnd: HWND) {
        if self.imports.is_some() { return; }
        let Some(paths) = media_pick(hwnd) else { return };
        let paths: Vec<_> = paths.into_iter().filter(|p| !self.media.iter().any(|m| m.path == *p)).collect();
        if paths.is_empty() { return; }
        let (tx, rx) = mpsc::channel();
        self.imports = Some(rx);
        std::thread::spawn(move || {
            use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
            let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
            let mut media = Vec::new();
            let mut skipped = 0;
            for path in paths {
                let Some(kind) = media_kind(&path) else { skipped += 1; continue };
                let duration = if kind == Kind::Image { Some(5.0) } else { media_duration(&path) };
                let Some(duration) = duration else { skipped += 1; continue };
                let date = path.metadata().ok().and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
                media.push(Media { path, kind, duration, date });
            }
            let _ = tx.send((media, skipped));
            if com { unsafe { CoUninitialize() }; }
            crate::worker::post(crate::worker::Msg::WaveReady);
        });
    }
    /// Ouvre un nouveau montage avec la vidéo déjà placée sur la première piste.
    pub fn for_video(media: Vec<Media>, path: &Path) -> Self {
        let mut panel = Self::new(media);
        panel.new_project();
        if let Some(i) = panel.media.iter().position(|m| m.path == path) {
            panel.append(i);
            panel.initial_preview = Some(path.to_owned());
        }
        panel
    }

    fn new_project(&mut self) {
        self.project_menu = false;
        self.prop_scroll = 0.0;
        self.player = None;
        self.initial_preview = None;
        self.preview_enabled = false;
        self.preview_offset = 0.0;
        self.preview_end = None;
        self.codec = 0;
        self.library_preview = false;
        self.project = Project::default();
        self.project_name = Input::of(&self.project.name);
        self.path = root().join(format!("{}.json", now_id()));
        self.selected = None;
        self.next = 1;
        self.video_tracks = 2;
        self.audio_tracks = 2;
        self.track_scroll = 0;
        self.time_scroll = 0.0;
        self.undo.clear();
        self.redo.clear();
        self.playhead = 0.0;
        self.commit();
    }

    fn open_project(&mut self, path: PathBuf) {
        match load(&path) {
            Ok(project) => {
                self.player = None;
                self.initial_preview = None;
                self.preview_enabled = false;
                self.preview_offset = 0.0;
                self.preview_end = None;
                self.library_preview = false;
                self.changed = None;
                self.playing = false;
                self.autoplay = false;
                self.next = project.items.iter().map(|i| i.id).max().unwrap_or(0) + 1;
                self.video_tracks = project.items.iter().filter(|i| i.track < 32).map(|i| i.track + 1).max().unwrap_or(2).max(project.video_tracks).clamp(2, 32);
                self.audio_tracks = project.items.iter().filter(|i| i.track >= 32).map(|i| i.track - 31).max().unwrap_or(2).max(project.audio_tracks).clamp(2, 32);
                self.codec = project.codec.min(2);
                self.project_name = Input::of(&project.name);
                self.project = project;
                self.path = path;
                self.selected = None;
                self.undo.clear();
                self.redo.clear();
                self.playhead = 0.0;
                self.time_scroll = 0.0;
                self.track_scroll = 0;
                self.prop_scroll = 0.0;
                self.revision += 1;
                self.message.clear();
                self.refresh_preview();
            }
            Err(e) => self.message = format!("Projet illisible : {e}"),
        }
        self.project_menu = false;
    }

    pub fn new(mut media: Vec<Media>) -> Self {
        let imported: Vec<Media> = std::fs::read(root().join("bibliotheque/media.json"))
            .ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        for m in &imported {
            if m.path.is_file() && !media.iter().any(|v| v.path == m.path) { media.push(m.clone()); }
        }
        let files = projects();
        let path = files
            .first()
            .cloned()
            .unwrap_or_else(|| root().join(format!("{}.json", now_id())));
        let project = load(&path).unwrap_or_default();
        let next = project.items.iter().map(|i| i.id).max().unwrap_or(0) + 1;
        let video_tracks = project
            .items
            .iter()
            .filter(|i| i.track < 32)
            .map(|i| i.track + 1)
            .max()
            .unwrap_or(2)
            .max(project.video_tracks).clamp(2, 32);
        let audio_tracks = project
            .items
            .iter()
            .filter(|i| i.track >= 32)
            .map(|i| i.track - 31)
            .max()
            .unwrap_or(2)
            .max(project.audio_tracks).clamp(2, 32);
        let codec = project.codec.min(2);
        let project_name = Input::of(&project.name);
        let (thumb_tx, thumb_rx) = mpsc::channel();
        let mut panel = Self {
            media,
            imported,
            imports: None,
            project,
            path,
            files,
            selected: None,
            next,
            undo: vec![],
            redo: vec![],
            query: Input::default(),
            text: Input::default(),
            project_name,
            project_menu: false,
            export_menu: false,
            project_scroll: 0.0,
            prop_scroll: 0.0,
            track_scroll: 0,
            filter: 0,
            scroll: 0.0,
            time_scroll: 0.0,
            zoom: 30,
            playhead: 0.0,
            snap: true,
            drag: None,
            media_drag: None,
            video_tracks,
            audio_tracks,
            codec,
            property_before: None,
            message: String::new(),
            revision: 0,
            preview_enabled: false,
            library_preview: false,
            changed: None,
            preview: None,
            export: None,
            player: None,
            initial_preview: None,
            preview_path: None,
            preview_offset: 0.0,
            preview_end: None,
            fullscreen: false,
            playing: false,
            autoplay: false,
            thumbs: Default::default(),
            thumb_tx,
            thumb_rx,
            thumb_pending: Default::default(),
            bad_thumbs: Default::default(),
        };
        panel.refresh_preview();
        panel
    }
    fn checkpoint(&mut self, before: Project) {
        self.undo.push(before);
        if self.undo.len() > 40 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.commit();
    }
    fn commit(&mut self) {
        self.codec = self.project.codec.min(2);
        self.video_tracks = self.project.video_tracks.clamp(2, 32).max(self.project.items.iter().filter(|i| i.track < 32).map(|i| i.track + 1).max().unwrap_or(2));
        self.audio_tracks = self.project.audio_tracks.clamp(2, 32).max(self.project.items.iter().filter(|i| i.track >= 32).map(|i| i.track - 31).max().unwrap_or(2));
        self.revision += 1;
        self.refresh_preview();
        if let Err(e) = save(&self.project, &self.path) {
            self.message = format!("Sauvegarde impossible : {e}");
        }
        self.files = projects();
    }

    /// Invalide le lecteur précédent dès que le montage change.
    fn refresh_preview(&mut self) {
        self.message.clear();
        self.player = None;
        self.initial_preview = None;
        self.changed = None;
        self.preview_offset = 0.0;
        self.preview_end = None;
        self.library_preview = false;
        self.autoplay = false;
        self.playing = false;
        self.playhead = self.playhead.min(self.project.duration());
        self.preview_enabled = !self.project.items.is_empty();
        if !self.preview_enabled { return; }
        if let [i] = self.project.items.as_slice() {
            if i.kind == Kind::Video && self.project.aspect == 0 && i.start == 0.0
                && i.offset == 0.0 && i.speed == 1.0 && i.fade_in == 0.0
                && i.fade_out == 0.0 && i.volume == 1.0 && (i.length - i.source_length).abs() < 0.01 {
                self.initial_preview = Some(i.path.clone());
                return;
            }
        }
        if crate::ffmpeg::ready() {
            self.changed = Some(Instant::now());
        } else {
            self.message = "Clique sur Lecture pour activer l’aperçu du montage avec FFmpeg.".into();
        }
    }
    fn add(&mut self, path: PathBuf, kind: Kind, duration: f64, track: usize, start: f64) {
        let before = self.project.clone();
        let track = if kind == Kind::Audio {
            track.max(32)
        } else {
            track.min(31)
        };
        let mut i = Item::new(self.next, path, kind, track, start, duration);
        if kind == Kind::Text {
            i.text = "Votre texte".into();
        }
        self.next += 1;
        self.selected = Some(i.id);
        self.text = Input::of(&i.text);
        self.project.items.push(i);
        self.checkpoint(before);
    }
    fn append(&mut self, n: usize) {
        if let Some(m) = self.media.get(n).cloned() {
            let track = if m.kind == Kind::Audio { 32 } else { 0 };
            let start = self
                .project
                .items
                .iter()
                .filter(|i| i.track == track)
                .map(Item::end)
                .fold(0.0, f64::max);
            self.add(m.path, m.kind, m.duration, track, start);
        }
    }
    fn poll(&mut self, hwnd: HWND, rect: RECT) {
        let result = self.preview.as_ref().and_then(|j| match j.rx.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("Aperçu interrompu.".into())),
            _ => None,
        });
        if let Some(r) = result {
            let job = self.preview.take().unwrap();
            let rev = job.revision;
            if self.message == "Préparation de l’aperçu…" { self.message.clear(); }
            match r {
                Ok(path) if rev == self.revision && self.playhead >= job.start && self.playhead <= job.end => {
                    self.player = None;
                    self.preview_offset = job.start;
                    self.preview_end = Some(job.end);
                    if let Some(old) = self.preview_path.replace(path.clone()) {
                        let _ = std::fs::remove_file(old);
                    }
                    self.library_preview = false;
                    self.player = crate::player::Player::open(hwnd, &path, rect);
                    if let Some(p) = &self.player {
                        p.pause(!self.autoplay);
                        p.seek((self.playhead - job.start).max(0.0));
                        self.playing = self.autoplay;
                        self.autoplay = false;
                    } else {
                        self.message = "Lecteur mpv indisponible pour l’aperçu.".into();
                    }
                }
                Ok(path) => {
                    let _ = std::fs::remove_file(path);
                    if self.preview_enabled && self.changed.is_none() && self.initial_preview.is_none()
                        && (self.player.is_none() || self.preview_end.is_some()) && crate::ffmpeg::ready() {
                        self.changed = Some(Instant::now());
                    }
                }
                Err(e) if rev == self.revision => { self.message = e; self.autoplay = false; }
                Err(_) => (),
            }
        }
        if let Some(r) = self.export.as_ref().and_then(|j| match j.rx.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("Export interrompu.".into())),
            _ => None,
        }) {
            self.export = None;
            self.message = match r {
                Ok(p) => format!("Export terminé : {}", p.display()),
                Err(e) => format!("Export impossible : {e}"),
            };
        }
        if self.preview_enabled
            && self.preview.is_none()
            && self.changed.is_some_and(|t| t.elapsed().as_millis() > 700)
            && !self.project.items.is_empty()
        {
            self.changed = None;
            {
                let path = root().join(format!("preview-{}.mp4", now_id()));
                let (tx, rx) = mpsc::channel();
                let progress = Arc::new(AtomicU32::new(0));
                let start = (self.playhead - 2.0).max(0.0);
                let end = (start + 12.0).min(self.project.duration());
                let p = self.project.window(start, end);
                let q = progress.clone();
                std::thread::spawn(move || {
                    let result = if !crate::ffmpeg::ready() {
                        crate::ffmpeg::install()
                            .and_then(|_| render(p, path, true, "libx264".into(), q))
                    } else {
                        render(p, path, true, "libx264".into(), q)
                    };
                    if let Err(mpsc::SendError(Ok(path))) = tx.send(result) {
                        let _ = std::fs::remove_file(path);
                    }
                });
                self.preview = Some(RenderJob {
                    rx,
                    progress,
                    revision: self.revision,
                    start,
                    end,
                });
            }
        }
    }
    fn preview_media(&mut self, n: usize, hwnd: HWND, rect: RECT) {
        if let Some(m) = self.media.get(n) {
            self.player = None;
            self.revision += 1;
            self.preview_enabled = false;
            self.changed = None;
            self.library_preview = true;
            self.preview_offset = 0.0;
            self.preview_end = None;
            self.playing = false;
            self.player = crate::player::Player::open(hwnd, &m.path, rect);
            if let Some(p) = &self.player {
                p.pause(true);
            } else {
                self.message = "Lecteur mpv indisponible pour cet aperçu.".into();
            }
        }
    }

    fn seek_to(&mut self, time: f64) {
        self.playhead = time.clamp(0.0, self.project.duration());
        if self.initial_preview.is_some() { return; }
        if self.library_preview || self.player.is_none() || self.preview_end.is_some_and(|end| self.playhead < self.preview_offset || self.playhead >= end) {
            self.player = None;
            self.library_preview = false;
            self.preview_enabled = true;
            self.autoplay = self.playing;
            self.playing = false;
            if crate::ffmpeg::ready() {
                self.changed = Some(Instant::now() - std::time::Duration::from_secs(1));
            } else {
                self.changed = None;
                self.message = "Clique sur Lecture pour activer l’aperçu du montage avec FFmpeg.".into();
            }
        } else if let Some(p) = &self.player {
            p.seek((self.playhead - self.preview_offset).max(0.0));
        }
    }
    fn start_export(&mut self, hwnd: HWND, codec: &str) {
        if self.export.is_some() || self.project.items.is_empty() {
            return;
        }
        if !allow_ffmpeg(hwnd) {
            return;
        }
        let Some(dir) = crate::sys::pick_folder(hwnd, "Dossier de destination du montage", &root())
        else {
            return;
        };
        let out = dir.join(format!("ZonShot montage {}.mp4", now_id()));
        let (tx, rx) = mpsc::channel();
        let progress = Arc::new(AtomicU32::new(0));
        let q = progress.clone();
        let p = self.project.clone();
        let codec = codec.to_owned();
        std::thread::spawn(move || {
            if !crate::ffmpeg::ready() {
                if let Err(e) = crate::ffmpeg::install() {
                    let _ = tx.send(Err(e));
                    return;
                }
            }
            let ff = crate::ffmpeg::path();
            let codec = if codec.ends_with("_nvenc") && !available(&ff, &codec) {
                if codec.starts_with("hevc") {
                    "libx265".to_string()
                } else {
                    "libx264".to_string()
                }
            } else {
                codec
            };
            let _ = tx.send(render(p, out, false, codec, q));
        });
        self.export = Some(RenderJob {
            rx,
            progress,
            revision: self.revision,
            start: 0.0,
            end: 0.0,
        });
    }
    fn thumb(&mut self, p: &mut P, path: &Path, b: R) {
        p.fill(b, 6.0, well());
        p.stroke(b, 6.0, 1.0, hair());
        if let Some(bmp) = self.thumbs.get(path) {
            let s = unsafe { bmp.GetPixelSize() };
            let k = (b.w / s.width.max(1) as f32).min(b.h / s.height.max(1) as f32);
            let (w, h) = (s.width as f32 * k, s.height as f32 * k);
            p.image(
                bmp,
                r(b.x + (b.w - w) / 2.0, b.y + (b.h - h) / 2.0, w, h),
                b,
                5.0,
                1.0,
            );
        } else if self.thumb_pending.len() < 3 && !self.thumb_pending.contains(path) && !self.bad_thumbs.contains(path) {
            p.icon(if crate::clips::is_video(path) { Ic::Film } else { Ic::Sound }, b.mid(), 20.0, soft());
            let path = path.to_owned();
            self.thumb_pending.insert(path.clone());
            let tx = self.thumb_tx.clone();
            std::thread::spawn(move || {
                unsafe {
                    let _ = windows::Win32::System::Com::CoInitializeEx(
                        None,
                        windows::Win32::System::Com::COINIT_MULTITHREADED,
                    );
                }
                let px = crate::format::decode_thumb(&path, (96, 56)).ok();
                let _ = tx.send((path, px));
                unsafe {
                    windows::Win32::System::Com::CoUninitialize();
                }
                crate::worker::post(crate::worker::Msg::WaveReady);
            });
        } else {
            p.icon(if crate::clips::is_video(path) { Ic::Film } else { Ic::Sound }, b.mid(), 20.0, soft());
        }
    }
    fn snapped(&self, t: f64, except: u64) -> f64 {
        let t = t.max(0.0);
        if !self.snap {
            return t;
        }
        let tolerance = 8.0 / self.zoom as f64;
        let mut best = t;
        let mut distance = tolerance;
        for x in std::iter::once(0.0)
            .chain(std::iter::once(self.playhead))
            .chain(
                self.project
                    .items
                    .iter()
                    .filter(|i| i.id != except)
                    .flat_map(|i| [i.start, i.end()]),
            )
        {
            if (t - x).abs() < distance {
                distance = (t - x).abs();
                best = x;
            }
        }
        best
    }
    pub fn waiting(&self) -> bool {
        self.preview.is_some()
            || self.export.is_some()
            || self.changed.is_some()
            || !self.thumb_pending.is_empty()
            || self.playing
            || self.drag.is_some()
            || self.media_drag.is_some()
            || self.imports.is_some()
    }
    pub fn draw(&mut self, ui: &mut Ui, p: &mut P, w: f32, h: f32, hwnd: HWND, dpi: f32) -> bool {
        if let Some((result, skipped)) = self.imports.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.imports = None;
            for m in result {
                if !self.media.iter().any(|v| v.path == m.path) {
                    self.imported.push(m.clone());
                    self.media.push(m);
                }
            }
            let dir = root().join("bibliotheque");
            if std::fs::create_dir_all(&dir).is_ok() {
                if let Ok(data) = serde_json::to_vec(&self.imported) { let _ = std::fs::write(dir.join("media.json"), data); }
            }
            self.filter = 0;
            self.query = Input::default();
            self.scroll = 0.0;
            if skipped > 0 { self.message = format!("{skipped} fichier(s) non importé(s) : format ou durée indisponible."); }
        }
        while let Ok((path, px)) = self.thumb_rx.try_recv() {
            self.thumb_pending.remove(&path);
            if let Some(px) = px {
                if self.thumbs.len() >= 64 {
                    self.thumbs.clear();
                }
                if let Ok(bmp) = p.bitmap(&px) {
                    self.thumbs.insert(path, bmp);
                }
            } else {
                self.bad_thumbs.insert(path);
            }
        }
        let scale = dpi / 96.0;
        let top = 94.0;
        let side = ((w - 32.0) * 0.36).clamp(190.0, 520.0);
        let props = 0.0;
        let midw = (w - side - props - 32.0).max(100.0);
        let bottom = (h * 0.40).clamp(220.0, 270.0);
        let timeline_y = h - bottom - 8.0;
        let workspace_h = (timeline_y - top - 8.0).max(80.0);
        let mid = if self.fullscreen {
            r(8.0, top, w - 16.0, h - top - 8.0)
        } else {
            r(side + 16.0, top, midw, (workspace_h - 38.0).max(40.0))
        };
        let preview_area = if self.fullscreen { mid.grow(-8.0) } else { r(mid.x + 8.0, mid.y + 36.0, (mid.w - 16.0).max(1.0), (mid.h - 44.0).max(1.0)) };
        let frame = fit(preview_area, self.project.aspect);
        let rect = RECT {
            left: (frame.x * scale) as i32,
            top: (frame.y * scale) as i32,
            right: (frame.right() * scale) as i32,
            bottom: (frame.bottom() * scale) as i32,
        };
        if let Some(path) = self.initial_preview.take() {
            self.player = crate::player::Player::open(hwnd, &path, rect);
            if let Some(player) = &self.player {
                player.pause(true);
                player.seek(self.playhead);
                self.preview_enabled = true;
            } else {
                self.message = "Aperçu indisponible : installe le lecteur vidéo dans Vidéos.".into();
            }
        }
        self.poll(hwnd, rect);
        if let Some(pl) = &self.player {
            pl.place(rect);
            let st = pl.state();
            if st.failed {
                self.playing = false;
                self.message = "Impossible de démarrer le lecteur vidéo.".into();
            } else if self.playing && !self.library_preview {
                self.playhead = (st.pos + self.preview_offset).min(self.project.duration());
            }
            if st.ended && (self.library_preview || self.preview_end.is_none_or(|end| end >= self.project.duration() - 0.08)) {
                self.playing = false;
            }
        }
        if !self.library_preview && self.preview_end.is_some_and(|end| self.playhead >= end - 0.08 && end < self.project.duration() - 0.08) && self.playing {
            self.seek_to(self.preview_end.unwrap());
        }
        p.fill(r(0.0, 0.0, w, h), 0.0, well());
        ui.block(r(0.0, 0.0, w, h), id("multi-bg"));
        p.fill(r(0.0, 40.0, w, 46.0), 0.0, card());
        p.fill(r(0.0, 86.0, w, 1.0), 0.0, hair());
        p.text(
            if self.fullscreen { "Aperçu en plein écran" } else { "Montage multipiste" },
            r(18.0, 46.0, 200.0, 38.0),
            20.0,
            700,
            Al::L,
            fg(),
        );
        if !self.fullscreen {
        if ui.button(
            p,
            id("multi-close"),
            r(w - 110.0, 47.0, 96.0, 36.0),
            Some(Ic::Close),
            "Fermer",
            Btn::Plain,
        ) {
            return true;
        }
        if ui.button(
            p,
            id("multi-new"),
            r(218.0, 47.0, 88.0, 36.0),
            Some(Ic::Plus),
            "Nouveau",
            Btn::Plain,
        ) {
            self.new_project();
        }
        if ui.button(
            p,
            id("multi-project"),
            r(310.0, 47.0, 100.0, 36.0),
            Some(Ic::Folder),
            "Projets",
            Btn::Plain,
        ) {
            self.project_menu = !self.project_menu;
            self.files = projects();
            self.project_scroll = 0.0;
        }
        let compact_header = w < 900.0;
        if tool_button(ui, p, id("multi-undo"), r(416.0, 47.0, if compact_header { 36.0 } else { 90.0 }, 36.0),
            Ic::Undo, if compact_header { "" } else { "Annuler" }, !self.undo.is_empty()) {
            if let Some(prev) = self.undo.pop() {
                self.redo.push(std::mem::replace(&mut self.project, prev));
                self.selected = None;
                self.commit();
            }
        }
        if tool_button(ui, p, id("multi-redo"), r(if compact_header { 456.0 } else { 510.0 }, 47.0, if compact_header { 36.0 } else { 96.0 }, 36.0),
            Ic::Redo, if compact_header { "" } else { "Rétablir" }, !self.redo.is_empty()) {
            if let Some(next) = self.redo.pop() {
                self.undo.push(std::mem::replace(&mut self.project, next));
                self.selected = None;
                self.commit();
            }
        }
        if ui.button(
            p,
            id("multi-export"),
            r(w - 242.0, 47.0, 122.0, 36.0),
            Some(Ic::Open),
            "Exporter",
            Btn::Main,
        ) {
            self.export_menu = true;
            self.prop_scroll = 0.0;
            self.playing = false;
            if let Some(player) = &self.player { player.pause(true); }
        }
        }
        if self.fullscreen && !self.export_menu {
            p.fill(frame, 8.0, card());
            if ui.button(
                p,
                id("multi-full-back"),
                r(w - 154.0, 47.0, 140.0, 36.0),
                Some(Ic::Collapse),
                "Quitter le plein écran",
                Btn::Plain,
            ) {
                self.fullscreen = false;
            }
            if ui.button(p, id("multi-full-play"), r(w / 2.0 - 20.0, 49.0, 40.0, 32.0), Some(if self.playing { Ic::Pause } else { Ic::Play }), "", Btn::Plain) {
                if let Some(player) = &self.player {
                    self.playing = !self.playing;
                    player.pause(!self.playing);
                }
            }
            if let Some(pl) = &self.player {
                pl.place(rect);
            }
            #[cfg(feature = "e2e")]
            self.trace();
            return false;
        }
        let lib = r(8.0, top, side, workspace_h);
        for b in [lib, mid] {
            p.fill(b, 12.0, card());
            p.stroke(b, 12.0, 1.0, hair());
        }
        p.text("Prévisualisation", r(mid.x + 12.0, mid.y + 4.0, mid.w - 24.0, 28.0), 17.0, 700, Al::L, fg());
        p.text(
            "Bibliothèque",
            r(lib.x + 10.0, top + 7.0, side - 20.0, 28.0),
            17.0,
            700,
            Al::L,
            fg(),
        );
        ui.field(
            p,
            id("multi-search"),
            r(lib.x + 8.0, top + 40.0, side - 16.0, 34.0),
            &mut self.query,
            "Rechercher",
            Some(Ic::Search),
            hwnd,
        );
        if let Some(k) = ui.segment(
            p,
            id("multi-filter"),
            r(lib.x + 8.0, top + 79.0, side - 16.0, 32.0),
            &["Tout", "Vidéo", "Image", "Son"],
            self.filter,
        ) {
            self.filter = k;
            self.scroll = 0.0;
        }
        if ui.button(
            p,
            id("multi-import"),
            r(lib.x + 8.0, top + 116.0, side - 16.0, 30.0),
            Some(Ic::Plus),
            if self.imports.is_some() { "Import en cours…" } else { "Importer des médias" },
            Btn::Main,
        ) {
            self.import_media(hwnd);
        }
        let list = r(
            lib.x + 6.0,
            top + 152.0,
            side - 12.0,
            (lib.bottom() - top - 160.0).max(0.0),
        );
        if self.media.is_empty() {
            p.icon(Ic::Film, (list.mid().0, list.y + 42.0), 30.0, soft());
            p.text("Importez des médias pour commencer", r(list.x + 8.0, list.y + 60.0, list.w - 16.0, 30.0), 14.0, 600, Al::M, soft());
        }
        let query = crate::library::fold(&self.query.text);
        let indices: Vec<_> = self
            .media
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                (self.filter == 0
                    || matches!(
                        (self.filter, m.kind),
                        (1, Kind::Video) | (2, Kind::Image) | (3, Kind::Audio)
                    ))
                    && crate::library::fold(&m.name()).contains(&query)
            })
            .map(|(i, _)| i)
            .collect();
        if list.has(ui.mouse) {
            self.scroll = (self.scroll - ui.wheel * 42.0)
                .clamp(0.0, (indices.len() as f32 * 64.0 - list.h).max(0.0));
        }
        ui.set_clip(Some(list));
        p.clip(list, |p| {
            for (row, &i) in indices.iter().enumerate() {
                let y = list.y + row as f32 * 64.0 - self.scroll;
                if y + 60.0 < list.y || y > list.bottom() {
                    continue;
                }
                let b = r(list.x, y, list.w, 60.0);
                let m = self.media[i].clone();
                p.fill(b, 7.0, well());
                let thumb_w = if b.w > 350.0 { 90.0 } else { 58.0 };
                self.thumb(p, &m.path, r(b.x + 5.0, y + 5.0, thumb_w, 50.0));
                let text_x = b.x + thumb_w + 12.0;
                let add_w = if b.w > 350.0 { 76.0 } else { 26.0 };
                let text_w = (b.right() - text_x - add_w - 12.0).max(1.0);
                p.text(
                    &short_name(&m.name(), text_w),
                    r(text_x, y + 3.0, text_w, 26.0),
                    14.0,
                    600,
                    Al::L,
                    fg(),
                );
                p.text(
                    &format!("{:.1}s · {}", m.duration, crate::sys::pretty_date(m.date)),
                    r(text_x, y + 29.0, text_w, 22.0),
                    11.5,
                    400,
                    Al::L,
                    soft(),
                );
                let q = ui.zone(
                    r(b.x, y, b.w - 29.0, 60.0),
                    sub(id("multi-media"), i as u64),
                    false,
                );
                if q.down && self.media_drag.is_none() {
                    self.media_drag = Some(i);
                }
                if q.double {
                    self.preview_media(i, hwnd, rect);
                }
                if ui.button(
                    p,
                    sub(id("multi-add"), i as u64),
                    r(b.right() - add_w - 2.0, y + 14.0, add_w, 30.0),
                    Some(Ic::Plus),
                    if add_w > 30.0 { "Ajouter" } else { "" },
                    Btn::Plain,
                ) {
                    self.append(i);
                }
            }
        });
        ui.set_clip(None);
        p.fill(frame, 7.0, well());
        if self.player.is_none() {
            let (cx, cy) = frame.mid();
            p.icon(Ic::Film, (cx, cy - 15.0), 32.0, soft());
            p.text("Aperçu du montage", r(frame.x + 8.0, cy + 10.0, frame.w - 16.0, 26.0), 14.0, 600, Al::M, soft());
        }
        let controls_y = mid.bottom() + 2.0;
        let transport = mid.mid().0 - 115.0;
        if ui.button(
            p,
            id("multi-play"),
            r(transport, controls_y, 38.0, 30.0),
            Some(if self.playing { Ic::Pause } else { Ic::Play }),
            "",
            Btn::Plain,
        ) {
            if self.player.is_none() && self.project.items.is_empty() {
                self.message = "Ajoute un média à la timeline.".into();
            } else if self.changed.is_some() || self.preview.is_some() {
                self.autoplay = true;
            } else if self.player.is_none() {
                if !allow_ffmpeg(hwnd) {
                    return false;
                }
                self.preview_enabled = true;
                self.autoplay = true;
                self.changed = Some(Instant::now() - std::time::Duration::from_secs(1));
            } else if let Some(pl) = &self.player {
                self.playing = !self.playing;
                pl.pause(!self.playing);
            }
        }
        if ui.button(
            p,
            id("multi-prev"),
            r(transport + 42.0, controls_y, 32.0, 30.0),
            Some(Ic::Prev),
            "",
            Btn::Plain,
        ) {
            self.step(false);
        }
        if ui.button(
            p,
            id("multi-next"),
            r(transport + 78.0, controls_y, 32.0, 30.0),
            Some(Ic::Next),
            "",
            Btn::Plain,
        ) {
            self.step(true);
        }
        p.text(
            &format!("{:.2}s", self.playhead),
            r(transport + 116.0, controls_y, 70.0, 30.0),
            12.0,
            600,
            Al::L,
            fg(),
        );
        if self.library_preview
            && ui.button(
                p,
                id("multi-timeline-preview"),
                r(mid.right() - 120.0, mid.y + 3.0, 110.0, 30.0),
                Some(Ic::Film),
                "Montage",
                Btn::Plain,
            )
        {
            if !allow_ffmpeg(hwnd) {
                return false;
            }
            self.player = None;
            self.library_preview = false;
            self.playing = false;
            self.preview_enabled = true;
            self.changed = Some(Instant::now() - std::time::Duration::from_secs(1));
        }
        if ui.button(
            p,
            id("multi-full"),
            r(transport + 194.0, controls_y, 36.0, 30.0),
            Some(Ic::Expand),
            "",
            Btn::Plain,
        ) {
            self.fullscreen = true;
        }
        let timeline = r(
            8.0,
            timeline_y,
            w - 16.0,
            bottom,
        );
        self.timeline(ui, p, timeline, hwnd);
        if let Some(i) = self.media_drag {
            if ui.active == 0 {
                if timeline.has(ui.mouse) {
                    let t = (self.time_scroll
                        + ((ui.mouse.0 - timeline.x - 69.0) / self.zoom as f32) as f64)
                        .max(0.0);
                    if let Some(m) = self.media.get(i).cloned() {
                        let tr = self.track_at(timeline, ui.mouse.1);
                        let tr = if m.kind == Kind::Audio {
                            tr.max(32)
                        } else {
                            tr.min(31)
                        };
                        self.add(m.path, m.kind, m.duration, tr, self.snapped(t, 0));
                    }
                }
                self.media_drag = None;
            } else {
                p.text(
                    "Déposer dans la timeline",
                    r(ui.mouse.0 + 10.0, ui.mouse.1 + 8.0, 160.0, 24.0),
                    12.0,
                    600,
                    Al::L,
                    accent(),
                );
            }
        }
        if let Some(j) = &self.export {
            self.message = format!("Export en cours · {} %", j.progress.load(Ordering::Relaxed));
        } else if self.preview.is_some() {
            self.message = "Préparation de l’aperçu…".into();
        }
        if !self.message.is_empty() {
            p.text(
                &self.message,
                r(614.0, 48.0, (w - 862.0).max(0.0), 34.0),
                11.0,
                500,
                Al::L,
                soft(),
            );
        }
        if self.project_menu {
            self.projects_popup(ui, p, w, h);
        }
        if self.export_menu {
            self.export_popup(ui, p, w, h, hwnd);
        }
        if let Some(player) = &self.player {
            player.visible(!self.export_menu && !self.project_menu);
        }
        #[cfg(feature = "e2e")]
        self.trace();
        false
    }

    fn export_popup(&mut self, ui: &mut Ui, p: &mut P, w: f32, h: f32, hwnd: HWND) {
        ui.block(r(0.0, 0.0, w, h), id("multi-export-overlay"));
        p.fill(r(0.0, 0.0, w, h), 0.0, rgba(0x000000, 0.55));
        let bw = 410.0_f32.min(w - 24.0);
        let bh = 390.0_f32.min(h - 24.0);
        let b = r((w - bw) / 2.0, (h - bh) / 2.0, bw, bh);
        p.fill(b, 16.0, card());
        p.stroke(b, 16.0, 1.0, hair());
        p.text("Exporter la vidéo", r(b.x + 18.0, b.y + 8.0, b.w - 36.0, 32.0), 19.0, 700, Al::L, fg());
        let view = r(b.x + 6.0, b.y + 42.0, b.w - 12.0, b.h - 94.0);
        if view.has(ui.mouse) {
            self.prop_scroll = (self.prop_scroll - ui.wheel * 42.0).clamp(0.0, (740.0 - view.h).max(0.0));
        }
        ui.set_clip(Some(view));
        p.clip(view, |p| self.properties(ui, p, r(b.x + 6.0, view.y - 36.0 - self.prop_scroll, b.w - 12.0, 740.0), hwnd));
        ui.set_clip(None);
        if ui.key(0x1B, 0) { self.export_menu = false; }
        if ui.button(p, id("multi-export-cancel"), r(b.x + 16.0, b.bottom() - 42.0, 108.0, 32.0), None, "Annuler", Btn::Plain) {
            self.export_menu = false;
        }
        if ui.button(p, id("multi-export-confirm"), r(b.right() - 146.0, b.bottom() - 42.0, 130.0, 32.0), Some(Ic::Open), "Exporter", Btn::Main) {
            self.export_menu = false;
            self.start_export(hwnd, match self.codec { 1 => "libx265", 2 => "h264_nvenc", _ => "libx264" });
        }
    }

    fn projects_popup(&mut self, ui: &mut Ui, p: &mut P, w: f32, h: f32) {
        let outside = ui.block(r(0.0, 0.0, w, h), id("multi-project-out"));
        let b = r(310.0_f32.min((w - 340.0).max(8.0)), 89.0, 330.0_f32.min(w - 16.0), 300.0_f32.min((h - 100.0).max(60.0)));
        ui.zone(b, id("multi-project-bg"), false);
        p.shadow(b, 12.0, 16.0, 0.5);
        p.fill(b, 12.0, card());
        p.stroke(b, 12.0, 1.0, hair());
        p.text("Projets enregistrés", r(b.x + 12.0, b.y + 4.0, b.w - 24.0, 32.0), 15.0, 700, Al::L, fg());
        let list = r(b.x + 6.0, b.y + 38.0, b.w - 12.0, b.h - 44.0);
        if list.has(ui.mouse) {
            self.project_scroll = (self.project_scroll - ui.wheel * 40.0).clamp(0.0, (self.files.len() as f32 * 36.0 - list.h).max(0.0));
        }
        let mut chosen = None;
        ui.set_clip(Some(list));
        p.clip(list, |p| {
            if self.files.is_empty() { p.text("Aucun projet enregistré.", list, 13.0, 400, Al::L, soft()); }
            for (n, path) in self.files.iter().enumerate() {
                let y = list.y + n as f32 * 36.0 - self.project_scroll;
                if y + 34.0 <= list.y || y >= list.bottom() { continue; }
                let row = r(list.x, y, list.w, 34.0);
                let q = ui.zone(row, sub(id("multi-project-row"), n as u64), true);
                p.fill(row, 7.0, if q.hover || *path == self.path { card_hi() } else { well() });
                let name = load(path).map(|p| p.name).unwrap_or_else(|_| "Projet illisible".into());
                p.text(&short_name(&name, row.w - 20.0), r(row.x + 10.0, row.y, row.w - 20.0, row.h), 14.0, 600, Al::L, fg());
                if q.clicked { chosen = Some(path.clone()); }
            }
        });
        ui.set_clip(None);
        if let Some(path) = chosen { self.open_project(path); }
        else if outside.clicked || ui.key(0x1B, 0) { self.project_menu = false; }
    }

    fn step(&mut self, forward: bool) {
        self.playing = false;
        let next = (self.playhead
            + (if forward { 1.0 } else { -1.0 }) / self.project.fps as f64)
            .max(0.0)
            .min(self.project.duration());
        if let Some(p) = &self.player { p.pause(true); }
        self.seek_to(next);
    }
    fn track_at(&self, b: R, y: f32) -> usize {
        let row = ((y - b.y - 89.0) / 38.0).floor().max(0.0) as usize + self.track_scroll;
        if row < self.video_tracks {
            row
        } else {
            32 + (row - self.video_tracks).min(self.audio_tracks - 1)
        }
    }
    fn properties(&mut self, ui: &mut Ui, p: &mut P, b: R, hwnd: HWND) {
        let x = b.x + 12.0;
        let w = b.w - 24.0;
        let mut y = b.y + 42.0;
        if ui.field(
            p,
            id("multi-name"),
            r(x, y, w, 30.0),
            &mut self.project_name,
            "Nom du projet",
            None,
            hwnd,
        ) {
            let old = self.project.clone();
            self.project.name = self.project_name.text.trim().chars().take(80).collect();
            self.checkpoint(old);
        }
        y += 36.0;
        p.text(
            "Format du projet",
            r(x, y, w, 22.0),
            12.0,
            600,
            Al::L,
            soft(),
        );
        y += 24.0;
        if let Some(k) = ui.segment(
            p,
            id("multi-aspect"),
            r(x, y, w, 30.0),
            &["16:9", "9:16", "1:1"],
            self.project.aspect,
        ) {
            let old = self.project.clone();
            self.project.aspect = k;
            self.checkpoint(old);
        }
        y += 38.0;
        p.text("Fréquence", r(x, y, w, 18.0), 12.0, 600, Al::L, soft());
        y += 20.0;
        if let Some(k) = ui.segment(
            p,
            id("multi-fps"),
            r(x, y, w, 30.0),
            &["30 FPS", "60 FPS"],
            (self.project.fps == 60) as usize,
        ) {
            let old = self.project.clone();
            self.project.fps = if k == 0 { 30 } else { 60 };
            self.checkpoint(old);
        }
        y += 38.0;
        p.text("Résolution", r(x, y, w, 18.0), 12.0, 600, Al::L, soft());
        y += 20.0;
        if let Some(k) = ui.segment(
            p,
            id("multi-res"),
            r(x, y, w, 30.0),
            &["720p", "1080p", "4K"],
            match self.project.height {
                720 => 0,
                2160 => 2,
                _ => 1,
            },
        ) {
            let old = self.project.clone();
            self.project.height = [720, 1080, 2160][k];
            self.checkpoint(old);
        }
        y += 38.0;
        p.text("Codec", r(x, y, w, 18.0), 12.0, 600, Al::L, soft());
        y += 20.0;
        if let Some(k) = ui.segment(
            p,
            id("multi-codec"),
            r(x, y, w, 30.0),
            &["H.264", "H.265", "GPU"],
            self.codec,
        ) {
            let old = self.project.clone();
            self.project.codec = k;
            self.checkpoint(old);
        }
        y += 42.0;
        let Some(idn) = self.selected else {
            p.text(
                "Sélectionnez un clip.",
                r(x, y, w, 24.0),
                13.0,
                400,
                Al::L,
                soft(),
            );
            return;
        };
        let Some(idx) = self.project.items.iter().position(|i| i.id == idn) else {
            return;
        };
        p.text("Clip sélectionné", r(x, y, w, 24.0), 15.0, 600, Al::L, fg());
        y += 28.0;
        if self.project.items[idx].kind == Kind::Text {
            if ui.field(
                p,
                id("multi-text"),
                r(x, y, w, 32.0),
                &mut self.text,
                "Texte",
                None,
                hwnd,
            ) {
                let old = self.project.clone();
                self.project.items[idx].text = self.text.text.clone();
                self.checkpoint(old);
            }
            y += 40.0;
        }
        let fields = [
            ("Volume", 0u8, 0, 200),
            ("Vitesse", 1, 25, 400),
            ("Fondu entrant", 2, 0, 50),
            ("Fondu sortant", 3, 0, 50),
        ];
        for (label, k, lo, hi) in fields {
            if y + 42.0 > b.bottom() {
                break;
            }
            let i = &self.project.items[idx];
            let v = match k {
                0 => (i.volume * 100.0) as u32,
                1 => (i.speed * 100.0) as u32,
                2 => (i.fade_in * 10.0) as u32,
                _ => (i.fade_out * 10.0) as u32,
            }
            .clamp(lo, hi);
            let value = match k {
                0 => format!("{v} %"),
                1 => format!("{:.2}×", v as f64 / 100.0),
                _ => format!("{:.1} s", v as f64 / 10.0),
            };
            p.text(
                &format!("{label} · {value}"),
                r(x, y, w, 20.0),
                12.0,
                500,
                Al::L,
                soft(),
            );
            if let Some(n) = ui.slider(
                p,
                sub(id("multi-prop"), k as u64),
                r(x, y + 21.0, w, 18.0),
                v,
                lo,
                hi,
            ) {
                if self.property_before.is_none() {
                    self.property_before = Some(self.project.clone());
                }
                let i = &mut self.project.items[idx];
                match k {
                    0 => i.volume = n as f64 / 100.0,
                    1 => {
                        let src = i.length * i.speed;
                        i.speed = n as f64 / 100.0;
                        i.length = (src / i.speed)
                            .min((i.source_length - i.offset) / i.speed)
                            .max(0.04);
                    }
                    2 => i.fade_in = (n as f64 / 10.0).min(i.length / 2.0),
                    _ => i.fade_out = (n as f64 / 10.0).min(i.length / 2.0),
                }
            }
            y += 45.0;
        }
        if ui.active == 0 {
            if let Some(old) = self.property_before.take() {
                self.checkpoint(old);
            }
        }
    }
    fn timeline(&mut self, ui: &mut Ui, p: &mut P, b: R, _hwnd: HWND) {
        p.fill(b, 12.0, card());
        p.stroke(b, 12.0, 1.0, hair());
        let y = b.y + 5.0;
        p.text(
            "Timeline",
            r(b.x + 9.0, y, 76.0, 30.0),
            15.0,
            700,
            Al::L,
            fg(),
        );
        let mut x = b.x + 88.0;
        for (name, ic, action) in [
            ("Couper", Ic::Scissors, 0),
            ("Dupliquer", Ic::Copy, 1),
            ("Supprimer", Ic::Trash, 2),
            ("Texte", Ic::Text, 3),
        ] {
            let enabled = action == 3 || self.selected.is_some_and(|id| self.project.items.iter().any(|i| {
                i.id == id && (action != 0 || (self.playhead > i.start + 0.04 && self.playhead < i.end() - 0.04))
            }));
            if tool_button(ui, p, sub(id("multi-tool"), action), r(x, y, if b.w >= 700.0 { 104.0 } else { 34.0 }, 30.0),
                ic, if b.w >= 700.0 { name } else { "" }, enabled) {
                let old = self.project.clone();
                match action {
                    0 => {
                        if let Some(s) = self.selected {
                            let n = self.next;
                            if self.project.split(s, self.playhead, n) {
                                self.next += 1;
                                self.selected = Some(n);
                                self.checkpoint(old);
                            }
                        }
                    }
                    1 => {
                        if let Some(mut item) = self
                            .project
                            .items
                            .iter()
                            .find(|i| Some(i.id) == self.selected)
                            .cloned()
                        {
                            item.id = self.next;
                            self.next += 1;
                            item.start = item.end();
                            self.selected = Some(item.id);
                            self.project.items.push(item);
                            self.checkpoint(old);
                        }
                    }
                    2 => {
                        if self.selected.is_some() {
                            self.project.items.retain(|i| Some(i.id) != self.selected);
                            self.selected = None;
                            self.checkpoint(old);
                        }
                    }
                    _ => self.add(PathBuf::new(), Kind::Text, 5.0, 0, self.playhead),
                }
            }
            x += if b.w >= 700.0 { 108.0 } else { 38.0 };
        }
        if ui.button(
            p,
            id("multi-snap"),
            r(x + 3.0, y, 76.0, 30.0),
            None,
            if self.snap { "Aimant ✓" } else { "Aimant" },
            Btn::Plain,
        ) {
            self.snap = !self.snap;
        }
        x += 84.0;
        let zoom_x = (b.right() - 150.0).max(x + 24.0);
        p.text("Zoom", r(zoom_x, y, 42.0, 30.0), 12.0, 600, Al::L, soft());
        if let Some(z) = ui.slider(
            p,
            id("multi-zoom"),
            r(
                zoom_x + 45.0,
                y + 3.0,
                (b.right() - zoom_x - 54.0).clamp(35.0, 100.0),
                24.0,
            ),
            self.zoom,
            8,
            120,
        ) {
            self.zoom = z;
        }
        let y2 = y + 34.0;
        if ui.button(
            p,
            id("multi-vtrack"),
            r(b.x + 8.0, y2, 90.0, 27.0),
            Some(Ic::Plus),
            "Vidéo",
            Btn::Plain,
        ) {
            let old = self.project.clone();
            self.project.video_tracks = (self.video_tracks + 1).min(32);
            self.video_tracks = self.project.video_tracks;
            self.checkpoint(old);
        }
        if ui.button(
            p,
            id("multi-atrack"),
            r(b.x + 102.0, y2, 88.0, 27.0),
            Some(Ic::Plus),
            "Son",
            Btn::Plain,
        ) {
            let old = self.project.clone();
            self.project.audio_tracks = (self.audio_tracks + 1).min(32);
            self.audio_tracks = self.project.audio_tracks;
            self.checkpoint(old);
        }
        p.text(
            &format!("{:.2} / {:.2} s", self.playhead, self.project.duration()),
            r(b.x + 196.0, y2, 150.0, 27.0),
            12.0,
            500,
            Al::L,
            soft(),
        );
        let rows = self.video_tracks + self.audio_tracks;
        let grid = r(b.x + 5.0, b.y + 68.0, b.w - 10.0, (b.h - 72.0).max(1.0));
        if grid.has(ui.mouse) && ui.wheel != 0.0 {
            if ui.mouse.0 < grid.x + 64.0 {
                let visible = ((grid.h - 22.0) / 38.0).floor().max(1.0) as usize;
                self.track_scroll = ((self.track_scroll as f32 - ui.wheel).round().max(0.0)
                    as usize)
                    .min(rows.saturating_sub(visible));
            } else {
                self.time_scroll = (self.time_scroll - ui.wheel as f64 * 2.0).max(0.0);
            }
        }
        let origin = grid.x + 64.0;
        let (time_scroll, zoom) = (self.time_scroll, self.zoom);
        let xat = |t: f64| origin + ((t - time_scroll) * zoom as f64) as f32;
        ui.set_clip(Some(grid));
        p.clip(grid, |p| {
            let ruler = ui.zone(
                r(origin, grid.y, grid.right() - origin, 20.0),
                id("multi-ruler"),
                false,
            );
            if ruler.down || ruler.clicked {
                let time = (self.time_scroll + (ui.mouse.0 - origin) as f64 / self.zoom as f64).max(0.0);
                self.seek_to(time);
            }
            let tick = if self.zoom >= 60 {
                1.0
            } else if self.zoom >= 20 {
                2.0
            } else {
                5.0
            };
            let first = (self.time_scroll / tick).floor() as i64;
            for k in first..first + ((grid.w / self.zoom as f32 / tick as f32).ceil() as i64 + 2) {
                let t = k as f64 * tick;
                let xx = xat(t);
                p.line((xx, grid.y + 16.0), (xx, grid.y + 20.0), 1.0, hair());
                p.text(
                    &format!("{t:.0}s"),
                    r(xx + 2.0, grid.y, 48.0, 18.0),
                    12.0,
                    400,
                    Al::L,
                    soft(),
                );
            }
            for row in self.track_scroll..rows {
                let yy = grid.y + 21.0 + (row - self.track_scroll) as f32 * 38.0;
                if yy + 35.0 > grid.bottom() {
                    break;
                }
                let label = if row < self.video_tracks {
                    format!("Vidéo {}", row + 1)
                } else {
                    format!("Son {}", row - self.video_tracks + 1)
                };
                p.fill(r(grid.x, yy, grid.w, 36.0), 6.0, if row % 2 == 0 { well() } else { card() });
                p.fill(r(grid.x + 1.0, yy, 61.0, 36.0), 6.0, card_hi());
                p.text(
                    &label,
                    r(grid.x + 3.0, yy, 59.0, 36.0),
                    12.0,
                    500,
                    Al::L,
                    soft(),
                );
            }
            let items = self.project.items.clone();
            for item in items {
                let row = if item.track < 32 {
                    item.track
                } else {
                    self.video_tracks + item.track - 32
                };
                if row >= rows {
                    continue;
                }
                if row < self.track_scroll {
                    continue;
                }
                let xx = xat(item.start);
                let yy = grid.y + 21.0 + (row - self.track_scroll) as f32 * 38.0;
                if yy + 35.0 > grid.bottom() {
                    continue;
                }
                let boxr = r(xx, yy, (item.length * self.zoom as f64) as f32, 35.0);
                if boxr.right() < origin || boxr.x > grid.right() {
                    continue;
                }
                let selected = self.selected == Some(item.id);
                p.fill(
                    boxr,
                    5.0,
                    if selected {
                        fade(accent(), 0.55)
                    } else if item.kind == Kind::Audio {
                        rgb(0x235c60)
                    } else {
                        rgb(0x294a84)
                    },
                );
                p.stroke(boxr, 5.0, 1.0, if selected { accent() } else { hair() });
                let label = if item.kind == Kind::Text {
                    item.text.clone()
                } else {
                    item.path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                };
                let mut inset = 5.0;
                p.clip(boxr, |p| {
                    if boxr.w > 75.0 {
                        if let Some(bmp) = self.thumbs.get(&item.path) {
                            let thumb = r(boxr.x + 3.0, boxr.y + 3.0, 29.0, 21.0);
                            p.image(bmp, thumb, thumb, 3.0, 1.0);
                            inset = 36.0;
                        } else {
                            let icon = match item.kind {
                                Kind::Audio => Ic::Sound,
                                Kind::Text => Ic::Text,
                                _ => Ic::Film,
                            };
                            p.icon(icon, (boxr.x + 13.0, boxr.mid().1), 15.0, fg());
                            inset = 25.0;
                        }
                    }
                    p.text(
                        &label,
                        r(boxr.x + inset, boxr.y, (boxr.w - inset - 3.0).max(1.0), boxr.h),
                        11.0,
                        600,
                        Al::L,
                        fg(),
                    )
                });
                let q = ui.zone(boxr, sub(id("multi-clip"), item.id), false);
                if (q.down || q.clicked) && self.drag.is_none() {
                    let edge = if ui.mouse.0 - boxr.x < 7.0 {
                        -1
                    } else if boxr.right() - ui.mouse.0 < 7.0 {
                        1
                    } else {
                        0
                    };
                    self.selected = Some(item.id);
                    self.text = Input::of(&item.text);
                    if self.library_preview {
                        self.player = None;
                        self.library_preview = false;
                    }

                    self.drag = Some(Drag {
                        id: item.id,
                        original: item.clone(),
                        before: self.project.clone(),
                        x: ui.mouse.0,
                        y: ui.mouse.1,
                        edge,
                    });
                }
            }
            let head = xat(self.playhead);
            p.line((head, grid.y), (head, grid.bottom()), 2.0, accent());
        });
        ui.set_clip(None);
        if let Some(d) = &self.drag {
            let dx = (ui.mouse.0 - d.x) as f64 / self.zoom as f64;
            let dragging = (ui.mouse.0 - d.x).abs() > 3.0 || (ui.mouse.1 - d.y).abs() > 3.0;
            let orig = d.original.clone();
            let edge = d.edge;
            let idn = d.id;
            let snapped = if edge == 1 && (!dragging || dx.abs() < 0.001) { orig.end() } else if !dragging { orig.start } else if edge == 1 {
                self.snapped(orig.end() + dx, idn)
            } else if dx.abs() < 0.001 {
                orig.start
            } else {
                self.snapped(orig.start + dx, idn)
            };
            if let Some(i) = self.project.items.iter_mut().find(|i| i.id == idn) {
                if !dragging { *i = orig.clone(); }
                else {
                match edge {
                    -1 => {
                        let end = orig.end();
                        let start = snapped
                            .clamp((orig.start - orig.offset / orig.speed).max(0.0), end - 0.04);
                        i.trim(
                            start,
                            orig.offset + (start - orig.start) * orig.speed,
                            end - start,
                        );
                    }
                    1 => i.trim(orig.start, orig.offset, snapped - orig.start),
                    _ => {
                        i.start = snapped;
                        if grid.has(ui.mouse) {
                            let row = ((ui.mouse.1 - grid.y - 21.0) / 38.0).floor().max(0.0)
                                as usize
                                + self.track_scroll;
                            let track = if row < self.video_tracks {
                                row
                            } else {
                                32 + (row - self.video_tracks).min(self.audio_tracks - 1)
                            };
                            if (orig.kind == Kind::Audio) == (track >= 32) {
                                i.track = track;
                            }
                        }
                    }
                }
                }
            }
            if ui.active == 0 {
                let d = self.drag.take().unwrap();
                let moved = self.project.items.iter().find(|i| i.id == d.id)
                    .is_some_and(|i| i.track != d.original.track || (i.start - d.original.start).abs() > 0.001
                        || (i.length - d.original.length).abs() > 0.001 || (i.offset - d.original.offset).abs() > 0.001);
                if moved {
                    self.checkpoint(d.before);
                } else {
                    let at = (self.time_scroll + ((ui.mouse.0 - origin) / self.zoom as f32) as f64)
                        .clamp(d.original.start, d.original.end());
                    self.seek_to(at);
                }
            }
        }
        if !ui.typing() {
            if ui.key(0x2E, 0) && self.selected.is_some() {
                let old = self.project.clone();
                self.project.items.retain(|i| Some(i.id) != self.selected);
                self.selected = None;
                self.checkpoint(old);
            }
            if ui.key(0x5A, 2) {
                if let Some(old) = self.undo.pop() {
                    self.redo.push(std::mem::replace(&mut self.project, old));
                    self.selected = None;
                    self.commit();
                }
            }
            if ui.key(0x59, 2) {
                if let Some(next) = self.redo.pop() {
                    self.undo.push(std::mem::replace(&mut self.project, next));
                    self.selected = None;
                    self.commit();
                }
            }
        }
    }
}
fn fit(b: R, aspect: usize) -> R {
    let a = match aspect {
        1 => 9.0 / 16.0,
        2 => 1.0,
        _ => 16.0 / 9.0,
    };
    let w = b.w.min(b.h * a).max(1.0);
    let h = (w / a).max(1.0);
    r(b.x + (b.w - w) / 2.0, b.y + (b.h - h) / 2.0, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fenetre_lecture_respecte_positions_vitesse_et_silence() {
        let mut p = Project::default();
        let mut clip = Item::new(1, PathBuf::new(), Kind::Video, 0, 2.0, 12.0);
        clip.speed = 2.0;
        clip.source_length = 24.0;
        p.items.push(clip);
        let part = p.window(5.0, 10.0);
        assert_eq!(part.duration(), 5.0);
        assert_eq!(part.items[0].start, 0.0);
        assert_eq!(part.items[0].offset, 6.0);
        assert_eq!(part.items[0].length, 5.0);
        assert!(p.window(0.0, 1.0).items.is_empty());
        assert_eq!(p.window(0.0, 1.0).duration(), 1.0);
        assert_eq!(p.items[0].offset, 0.0);
    }

    #[test]
    fn import_reconnait_videos_images_et_sons() {
        assert_eq!(media_kind(Path::new("film.MP4")), Some(Kind::Video));
        assert_eq!(media_kind(Path::new("photo.png")), Some(Kind::Image));
        assert_eq!(media_kind(Path::new("musique.flac")), Some(Kind::Audio));
        assert_eq!(media_kind(Path::new("document.txt")), None);
    }

    #[test]
    fn noms_de_bibliotheque_sur_une_ligne() {
        assert_eq!(short_name("clip.mp4", 100.0), "clip.mp4");
        assert_eq!(short_name("longue_video.mp4", 46.0), "long…");
        assert!(short_name("été.mp4", 30.0).ends_with('…'));
    }
    #[test]
    fn split_trim_and_snap() {
        let mut p = Project::default();
        p.items
            .push(Item::new(1, PathBuf::new(), Kind::Video, 0, 2.0, 10.0));
        assert!(!p.split(1, 2.0, 2));
        assert!(p.split(1, 6.0, 2));
        assert_eq!(p.items[0].length, 4.0);
        assert_eq!(p.items[1].offset, 4.0);
        assert_eq!(p.duration(), 12.0);
        p.items[1].trim(6.0, 9.0, 100.0);
        assert_eq!(p.items[1].length, 1.0);
        let q: Project = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        assert_eq!(q.items.len(), 2);
        assert_eq!(q.size(1080), (1920, 1080));
        p.aspect = 1;
        assert_eq!(p.size(720), (720, 1280));
        p.aspect = 2;
        assert_eq!(p.size(720), (720, 720));
    }
    #[test]
    fn audio_speed_filters() {
        assert_eq!(tempo(0.25), "atempo=0.5,atempo=0.500000");
        assert_eq!(tempo(4.0), "atempo=2,atempo=2.000000");
    }

    #[test]
    fn timeline_video_visible_aux_bonnes_positions() {
        let ff = std::env::var_os("ZONSHOT_TEST_FFMPEG").map(PathBuf::from).unwrap_or_else(crate::ffmpeg::path);
        if !ff.is_file() { return; }
        let dir = std::env::temp_dir().join(format!("zonshot-positions-{}", now_id()));
        std::fs::create_dir(&dir).unwrap();
        let mut p = Project::default();
        for (n, color) in ["red", "blue"].iter().enumerate() {
            let src = dir.join(format!("source-{n}.mp4"));
            let status = Command::new(&ff).args(["-v", "error", "-f", "lavfi", "-i", &format!("color=c={color}:s=160x90:r=30:d=2"), "-c:v", "libx264", "-threads", "2", "-pix_fmt", "yuv420p"])
                .arg(&src).creation_flags(HIDDEN).status().unwrap();
            assert!(status.success());
            p.items.push(Item::new(n as u64 + 1, src, Kind::Video, n, if n == 0 { 0.0 } else { 0.5 }, if n == 0 { 2.0 } else { 0.75 }));
        }
        let out = dir.join("out.mp4");
        let a = args(&ff, &p, &out, &dir, true, "libx264").unwrap();
        let result = Command::new(&ff).args(a).current_dir(&dir).creation_flags(HIDDEN).output().unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        for (time, blue) in [(0.2, false), (0.8, true), (1.6, false)] {
            let frame = Command::new(&ff).args(["-v", "error", "-ss", &time.to_string(), "-i"]).arg(&out)
                .args(["-frames:v", "1", "-vf", "scale=1:1", "-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"])
                .creation_flags(HIDDEN).output().unwrap();
            assert!(frame.status.success() && frame.stdout.len() == 3);
            let rgb = frame.stdout;
            assert!(if blue { rgb[2] > rgb[0] + 60 } else { rgb[0] > rgb[2] + 60 }, "{time}: {rgb:?}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn real_ffmpeg_composite() {
        let ff = std::env::var_os("ZONSHOT_TEST_FFMPEG")
            .map(PathBuf::from)
            .unwrap_or_else(crate::ffmpeg::path);
        if !ff.is_file() {
            eprintln!("ffmpeg absent : test d’intégration non exécuté");
            return;
        }
        let dir = std::env::temp_dir().join(format!("zonshot-multi-test-{}", now_id()));
        std::fs::create_dir(&dir).unwrap();
        let src = dir.join("source.mp4");
        let s = Command::new(&ff)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=320x180:r=30:d=2",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=2",
                "-c:v",
                "libx264",
                "-threads",
                "2",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(&src)
            .creation_flags(HIDDEN)
            .status()
            .unwrap();
        assert!(s.success());
        let mut p = Project::default();
        p.items
            .push(Item::new(1, src.clone(), Kind::Video, 0, 0.0, 1.5));
        let mut overlay = Item::new(2, src.clone(), Kind::Video, 1, 0.5, 1.0);
        overlay.speed = 0.5;
        overlay.fade_in = 0.2;
        overlay.fade_out = 0.2;
        p.items.push(overlay);
        let mut audio = Item::new(3, src, Kind::Audio, 32, 0.2, 1.0);
        audio.volume = 0.3;
        p.items.push(audio);
        let mut title = Item::new(4, PathBuf::new(), Kind::Text, 2, 0.2, 1.0);
        title.text = "Essai ZonShot".into();
        p.items.push(title);
        let out = dir.join("out.mp4");
        let a = args(&ff, &p, &out, &dir, true, "libx264").unwrap();
        let o = Command::new(&ff)
            .args(a)
            .current_dir(&dir)
            .creation_flags(HIDDEN)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        assert!(out.metadata().unwrap().len() > 1000);
        assert!(crate::clips::duration(&out).is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.player = None;
        if let Some(path) = self.preview_path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}
