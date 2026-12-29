//! Conversion de fichiers depuis le menu clic droit de Windows. Le menu est
//! intelligent : sur une image il propose des formats d'image, sur une vidéo
//! des formats vidéo plus l'extraction du son, sur un audio des formats audio.
//!
//! La conversion elle-même est faite par ffmpeg (téléchargé au besoin, voir
//! ffmpeg.rs), lancé sans fenêtre. Succès silencieux, erreur signalée.
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Image,
    Video,
    Audio,
    Autre,
}

/// Type d'un fichier d'après son extension.
pub fn kind(ext: &str) -> Kind {
    match ext.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tiff" | "tif" | "gif" | "heic" | "avif" => Kind::Image,
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "wmv" | "flv" | "m4v" | "mpg" | "mpeg" | "ts" => Kind::Video,
        "mp3" | "wav" | "ogg" | "flac" | "m4a" | "aac" | "opus" | "wma" => Kind::Audio,
        _ => Kind::Autre,
    }
}

/// Les formats de sortie proposés pour un type, les plus utiles d'abord.
pub fn targets(k: Kind) -> &'static [&'static str] {
    match k {
        Kind::Image => &["png", "jpg", "webp", "bmp", "gif"],
        Kind::Video => &["mp4", "mkv", "webm", "gif", "mp3", "wav"],
        Kind::Audio => &["mp3", "wav", "ogg", "flac", "m4a"],
        Kind::Autre => &[],
    }
}

/// Les arguments passés à ffmpeg pour convertir `input` vers `out`.
pub fn args(input: &Path, out: &Path) -> Vec<String> {
    let mut v = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
        "-y".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
    ];
    // Sortie audio depuis une source qui peut contenir de la vidéo : on ne
    // garde que le son.
    let oe = ext_of(out);
    if kind(&oe) == Kind::Audio {
        v.push("-vn".into());
    }
    v.push(out.to_string_lossy().into_owned());
    v
}

fn ext_of(p: &Path) -> String {
    p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// Le chemin de sortie : même dossier, même nom, nouvelle extension. Si un
/// fichier existe déjà, on ajoute un numéro pour ne jamais écraser.
pub fn out_path(input: &Path, ext: &str) -> PathBuf {
    let dir = input.parent().unwrap_or(Path::new("."));
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("fichier");
    let first = dir.join(format!("{stem}.{ext}"));
    // Si on convertit vers la même extension, on force un numéro tout de suite.
    if first != input && !first.exists() {
        return first;
    }
    for n in 2..10_000 {
        let p = dir.join(format!("{stem} ({n}).{ext}"));
        if p != input && !p.exists() {
            return p;
        }
    }
    first
}

/// `--convertir <ext> <fichier> [<fichier>...]`, dans son propre processus,
/// sans fenêtre. Lancé par le menu clic droit de Windows.
pub fn run_cli(a: &[String]) -> i32 {
    let Some((ext, files)) = a.split_first() else {
        return 2;
    };
    if files.is_empty() {
        return 2;
    }
    let ff = match crate::ffmpeg::ensure() {
        Ok(p) => p,
        Err(e) => {
            msg(&format!("Conversion impossible.\n{e}"), true);
            return 1;
        }
    };

    let mut fails = Vec::new();
    for f in files {
        let input = PathBuf::from(f);
        let out = out_path(&input, ext);
        if !convert_one(&ff, &input, &out) {
            fails.push(input.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
        }
    }

    if fails.is_empty() {
        0
    } else {
        msg(&format!("Échec de la conversion de :\n{}", fails.join("\n")), true);
        1
    }
}

fn convert_one(ff: &Path, input: &Path, out: &Path) -> bool {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new(ff)
        .args(args(input, out))
        .creation_flags(NO_WINDOW)
        .output()
        .map(|o| o.status.success() && out.exists())
        .unwrap_or(false)
}

/// Petit message système, sans ouvrir le logiciel.
fn msg(text: &str, error: bool) {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::*;
    let t: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let icon = if error { MB_ICONERROR } else { MB_ICONINFORMATION };
    unsafe {
        MessageBoxW(None, PCWSTR(t.as_ptr()), windows::core::w!("Zonshot"), MB_OK | icon);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types() {
        assert_eq!(kind("PNG"), Kind::Image);
        assert_eq!(kind("mp4"), Kind::Video);
        assert_eq!(kind("Mp3"), Kind::Audio);
        assert_eq!(kind("exe"), Kind::Autre);
        assert_eq!(kind("gif"), Kind::Image);
    }

    #[test]
    fn propositions() {
        assert!(targets(Kind::Video).contains(&"mp3")); // extraire le son d'une vidéo
        assert!(targets(Kind::Image).contains(&"png"));
        assert!(targets(Kind::Audio).contains(&"wav"));
        assert!(targets(Kind::Autre).is_empty());
    }

    #[test]
    fn arguments_ffmpeg() {
        let a = args(Path::new(r"C:\x\clip.mp4"), Path::new(r"C:\x\clip.mp3"));
        assert!(a.contains(&"-vn".to_string())); // son seul
        assert!(a.contains(&"-i".to_string()));
        assert_eq!(a.last().unwrap(), r"C:\x\clip.mp3");
        // Vidéo vers vidéo : pas de -vn.
        let b = args(Path::new(r"C:\x\clip.mp4"), Path::new(r"C:\x\clip.webm"));
        assert!(!b.contains(&"-vn".to_string()));
    }

    #[test]
    fn sortie_sans_ecraser() {
        // Dossier temporaire réel pour tester les collisions.
        let d = std::env::temp_dir().join(format!("zc{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        let src = d.join("photo.png");
        std::fs::write(&src, b"x").unwrap();
        // Vers jpg : libre, on prend photo.jpg.
        assert_eq!(out_path(&src, "jpg"), d.join("photo.jpg"));
        // Vers png (même ext que la source) : on ne doit pas renvoyer la source.
        let p = out_path(&src, "png");
        assert_ne!(p, src);
        assert_eq!(p, d.join("photo (2).png"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
