//! Moteur du mini monteur vidéo. Coupe un passage, recadre en plusieurs
//! formats (short vertical, carré, portrait, paysage) et sépare la piste son.
//! Tout passe par ffmpeg, lancé sans fenêtre.
//!
//! Rapidité : garder le début d'une vidéo sans recadrer se fait en copie de
//! flux, instantanée et sans perte. Le reste est ré-encodé, pour couper à
//! l'image près, avec la puce vidéo de la carte graphique si elle marche
//! vraiment (essayée une fois), sinon avec le processeur.
use std::io::{BufRead, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::OnceLock;

const NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fmt {
    Original,
    Short,     // 9:16, 1080x1920
    Square,    // 1:1, 1080x1080
    Portrait,  // 4:5, 1080x1350
    Landscape, // 16:9, 1920x1080
}

impl Fmt {
    pub fn label(self) -> &'static str {
        match self {
            Fmt::Original => "Original",
            Fmt::Short => "Short 9:16",
            Fmt::Square => "Carré 1:1",
            Fmt::Portrait => "Portrait 4:5",
            Fmt::Landscape => "Paysage 16:9",
        }
    }

    pub fn size(self) -> Option<(u32, u32)> {
        match self {
            Fmt::Original => None,
            Fmt::Short => Some((1080, 1920)),
            Fmt::Square => Some((1080, 1080)),
            Fmt::Portrait => Some((1080, 1350)),
            Fmt::Landscape => Some((1920, 1080)),
        }
    }

    /// On agrandit pour couvrir puis on recadre au centre : remplit le format
    /// sans bandes noires, quelle que soit la source.
    pub fn filter(self) -> Option<String> {
        let (w, h) = self.size()?;
        Some(format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}"))
    }

    /// Suffixe du fichier monté. Contient toujours « montage » : la galerie
    /// reconnaît la vidéo montée et affiche le badge rouge.
    fn montage_suffix(self) -> &'static str {
        match self {
            Fmt::Original => "montage",
            Fmt::Short => "montage short",
            Fmt::Square => "montage carré",
            Fmt::Portrait => "montage portrait",
            Fmt::Landscape => "montage paysage",
        }
    }
}

/// Une vidéo montée se reconnaît à « montage » dans son nom.
pub fn is_montage(path: &Path) -> bool {
    path.file_stem().and_then(|s| s.to_str()).map(|s| s.to_lowercase().contains("montage")).unwrap_or(false)
}

// ----------------------------------------------------------------- encodage

/// Les puces vidéo connues, puis le processeur. ffmpeg les liste toutes, même
/// celles d'une carte absente : `works` dit si l'encodeur marche sur ce PC.
fn pick_encoder(works: impl Fn(&str) -> bool) -> &'static str {
    ["h264_nvenc", "h264_amf", "h264_qsv"].into_iter().find(|e| works(e)).unwrap_or("libx264")
}

/// Arguments vidéo pour un encodeur donné (codec, qualité, format d'image).
fn enc_args(enc: &str) -> Vec<String> {
    let v: &[&str] = match enc {
        "h264_nvenc" => &["-c:v", "h264_nvenc", "-preset", "p5", "-cq", "21", "-b:v", "0", "-pix_fmt", "yuv420p"],
        "h264_amf" => &["-c:v", "h264_amf", "-quality", "balanced", "-rc", "cqp", "-qp_i", "21", "-qp_p", "21", "-pix_fmt", "yuv420p"],
        "h264_qsv" => &["-c:v", "h264_qsv", "-global_quality", "21", "-pix_fmt", "nv12"],
        _ => &["-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p"],
    };
    v.iter().map(|s| s.to_string()).collect()
}

/// L'encodeur de ce PC, essayé pour de vrai sur trois images, une seule fois.
fn encoder(ff: &Path) -> &'static str {
    static ENC: OnceLock<&'static str> = OnceLock::new();
    ENC.get_or_init(|| {
        pick_encoder(|e| {
            let mut a = strs(&["-hide_banner", "-loglevel", "error", "-nostdin", "-f", "lavfi", "-i", "color=black:s=640x360:r=30", "-frames:v", "3"]);
            a.extend(enc_args(e));
            a.extend(strs(&["-f", "null", "-"]));
            run(ff, &a, 1.0, &AtomicU32::new(0)).is_ok()
        })
    })
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn t(s: f64) -> String {
    format!("{:.3}", s.max(0.0))
}

/// Une piste son du montage : sa place dans le fichier, et son volume dans chaque morceau (1 = normal, 0 = muet).
#[derive(Clone, Debug, PartialEq)]
pub struct Lane {
    pub track: usize,
    pub gain: Vec<f32>,
}

/// Une copie suffit quand on garde un seul passage qui part du début : une
/// copie ne sait commencer que sur une image clé, donc ailleurs elle
/// démarrerait trop tôt.
fn copies(keep: &[(f64, f64)], fmt: Fmt) -> bool {
    fmt == Fmt::Original && keep.len() == 1 && keep[0].0 < 0.02
}

/// Arguments ffmpeg pour garder les morceaux `keep`, les recoller et recadrer.
/// Chaque morceau est ouvert à sa place : ffmpeg ne relit pas toute la vidéo.
fn export_args(input: &Path, keep: &[(f64, f64)], lanes: &[Lane], fmt: Fmt, enc: &str, audio: bool, out: &Path) -> Vec<String> {
    let src = input.to_string_lossy().into_owned();
    let mut a = strs(&["-hide_banner", "-loglevel", "error", "-nostdin", "-nostats", "-progress", "pipe:1", "-y"]);
    let copie = copies(keep, fmt) && lanes.is_empty();
    if copie {
        a.extend(strs(&["-i", &src, "-t", &t(keep[0].1), "-map", "0:v:0", "-map", "0:a?", "-c", "copy"]));
    } else {
        // Les dimensions doivent être paires pour l'encodeur.
        let vf = fmt.filter().unwrap_or_else(|| "scale=trunc(iw/2)*2:trunc(ih/2)*2".into());
        let (mut parts, mut cat) = (Vec::new(), String::new());
        for (i, (s, e)) in keep.iter().enumerate() {
            a.extend(strs(&["-ss", &t(*s), "-t", &t(e - s), "-i", &src]));
            parts.push(format!("[{i}:v:0]{vf},setsar=1,setpts=PTS-STARTPTS[v{i}]"));
            cat += &format!("[v{i}]");
            if !lanes.is_empty() {
                // Chaque piste à son volume, puis toutes ensemble.
                let mut mix = String::new();
                for (k, l) in lanes.iter().enumerate() {
                    parts.push(format!("[{i}:a:{}]aresample=async=1:first_pts=0,asetpts=PTS-STARTPTS,volume={:.3}[p{i}x{k}]", l.track, l.gain.get(i).copied().unwrap_or(1.0)));
                    mix += &format!("[p{i}x{k}]");
                }
                parts.push(format!("{mix}amix=inputs={}:normalize=0:duration=longest[a{i}]", lanes.len()));
                cat += &format!("[a{i}]");
            } else if audio {
                parts.push(format!("[{i}:a:0]aresample=async=1:first_pts=0,asetpts=PTS-STARTPTS[a{i}]"));
                cat += &format!("[a{i}]");
            }
        }
        parts.push(format!("{cat}concat=n={}:v=1:a={}[v]{}", keep.len(), audio as u8, if audio { "[a]" } else { "" }));
        a.extend(strs(&["-filter_complex", &parts.join(";"), "-map", "[v]"]));
        if audio {
            a.extend(strs(&["-map", "[a]", "-c:a", "aac", "-b:a", "192k"]));
        }
        a.extend(enc_args(enc));
    }
    // L'index au début : la vidéo démarre tout de suite à la lecture.
    if copie && !matches!(ext_of(input).as_str(), "mp4" | "mov" | "m4v") {
        a.push(out.to_string_lossy().into_owned());
        return a;
    }
    a.extend(strs(&["-movflags", "+faststart", &out.to_string_lossy()]));
    a
}

/// Le codec de chaque piste son, dans l'ordre. ffmpeg décrit les flux sur sa
/// sortie d'erreur ; pas besoin de ffprobe.
pub(crate) fn sounds(ff: &Path, input: &Path) -> Vec<String> {
    let o = Command::new(ff).args(["-hide_banner", "-i"]).arg(input).creation_flags(NO_WINDOW).output();
    o.map(|o| codecs(&String::from_utf8_lossy(&o.stderr))).unwrap_or_default()
}

fn codecs(info: &str) -> Vec<String> {
    info.lines()
        .filter(|l| l.trim_start().starts_with("Stream #"))
        .filter_map(|l| l.split_once("Audio: "))
        .map(|(_, c)| c.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect())
        .collect()
}

/// Nom de sortie à côté de la source, jamais la source elle-même.
pub fn out_path(input: &Path, suffix: &str, ext: &str) -> PathBuf {
    let dir = input.parent().unwrap_or(Path::new("."));
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
    let first = dir.join(format!("{stem} {suffix}.{ext}"));
    std::iter::once(first.clone())
        .chain((2..10_000).map(|n| dir.join(format!("{stem} {suffix} ({n}).{ext}"))))
        .find(|p| p != input && !p.exists())
        .unwrap_or(first)
}

fn ext_of(p: &Path) -> String {
    p.extension().and_then(|e| e.to_str()).unwrap_or("mp4").to_ascii_lowercase()
}

/// Lance ffmpeg sans fenêtre. `done` avance de 0 à 100 sur `total` secondes.
fn run(ff: &Path, args: &[String], total: f64, done: &AtomicU32) -> Result<(), String> {
    let mut p = Command::new(ff)
        .args(args)
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| crate::sys::why(&e))?;
    let mut err = p.stderr.take().unwrap();
    let why = std::thread::spawn(move || {
        let mut tail=std::collections::VecDeque::with_capacity(8192);
        let mut buf=[0;4096];
        while let Ok(n)=err.read(&mut buf) {
            if n==0{break}
            tail.drain(..(tail.len()+n).saturating_sub(8192));tail.extend(&buf[..n]);
        }
        String::from_utf8_lossy(tail.make_contiguous()).into_owned()
    });
    for l in std::io::BufReader::new(p.stdout.take().unwrap()).lines().map_while(Result::ok) {
        if let Some(us) = l.strip_prefix("out_time_us=").and_then(|v| v.parse::<f64>().ok()) {
            done.store((us / 10_000.0 / total.max(0.1)).clamp(0.0, 99.0) as u32, Relaxed);
        }
    }
    let ok = p.wait().is_ok_and(|s| s.success());
    let why = why.join().unwrap_or_default();
    if ok {
        return Ok(());
    }
    Err(why.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("ffmpeg s'est arrêté.").trim().to_string())
}

/// Monte : garde les morceaux `keep` (dans l'ordre), recolle, recadre au
/// format voulu et écrit à côté de la source, jamais par-dessus. Le nom porte
/// « montage » et garde le préfixe de la source, donc un clip reste un clip.
pub fn make(ff: &Path, input: &Path, keep: &[(f64, f64)], lanes: &[Lane], fmt: Fmt, done: &AtomicU32) -> Result<PathBuf, String> {
    let copie = copies(keep, fmt) && lanes.is_empty();
    let out = out_path(input, fmt.montage_suffix(), &if copie { ext_of(input) } else { "mp4".into() });
    let audio = !sounds(ff, input).is_empty();
    let total: f64 = keep.iter().map(|(a, b)| b - a).sum();
    let go = |enc: &str| run(ff, &export_args(input, keep, lanes, fmt, enc, audio, &out), total, done);
    let enc = if copie { "" } else { encoder(ff) };
    let mut r = go(enc);
    // La puce vidéo peut refuser (trop d'enregistrements en même temps) : le processeur finit le travail.
    if r.is_err() && !copie && enc != "libx264" {
        r = go("libx264");
    }
    r.map(|_| out.clone()).inspect_err(|_| {
        let _ = std::fs::remove_file(&out);
    })
}

/// Points de la forme du son par seconde.
pub const WAVE: usize = 50;

/// La forme du son d'une piste, `WAVE` valeurs de 0 à 128 par seconde.
pub fn wave(ff: &Path, input: &Path, track: usize, cancel: &std::sync::atomic::AtomicBool) -> Vec<u8> {
    let p = Command::new(ff)
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(input)
        .args(["-map", &format!("0:a:{track}"), "-ac", "1", "-ar", "8000", "-f", "s8", "-"])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut p) = p else { return Vec::new() };
    let mut out = Vec::new();
    let mut r = std::io::BufReader::with_capacity(64 << 10, p.stdout.take().unwrap());
    let mut b = [0u8; 8000 / WAVE];
    while r.read_exact(&mut b).is_ok() {
        if cancel.load(Relaxed) { let _=p.kill(); break; }
        out.push(b.iter().map(|v| (*v as i8).unsigned_abs()).max().unwrap_or(0));
    }
    let _ = p.wait();
    out
}

/// Sépare : la vidéo sans son, et un fichier par piste son. Un enregistrement
/// Zonshot à pistes séparées donne le mélange, le son du PC et le micro.
pub fn split(ff: &Path, input: &Path, done: &AtomicU32) -> Result<Vec<PathBuf>, String> {
    let pistes = sounds(ff, input);
    if pistes.is_empty() {
        return Err("Cette vidéo n'a pas de son.".into());
    }
    let src = input.to_string_lossy();
    let base = |rest: &[&str], out: &Path| {
        let mut a = strs(&["-hide_banner", "-loglevel", "error", "-nostdin", "-nostats", "-progress", "pipe:1", "-y", "-i", &src]);
        a.extend(strs(rest));
        a.push(out.to_string_lossy().into_owned());
        a
    };
    let mut made = vec![out_path(input, "sans son", &ext_of(input))];
    run(ff, &base(&["-map", "0:v:0", "-an", "-c", "copy"], &made[0]), 1e9, done)?;
    for (i, codec) in pistes.iter().enumerate() {
        done.store((100 * (i + 1) / (pistes.len() + 1)) as u32, Relaxed);
        let name = match (pistes.len(), i) {
            (1, _) => "audio".to_string(),
            (3, 0) => "audio complet".into(),
            (3, 1) => "audio PC".into(),
            (3, 2) => "audio micro".into(),
            _ => format!("audio {}", i + 1),
        };
        let out = out_path(input, &name, "m4a");
        let c = if codec == "aac" { "copy" } else { "aac" };
        run(ff, &base(&["-map", &format!("0:a:{i}"), "-c:a", c], &out), 1e9, done)?;
        made.push(out);
    }
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(keep: &[(f64, f64)], fmt: Fmt, audio: bool) -> Vec<String> {
        export_args(Path::new("in.mp4"), keep, &[], fmt, "libx264", audio, Path::new("out.mp4"))
    }
    fn after<'a>(a: &'a [String], k: &str) -> Option<&'a str> {
        a.iter().position(|s| s == k).map(|i| a[i + 1].as_str())
    }

    #[test]
    fn copie_seulement_depuis_le_debut() {
        let a = args(&[(0.0, 5.0)], Fmt::Original, true);
        assert_eq!((after(&a, "-c"), after(&a, "-t")), (Some("copy"), Some("5.000")));
        // Ailleurs, une copie partirait de l'image clé d'avant : on ré-encode.
        let a = args(&[(2.0, 5.0)], Fmt::Original, true);
        assert_eq!((after(&a, "-c"), after(&a, "-ss"), after(&a, "-t")), (None, Some("2.000"), Some("3.000")));
        assert_eq!(after(&a, "-c:v"), Some("libx264"));
    }

    #[test]
    fn morceaux_recolles_et_recadres() {
        let a = args(&[(0.0, 2.0), (5.0, 7.0)], Fmt::Short, true);
        let fc = after(&a, "-filter_complex").unwrap();
        assert_eq!(a.iter().filter(|s| *s == "-i").count(), 2);
        assert_eq!(fc.matches("crop=1080:1920").count(), 2);
        assert!(fc.ends_with("[v0][a0][v1][a1]concat=n=2:v=1:a=1[v][a]"));
        let muet = args(&[(0.0, 2.0), (5.0, 7.0)], Fmt::Short, false);
        let fc = after(&muet, "-filter_complex").unwrap();
        assert!(fc.ends_with("[v0][v1]concat=n=2:v=1:a=0[v]") && !fc.contains(":a:0"));
        assert_eq!(after(&muet, "-c:a"), None);
    }

    #[test]
    fn pistes_melangees() {
        let lanes = [Lane { track: 1, gain: vec![1.0, 0.0] }, Lane { track: 2, gain: vec![0.5, 1.5] }];
        let a = export_args(Path::new("in.mp4"), &[(0.0, 2.0), (2.0, 4.0)], &lanes, Fmt::Original, "libx264", true, Path::new("out.mp4"));
        let fc = after(&a, "-filter_complex").unwrap();
        for want in ["[0:a:1]", "volume=0.500[p0x1]", "volume=0.000[p1x0]", "volume=1.500[p1x1]", "[p1x0][p1x1]amix=inputs=2:normalize=0"] {
            assert!(fc.contains(want), "{want} absent de {fc}");
        }
        // Un volume changé interdit la copie, même depuis le début.
        let a = export_args(Path::new("in.mp4"), &[(0.0, 5.0)], &lanes, Fmt::Original, "libx264", true, Path::new("out.mp4"));
        assert_eq!(after(&a, "-c"), None);
    }

    #[test]
    fn choix_encodeur() {
        assert_eq!(pick_encoder(|e| e == "h264_amf"), "h264_amf");
        assert_eq!(pick_encoder(|_| true), "h264_nvenc");
        assert_eq!(pick_encoder(|_| false), "libx264");
    }

    #[test]
    fn pistes_son() {
        let info = "  Stream #0:0[0x1](und): Video: h264 (High), 1920x1080\n  Stream #0:1[0x2](und): Audio: aac (LC), 48000 Hz\n    title : Audio: faux\n  Stream #0:2: Audio: pcm_s16le, 48000 Hz";
        assert_eq!(codecs(info), ["aac", "pcm_s16le"]);
        assert!(codecs("Stream #0:0: Video: h264").is_empty());
    }

    #[test]
    fn badge_montage() {
        assert!(is_montage(Path::new("C:/v/Zonshot_clip_12 montage short.mp4")));
        assert!(!is_montage(Path::new("C:/v/Zonshot_clip_12.mp4")));
    }

    #[test]
    fn noms() {
        let d = std::env::temp_dir().join(format!("zmo{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        let src = d.join("clip.mp4");
        std::fs::write(&src, b"x").unwrap();
        assert_eq!(out_path(&src, "short", "mp4"), d.join("clip short.mp4"));
        std::fs::write(d.join("clip short.mp4"), b"x").unwrap();
        assert_eq!(out_path(&src, "short", "mp4"), d.join("clip short (2).mp4"));
        let _ = std::fs::remove_dir_all(&d);
    }

    // Vrai montage, avec le vrai ffmpeg, sur le Windows de la CI. La vidéo a une
    // image clé au début seulement et trois pistes son, comme un enregistrement
    // à pistes séparées.
    #[test]
    fn montage_reel_sur_windows() {
        if std::env::var("GITHUB_ACTIONS").is_err() {
            return;
        }
        crate::ffmpeg::install().expect("ffmpeg");
        let ff = crate::ffmpeg::path();
        let d = std::env::temp_dir().join("zmo_ci été");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let src = d.join("Zonshot_clip_l'essai.mp4");
        let o = Command::new(&ff)
            .args(["-y", "-f", "lavfi", "-i", "testsrc=d=6:s=640x360:r=30", "-f", "lavfi", "-i", "sine=d=6", "-map", "0:v", "-map", "1:a", "-map", "1:a", "-map", "1:a", "-g", "600", "-pix_fmt", "yuv420p"])
            .arg(&src)
            .output()
            .unwrap();
        assert!(o.status.success(), "génération: {}", String::from_utf8_lossy(&o.stderr));
        let info = |p: &Path| String::from_utf8_lossy(&Command::new(&ff).arg("-i").arg(p).output().unwrap().stderr).into_owned();
        let secs = |s: &str| {
            let t = s.split("Duration: ").nth(1).unwrap().split(',').next().unwrap().to_string();
            t.split(':').fold(0.0, |a, b| a * 60.0 + b.parse::<f64>().unwrap())
        };
        let done = AtomicU32::new(0);
        println!("encodeur : {}", encoder(&ff));
        for (keep, fmt, want, size) in [
            (vec![(0.0, 2.0)], Fmt::Original, 2.0, "640x360"),
            (vec![(3.0, 4.5)], Fmt::Original, 1.5, "640x360"),
            (vec![(0.0, 1.0), (4.0, 6.0)], Fmt::Original, 3.0, "640x360"),
            (vec![(0.0, 6.0)], Fmt::Landscape, 6.0, "1920x1080"),
            (vec![(1.0, 2.0), (3.0, 4.0)], Fmt::Short, 2.0, "1080x1920"),
            (vec![(1.0, 2.0)], Fmt::Square, 1.0, "1080x1080"),
            (vec![(1.0, 2.0)], Fmt::Portrait, 1.0, "1080x1350"),
        ] {
            let out = make(&ff, &src, &keep, &[], fmt, &done).unwrap_or_else(|e| panic!("{fmt:?} {keep:?}: {e}"));
            let i = info(&out);
            assert!(i.contains(size), "{fmt:?}: {i}");
            assert!((secs(&i) - want).abs() < 0.15, "{fmt:?} {keep:?} dure {} au lieu de {want}", secs(&i));
            assert!(i.contains("Audio: aac") && is_montage(&out));
        }
        // Deux pistes, l'une muette dans le deuxième morceau.
        let lanes = [Lane { track: 1, gain: vec![1.0, 0.0] }, Lane { track: 2, gain: vec![0.0, 0.0] }];
        let out = make(&ff, &src, &[(0.0, 2.0), (3.0, 5.0)], &lanes, Fmt::Original, &done).expect("pistes");
        let w = wave(&ff, &out, 0, &false.into());
        assert!(w.len().abs_diff(4 * WAVE) < 8, "{} points", w.len());
        assert!(w[20..80].iter().all(|v| *v > 8) && w[110..180].iter().all(|v| *v < 3), "{w:?}");
        let made = split(&ff, &src, &done).expect("séparation");
        assert_eq!(made.len(), 4);
        assert!(!info(&made[0]).contains("Audio:"));
        for m in &made[1..] {
            assert!(info(m).contains("Audio: aac") && (secs(&info(m)) - 6.0).abs() < 0.2);
        }
        assert_eq!(split(&ff, &made[0], &done).unwrap_err(), "Cette vidéo n'a pas de son.");
        // Un fichier illisible donne une erreur, et ne laisse rien derrière.
        let bad = d.join("bad.mp4");
        std::fs::write(&bad, b"pas une video").unwrap();
        assert!(make(&ff, &bad, &[(1.0, 2.0)], &[], Fmt::Short, &done).is_err());
        assert!(!d.join("bad montage short.mp4").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
