//! Petit son joué quand un clip ou une vidéo est enregistré. Il est calculé ici : aucun fichier à livrer.
use std::sync::LazyLock;
use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

const HZ: f32 = 44_100.0;

/// Deux notes de cloche qui montent. La vidéo a la même couleur, une quarte plus bas.
static CLIP: LazyLock<Vec<u8>> = LazyLock::new(|| wav(&chime(&[(783.99, 0.03), (1174.66, 0.13), (1567.98, 0.13)])));
static VIDEO: LazyLock<Vec<u8>> = LazyLock::new(|| wav(&chime(&[(587.33, 0.03), (880.0, 0.13), (1174.66, 0.13)])));

pub fn play(clip: bool) {
    let w: &'static [u8] = if clip { &CLIP } else { &VIDEO };
    // SAFETY : le tampon vit aussi longtemps que le programme, comme SND_ASYNC le demande.
    unsafe {
        let _ = PlaySoundW(PCWSTR(w.as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

fn chime(notes: &[(f32, f32)]) -> Vec<f32> {
    use std::f32::consts::TAU;
    let n = (HZ * 1.1) as usize;
    let mut v = vec![0.0f32; n];
    let mut noise = 0x2545_F491u32;
    let mut low = 0.0;
    for (i, s) in v.iter_mut().enumerate() {
        let t = i as f32 / HZ;
        // Déclic d'obturateur au tout début.
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        let raw = noise as f32 / u32::MAX as f32 * 2.0 - 1.0;
        low += (raw - low) * 0.35;
        *s += low * 0.30 * (-t * 260.0).exp();
        for (k, &(f, at)) in notes.iter().enumerate() {
            let u = t - at;
            if u <= 0.0 {
                continue;
            }
            let rise = (u / 0.004).min(1.0);
            // Modulation courte : l'attaque brille, puis la note devient pure.
            let m = (TAU * f * 2.0 * u).sin() * 1.1 * (-u * 16.0).exp();
            let body = (TAU * f * u + m).sin() * (-u * 6.5).exp();
            let air = (TAU * f * 3.0 * u).sin() * 0.10 * (-u * 14.0).exp();
            *s += rise * (body + air) * [0.26, 0.30, 0.14][k.min(2)];
        }
    }
    // Un peu d'espace : trois échos courts.
    for (d, g) in [(0.047, 0.22), (0.083, 0.15), (0.131, 0.10)] {
        let d = (d * HZ) as usize;
        for i in d..n {
            v[i] += v[i - d] * g;
        }
    }
    let top = v.iter().fold(0.0f32, |a, x| a.max(x.abs())).max(1e-6);
    let fade = HZ * 0.08;
    v.iter().enumerate().map(|(i, x)| x / top * 0.42 * ((n - i) as f32 / fade).min(1.0)).collect()
}

fn wav(v: &[f32]) -> Vec<u8> {
    let len = v.len() as u32 * 2;
    let mut o = Vec::with_capacity(44 + len as usize);
    o.extend(b"RIFF");
    o.extend((36 + len).to_le_bytes());
    o.extend(b"WAVEfmt ");
    o.extend(16u32.to_le_bytes());
    o.extend(1u16.to_le_bytes());
    o.extend(1u16.to_le_bytes());
    o.extend((HZ as u32).to_le_bytes());
    o.extend((HZ as u32 * 2).to_le_bytes());
    o.extend(2u16.to_le_bytes());
    o.extend(16u16.to_le_bytes());
    o.extend(b"data");
    o.extend(len.to_le_bytes());
    v.iter().for_each(|x| o.extend(((x * 32767.0) as i16).to_le_bytes()));
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn son_propre() {
        for w in [&*CLIP, &*VIDEO] {
            assert_eq!(w.len(), 44 + u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize);
            let v: Vec<i32> = w[44..].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as i32).collect();
            let top = v.iter().map(|x| x.abs()).max().unwrap();
            assert!((9_000..15_000).contains(&top), "volume {top}");
            // Il finit en silence : pas de claquement.
            assert!(v[v.len() - 50..].iter().all(|x| x.abs() < 40));
            if let Ok(d) = std::env::var("ZONSHOT_SON") {
                std::fs::write(format!("{d}/{}.wav", w.as_ptr() as usize == CLIP.as_ptr() as usize), w).unwrap();
            }
        }
    }
}
