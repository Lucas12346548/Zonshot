//! Petits sons joués quand un clip ou une vidéo est enregistré. Ils sont calculés ici : aucun fichier à livrer.
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

const HZ: usize = 48_000;
pub const NAMES: [&str; 4] = ["Doux", "Cristal", "Bulle", "Grave"];

/// Joue le son `kind` (1 pour le premier, 0 pour aucun). Une vidéo sonne un peu plus bas qu'un clip.
pub fn play(kind: u8, clip: bool) {
    static MADE: [OnceLock<Vec<u8>>; NAMES.len() * 2] = [const { OnceLock::new() }; NAMES.len() * 2];
    let Some(k) = (kind as usize).checked_sub(1).filter(|k| *k < NAMES.len()) else { return };
    let w: &'static [u8] = MADE[k * 2 + clip as usize].get_or_init(|| wav(&make(k, clip)));
    // SAFETY : le tampon vit aussi longtemps que le programme, comme SND_ASYNC le demande.
    unsafe {
        let _ = PlaySoundW(PCWSTR(w.as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

/// Une note : hauteur au départ et à l'arrivée, moment, force, vitesse d'extinction, et harmoniques
/// (rapport, force, extinction plus rapide).
struct Note {
    from: f32,
    to: f32,
    at: f32,
    amp: f32,
    fall: f32,
    parts: &'static [(f32, f32, f32)],
}

/// Lame de bois : une fondamentale ronde, et un éclat qui disparaît aussitôt.
const WOOD: &[(f32, f32, f32)] = &[(1.0, 1.0, 1.0), (2.0, 0.10, 1.6), (3.93, 0.16, 4.5)];
const GLASS: &[(f32, f32, f32)] = &[(1.0, 1.0, 1.0), (2.01, 0.28, 1.5), (3.02, 0.10, 2.6)];
const PURE: &[(f32, f32, f32)] = &[(1.0, 1.0, 1.0)];

fn notes(k: usize) -> Vec<Note> {
    let n = |f: f32, at: f32, amp: f32, fall: f32, parts| Note { from: f, to: f, at, amp, fall, parts };
    match k {
        // Mi puis si, une quinte : elle sonne posée, sans insister.
        0 => vec![n(329.63, 0.0, 0.35, 9.0, PURE), n(659.26, 0.0, 0.62, 8.5, WOOD), n(987.77, 0.095, 0.72, 6.5, WOOD)],
        // Accord de la majeur égrené.
        1 => vec![n(880.0, 0.0, 0.42, 6.5, GLASS), n(1108.73, 0.055, 0.42, 6.0, GLASS), n(1318.51, 0.11, 0.50, 4.8, GLASS)],
        2 => vec![
            Note { from: 300.0, to: 620.0, at: 0.0, amp: 0.75, fall: 17.0, parts: PURE },
            Note { from: 480.0, to: 990.0, at: 0.095, amp: 0.80, fall: 14.0, parts: PURE },
        ],
        _ => vec![
            Note { from: 150.0, to: 62.0, at: 0.0, amp: 0.95, fall: 13.0, parts: PURE },
            n(293.66, 0.02, 0.42, 7.0, WOOD),
            n(440.0, 0.11, 0.55, 5.5, WOOD),
        ],
    }
}

/// Le son en stéréo, gauche et droite mêlées.
fn make(k: usize, clip: bool) -> Vec<f32> {
    use std::f32::consts::TAU;
    let n = HZ * 13 / 10;
    let tune = if clip { 1.0 } else { 0.84 };
    let mut dry = vec![0.0f32; n];
    for v in notes(k) {
        for (ratio, amp, fast) in v.parts {
            let mut phase = 0.0f32;
            for (i, s) in dry.iter_mut().enumerate().skip((v.at * HZ as f32) as usize) {
                let u = i as f32 / HZ as f32 - v.at;
                // La hauteur glisse en 70 ms.
                let f = v.to + (v.from - v.to) * (-u * 42.0).exp();
                phase = (phase + TAU * f * ratio * tune / HZ as f32) % TAU;
                let rise = 0.5 - 0.5 * (std::f32::consts::PI * (u / 0.005).min(1.0)).cos();
                *s += phase.sin() * v.amp * amp * rise * (-u * v.fall * fast).exp();
            }
        }
    }
    // Une petite pièce : des retours serrés, plus sourds à chaque passage, différents à gauche et à droite.
    let room = |delays: [usize; 4]| {
        let mut wet = vec![0.0f32; n];
        for d in delays {
            let (mut line, mut low) = (vec![0.0f32; n], 0.0f32);
            for i in 0..n {
                let back = if i >= d { line[i - d] } else { 0.0 };
                low += (back - low) * 0.35;
                line[i] = dry[i] + low * 0.62;
                wet[i] += (line[i] - dry[i]) * 0.25;
            }
        }
        wet
    };
    let (l, r) = (room([1427, 1789, 2131, 2473]), room([1511, 1693, 2239, 2371]));
    let mut out: Vec<f32> = (0..n).flat_map(|i| [dry[i] + l[i] * 0.55, dry[i] + r[i] * 0.55]).collect();
    let top = out.iter().fold(1e-6f32, |a, x| a.max(x.abs()));
    let fade = 0.12 * HZ as f32;
    for (i, x) in out.iter_mut().enumerate() {
        *x *= 0.34 / top * ((n - i / 2) as f32 / fade).min(1.0);
    }
    out
}

fn wav(v: &[f32]) -> Vec<u8> {
    let (len, hz) = (v.len() as u32 * 2, HZ as u32);
    let mut o = Vec::with_capacity(44 + len as usize);
    o.extend(b"RIFF");
    o.extend((36 + len).to_le_bytes());
    o.extend(b"WAVEfmt ");
    o.extend(16u32.to_le_bytes());
    o.extend([1u16, 2].iter().flat_map(|x| x.to_le_bytes()));
    o.extend([hz, hz * 4].iter().flat_map(|x| x.to_le_bytes()));
    o.extend([4u16, 16].iter().flat_map(|x| x.to_le_bytes()));
    o.extend(b"data");
    o.extend(len.to_le_bytes());
    v.iter().for_each(|x| o.extend(((x * 32767.0) as i16).to_le_bytes()));
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sons_propres() {
        for k in 0..NAMES.len() {
            for clip in [false, true] {
                let w = wav(&make(k, clip));
                assert_eq!(w.len(), 44 + u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize);
                let v: Vec<i32> = w[44..].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as i32).collect();
                let top = v.iter().map(|x| x.abs()).max().unwrap();
                assert!((9_000..13_000).contains(&top), "{} : volume {top}", NAMES[k]);
                // Il commence et finit en silence : pas de claquement.
                assert!(v[..8].iter().chain(&v[v.len() - 60..]).all(|x| x.abs() < 60), "{}", NAMES[k]);
                if let Ok(d) = std::env::var("ZONSHOT_SON") {
                    std::fs::write(format!("{d}/{}-{}.wav", NAMES[k], if clip { "clip" } else { "video" }), w).unwrap();
                }
            }
        }
        // Un numéro inconnu ne joue rien.
        play(0, true);
        play(200, true);
    }
}
