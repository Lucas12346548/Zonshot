//! Moteur du mini monteur vidéo. Coupe un passage, recadre en plusieurs
//! formats (short vertical, carré, portrait, paysage) et sépare la piste son.
//! Tout passe par ffmpeg, lancé sans fenêtre.
//!
//! Rapidité : une coupe sans recadrage se fait en copie de flux, instantanée
//! et sans perte. Le recadrage ré-encode, et il prend l'encodeur matériel du
//! GPU si présent (NVIDIA NVENC, AMD AMF, Intel QSV), sinon le processeur. Ça
//! garde le débit d'images élevé.
// L'interface du monteur appellera ces fonctions ; moteur livré et prouvé d'abord.
#![allow(dead_code)]
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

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

    fn suffix(self) -> &'static str {
        match self {
            Fmt::Original => "coupé",
            Fmt::Short => "short",
            Fmt::Square => "carré",
            Fmt::Portrait => "portrait",
            Fmt::Landscape => "paysage",
        }
    }
}

// ----------------------------------------------------------------- encodage

/// Choisit l'encodeur d'après la liste des encodeurs de ffmpeg. GPU d'abord,
/// processeur en dernier recours.
pub fn pick_encoder(list: &str) -> &'static str {
    for e in ["h264_nvenc", "h264_amf", "h264_qsv"] {
        if list.contains(e) {
            return match e {
                "h264_nvenc" => "h264_nvenc",
                "h264_amf" => "h264_amf",
                _ => "h264_qsv",
            };
        }
    }
    "libx264"
}

/// Arguments vidéo pour un encodeur donné (codec plus qualité adaptée).
pub fn enc_args(enc: &str) -> Vec<String> {
    let v: &[&str] = match enc {
        "h264_nvenc" => &["-c:v", "h264_nvenc", "-preset", "p5", "-cq", "23"],
        "h264_amf" => &["-c:v", "h264_amf", "-quality", "balanced", "-rc", "cqp", "-qp_i", "23", "-qp_p", "23"],
        "h264_qsv" => &["-c:v", "h264_qsv", "-global_quality", "23"],
        _ => &["-c:v", "libx264", "-preset", "veryfast", "-crf", "20"],
    };
    v.iter().map(|s| s.to_string()).collect()
}

/// L'encodeur matériel disponible sur cette machine, détecté une fois.
fn encoder(ff: &Path) -> &'static str {
    static ENC: OnceLock<&'static str> = OnceLock::new();
    ENC.get_or_init(|| {
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new(ff)
            .args(["-hide_banner", "-encoders"])
            .creation_flags(0x0800_0000)
            .output();
        match out {
            Ok(o) => pick_encoder(&String::from_utf8_lossy(&o.stdout)),
            Err(_) => "libx264",
        }
    })
}

fn t(s: f64) -> String {
    format!("{:.3}", s.max(0.0))
}

/// Arguments ffmpeg pour exporter le passage [start, end] au format donné.
/// Sans recadrage : copie de flux, instantané et sans perte.
pub fn export_args(input: &Path, start: Option<f64>, end: Option<f64>, fmt: Fmt, enc: &str, out: &Path) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin", "-y"].iter().map(|s| s.to_string()).collect();
    let dur = match (start, end) {
        (Some(s), Some(e)) => Some((e - s).max(0.0)),
        (None, Some(e)) => Some(e),
        _ => None,
    };
    if let Some(s) = start {
        a.push("-ss".into());
        a.push(t(s));
    }
    if let Some(d) = dur {
        a.push("-t".into());
        a.push(t(d));
    }
    a.push("-i".into());
    a.push(input.to_string_lossy().into_owned());
    match fmt.filter() {
        Some(vf) => {
            a.push("-vf".into());
            a.push(vf);
            a.extend(enc_args(enc));
            // yuv420p : lu partout, même sur vieux lecteurs et petits PC.
            a.extend(["-pix_fmt", "yuv420p", "-c:a", "aac"].iter().map(|s| s.to_string()));
        }
        None => {
            // Copie de flux : aucune charge processeur, instantané.
            a.push("-c".into());
            a.push("copy".into());
        }
    }
    // L'index au début : la vidéo démarre tout de suite à la lecture.
    a.push("-movflags".into());
    a.push("+faststart".into());
    a.push(out.to_string_lossy().into_owned());
    a
}

pub fn mute_args(input: &Path, out: &Path) -> Vec<String> {
    vec![
        "-hide_banner".into(), "-loglevel".into(), "error".into(), "-nostdin".into(), "-y".into(),
        "-i".into(), input.to_string_lossy().into_owned(),
        "-an".into(), "-c:v".into(), "copy".into(),
        out.to_string_lossy().into_owned(),
    ]
}

pub fn audio_args(input: &Path, out: &Path) -> Vec<String> {
    vec![
        "-hide_banner".into(), "-loglevel".into(), "error".into(), "-nostdin".into(), "-y".into(),
        "-i".into(), input.to_string_lossy().into_owned(),
        "-vn".into(),
        out.to_string_lossy().into_owned(),
    ]
}

/// Nom de sortie à côté de la source, jamais la source elle-même.
pub fn out_path(input: &Path, suffix: &str, ext: &str) -> PathBuf {
    let dir = input.parent().unwrap_or(Path::new("."));
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
    let first = dir.join(format!("{stem} {suffix}.{ext}"));
    if first != input && !first.exists() {
        return first;
    }
    for n in 2..10_000 {
        let p = dir.join(format!("{stem} {suffix} ({n}).{ext}"));
        if p != input && !p.exists() {
            return p;
        }
    }
    first
}

fn ext_of(p: &Path) -> String {
    p.extension().and_then(|e| e.to_str()).unwrap_or("mp4").to_ascii_lowercase()
}

fn run(ff: &Path, args: &[String]) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new(ff)
        .args(args)
        .creation_flags(0x0800_0000)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Exporte le passage [start, end] au format donné. Rend le fichier produit.
pub fn cut(ff: &Path, input: &Path, start: Option<f64>, end: Option<f64>, fmt: Fmt) -> Option<PathBuf> {
    let ext = if fmt == Fmt::Original { ext_of(input) } else { "mp4".into() };
    let out = out_path(input, fmt.suffix(), &ext);
    run(ff, &export_args(input, start, end, fmt, encoder(ff), &out)).then_some(out)
}

/// Sépare : écrit la vidéo sans son et le son à part. Rend les deux chemins.
pub fn split(ff: &Path, input: &Path) -> Option<(PathBuf, PathBuf)> {
    let v = out_path(input, "sans-son", &ext_of(input));
    let a = out_path(input, "audio", "m4a");
    let ok_v = run(ff, &mute_args(input, &v));
    let ok_a = run(ff, &audio_args(input, &a));
    (ok_v && ok_a).then_some((v, a))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coupe_copie() {
        let a = export_args(Path::new("in.mp4"), Some(2.0), Some(5.0), Fmt::Original, "libx264", Path::new("out.mp4"));
        assert!(a.windows(2).any(|w| w[0] == "-c" && w[1] == "copy"));
        assert!(a.windows(2).any(|w| w[0] == "-ss" && w[1] == "2.000"));
        assert!(a.windows(2).any(|w| w[0] == "-t" && w[1] == "3.000"));
        assert!(!a.iter().any(|s| s == "libx264")); // copie, pas de ré-encodage
        assert!(a.windows(2).any(|w| w[0] == "-movflags" && w[1] == "+faststart"));
    }

    #[test]
    fn recadrage() {
        let a = export_args(Path::new("in.mp4"), None, None, Fmt::Short, "libx264", Path::new("out.mp4"));
        let vf = a.iter().position(|s| s == "-vf").map(|i| &a[i + 1]).unwrap();
        assert!(vf.contains("crop=1080:1920"));
        assert!(a.iter().any(|s| s == "libx264"));
        assert!(a.windows(2).any(|w| w[0] == "-pix_fmt" && w[1] == "yuv420p"));
        assert!(a.windows(2).any(|w| w[0] == "-movflags" && w[1] == "+faststart"));
    }

    #[test]
    fn choix_encodeur() {
        assert_eq!(pick_encoder("V..... h264_nvenc\nV..... libx264"), "h264_nvenc");
        assert_eq!(pick_encoder("V..... h264_amf\nV..... libx264"), "h264_amf");
        assert_eq!(pick_encoder("V..... h264_qsv"), "h264_qsv");
        assert_eq!(pick_encoder("V..... libx264 only"), "libx264");
        // NVENC prioritaire sur les autres.
        assert_eq!(pick_encoder("h264_qsv h264_amf h264_nvenc"), "h264_nvenc");
    }

    #[test]
    fn encodeur_matos_remplace_le_cpu() {
        let a = export_args(Path::new("in.mp4"), None, None, Fmt::Short, "h264_nvenc", Path::new("out.mp4"));
        assert!(a.iter().any(|s| s == "h264_nvenc"));
        assert!(!a.iter().any(|s| s == "libx264"));
    }

    #[test]
    fn formats() {
        assert_eq!(Fmt::Short.size(), Some((1080, 1920)));
        assert_eq!(Fmt::Landscape.size(), Some((1920, 1080)));
        assert!(Fmt::Original.filter().is_none());
    }

    #[test]
    fn noms() {
        let d = std::env::temp_dir().join(format!("zmo{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        let src = d.join("clip.mp4");
        std::fs::write(&src, b"x").unwrap();
        assert_eq!(out_path(&src, "short", "mp4"), d.join("clip short.mp4"));
        let _ = std::fs::remove_dir_all(&d);
    }

    // Vrai montage sur le Windows de la CI : vidéo fabriquée, coupe, recadrage
    // en short, séparation du son, et vérification des fichiers et résolution.
    #[test]
    fn montage_reel_sur_windows() {
        if std::env::var("GITHUB_ACTIONS").is_err() {
            return;
        }
        crate::ffmpeg::install().expect("ffmpeg");
        let ff = crate::ffmpeg::path();
        let d = std::env::temp_dir().join("zmo_ci");
        let _ = std::fs::create_dir_all(&d);
        let src = d.join("src.mp4");
        let o = std::process::Command::new(&ff)
            .args(["-y", "-f", "lavfi", "-i", "testsrc=d=3:s=320x240", "-f", "lavfi", "-i", "sine=d=3", "-shortest", src.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(o.status.success(), "génération: {}", String::from_utf8_lossy(&o.stderr));

        let cut1 = cut(&ff, &src, Some(1.0), Some(2.0), Fmt::Original).expect("coupe");
        assert!(std::fs::metadata(&cut1).unwrap().len() > 0);

        let short = cut(&ff, &src, None, None, Fmt::Short).expect("short");
        let info = std::process::Command::new(&ff).args(["-i", short.to_str().unwrap()]).output().unwrap();
        assert!(String::from_utf8_lossy(&info.stderr).contains("1080x1920"), "résolution short");

        let (v, a) = split(&ff, &src).expect("séparation");
        assert!(std::fs::metadata(&v).unwrap().len() > 0);
        assert!(std::fs::metadata(&a).unwrap().len() > 0);

        let _ = std::fs::remove_dir_all(&d);
    }
}
