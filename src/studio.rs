//! Interface du mini monteur. Aperçu par le lecteur mpv, timeline à segments,
//! couper à la tête de lecture, supprimer un morceau, undo/redo, choix du
//! format, séparer le son, exporter. Le moteur (coupe, recollage, recadrage,
//! encodage GPU) est dans `monteur`.
use crate::app::App;
use crate::gfx::*;
use crate::monteur::{self, Fmt};
use crate::player::Player;
use crate::ui::*;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::Instant;
use windows::Win32::Foundation::RECT;

const FORMATS: [(Fmt, &str); 5] = [
    (Fmt::Original, "Original"),
    (Fmt::Landscape, "16:9"),
    (Fmt::Square, "1:1"),
    (Fmt::Portrait, "4:5"),
    (Fmt::Short, "9:16"),
];

/// Le rectangle au format voulu, centré et au plus grand dans `outer`. Sans
/// format (Original), on remplit tout `outer`.
fn fit(outer: R, aspect: Option<(u32, u32)>) -> R {
    match aspect {
        None => outer,
        Some((aw, ah)) => {
            let ar = aw as f32 / ah as f32;
            let (w, h) = if ar > outer.w / outer.h { (outer.w, outer.w / ar) } else { (outer.h * ar, outer.h) };
            r(outer.x + (outer.w - w) / 2.0, outer.y + (outer.h - h) / 2.0, w, h)
        }
    }
}

enum Done {
    Ok(String),
    Err(String),
}

struct Job {
    rx: Receiver<Done>,
}

pub struct Studio {
    pub src: PathBuf,
    pub dur: f64,
    player: Option<Player>,
    tried: bool,
    pos: f64,
    scrub: Option<f64>,
    hold: Option<f64>,
    hold_age: u8,
    playing: bool,
    cuts: Vec<f64>,
    keep: Vec<bool>,
    sel: usize,
    fmt: Fmt,
    undo: Vec<(Vec<f64>, Vec<bool>)>,
    redo: Vec<(Vec<f64>, Vec<bool>)>,
    job: Option<Job>,
    msg: Option<(String, bool, Instant)>,
    pub t0: Instant,
    pub closing: Option<Instant>,
}

impl Studio {
    pub fn new(src: PathBuf, dur: f64) -> Studio {
        Studio {
            src,
            dur: dur.max(0.1),
            player: None,
            tried: false,
            pos: 0.0,
            scrub: None,
            hold: None,
            hold_age: 0,
            playing: false,
            cuts: Vec::new(),
            keep: vec![true],
            sel: 0,
            fmt: Fmt::Original,
            undo: Vec::new(),
            redo: Vec::new(),
            job: None,
            msg: None,
            t0: Instant::now(),
            closing: None,
        }
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn drop_player(&mut self) {
        self.player = None;
        self.tried = false;
    }

    fn segs(&self) -> usize {
        self.cuts.len() + 1
    }

    fn bounds(&self) -> Vec<f64> {
        let mut b = Vec::with_capacity(self.cuts.len() + 2);
        b.push(0.0);
        b.extend(self.cuts.iter().copied());
        b.push(self.dur);
        b
    }

    fn seg_at(&self, t: f64) -> usize {
        let b = self.bounds();
        (0..self.segs()).find(|&i| t >= b[i] && t < b[i + 1]).unwrap_or(self.segs() - 1)
    }

    fn snap(&mut self) {
        self.undo.push((self.cuts.clone(), self.keep.clone()));
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn cut_here(&mut self) {
        let t = self.pos;
        let eps = (self.dur * 0.01).max(0.05);
        if t <= eps || t >= self.dur - eps || self.cuts.iter().any(|c| (c - t).abs() < eps) {
            return;
        }
        self.snap();
        let i = self.seg_at(t);
        self.cuts.push(t);
        self.cuts.sort_by(|a, b| a.partial_cmp(b).unwrap());
        self.keep.insert(i, self.keep[i]);
        self.sel = i;
    }

    fn delete_sel(&mut self) {
        if self.keep.iter().filter(|k| **k).count() <= 1 || !self.keep[self.sel] {
            return;
        }
        self.snap();
        self.keep[self.sel] = false;
    }

    fn undo(&mut self) {
        if let Some((c, k)) = self.undo.pop() {
            self.redo.push((self.cuts.clone(), self.keep.clone()));
            self.cuts = c;
            self.keep = k;
            self.sel = self.sel.min(self.segs() - 1);
        }
    }

    fn redo(&mut self) {
        if let Some((c, k)) = self.redo.pop() {
            self.undo.push((self.cuts.clone(), self.keep.clone()));
            self.cuts = c;
            self.keep = k;
            self.sel = self.sel.min(self.segs() - 1);
        }
    }

    /// Les morceaux gardés, dans l'ordre, les voisins collés recollés en un seul.
    fn ranges(&self) -> Vec<(f64, f64)> {
        let b = self.bounds();
        let mut out: Vec<(f64, f64)> = Vec::new();
        for i in 0..self.segs() {
            if !self.keep[i] {
                continue;
            }
            match out.last_mut() {
                Some(last) if (last.1 - b[i]).abs() < 1e-3 => last.1 = b[i + 1],
                _ => out.push((b[i], b[i + 1])),
            }
        }
        out
    }

    fn say(&mut self, text: &str, err: bool) {
        self.msg = Some((text.to_string(), err, Instant::now()));
    }
}

fn spawn(src: PathBuf, fmt: Option<Fmt>, ranges: Vec<(f64, f64)>) -> Job {
    let (tx, rx) = std::sync::mpsc::channel();
    crate::worker::spawn(move || {
        let done = match crate::ffmpeg::ensure() {
            Ok(ff) => match fmt {
                // Export d'un montage.
                Some(f) => match monteur::make(&ff, &src, &ranges, f) {
                    Some(p) => Done::Ok(format!("Montage prêt : {}", p.file_name().unwrap_or_default().to_string_lossy())),
                    None => Done::Err("L'export a échoué.".into()),
                },
                // Séparation du son.
                None => match monteur::split(&ff, &src) {
                    Some(_) => Done::Ok("Son séparé : vidéo sans son et fichier audio créés.".into()),
                    None => Done::Err("La séparation a échoué.".into()),
                },
            },
            Err(e) => Done::Err(e),
        };
        let _ = tx.send(done);
    });
    Job { rx }
}

impl App {
    pub fn open_studio(&mut self, src: PathBuf, dur: f64) {
        // Le lecteur plein écran et le monteur ne cohabitent pas.
        self.player = None;
        self.montage = Some(Studio::new(src, dur));
        self.touch();
    }

    pub fn close_studio(&mut self) {
        if let Some(s) = &mut self.montage {
            if s.busy() {
                s.say("Patiente, l'export est en cours.", false);
                return;
            }
            s.closing.get_or_insert(Instant::now());
            s.player = None;
        }
    }

    pub fn studio(&mut self, ui: &mut Ui, p: &mut P, w: f32, h: f32) {
        let Some(mut s) = self.montage.take() else { return };
        let t = match s.closing {
            Some(c) => 1.0 - ui.since(c, 0.0, 160.0),
            None => ui.since(s.t0, 0.0, 220.0),
        };
        if s.closing.is_some() && t <= 0.0 {
            ui.moving = true;
            return;
        }

        // Fin d'un travail de fond.
        if let Some(job) = &s.job {
            if let Ok(done) = job.rx.try_recv() {
                match done {
                    Done::Ok(m) => {
                        s.say(&m, false);
                        self.cmds.push(crate::app::Cmd::Video(crate::clips::Do::Refresh));
                    }
                    Done::Err(m) => s.say(&m, true),
                }
                s.job = None;
            } else {
                ui.moving = true;
            }
        }

        ui.block(r(0.0, 0.0, w, h), id("mo-bg"));
        let k = self.dpi / 96.0;
        let top = 60.0;
        let foot = 214.0;
        let pv = r(0.0, top, w, (h - top - foot).max(0.0));

        // L'aperçu prend la forme du format choisi : on voit tout de suite
        // l'effet d'un bouton de format.
        let frame = fit(pv.grow(-10.0), s.fmt.size());
        let px_rect = |b: R| RECT { left: (b.x * k) as i32, top: (b.y * k) as i32, right: ((b.x + b.w) * k) as i32, bottom: ((b.y + b.h) * k) as i32 };
        // Aperçu : mpv dessine dans une fenêtre fille placée sur la zone d'aperçu.
        if !s.tried && crate::mpv::on_disk() {
            s.tried = true;
            s.player = Player::open(self.hwnd, &s.src, px_rect(frame));
        }
        if let Some(pl) = &s.player {
            pl.place(px_rect(frame));
            let st = pl.state();
            if st.dur > 0.1 {
                s.dur = st.dur;
            }
            s.playing = st.playing;
            // On garde la position voulue tant que la vidéo ne l'a pas rejointe.
            if s.scrub.is_none() {
                if let Some(hld) = s.hold {
                    s.hold_age = s.hold_age.saturating_add(1);
                    if (st.pos - hld).abs() < 0.5 || s.hold_age > 12 {
                        s.hold = None;
                    }
                }
            }
            s.pos = s.scrub.or(s.hold).unwrap_or(st.pos).clamp(0.0, s.dur);
            if st.playing {
                ui.moving = true;
            }
        } else {
            s.pos = s.scrub.unwrap_or(s.pos).clamp(0.0, s.dur);
        }

        p.with(t, |p| {
            p.fill(r(0.0, 0.0, w, h), 0.0, bg());
            // Fond de l'aperçu, sous la fenêtre mpv (visible si pas de lecteur).
            p.fill(pv, 0.0, rgb(0x05070d));
            // Cadre au format choisi, avec ses dimensions, dans le coin de
            // l'aperçu (hors de la fenêtre mpv). Change à chaque format.
            if let Some((fw, fh)) = s.fmt.size() {
                p.stroke(frame, 6.0, 2.0, accent());
                let tag = format!("{} · {fw} × {fh}", s.fmt.label());
                let tw = p.width(&tag, 12.5, 700) + 22.0;
                let tb = r(pv.x + 12.0, pv.y + 12.0, tw, 26.0);
                p.fill(tb, 7.0, accent());
                p.text(&tag, tb, 12.5, 700, Al::M, white());
            }
            if s.player.is_none() {
                p.gray_text(true);
                p.text("Aperçu indisponible. Installe le lecteur vidéo depuis l'onglet Vidéos.", r(pv.x, pv.mid().1 - 14.0, pv.w, 28.0), 15.0, 600, Al::M, soft());
                p.gray_text(false);
            }
            self.studio_top(ui, p, &mut s, w);
            self.studio_island(ui, p, &mut s, w, h, foot);
            self.studio_formats(ui, p, &mut s, w, h, foot);
            self.studio_timeline(ui, p, &mut s, w, h, foot);
            self.studio_msg(p, &mut s, w, h, foot);
        });

        self.studio_keys(ui, &mut s);
        self.montage = Some(s);
    }

    fn studio_top(&mut self, ui: &mut Ui, p: &mut P, s: &mut Studio, w: f32) {
        p.fill(r(0.0, 0.0, w, 60.0), 0.0, side());
        p.fill(r(0.0, 59.0, w, 1.0), 0.0, hair());
        if ui.icon_button(p, id("mo-x"), r(12.0, 11.0, 38.0, 38.0), Ic::Prev, fg(), true) {
            self.close_studio();
        }
        p.icon(Ic::Clapper, (74.0, 30.0), 20.0, accent());
        let name = s.src.file_name().unwrap_or_default().to_string_lossy().into_owned();
        p.text(&name, r(92.0, 9.0, (w - 520.0).max(120.0), 22.0), 14.0, 600, Al::L, fg());
        p.text("Monteur", r(92.0, 30.0, 200.0, 18.0), 12.0, 400, Al::L, soft());

        // Exporter (accent) à droite, Séparer le son (discret) juste avant.
        let busy = s.busy();
        let ex = r(w - 152.0, 11.0, 140.0, 38.0);
        let label = if busy { "Export…" } else { "Exporter" };
        p.with(if busy { 0.5 } else { 1.0 }, |p| {
            if ui.button(p, id("mo-export"), ex, Some(Ic::Down), label, Btn::Main) && !busy {
                let ranges = s.ranges();
                if ranges.is_empty() {
                    s.say("Garde au moins un morceau avant d'exporter.", true);
                } else {
                    s.job = Some(spawn(s.src.clone(), Some(s.fmt), ranges));
                    s.say("Export lancé…", false);
                }
            }
        });
        let sep = r(ex.x - 168.0, 11.0, 160.0, 38.0);
        p.with(if busy { 0.5 } else { 1.0 }, |p| {
            if ui.button(p, id("mo-sep"), sep, Some(Ic::Sound), "Séparer le son", Btn::Plain) && !busy {
                s.job = Some(spawn(s.src.clone(), None, Vec::new()));
                s.say("Séparation du son lancée…", false);
            }
        });
    }

    /// Îlot flottant : undo, ciseaux, lecture, poubelle, redo.
    fn studio_island(&mut self, ui: &mut Ui, p: &mut P, s: &mut Studio, w: f32, h: f32, foot: f32) {
        let y = h - foot + 14.0;
        let bs = 46.0;
        let gap = 10.0;
        let total = bs * 5.0 + gap * 4.0;
        let x0 = (w - total) / 2.0;
        let pill = r(x0 - 16.0, y - 6.0, total + 32.0, bs + 12.0);
        p.shadow(pill, 18.0, 14.0, 0.5);
        p.fill(pill, 18.0, card());
        p.stroke(pill, 18.0, 1.0, hair());

        let slot = |i: usize| r(x0 + i as f32 * (bs + gap), y, bs, bs);
        // Undo
        p.with(if s.undo.is_empty() { 0.35 } else { 1.0 }, |p| {
            if ui.icon_button(p, id("mo-undo"), slot(0), Ic::Undo, fg(), false) && !s.undo.is_empty() {
                s.undo();
            }
        });
        // Ciseaux : couper à la tête de lecture.
        if ui.icon_button(p, id("mo-cut"), slot(1), Ic::Scissors, fg(), false) {
            s.cut_here();
        }
        // Lecture / pause, en accent au centre.
        let pb = slot(2);
        p.fill(pb, bs / 2.0, accent());
        if ui.icon_button(p, id("mo-play"), pb, if s.playing { Ic::Pause } else { Ic::Play }, white(), false) {
            if let Some(pl) = &s.player {
                pl.toggle();
            }
        }
        // Poubelle : supprimer le morceau choisi.
        let can_del = s.keep.get(s.sel) == Some(&true) && s.keep.iter().filter(|x| **x).count() > 1;
        p.with(if can_del { 1.0 } else { 0.35 }, |p| {
            if ui.icon_button(p, id("mo-del"), slot(3), Ic::Trash, danger(), false) && can_del {
                s.delete_sel();
            }
        });
        // Redo
        p.with(if s.redo.is_empty() { 0.35 } else { 1.0 }, |p| {
            if ui.icon_button(p, id("mo-redo"), slot(4), Ic::Redo, fg(), false) && !s.redo.is_empty() {
                s.redo();
            }
        });
    }

    fn studio_formats(&mut self, ui: &mut Ui, p: &mut P, s: &mut Studio, w: f32, h: f32, foot: f32) {
        let y = h - foot + 80.0;
        let bw = 86.0;
        let gap = 6.0;
        let total = bw * FORMATS.len() as f32 + gap * (FORMATS.len() as f32 - 1.0);
        let mut x = (w - total) / 2.0;
        for (i, (f, label)) in FORMATS.iter().enumerate() {
            let b = r(x, y, bw, 30.0);
            let on = s.fmt == *f;
            let q = ui.zone(b, sub(id("mo-fmt"), i as u64), false);
            p.fill(b, 8.0, if on { accent() } else { blend(card(), card_hi(), q.hover as u8 as f32) });
            p.text(label, b, 13.0, 600, Al::M, if on { white() } else { soft() });
            if q.clicked {
                s.fmt = *f;
            }
            x += bw + gap;
        }
    }

    fn studio_timeline(&mut self, ui: &mut Ui, p: &mut P, s: &mut Studio, w: f32, h: f32, foot: f32) {
        let mg = 20.0;
        let y = h - foot + 132.0;
        let th = 30.0;
        let track = r(mg, y, w - mg * 2.0, th);
        let dur = s.dur.max(0.001);
        let xof = |tt: f64| track.x + track.w * (tt / dur).clamp(0.0, 1.0) as f32;

        p.fill(track, 8.0, well());
        // Segments : gardés en accent doux, retirés rayés et sombres.
        let b = s.bounds();
        for i in 0..s.segs() {
            let seg = r(xof(b[i]), track.y, (xof(b[i + 1]) - xof(b[i])).max(1.0), track.h);
            let kept = s.keep[i];
            let col = if !kept {
                well()
            } else if i == s.sel {
                accent()
            } else {
                blend(accent(), card(), 0.45)
            };
            p.fill(seg.grow(-1.0), 6.0, col);
            if !kept {
                p.text("retiré", seg, 11.0, 600, Al::M, soft());
            }
        }
        // Points de coupe.
        for c in &s.cuts {
            p.fill(r(xof(*c) - 0.5, track.y - 3.0, 1.5, track.h + 6.0), 0.0, fg());
        }

        // Clic ou glissement : déplace la tête et choisit le morceau sous le curseur.
        let q = ui.zone(track.grow(10.0), id("mo-track"), true);
        if q.down {
            let nt = ((ui.mouse.0 - track.x) / track.w).clamp(0.0, 1.0) as f64 * dur;
            s.scrub = Some(nt);
            s.pos = nt;
            s.sel = s.seg_at(nt);
            ui.moving = true;
        } else if let Some(nt) = s.scrub.take() {
            if let Some(pl) = &s.player {
                pl.seek(nt);
                s.hold = Some(nt);
                s.hold_age = 0;
            }
        }

        // Tête de lecture, avec un ciseau au-dessus.
        let px = xof(s.pos);
        p.fill(r(px - 1.0, track.y - 10.0, 2.0, track.h + 16.0), 0.0, white());
        p.icon(Ic::Scissors, (px, track.y - 20.0), 16.0, white());

        // Temps écoulé et total.
        let el = crate::clips::clock(s.pos.round() as u64);
        let tot = crate::clips::clock(dur.round() as u64);
        p.text(&format!("{el} / {tot}"), r(mg, track.bottom() + 8.0, 200.0, 18.0), 12.5, 600, Al::L, soft());
        let kept: f64 = s.ranges().iter().map(|(a, b)| b - a).sum();
        p.text(&format!("{} gardé", crate::clips::clock(kept.round() as u64)), r(w - mg - 200.0, track.bottom() + 8.0, 200.0, 18.0), 12.5, 600, Al::Rt, fg());
    }

    fn studio_msg(&mut self, p: &mut P, s: &mut Studio, w: f32, h: f32, foot: f32) {
        let Some((text, err, t0)) = &s.msg else { return };
        let age = t0.elapsed().as_secs_f32();
        if age > 6.0 && !s.busy() {
            s.msg = None;
            return;
        }
        let bw = p.width(text, 13.0, 600) + 40.0;
        let b = r((w - bw) / 2.0, h - foot - 42.0, bw, 32.0);
        p.shadow(b, 16.0, 12.0, 0.4);
        p.fill(b, 16.0, if *err { danger() } else { card() });
        p.text(text, b, 13.0, 600, Al::M, if *err { white() } else { fg() });
    }

    fn studio_keys(&mut self, ui: &mut Ui, s: &mut Studio) {
        if ui.key(0x1B, 0) {
            self.close_studio();
        }
        if ui.key(0x20, 0) {
            if let Some(pl) = &s.player {
                pl.toggle();
            }
        }
        if ui.key(0x53, 0) {
            s.cut_here();
        }
        if ui.key(0x2E, 0) || ui.key(0x08, 0) {
            s.delete_sel();
        }
        if ui.key(0x5A, 2) {
            s.undo();
        }
        if ui.key(0x59, 2) || ui.key(0x5A, 6) {
            s.redo();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st() -> Studio {
        Studio::new(PathBuf::from("v.mp4"), 10.0)
    }

    #[test]
    fn depart_un_seul_morceau() {
        let s = st();
        assert_eq!(s.segs(), 1);
        assert_eq!(s.ranges(), vec![(0.0, 10.0)]);
    }

    #[test]
    fn couper_fait_deux_segments_colles() {
        let mut s = st();
        s.pos = 5.0;
        s.cut_here();
        assert_eq!(s.segs(), 2);
        // Les deux gardés et voisins : recollés en un seul morceau.
        assert_eq!(s.ranges(), vec![(0.0, 10.0)]);
    }

    #[test]
    fn supprimer_un_morceau_du_milieu() {
        let mut s = st();
        s.pos = 3.0;
        s.cut_here();
        s.pos = 7.0;
        s.cut_here();
        // Trois morceaux : [0,3] [3,7] [7,10]. On retire celui du milieu.
        assert_eq!(s.segs(), 3);
        s.sel = 1;
        s.delete_sel();
        assert_eq!(s.ranges(), vec![(0.0, 3.0), (7.0, 10.0)]);
    }

    #[test]
    fn jamais_tout_retirer() {
        let mut s = st();
        s.sel = 0;
        s.delete_sel(); // un seul morceau : refusé
        assert_eq!(s.ranges(), vec![(0.0, 10.0)]);
    }

    #[test]
    fn annuler_retablir() {
        let mut s = st();
        s.pos = 5.0;
        s.cut_here();
        assert_eq!(s.segs(), 2);
        s.undo();
        assert_eq!(s.segs(), 1);
        s.redo();
        assert_eq!(s.segs(), 2);
    }

    #[test]
    fn pas_de_coupe_au_bord() {
        let mut s = st();
        s.pos = 0.01;
        s.cut_here();
        s.pos = 9.99;
        s.cut_here();
        assert_eq!(s.segs(), 1);
    }
}
