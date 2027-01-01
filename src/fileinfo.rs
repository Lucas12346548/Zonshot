//! Lecture locale à la demande. Les images ne sont pas décodées en pleine résolution.
use crate::{
    gfx::*,
    sys,
    ui::*,
    worker::{self, Msg},
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use windows::{
    core::{Interface, HSTRING},
    Win32::{
        Foundation::{GENERIC_READ, HWND},
        Graphics::Imaging::*,
    },
};

const NA: &str = "Non disponible";
type Rows = BTreeMap<String, String>;
#[derive(Default)]
pub struct Report(BTreeMap<String, Rows>);
impl Report {
    fn add(&mut self, tab: &str, key: &str, val: impl ToString) {
        self.0
            .entry(tab.into())
            .or_default()
            .insert(key.into(), val.to_string());
    }
    fn text(&self) -> String {
        self.0
            .iter()
            .map(|(tab, rows)| {
                format!(
                    "[{tab}]\r\n{}",
                    rows.iter()
                        .map(|(k, v)| format!("{k}  {v}"))
                        .collect::<Vec<_>>()
                        .join("\r\n")
                )
            })
            .collect::<Vec<_>>()
            .join("\r\n\r\n")
    }
}
fn date(t: std::io::Result<std::time::SystemTime>) -> String {
    t.ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| {
            let s = sys::local(d.as_secs() as i64);
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                s.wYear, s.wMonth, s.wDay, s.wHour, s.wMinute, s.wSecond
            )
        })
        .unwrap_or(NA.into())
}

fn analyse(path: &Path, video: bool, cancel: &AtomicBool) -> Report {
    let mut r = Report::default();
    let tab = if video { "Vidéo" } else { "Image" };
    let fields: &[&str] = if video {
        &[
            "Conteneur",
            "Durée (s)",
            "Codec",
            "Largeur",
            "Hauteur",
            "FPS",
            "Débit (bit/s)",
            "Profil",
            "Profondeur",
            "Pixels",
            "HDR / SDR",
            "Ratio",
            "Rotation",
            "Sous-titres",
        ]
    } else {
        &[
            "Format",
            "Dimensions",
            "Résolution X",
            "Résolution Y",
            "Profondeur (bits/pixel)",
            "Canaux",
            "Canal alpha",
            "Profil colorimétrique",
            "Appareil",
            "Modèle",
            "Objectif",
            "Prise de vue",
            "Exposition",
            "Ouverture",
            "ISO",
            "Focale",
            "Orientation",
            "GPS latitude",
            "GPS longitude",
            "Logiciel",
            "IPTC",
            "XMP",
        ]
    };
    for k in fields {
        r.add(tab, k, NA);
    }
    r.add(
        "Général",
        "Nom",
        path.file_name().unwrap_or_default().to_string_lossy(),
    );
    r.add("Général", "Emplacement", path.display());
    let Ok(meta) = fs::metadata(path) else {
        r.add("Technique", "Lecture", "Fichier inaccessible");
        return r;
    };
    let size = meta.len();
    r.add(
        "Général",
        "Taille",
        format!(
            "{size} octets   ·   {:.2} Ko   ·   {:.3} Mo",
            size as f64 / 1000.,
            size as f64 / 1e6
        ),
    );
    r.add("Général", "Création", date(meta.created()));
    r.add("Général", "Modification", date(meta.modified()));
    if video {
        if let Err(e) = video_info(path, &mut r, cancel) {
            r.add("Technique", "Analyse FFprobe", e);
        }
    } else {
        image_info(path, &mut r);
    }
    if !cancel.load(Ordering::Acquire) {
        if let Err(e) = exif_info(path, &mut r, video, cancel) {
            r.add("Technique", "Lecture ExifTool", e);
        }
    }
    if r.0.get("Métadonnées").is_none() {
        r.add("Métadonnées", "Métadonnées", NA);
    }
    r
}
fn image_info(path: &Path, r: &mut Report) {
    if let Some(fmt) = crate::format::head(path) {
        r.add("Image", "Format", fmt.name());
    }
    if let Some((w, h)) = crate::format::dims(path) {
        r.add("Image", "Dimensions", format!("{w} × {h} px"));
    }
    if let Err(e) = unsafe { wic_info(path, r) } {
        r.add("Technique", "WIC", e.message());
    }
}
unsafe fn wic_info(path: &Path, r: &mut Report) -> windows::core::Result<()> {
    let f = crate::imaging::factory()?;
    let d = f.CreateDecoderFromFilename(
        &HSTRING::from(path.as_os_str()),
        None,
        GENERIC_READ,
        WICDecodeMetadataCacheOnDemand,
    )?;
    let frame = d.GetFrame(0)?;
    let fmt = frame.GetPixelFormat()?;
    let info: IWICPixelFormatInfo2 = f.CreateComponentInfo(&fmt)?.cast()?;
    r.add("Technique", "Format WIC", format!("{fmt:?}"));
    r.add("Image", "Profondeur (bits/pixel)", info.GetBitsPerPixel()?);
    r.add("Image", "Canaux", info.GetChannelCount()?);
    r.add(
        "Image",
        "Canal alpha",
        if info.SupportsTransparency()?.as_bool() {
            "Pris en charge par le format de pixels"
        } else {
            "Absent"
        },
    );
    let mut contexts = [Some(f.CreateColorContext()?)];
    let mut n = 0;
    if frame.GetColorContexts(&mut contexts, &mut n).is_ok() && n > 0 {
        if let Some(c) = &contexts[0] {
            if let Ok(v) = c.GetExifColorSpace() {
                r.add("Image", "Profil colorimétrique", format!("Espace EXIF {v}"));
            } else {
                let mut bytes = 0;
                if c.GetProfileBytes(&mut [], &mut bytes).is_ok() && bytes > 0 {
                    r.add(
                        "Image",
                        "Profil colorimétrique",
                        format!("ICC intégré · {bytes} octets"),
                    );
                }
            }
        }
    }
    Ok(())
}

const EXIF_DIR: &str = "exiftool-13.72_64";
fn exif_tool() -> Result<PathBuf, String> {
    static INSTALL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = INSTALL
        .lock()
        .map_err(|_| "Installation ExifTool interrompue.")?;
    let root = sys::local_dir();
    let dest = root.join(EXIF_DIR);
    let exe = dest.join("exiftool.exe");
    if exe.is_file() {
        return Ok(exe);
    }
    fs::create_dir_all(&root).map_err(|e| sys::why(&e))?;
    let stage = root.join(format!(
        ".exif-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&stage).map_err(|e| sys::why(&e))?;
    let result = (|| {
        let zip = stage.join("archive.zip");
        crate::update::fetch_file(
            "github.com",
            "/Lucas12346548/Zonshot/releases/download/v1.30.0/exiftool-13.72_64.zip",
            &zip,
            32 << 20,
            Some("fdc7da1f6e26cac7bffbc3caf25dd75edb6d08c00054ea497036de585f2a9b77"),
        )
        .ok_or("ExifTool indisponible. Vérifiez la connexion pour la première utilisation.")?;
        use std::{
            os::windows::process::CommandExt,
            process::{Command, Stdio},
        };
        let tar = sys::known_folder(&windows::Win32::UI::Shell::FOLDERID_System)
            .ok_or("Dossier système introuvable.")?
            .join("tar.exe");
        let status = Command::new(tar)
            .arg("-xf")
            .arg(&zip)
            .arg("-C")
            .arg(&stage)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x08000000)
            .status()
            .map_err(|e| sys::why(&e))?;
        if !status.success() {
            return Err("Extraction ExifTool impossible.".into());
        }
        let source = stage.join(EXIF_DIR);
        fs::rename(source.join("exiftool(-k).exe"), source.join("exiftool.exe"))
            .map_err(|e| sys::why(&e))?;
        if let Err(e) = fs::rename(source, &dest) {
            if !exe.is_file() {
                return Err(sys::why(&e));
            }
        }
        Ok(exe)
    })();
    let _ = fs::remove_dir_all(stage);
    result
}
fn exif_info(path: &Path, r: &mut Report, video: bool, cancel: &AtomicBool) -> Result<(), String> {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };
    let exe = exif_tool()?;
    if cancel.load(Ordering::Acquire) {
        return Ok(());
    }
    let mut child = Command::new(&exe)
        .current_dir(exe.parent().unwrap())
        .args([
            "-config",
            "",
            "-charset",
            "filename=UTF8",
            "-G1:4",
            "-j",
            "-a",
            "-struct",
            "-api",
            "LargeFileSupport=1",
            "-@",
            "-",
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .creation_flags(0x08000000)
        .spawn()
        .map_err(|e| sys::why(&e))?;
    if writeln!(child.stdin.take().unwrap(), "{}", path.display()).is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return Err("ExifTool indisponible.".into());
    }
    let j = command_output(child, cancel)?;
    let tags = j
        .get(0)
        .and_then(Value::as_object)
        .ok_or("Métadonnées inaccessibles.")?;
    for (key, v) in tags {
        flat(r, "Métadonnées", key, v);
        if video {
            continue;
        }
        let (group, tag) = key.rsplit_once(':').unwrap_or(("", key));
        let label = match tag {
            "Make" => "Appareil",
            "Model" => "Modèle",
            "LensModel" | "LensID" => "Objectif",
            "DateTimeOriginal" => "Prise de vue",
            "ExposureTime" => "Exposition",
            "FNumber" => "Ouverture",
            "ISO" => "ISO",
            "FocalLength" => "Focale",
            "Orientation" => "Orientation",
            "GPSLatitude" => "GPS latitude",
            "GPSLongitude" => "GPS longitude",
            "Software" | "CreatorTool" => "Logiciel",
            "XResolution" => "Résolution X",
            "YResolution" => "Résolution Y",
            "ResolutionUnit" => "Unité de résolution",
            "PixelsPerUnitX" => "Pixels/unité X",
            "PixelsPerUnitY" => "Pixels/unité Y",
            "PixelUnits" => "Unité de l’image",
            "ProfileDescription" => "Profil colorimétrique",
            "FileType" => "Format",
            _ => {
                if group.starts_with("XMP") {
                    r.add("Image", "XMP", "Présent · voir Métadonnées");
                }
                if group.starts_with("IPTC") {
                    r.add("Image", "IPTC", "Présent · voir Métadonnées");
                }
                continue;
            }
        };
        r.add(
            "Image",
            label,
            v.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| v.to_string()),
        );
    }
    Ok(())
}
fn probe_json(path: &Path, cancel: &AtomicBool) -> Result<Value, String> {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };
    let exe = crate::ffmpeg::probe()?;
    if cancel.load(Ordering::Relaxed) {
        return Err("Analyse fermée".into());
    }
    let child = Command::new(exe)
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "mov,matroska,webm,avi,mpeg,mpegts,asf,flv,ogg,gif,image2",
            "-show_format",
            "-show_streams",
            "-show_chapters",
            "-of",
            "json",
            "-i",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .creation_flags(0x08000000)
        .spawn()
        .map_err(|e| sys::why(&e))?;
    command_output(child, cancel)
}

fn command_output(mut child: std::process::Child, cancel: &AtomicBool) -> Result<Value, String> {
    let pipe = child.stdout.take().unwrap();
    let read = std::thread::spawn(move || {
        let mut buf = Vec::new();
        pipe.take(4 * 1024 * 1024 + 1)
            .read_to_end(&mut buf)
            .map(|_| buf)
    });
    let start = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) || start.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = read.join();
            return Err("Analyse interrompue.".into());
        }
        if child.try_wait().map_err(|e| sys::why(&e))?.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    let bytes = read
        .join()
        .map_err(|_| "Analyse interrompue")?
        .map_err(|e| sys::why(&e))?;
    serde_json::from_slice(&bytes)
        .map_err(|_| "Rapport technique illisible ou trop volumineux.".into())
}
fn flat(r: &mut Report, tab: &str, key: &str, v: &Value) {
    match v {
        Value::Object(o) => {
            for (k, v) in o {
                flat(r, tab, &format!("{key}/{k}"), v)
            }
        }
        Value::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                flat(r, tab, &format!("{key}/{i}"), v)
            }
        }
        Value::Null => (),
        x => r.add(
            tab,
            key,
            x.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| x.to_string()),
        ),
    }
}
fn video_info(path: &Path, r: &mut Report, cancel: &AtomicBool) -> Result<(), String> {
    let j = probe_json(path, cancel)?;
    parse_video(&j, r);
    Ok(())
}
fn parse_video(j: &Value, r: &mut Report) {
    let val = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => NA.into(),
    };
    let f = &j["format"];
    r.add("Vidéo", "Conteneur", val(&f["format_long_name"]));
    r.add("Vidéo", "Durée (s)", val(&f["duration"]));
    r.add(
        "Métadonnées",
        "Logiciel d’encodage",
        val(&f["tags"]["encoder"]),
    );
    r.add(
        "Métadonnées",
        "Date d’encodage",
        val(&f["tags"]["creation_time"]),
    );
    flat(r, "Métadonnées", "Conteneur", &f["tags"]);
    let mut sounds = 0;
    let mut subs = 0;
    let mut main = false;
    for s in j["streams"].as_array().into_iter().flatten() {
        let index = val(&s["index"]);
        flat(r, "Métadonnées", &format!("Piste {index}"), &s["tags"]);
        match s["codec_type"].as_str() {
            Some("video") if !main && s["disposition"]["attached_pic"].as_u64() != Some(1) => {
                main = true;
                for (k, v) in [
                    ("Codec", "codec_name"),
                    ("Largeur", "width"),
                    ("Hauteur", "height"),
                    ("Profil", "profile"),
                    ("Pixels", "pix_fmt"),
                    ("Ratio", "display_aspect_ratio"),
                    ("Débit (bit/s)", "bit_rate"),
                    ("Profondeur", "bits_per_raw_sample"),
                ] {
                    r.add("Vidéo", k, val(&s[v]));
                }
                if let Some((a, b)) = s["avg_frame_rate"]
                    .as_str()
                    .and_then(|v| v.split_once('/'))
                    .and_then(|(a, b)| Some((a.parse::<f64>().ok()?, b.parse::<f64>().ok()?)))
                {
                    if b > 0.0 {
                        r.add("Vidéo", "FPS", format!("{:.3} ({a}/{b})", a / b));
                    }
                }
                match s["color_transfer"].as_str() {
                    Some("smpte2084" | "arib-std-b67") => r.add("Vidéo", "HDR / SDR", "HDR"),
                    Some("bt709" | "iec61966-2-1" | "smpte170m") => {
                        r.add("Vidéo", "HDR / SDR", "SDR")
                    }
                    _ => (),
                }
                if let Some(v) = s["side_data_list"]
                    .as_array()
                    .and_then(|a| a.iter().find_map(|x| x.get("rotation")))
                    .or_else(|| s["tags"].get("rotate"))
                {
                    r.add("Vidéo", "Rotation", val(v));
                }
            }
            Some("audio") => {
                sounds += 1;
                for (k, v) in [
                    ("Codec", "codec_name"),
                    ("Débit (bit/s)", "bit_rate"),
                    ("Fréquence (Hz)", "sample_rate"),
                    ("Canaux", "channels"),
                ] {
                    r.add("Audio", &format!("Piste {sounds} · {k}"), val(&s[v]));
                }
                r.add(
                    "Audio",
                    &format!("Piste {sounds} · Langue"),
                    val(&s["tags"]["language"]),
                );
            }
            Some("subtitle") => subs += 1,
            _ => (),
        }
    }
    r.add("Audio", "Pistes audio", sounds);
    r.add("Vidéo", "Sous-titres", subs);
    flat(r, "Technique", "FFprobe", j);
}
static NEXT: AtomicU64 = AtomicU64::new(1);
pub struct Panel {
    pub id: u64,
    pub report: Option<Report>,
    path: PathBuf,
    video: bool,
    tab: usize,
    search: Input,
    offset: usize,
    status: String,
    cancel: Arc<AtomicBool>,
}
impl Drop for Panel {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
impl Panel {
    pub fn open(path: PathBuf) -> Self {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let video = crate::clips::is_video(&path);
        let source = path.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        worker::spawn(move || {
            let report = analyse(&source, video, &flag);
            if !flag.load(Ordering::Acquire) {
                worker::post(Msg::FileInfo(id, report));
            }
        });
        Self {
            id,
            path,
            video,
            cancel,
            report: None,
            tab: 0,
            search: Input::default(),
            offset: 0,
            status: String::new(),
        }
    }
    pub fn draw(&mut self, ui: &mut Ui, p: &mut P, w: f32, h: f32, hwnd: HWND) -> bool {
        ui.block(r(0., 0., w, h), id("info-window"));
        p.fill(r(0., 0., w, h), 0., card());
        p.text(
            "Informations complètes",
            r(24., 12., w - 96., 45.),
            24.,
            700,
            Al::L,
            fg(),
        );
        if ui.icon_button(
            p,
            id("info-close"),
            r(w - 62., 16., 38., 38.),
            Ic::Close,
            fg(),
            false,
        ) || ui.key(27, 0)
        {
            return true;
        }
        let tabs: &[&str] = if self.video {
            &["Général", "Vidéo", "Audio", "Métadonnées", "Technique"]
        } else {
            &["Général", "Image", "Métadonnées", "Technique"]
        };
        if let Some(i) = ui.segment(
            p,
            id("info-tabs"),
            r(24., 66., w - 48., 38.),
            tabs,
            self.tab,
        ) {
            self.tab = i;
            self.offset = 0;
        }
        if ui.field(
            p,
            id("info-search"),
            r(24., 120., w - 48., 36.),
            &mut self.search,
            "Rechercher un nom ou une valeur",
            Some(Ic::Search),
            hwnd,
        ) {
            self.offset = 0;
        }
        let Some(report) = &self.report else {
            p.text(
                "Lecture des informations locales…",
                r(24., 180., w - 48., 44.),
                16.,
                500,
                Al::M,
                soft(),
            );
            return false;
        };
        let filter = self.search.text.to_lowercase();
        let entries: Vec<_> = report
            .0
            .iter()
            .filter(|(k, _)| !filter.is_empty() || k.as_str() == tabs[self.tab])
            .flat_map(|(_, m)| m.iter())
            .filter(|(k, v)| {
                filter.is_empty()
                    || k.to_lowercase().contains(&filter)
                    || v.to_lowercase().contains(&filter)
            })
            .collect();
        let count = ((h - 246.).max(40.) / 36.) as usize;
        if ui.wheel != 0. {
            self.offset = self
                .offset
                .saturating_add_signed(if ui.wheel > 0. { -3 } else { 3 })
        }
        self.offset = self.offset.min(entries.len().saturating_sub(count));
        for (i, (k, v)) in entries.iter().skip(self.offset).take(count).enumerate() {
            let y = 166. + i as f32 * 36.;
            let split = (w * 0.40).min(360.);
            p.text(k, r(24., y, split - 32., 32.), 13., 600, Al::L, soft());
            p.text(v, r(split, y, w - split - 24., 32.), 14., 450, Al::L, fg());
        }
        let step = ((w - 48.) / 3.).min(230.);
        for (i, label) in [
            "Copier les informations",
            "Enregistrer en TXT",
            "Enregistrer en JSON",
        ]
        .iter()
        .enumerate()
        {
            if ui.button(
                p,
                sub(id("info-export"), i as u64),
                r(24. + i as f32 * step, h - 56., step - 8., 36.),
                None,
                label,
                Btn::Plain,
            ) {
                if i == 0 {
                    self.status = if crate::clipboard::restore_text(hwnd, &report.text()) {
                        "Informations copiées"
                    } else {
                        "Presse-papiers occupé"
                    }
                    .into();
                } else if let Some(dir) = sys::pick_folder(
                    hwnd,
                    "Enregistrer le rapport",
                    self.path.parent().unwrap_or(Path::new(".")),
                ) {
                    let data = if i == 1 {
                        report.text()
                    } else {
                        serde_json::to_string_pretty(&report.0).unwrap_or_default()
                    };
                    self.status = crate::store::save_unique(
                        &dir,
                        "Zonshot - informations",
                        if i == 1 { "txt" } else { "json" },
                        data.as_bytes(),
                    )
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|e| sys::why(&e));
                }
            }
        }
        p.text(
            &self.status,
            r(24., h - 84., w - 48., 24.),
            12.,
            400,
            Al::L,
            accent(),
        );
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn streams_preserve_missing_values() {
        let j = serde_json::json!({"format":{"duration":"10.123"},"streams":[
            {"codec_type":"video","codec_name":"h264","index":0,"avg_frame_rate":"30000/1001","side_data_list":[{"rotation":90}]},
            {"codec_type":"audio","index":1,"channels":2,"tags":{"language":"fra"}},
            {"codec_type":"subtitle","index":2}]});
        let mut r = Report::default();
        parse_video(&j, &mut r);
        assert_eq!(r.0["Audio"]["Piste 1 · Langue"], "fra");
        assert_eq!(r.0["Vidéo"]["Rotation"], "90");
        assert_eq!(r.0["Vidéo"]["Profil"], NA);
        assert_eq!(r.0["Vidéo"]["Sous-titres"], "1");
        assert!(r.text().contains("29.970"));
        assert!(serde_json::to_string(&r.0).is_ok());
    }
    #[test]
    #[ignore = "Vérifie l’acquisition des outils officiels et lit deux médias locaux"]
    fn real_reports() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_MULTITHREADED,
            );
        }
        for (env, video) in [("ZONSHOT_TEST_IMAGE", false), ("ZONSHOT_TEST_VIDEO", true)] {
            let path = PathBuf::from(std::env::var_os(env).unwrap());
            let before = fs::metadata(&path).unwrap().modified().unwrap();
            let report = analyse(&path, video, &false.into());
            assert!(report.0["Métadonnées"].len() > 5, "{}", report.text());
            if video {
                assert_eq!(report.0["Vidéo"]["Codec"], "h264", "{}", report.text());
            } else {
                assert_eq!(report.0["Image"]["Format"], "PNG", "{}", report.text());
            }
            assert_eq!(before, fs::metadata(&path).unwrap().modified().unwrap());
        }
    }
}
