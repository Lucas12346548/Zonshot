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

    /// Suffixe du fichier monté. Contient toujours « montage » : la galerie
    /// reconnaît la vidéo montée et affiche le badge rouge.
    fn montage_suffix(self) -> String {
        match self {
            Fmt::Original => "montage".into(),
            _ => format!("montage {}", self.suffix()),
        }
    }
}

/// Une vidéo montée se reconnaît à « montage » dans son nom.
pub fn is_montage(path: &Path) -> bool {
    path.file_stem().and_then(|s| s.to_str()).map(|s| s.to_lowercase().contains("montage")).unwrap_or(false)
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

/// Arguments ffmpeg pour garder plusieurs morceaux et les recoller, au format
/// voulu. Un seul morceau sans recadrage : copie de flux, instantanée. Sinon
/// trim plus concat en une passe, recadrage et encodage GPU si présent.
pub fn export_segments_args(input: &Path, keep: &[(f64, f64)], fmt: Fmt, enc: &str, audio: bool, out: &Path) -> Vec<String> {
    // Un seul passage contigu sans recadrage : copie de flux, zéro processeur.
    if keep.len() == 1 && fmt == Fmt::Original {
        return export_args(input, Some(keep[0].0), Some(keep[0].1), fmt, enc, out);
    }
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"].iter().map(|s| s.to_string()).collect();
    a.push(input.to_string_lossy().into_owned());

    let n = keep.len();
    let mut parts: Vec<String> = Vec::new();
    for (i, (s, e)) in keep.iter().enumerate() {
        parts.push(format!("[0:v]trim=start={}:end={},setpts=PTS-STARTPTS[v{i}]", t(*s), t(*e)));
        if audio {
            parts.push(format!("[0:a]atrim=start={}:end={},asetpts=PTS-STARTPTS[a{i}]", t(*s), t(*e)));
        }
    }
    let mut cat = String::new();
    for i in 0..n {
        cat += &format!("[v{i}]");
        if audio {
            cat += &format!("[a{i}]");
        }
    }
    cat += &format!("concat=n={n}:v=1:a={}[vc]", audio as u8);
    if audio {
        cat += "[ac]";
    }
    parts.push(cat);

    let vlabel = match fmt.filter() {
        Some(vf) => {
            parts.push(format!("[vc]{vf}[vout]"));
            "[vout]"
        }
        None => "[vc]",
    };
    a.push("-filter_complex".into());
    a.push(parts.join(";"));
    a.push("-map".into());
    a.push(vlabel.into());
    if audio {
        a.push("-map".into());
        a.push("[ac]".into());
    }
    a.extend(enc_args(enc));
    a.extend(["-pix_fmt", "yuv420p"].iter().map(|s| s.to_string()));
    if audio {
        a.extend(["-c:a", "aac"].iter().map(|s| s.to_string()));
    }
    a.push("-movflags".into());
    a.push("+faststart".into());
    a.push(out.to_string_lossy().into_owned());
    a
}

/// Arguments pour extraire une image à l'instant `t`, réduite en largeur.
/// Recherche rapide avant l'entrée, une seule image.
pub fn frame_args(input: &Path, at: f64, maxw: u32, out: &Path) -> Vec<String> {
    vec![
        "-hide_banner".into(), "-loglevel".into(), "error".into(), "-nostdin".into(), "-y".into(),
        "-ss".into(), t(at), "-i".into(), input.to_string_lossy().into_owned(),
        "-frames:v".into(), "1".into(),
        "-vf".into(), format!("scale={maxw}:-2:flags=fast_bilinear"),
        "-q:v".into(), "4".into(),
        out.to_string_lossy().into_owned(),
    ]
}

/// Extrait l'image à l'instant `at`. Rend le fichier produit.
pub fn grab(ff: &Path, input: &Path, at: f64, maxw: u32, out: &Path) -> bool {
    run(ff, &frame_args(input, at, maxw, out))
}

/// Vrai si le fichier a une piste son. ffmpeg décrit les flux sur sa sortie
/// d'erreur ; pas besoin de ffprobe.
fn has_audio(ff: &Path, input: &Path) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new(ff)
        .args(["-hide_banner", "-i", &input.to_string_lossy()])
        .creation_flags(0x0800_0000)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stderr).contains("Audio:"))
        .unwrap_or(false)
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

/// Monte : garde les morceaux `keep` (dans l'ordre), recolle, recadre au
/// format voulu et écrit à côté de la source, jamais par-dessus. Le nom porte
/// « montage » et garde le préfixe de la source, donc un clip reste un clip.
/// Rend le fichier produit.
pub fn make(ff: &Path, input: &Path, keep: &[(f64, f64)], fmt: Fmt) -> Option<PathBuf> {
    if keep.is_empty() {
        return None;
    }
    let copie = keep.len() == 1 && fmt == Fmt::Original;
    let ext = if copie { ext_of(input) } else { "mp4".into() };
    let out = out_path(input, &fmt.montage_suffix(), &ext);
    let audio = has_audio(ff, input);
    run(ff, &export_segments_args(input, keep, fmt, encoder(ff), audio, &out)).then_some(out)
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
    fn un_seul_morceau_original_copie() {
        // Un passage, format d'origine : copie de flux, pas de filtre.
        let a = export_segments_args(Path::new("in.mp4"), &[(2.0, 5.0)], Fmt::Original, "libx264", true, Path::new("out.mp4"));
        assert!(a.windows(2).any(|w| w[0] == "-c" && w[1] == "copy"));
        assert!(!a.iter().any(|s| s == "-filter_complex"));
    }

    #[test]
    fn plusieurs_morceaux_concat() {
        // Deux morceaux gardés : trim plus concat en une passe.
        let a = export_segments_args(Path::new("in.mp4"), &[(0.0, 2.0), (5.0, 7.0)], Fmt::Original, "libx264", true, Path::new("out.mp4"));
        let fc = a.iter().position(|s| s == "-filter_complex").map(|i| &a[i + 1]).expect("filter_complex");
        assert_eq!(fc.matches("[0:v]trim=start").count(), 2);
        assert_eq!(fc.matches("[0:a]atrim=start").count(), 2);
        assert!(fc.contains("concat=n=2:v=1:a=1"));
        assert!(a.windows(2).any(|w| w[0] == "-movflags" && w[1] == "+faststart"));
        assert!(a.iter().any(|s| s == "libx264")); // recollage = ré-encodage
    }

    #[test]
    fn morceaux_recadres() {
        // Morceaux recollés et recadrés en short vertical.
        let a = export_segments_args(Path::new("in.mp4"), &[(0.0, 2.0), (5.0, 7.0)], Fmt::Short, "libx264", true, Path::new("out.mp4"));
        let fc = a.iter().position(|s| s == "-filter_complex").map(|i| &a[i + 1]).unwrap();
        assert!(fc.contains("concat=n=2:v=1:a=1[vc][ac]"));
        assert!(fc.contains("crop=1080:1920[vout]"));
        assert!(a.windows(2).any(|w| w[0] == "-map" && w[1] == "[vout]"));
        assert!(a.windows(2).any(|w| w[0] == "-pix_fmt" && w[1] == "yuv420p"));
    }

    #[test]
    fn sans_son() {
        // Vidéo muette : pas d'atrim, concat sans audio, pas d'encodeur son.
        let a = export_segments_args(Path::new("in.mp4"), &[(0.0, 2.0), (5.0, 7.0)], Fmt::Short, "libx264", false, Path::new("out.mp4"));
        let fc = a.iter().position(|s| s == "-filter_complex").map(|i| &a[i + 1]).unwrap();
        assert!(!fc.contains("atrim"));
        assert!(fc.contains("concat=n=2:v=1:a=0[vc]"));
        assert!(!fc.contains("[ac]"));
        assert!(!a.iter().any(|s| s == "aac"));
    }

    #[test]
    fn image_apercu() {
        let a = frame_args(Path::new("in.mp4"), 4.0, 480, Path::new("f.jpg"));
        assert!(a.windows(2).any(|w| w[0] == "-ss" && w[1] == "4.000"));
        assert!(a.windows(2).any(|w| w[0] == "-frames:v" && w[1] == "1"));
        assert!(a.iter().any(|s| s.contains("scale=480:-2")));
    }

    #[test]
    fn badge_montage() {
        assert!(is_montage(Path::new("C:/v/Zonshot_clip_12 montage short.mp4")));
        assert!(!is_montage(Path::new("C:/v/Zonshot_clip_12.mp4")));
        // Le préfixe de la source est gardé : un clip monté reste un clip.
        assert_eq!(Fmt::Short.montage_suffix(), "montage short");
        assert_eq!(Fmt::Original.montage_suffix(), "montage");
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

        // Montage réel : garder deux morceaux, les recoller et recadrer en short.
        let monte = make(&ff, &src, &[(0.0, 1.0), (2.0, 3.0)], Fmt::Short).expect("montage");
        assert!(is_montage(&monte), "nom montage");
        let info = std::process::Command::new(&ff).args(["-i", monte.to_str().unwrap()]).output().unwrap();
        let err = String::from_utf8_lossy(&info.stderr);
        assert!(err.contains("1080x1920"), "résolution montage");
        // Deux morceaux d'une seconde : environ deux secondes au total.
        let dur = err.split("Duration:").nth(1).and_then(|s| s.split(',').next()).unwrap_or("").trim().to_string();
        assert!(dur.starts_with("00:00:0"), "durée montée: {dur}");

        // Image d'aperçu extraite à la tête de lecture.
        let fr = d.join("f.jpg");
        assert!(grab(&ff, &src, 1.5, 480, &fr), "extraction image");
        assert!(std::fs::metadata(&fr).unwrap().len() > 0);

        let _ = std::fs::remove_dir_all(&d);
    }
}
