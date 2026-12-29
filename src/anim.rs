//! GIF animés : écriture image par image pendant le film, et lecture dans la visionneuse.
//!
//! Rien n'est gardé en mémoire à part la dernière image : la durée du film ne change pas la RAM.
use std::io::{BufReader, Write};
use std::path::Path;

/// Écart par couleur en dessous duquel un pixel est considéré comme inchangé.
const SAME: i32 = 3;
/// Dernière place de la palette : « ce pixel n'a pas changé ».
const COLORS: usize = 255;

pub struct Film<W: Write> {
    out: gif::Encoder<W>,
    w: usize,
    h: usize,
    /// Couleurs déjà écrites. La comparaison se fait avec elles, pour que de petits écarts ne s'accumulent pas.
    last: Vec<u32>,
    /// Image prête, dont la durée n'est connue qu'à la suivante.
    held: Option<gif::Frame<'static>>,
    /// Centièmes de seconde déjà écrits.
    done: u64,
    pub frames: u32,
}

fn rgb(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

fn close(a: u32, b: u32) -> bool {
    let (a, b) = (rgb(a), rgb(b));
    (0..3).all(|i| (a[i] as i32 - b[i] as i32).abs() <= SAME)
}

impl<W: Write> Film<W> {
    pub fn new(w: W, width: u16, height: u16) -> Option<Film<W>> {
        let mut out = gif::Encoder::new(w, width, height, &[]).ok()?;
        out.set_repeat(gif::Repeat::Infinite).ok()?;
        Some(Film { out, w: width as usize, h: height as usize, last: Vec::new(), held: None, done: 0, frames: 0 })
    }

    /// Ajoute l'image vue à `ms` millisecondes du début. Une image identique allonge seulement la précédente.
    pub fn add(&mut self, px: &[u32], ms: u64) -> Result<(), String> {
        let first = self.last.is_empty();
        let mut b = (self.w, self.h, 0, 0);
        if first {
            b = (0, 0, self.w, self.h);
        } else {
            for (y, (n, o)) in px.chunks_exact(self.w).zip(self.last.chunks_exact(self.w)).enumerate() {
                if n == o {
                    continue;
                }
                let Some(l) = n.iter().zip(o).position(|(a, b)| !close(*a, *b)) else { continue };
                let r = n.iter().zip(o).rposition(|(a, b)| !close(*a, *b)).unwrap();
                b = (b.0.min(l), b.1.min(y), b.2.max(r + 1), y + 1);
            }
        }
        if b.0 >= b.2 {
            return Ok(());
        }
        self.flush(ms)?;
        let (bw, bh) = (b.2 - b.0, b.3 - b.1);
        // Couleurs de la zone changée, ou `None` pour un pixel inchangé.
        let changed = |i: usize| first || !close(px[i], self.last[i]);
        let at = |x: usize, y: usize| (b.1 + y) * self.w + b.0 + x;
        let mut idx = vec![COLORS as u8; bw * bh];
        let mut pal: Vec<u8> = Vec::with_capacity(768);
        if !exact(px, bw, bh, at, changed, &mut idx, &mut pal) {
            reduce(px, self.w, (bw, bh), at, changed, &mut idx, &mut pal);
        }
        pal.resize(768, 0);
        if first {
            self.last = px.to_vec();
        } else {
            for y in b.1..b.3 {
                for i in y * self.w + b.0..y * self.w + b.2 {
                    if !close(px[i], self.last[i]) {
                        self.last[i] = px[i];
                    }
                }
            }
        }
        self.held = Some(gif::Frame {
            left: b.0 as u16,
            top: b.1 as u16,
            width: bw as u16,
            height: bh as u16,
            dispose: gif::DisposalMethod::Keep,
            transparent: Some(COLORS as u8),
            palette: Some(pal),
            buffer: idx.into(),
            ..Default::default()
        });
        Ok(())
    }

    fn flush(&mut self, ms: u64) -> Result<(), String> {
        let Some(mut f) = self.held.take() else { return Ok(()) };
        // Les lecteurs ralentissent les images de moins de 2 centièmes.
        let n = (ms / 10).saturating_sub(self.done).clamp(2, 60_000);
        f.delay = n as u16;
        self.done += n;
        self.frames += 1;
        self.out.write_frame(&f).map_err(|_| "Le disque est plein ou le dossier est protégé.".to_string())
    }

    pub fn finish(mut self, ms: u64) -> Result<u32, String> {
        self.flush(ms)?;
        let n = self.frames;
        let mut w = self.out.into_inner().map_err(|_| "Le disque est plein.".to_string())?;
        w.flush().map_err(|e| crate::sys::why(&e))?;
        Ok(n)
    }
}

/// 255 couleurs ou moins : elles sont gardées telles quelles.
fn exact(px: &[u32], bw: usize, bh: usize, at: impl Fn(usize, usize) -> usize, changed: impl Fn(usize) -> bool, idx: &mut [u8], pal: &mut Vec<u8>) -> bool {
    let mut table = [(u32::MAX, 0u8); 1024];
    let mut n = 0usize;
    for y in 0..bh {
        for x in 0..bw {
            let i = at(x, y);
            if !changed(i) {
                continue;
            }
            let c = px[i] & 0xFF_FFFF;
            let mut k = (c.wrapping_mul(0x9E37_79B1) >> 22) as usize;
            while table[k].0 != u32::MAX && table[k].0 != c {
                k = (k + 1) & 1023;
            }
            if table[k].0 == u32::MAX {
                if n == COLORS {
                    pal.clear();
                    return false;
                }
                table[k] = (c, n as u8);
                pal.extend_from_slice(&rgb(c));
                n += 1;
            }
            idx[y * bw + x] = table[k].1;
        }
    }
    true
}

#[derive(Clone, Copy, Default)]
struct Bin {
    n: u32,
    s: [u32; 3],
}

/// Choisit les 255 meilleures couleurs par coupes successives, puis les applique avec une trame légère.
fn reduce(px: &[u32], w0: usize, (bw, bh): (usize, usize), at: impl Fn(usize, usize) -> usize, changed: impl Fn(usize) -> bool, idx: &mut [u8], pal: &mut Vec<u8>) {
    let key = |c: [u8; 3]| (c[0] as usize >> 3) << 10 | (c[1] as usize >> 3) << 5 | c[2] as usize >> 3;
    let mut bins = vec![Bin::default(); 1 << 15];
    for y in 0..bh {
        for x in 0..bw {
            let i = at(x, y);
            if changed(i) {
                let c = rgb(px[i]);
                let b = &mut bins[key(c)];
                b.n += 1;
                (0..3).for_each(|k| b.s[k] += c[k] as u32);
            }
        }
    }
    let part = |k: usize, ch: usize| (k >> (10 - ch * 5) & 31) as u32;
    let mut all: Vec<u16> = (0..bins.len()).filter(|k| bins[*k].n > 0).map(|k| k as u16).collect();
    // Boîtes : début, fin, axe le plus étendu, et ce que coûte la boîte si on ne la coupe pas.
    let weigh = |v: &[u16]| {
        let (mut lo, mut hi, mut n) = ([31u32; 3], [0u32; 3], 0u64);
        for k in v {
            n += bins[*k as usize].n as u64;
            for ch in 0..3 {
                let p = part(*k as usize, ch);
                lo[ch] = lo[ch].min(p);
                hi[ch] = hi[ch].max(p);
            }
        }
        let axis = (0..3).max_by_key(|c| (hi[*c] - lo[*c]) * [3, 4, 2][*c]).unwrap();
        let span = (hi[axis] - lo[axis]) as f64;
        (axis, span * (n as f64).sqrt())
    };
    let mut boxes = vec![(0usize, all.len(), weigh(&all))];
    while boxes.len() < COLORS {
        let Some(j) = (0..boxes.len()).filter(|j| boxes[*j].2 .1 > 0.0).max_by(|a, b| boxes[*a].2 .1.total_cmp(&boxes[*b].2 .1)) else { break };
        let (s, e, (axis, _)) = boxes[j];
        let v = &mut all[s..e];
        v.sort_unstable_by_key(|k| part(*k as usize, axis));
        let half: u64 = v.iter().map(|k| bins[*k as usize].n as u64).sum::<u64>() / 2;
        let (mut m, mut sum) = (0, 0u64);
        while m < v.len() - 1 && sum + (bins[v[m] as usize].n as u64) <= half {
            sum += bins[v[m] as usize].n as u64;
            m += 1;
        }
        let m = m.max(1);
        boxes[j] = (s, s + m, weigh(&all[s..s + m]));
        boxes.push((s + m, e, weigh(&all[s + m..e])));
    }
    let mut lut = vec![u8::MAX; 1 << 15];
    for (i, (s, e, _)) in boxes.iter().enumerate() {
        let mut t = Bin::default();
        let mut sum = [0u64; 3];
        for k in &all[*s..*e] {
            let b = bins[*k as usize];
            t.n += b.n;
            (0..3).for_each(|c| sum[c] += b.s[c] as u64);
            lut[*k as usize] = i as u8;
        }
        (0..3).for_each(|c| pal.push((sum[c] / t.n.max(1) as u64) as u8));
    }
    let near = |c: [u8; 3]| {
        let d = |p: &[u8]| (0..3).map(|k| (p[k] as i32 - c[k] as i32).pow(2) * [3, 4, 2][k]).sum::<i32>();
        pal.chunks_exact(3).enumerate().min_by_key(|(_, p)| d(p)).map_or(0, |(i, _)| i as u8)
    };
    // Trame fixe : elle adoucit les dégradés sans scintiller d'une image à l'autre.
    const TRAME: [i32; 16] = [-4, 0, -3, 1, 2, -2, 3, -1, -3, 1, -4, 0, 3, -1, 2, -2];
    for y in 0..bh {
        for x in 0..bw {
            let i = at(x, y);
            if changed(i) {
                let t = TRAME[(i / w0 & 3) * 4 + (i % w0 & 3)];
                let c = rgb(px[i]).map(|v| (v as i32 + t).clamp(0, 255) as u8);
                let k = key(c);
                if lut[k] == u8::MAX {
                    lut[k] = near(c);
                }
                idx[y * bw + x] = lut[k];
            }
        }
    }
}

// ------------------------------------------------------------------ lecture

type Dec = gif::Decoder<BufReader<std::fs::File>>;

fn open(p: &Path, skip: bool) -> Option<Dec> {
    let mut o = gif::DecodeOptions::new();
    o.set_color_output(gif::ColorOutput::RGBA);
    o.set_memory_limit(gif::MemoryLimit::Bytes(std::num::NonZeroU64::new(64 << 20)?));
    o.skip_frame_decoding(skip);
    o.read_info(BufReader::new(std::fs::File::open(p).ok()?)).ok()
}

/// `true` si le fichier est un GIF d'au moins deux images.
pub fn moves(p: &Path) -> bool {
    if crate::format::head(p) != Some(crate::format::Format::Gif) {
        return false;
    }
    let Some(mut d) = open(p, true) else { return false };
    (0..2).all(|_| matches!(d.next_frame_info(), Ok(Some(_))))
}

/// Là où le GIF se dessine. Une zone : gauche, haut, largeur, hauteur.
pub trait Sheet {
    fn begin(&mut self) {}
    fn clear(&mut self, at: [u32; 4]);
    fn save(&mut self, at: [u32; 4]);
    fn restore(&mut self, at: [u32; 4]);
    /// Nombre de lignes acceptées à la fois.
    fn lines(&self) -> usize;
    /// Pixels bleu, vert, rouge, opacité. Un pixel transparent laisse voir l'image précédente.
    fn rows(&mut self, at: [u32; 4], px: &[u8]);
    fn end(&mut self) {}
}

/// Lit un GIF par bandes de quelques lignes : aucune image entière n'est en mémoire.
pub struct Player {
    path: std::path::PathBuf,
    dec: Dec,
    pub w: u32,
    pub h: u32,
    undo: Option<(gif::DisposalMethod, [u32; 4])>,
    next: std::time::Instant,
    bad: u8,
    /// Tampon de lecture réutilisé d'une image à l'autre, jamais réalloué.
    buf: Vec<u8>,
}

impl Player {
    pub fn open(p: &Path) -> Option<Player> {
        if !moves(p) {
            return None;
        }
        let dec = open(p, false)?;
        let (w, h) = (dec.width() as u32, dec.height() as u32);
        if w == 0 || h == 0 || w as u64 * h as u64 > 8_000_000 {
            return None;
        }
        Some(Player { path: p.to_path_buf(), dec, w, h, undo: None, next: std::time::Instant::now(), bad: 0, buf: Vec::new() })
    }

    /// Attente avant l'image suivante, en ms.
    pub fn wait(&self) -> u32 {
        self.next.saturating_duration_since(std::time::Instant::now()).as_millis() as u32
    }

    /// Passe à l'image suivante si c'est le moment. `true` si `on` a changé.
    pub fn step(&mut self, on: &mut impl Sheet) -> bool {
        if self.wait() > 0 || self.bad > 1 {
            return false;
        }
        // Fin, ou fichier abîmé : on repart du début, mais pas sans fin sur un fichier illisible.
        let mut fresh = false;
        while !matches!(self.dec.next_frame_info(), Ok(Some(_))) {
            self.bad += 1;
            if self.bad > 1 {
                return false;
            }
            let Some(d) = open(&self.path, false) else { return false };
            self.dec = d;
            fresh = true;
        }
        let Some(f) = self.dec.current_frame_info() else { return false };
        let (left, top) = ((f.left as u32).min(self.w), (f.top as u32).min(self.h));
        let (fw, fh) = (f.width as usize, f.height as usize);
        let at = [left, top, (fw as u32).min(self.w - left), (fh as u32).min(self.h - top)];
        let (dispose, delay, mixed) = (f.dispose, f.delay, f.interlaced);
        let seen = at[2] > 0 && at[3] > 0;

        on.begin();
        if fresh {
            self.undo = None;
            on.clear([0, 0, self.w, self.h]);
        }
        match self.undo.take() {
            Some((gif::DisposalMethod::Previous, at)) => on.restore(at),
            Some((_, at)) => on.clear(at),
            None => {}
        }
        if seen && matches!(dispose, gif::DisposalMethod::Previous | gif::DisposalMethod::Background) {
            if dispose == gif::DisposalMethod::Previous {
                on.save(at);
            }
            self.undo = Some((dispose, at));
        }
        // Un GIF entrelacé donne ses lignes dans le désordre : lui seul est lu en entier.
        let step = if mixed { fh } else { on.lines().min(fh) };
        let (n, w) = (on.lines(), at[2] as usize);
        // Tampon réutilisé : on le sort du lecteur, il ne grandit qu'au besoin.
        let mut buf = std::mem::take(&mut self.buf);
        let need = fw * step * 4;
        if buf.len() < need {
            buf.resize(need, 0);
        }
        let mut y = 0;
        let mut ok = true;
        while ok && y < fh && fw > 0 {
            let h = step.min(fh - y);
            let part = &mut buf[..fw * h * 4];
            ok = if mixed { self.dec.read_into_buffer(part).is_ok() } else { matches!(self.dec.fill_buffer(part), Ok(true)) };
            if ok && seen {
                for i in 0..fw * h {
                    let c = &mut part[i * 4..i * 4 + 4];
                    if c[3] == 0 {
                        c.fill(0);
                    } else {
                        c.swap(0, 2);
                    }
                }
                if w < fw {
                    (0..h).for_each(|l| part.copy_within(l * fw * 4..(l * fw + w) * 4, l * w * 4));
                }
                for (i, b) in part[..w * h * 4].chunks(w * n * 4).enumerate() {
                    let t = (y + i * n) as u32;
                    if t < at[3] {
                        let h = ((b.len() / 4 / w) as u32).min(at[3] - t);
                        on.rows([left, top + t, at[2], h], &b[..w * h as usize * 4]);
                    }
                }
            }
            y += h;
        }
        self.buf = buf; // on le remet pour la prochaine image
        on.end();
        if ok {
            self.bad = 0;
        } else {
            self.bad += 1;
        }
        // Comme les navigateurs : une durée absente vaut 100 ms.
        let ms = if delay < 2 { 100 } else { delay as u64 * 10 };
        self.next = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feuille en mémoire, pour comparer.
    struct Mem(usize, Vec<u8>, Vec<u8>);
    impl Mem {
        fn new(pl: &Player) -> Mem {
            Mem(pl.w as usize, vec![0; (pl.w * pl.h * 4) as usize], Vec::new())
        }
        fn each(&mut self, [x, y, w, h]: [u32; 4], mut f: impl FnMut(usize, &mut [u8])) {
            for l in 0..h as usize {
                let i = ((y as usize + l) * self.0 + x as usize) * 4;
                f(l * w as usize * 4, &mut self.1[i..i + w as usize * 4]);
            }
        }
    }
    impl Sheet for Mem {
        fn clear(&mut self, at: [u32; 4]) {
            self.each(at, |_, d| d.fill(0));
        }
        fn save(&mut self, at: [u32; 4]) {
            let mut v = Vec::new();
            self.each(at, |_, d| v.extend_from_slice(d));
            self.2 = v;
        }
        fn restore(&mut self, at: [u32; 4]) {
            let v = std::mem::take(&mut self.2);
            self.each(at, |i, d| d.copy_from_slice(&v[i..i + d.len()]));
        }
        fn lines(&self) -> usize {
            7
        }
        fn rows(&mut self, at: [u32; 4], px: &[u8]) {
            assert_eq!(px.len(), (at[2] * at[3] * 4) as usize);
            self.each(at, |i, d| {
                let n = d.len();
                for (o, c) in d.chunks_exact_mut(4).zip(px[i..i + n].chunks_exact(4)) {
                    if c[3] != 0 {
                        o.copy_from_slice(c);
                    }
                }
            });
        }
    }

    fn dir() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("zg{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn what_is_filmed_is_what_plays() {
        let (w, h) = (97usize, 61usize);
        let p = dir().join("film.gif");
        // Peu de couleurs : l'image relue doit être exacte.
        let scene = |n: usize| -> Vec<u32> {
            (0..w * h).map(|i| {
                let (x, y) = (i % w, i / w);
                if x >= n * 7 && x < n * 7 + 12 && (20..40).contains(&y) { 0xFF2040 } else { 0x102030 + (y as u32 / 8) * 0x080808 }
            }).collect()
        };
        let mut f = Film::new(std::fs::File::create(&p).unwrap(), w as u16, h as u16).unwrap();
        for n in 0..10 {
            f.add(&scene(n), n as u64 * 100).unwrap();
            // Image identique : rien de plus dans le fichier.
            f.add(&scene(n), n as u64 * 100 + 50).unwrap();
        }
        assert_eq!(f.finish(1000).unwrap(), 10);
        assert!(moves(&p));
        assert_eq!(crate::format::dims(&p), Some((w as u32, h as u32)));
        let mut pl = Player::open(&p).unwrap();
        let mut on = Mem::new(&pl);
        for n in (0..10).chain(0..3) {
            pl.next = std::time::Instant::now();
            assert!(pl.step(&mut on));
            assert!((90..=100).contains(&pl.wait()));
            let got: Vec<u32> = on.1.chunks(4).map(|c| (c[2] as u32) << 16 | (c[1] as u32) << 8 | c[0] as u32).collect();
            assert!(got == scene(n), "image {n}");
        }
        std::fs::remove_file(p).unwrap();
    }

    /// Zones effacées, zones rendues, et lignes dans le désordre.
    #[test]
    fn every_kind_of_frame() {
        let p = dir().join("sortes.gif");
        for mixed in [false, true] {
            let mut e = gif::Encoder::new(std::fs::File::create(&p).unwrap(), 40, 30, &[9, 9, 9, 200, 0, 0, 0, 200, 0, 0, 0, 200]).unwrap();
            let mut put = |x, y, w: u16, h: u16, dispose, c: &dyn Fn(usize) -> u8| {
                let mut b: Vec<u8> = (0..h as usize).flat_map(|l| vec![c(l); w as usize]).collect();
                if mixed {
                    let order = (0..h as usize).step_by(8).chain((4..h as usize).step_by(8)).chain((2..h as usize).step_by(4)).chain((1..h as usize).step_by(2));
                    b = order.flat_map(|l| vec![c(l); w as usize]).collect();
                }
                e.write_frame(&gif::Frame { left: x, top: y, width: w, height: h, dispose, interlaced: mixed, delay: 5, buffer: b.into(), ..Default::default() }).unwrap();
            };
            put(0, 0, 40, 30, gif::DisposalMethod::Keep, &|l| (l % 3) as u8);
            put(5, 5, 10, 20, gif::DisposalMethod::Previous, &|_| 3);
            put(20, 3, 10, 10, gif::DisposalMethod::Background, &|_| 1);
            put(0, 0, 1, 1, gif::DisposalMethod::Keep, &|_| 0);
            drop(e);
            let mut pl = Player::open(&p).unwrap();
            let mut on = Mem::new(&pl);
            let at = |on: &Mem, x: usize, y: usize| { let i = (y * 40 + x) * 4; [on.1[i + 2], on.1[i + 1], on.1[i], on.1[i + 3]] };
            let mut go = |on: &mut Mem| { pl.next = std::time::Instant::now(); assert!(pl.step(on)) };
            let line = |y: usize| [[9, 9, 9, 255], [200, 0, 0, 255], [0, 200, 0, 255]][y % 3];
            for tour in 0..2 {
                go(&mut on);
                assert!((0..30).all(|y| at(&on, 7, y) == line(y) && at(&on, 39, y) == line(y)), "{mixed} {tour}");
                go(&mut on);
                assert_eq!((at(&on, 7, 10), at(&on, 4, 10)), ([0, 0, 200, 255], line(10)));
                go(&mut on);
                assert_eq!((at(&on, 7, 10), at(&on, 7, 24), at(&on, 25, 5)), (line(10), line(24), [200, 0, 0, 255]));
                go(&mut on);
                assert_eq!((at(&on, 25, 5), at(&on, 25, 14)), ([0; 4], line(14)));
            }
        }
        std::fs::remove_file(p).unwrap();
    }

    #[test]
    fn busy_scenes_stay_close() {
        let (w, h) = (160usize, 90usize);
        let p = dir().join("jeu.gif");
        let scene = |n: u32| -> Vec<u32> {
            (0..(w * h) as u32).map(|i| {
                let (x, y) = (i % w as u32, i / w as u32);
                ((x + n * 3) % 256) << 16 | ((y * 2 + x / 2) % 256) << 8 | ((x * y / 40 + n) % 256)
            }).collect()
        };
        let mut f = Film::new(std::fs::File::create(&p).unwrap(), w as u16, h as u16).unwrap();
        (0..5).for_each(|n| f.add(&scene(n), n as u64 * 66).unwrap());
        f.finish(400).unwrap();
        let mut pl = Player::open(&p).unwrap();
        let mut on = Mem::new(&pl);
        for n in 0..5 {
            pl.next = std::time::Instant::now();
            pl.step(&mut on);
            let e: u64 = on.1.chunks(4).zip(scene(n)).map(|(c, s)| (c[2].abs_diff((s >> 16) as u8) as u64) + (c[1].abs_diff((s >> 8) as u8) as u64) + (c[0].abs_diff(s as u8) as u64)).sum();
            let mean = e as f64 / (w * h * 3) as f64;
            assert!(mean < 9.0, "écart moyen {mean}");
        }
        std::fs::remove_file(p).unwrap();
    }

    #[test]
    fn damaged_gifs_never_crash() {
        let p = dir().join("abime.gif");
        let mut good = Vec::new();
        let mut f = Film::new(&mut good, 30, 20).unwrap();
        (0..4u32).for_each(|n| f.add(&(0..600).map(|i| i * 0x10203 + n * 0x404040).collect::<Vec<_>>(), n as u64 * 50).unwrap());
        f.finish(200).unwrap();
        let mut s = 5u64;
        let mut rnd = move |n: usize| { s ^= s << 13; s ^= s >> 7; s ^= s << 17; (s % n.max(1) as u64) as usize };
        for _ in 0..1500 {
            let mut b = good.clone();
            (0..1 + rnd(8)).for_each(|_| { let i = rnd(b.len()); b[i] = rnd(256) as u8 });
            if rnd(4) == 0 { b.truncate(rnd(b.len())) }
            std::fs::write(&p, &b).unwrap();
            if let Some(mut pl) = Player::open(&p) {
                let mut on = Mem::new(&pl);
                for _ in 0..12 {
                    pl.next = std::time::Instant::now();
                    pl.step(&mut on);
                }
            }
        }
        std::fs::remove_file(p).unwrap();
    }

    /// Une minute à 15 images par seconde doit tenir en temps réel.
    #[test]
    fn fast_enough() {
        let (w, h) = (800usize, 450usize);
        let scene = |n: u32| -> Vec<u32> { (0..(w * h) as u32).map(|i| { let (x, y) = (i % 800, i / 800); ((x / 4 + n) & 255) << 16 | ((y / 2 + n * 2) & 255) << 8 | (((x ^ y) / 3 + n) & 255) }).collect() };
        let v: Vec<_> = (0..12).map(scene).collect();
        let mut f = Film::new(std::io::sink(), w as u16, h as u16).unwrap();
        let t = std::time::Instant::now();
        v.iter().enumerate().for_each(|(n, s)| f.add(s, n as u64 * 66).unwrap());
        println!("{:?} par image 800x450 entièrement changée", t.elapsed() / 12);
    }
}
