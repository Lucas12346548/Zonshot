//! Interface du mini monteur. Le montage est une suite de morceaux de la vidéo :
//! couper, supprimer (le trou se referme), glisser pour changer l'ordre, tirer un
//! bord pour raccourcir ou rallonger. mpv lit cette suite d'une traite. Aussi :
//! annuler, choix du format, séparer le son, exporter. Le moteur (coupe, recollage, recadrage,
//! encodage GPU) est dans `monteur`.
use crate::app::App;
use crate::gfx::*;
use crate::monteur::{self, Fmt};
use crate::player::Player;
use crate::ui::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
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

/// Un export ou une séparation, dans un autre fil.
struct Job {
    rx: Receiver<Result<String, String>>,
    /// Avancement, de 0 à 100. `FETCH` : ffmpeg se télécharge.
    done: Arc<AtomicU32>,
}
const FETCH: u32 = 1000;

/// Un morceau de la vidéo d'origine, de `a` à `b` en secondes.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Clip {
    /// Le suit à l'écran quand sa place change.
    id: u64,
    a: f64,
    b: f64,
}

impl Clip {
    fn len(&self) -> f64 {
        self.b - self.a
    }
}

/// Ce que mpv doit lire : la vidéo, ou la suite de ses passages (EDL), enchaînés sans trou.
fn playlist(src: &std::path::Path, dur: f64, parts: &[(f64, f64)]) -> String {
    let f = src.to_string_lossy();
    if parts == [(0.0, dur)] {
        return f.into_owned();
    }
    let v: Vec<String> = parts.iter().map(|(a, b)| format!("%{}%{f},{a:.3},{:.3}", f.len(), b - a)).collect();
    format!("edl://{}", v.join(";"))
}

/// Plus petit morceau possible.
const MIN: f64 = 0.1;

/// Ce que la souris tient dans la frise.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Grab {
    /// La tête de lecture.
    Head,
    /// Un morceau : simple clic tant que la souris n'a pas bougé. Abscisse de départ, puis décalage dans le morceau.
    Clip { i: usize, x: f32, off: f64, moved: bool },
    /// Un bord : abscisse de départ et morceau d'origine.
    Edge { i: usize, left: bool, x: f32, from: Clip, moved: bool },
}

pub struct Studio {
    pub src: PathBuf,
    pub dur: f64,
    player: Option<Player>,
    tried: bool,
    /// Temps dans le montage, pas dans la vidéo d'origine.
    pos: f64,
    /// Position demandée, montrée le temps que le lecteur la reçoive.
    hold: Option<Instant>,
    grab: Option<Grab>,
    /// Secondes que montre la largeur de la frise.
    span: f64,
    /// Ce que le lecteur a chargé.
    loaded: Vec<(f64, f64)>,
    playing: bool,
    ended: bool,
    /// Format montré par le lecteur, pour ne lui écrire que les changements.
    filled: bool,
    /// Dernier ordre donné au lecteur : l'écran suit sa réponse un instant.
    wake: Instant,
    clips: Vec<Clip>,
    ids: u64,
    sel: usize,
    fmt: Fmt,
    undo: Vec<Vec<Clip>>,
    redo: Vec<Vec<Clip>>,
    job: Option<Job>,
    msg: Option<(String, bool, Instant)>,
    pub t0: Instant,
    pub closing: Option<Instant>,
}

impl Studio {
    pub fn new(src: PathBuf, dur: f64) -> Studio {
        let dur = dur.max(MIN);
        Studio {
            src,
            dur,
            player: None,
            tried: false,
            pos: 0.0,
            hold: None,
            grab: None,
            span: dur,
            loaded: vec![(0.0, dur)],
            playing: false,
            ended: false,
            filled: false,
            wake: Instant::now(),
            clips: vec![Clip { id: 0, a: 0.0, b: dur }],
            ids: 0,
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

    fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// Ferme le monteur, sauf pendant un export.
    fn leave(&mut self) {
        if self.busy() {
            self.say("Attends la fin avant de fermer.", true);
            return;
        }
        self.closing = Some(Instant::now());
        self.player = None;
    }

    fn total(&self) -> f64 {
        self.clips.iter().map(Clip::len).sum()
    }

    /// Début d'un morceau dans le montage.
    fn start(&self, i: usize) -> f64 {
        self.clips[..i].iter().map(Clip::len).sum()
    }

    /// Le morceau joué au temps `t` du montage.
    fn at(&self, t: f64) -> usize {
        (1..self.clips.len()).rev().find(|&i| t >= self.start(i) - 1e-6).unwrap_or(0)
    }

    /// Juste avant la dernière image : le lecteur ne montre rien au delà.
    fn inside(&self, t: f64) -> f64 {
        t.clamp(0.0, (self.total() - 0.04).max(0.0))
    }

    fn seek(&mut self, t: f64) {
        self.pos = self.inside(t);
        self.wake = Instant::now();
        if let Some(pl) = &self.player {
            pl.seek(self.pos);
            self.hold = Some(Instant::now());
        }
    }

    fn pause(&mut self, on: bool) {
        self.wake = Instant::now();
        if let Some(pl) = &self.player {
            pl.pause(on);
        }
    }

    fn play(&mut self) {
        if !self.playing && (self.ended || self.pos >= self.total() - 0.1) {
            self.seek(0.0);
        }
        self.pause(self.playing);
    }

    fn load(&mut self, parts: Vec<(f64, f64)>, at: f64) {
        self.wake = Instant::now();
        if let Some(pl) = &self.player {
            pl.load(playlist(&self.src, self.dur, &parts), at);
            self.hold = Some(Instant::now());
        }
        self.loaded = parts;
    }

    /// Le montage a changé : le lecteur le suit, à la position voulue.
    fn apply(&mut self, pos: f64) {
        self.sel = self.sel.min(self.clips.len() - 1);
        self.pos = self.inside(pos);
        let parts = self.ranges();
        if parts != self.loaded {
            self.load(parts, self.pos);
        } else {
            self.seek(self.pos);
        }
    }

    pub fn drop_player(&mut self) {
        self.player = None;
        self.tried = false;
    }

    /// La durée exacte, donnée par le lecteur.
    fn set_dur(&mut self, dur: f64) {
        let old = self.dur;
        if (dur - old).abs() < 1e-3 {
            return;
        }
        for c in self.clips.iter_mut().chain(self.undo.iter_mut().chain(&mut self.redo).flatten()) {
            if c.b == old || c.b > dur {
                c.b = dur;
            }
        }
        (self.dur, self.loaded) = (dur, vec![(0.0, dur)]);
    }

    fn snap(&mut self) {
        self.undo.push(self.clips.clone());
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn new_id(&mut self) -> u64 {
        self.ids += 1;
        self.ids
    }

    fn cut_here(&mut self) {
        let i = self.at(self.pos);
        let (c, off) = (self.clips[i], self.pos - self.start(i));
        if off < MIN || c.len() - off < MIN {
            self.say("Place la tête de lecture dans un morceau pour couper.", false);
            return;
        }
        self.snap();
        let (l, r) = (self.new_id(), self.new_id());
        self.clips[i] = Clip { id: l, b: c.a + off, ..c };
        self.clips.insert(i + 1, Clip { id: r, a: c.a + off, ..c });
        // La tête est au début du morceau de droite : c'est lui qui est choisi.
        self.sel = i + 1;
    }

    /// Enlève le morceau choisi. Les suivants viennent boucher le trou.
    fn delete_sel(&mut self) {
        if self.clips.len() < 2 {
            self.say("C'est le seul morceau. Coupe d'abord avec le ciseau.", false);
            return;
        }
        let (st, len) = (self.start(self.sel), self.clips[self.sel].len());
        self.snap();
        self.clips.remove(self.sel);
        self.apply(if self.pos >= st + len { self.pos - len } else { self.pos.min(st) });
    }

    /// Place d'un morceau dont le milieu est lâché au temps `mid`.
    fn slot(&self, i: usize, mid: f64) -> usize {
        let mut t = 0.0;
        let mut n = 0;
        for (_, c) in self.clips.iter().enumerate().filter(|(k, _)| *k != i) {
            n += (t + c.len() / 2.0 < mid) as usize;
            t += c.len();
        }
        n
    }

    /// Tire un bord de `dt` secondes, sans sortir de la vidéo ni passer sous la taille minimale.
    fn trim(&mut self, i: usize, left: bool, from: Clip, dt: f64) {
        let c = &mut self.clips[i];
        if left {
            c.a = (from.a + dt).clamp(0.0, from.b - MIN);
        } else {
            c.b = (from.b + dt).clamp(from.a + MIN, self.dur);
        }
    }

    fn undo(&mut self) {
        if let Some(c) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.clips, c));
            self.apply(self.pos);
        }
    }

    fn redo(&mut self) {
        if let Some(c) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.clips, c));
            self.apply(self.pos);
        }
    }

    /// Les passages de la vidéo à garder, dans l'ordre du montage. Deux morceaux qui se suivent n'en font qu'un.
    fn ranges(&self) -> Vec<(f64, f64)> {
        let mut out: Vec<(f64, f64)> = Vec::new();
        for c in &self.clips {
            match out.last_mut() {
                Some(last) if (last.1 - c.a).abs() < 1e-3 => last.1 = c.b,
                _ => out.push((c.a, c.b)),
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
    let done = Arc::new(AtomicU32::new(0));
    let d = done.clone();
    crate::worker::spawn(move || {
        let go = || -> Result<String, String> {
            if !crate::ffmpeg::ready() {
                d.store(FETCH, Relaxed);
                crate::ffmpeg::install()?;
                d.store(0, Relaxed);
            }
            let ff = crate::ffmpeg::path();
            Ok(match fmt {
                Some(f) => {
                    let p = monteur::make(&ff, &src, &ranges, f, &d)?;
                    format!("Montage prêt : {}", p.file_name().unwrap_or_default().to_string_lossy())
                }
                None => {
                    let n = monteur::split(&ff, &src, &d)?.len() - 1;
                    format!("Son séparé : une vidéo sans son et {n} fichier{} audio, à côté de l'original.", if n > 1 { "s" } else { "" })
                }
            })
        };
        let _ = tx.send(go());
    });
    Job { rx, done }
}

impl App {
    pub fn open_studio(&mut self, src: PathBuf, dur: f64) {
        // Le lecteur plein écran et le monteur ne cohabitent pas.
        self.player = None;
        self.montage = Some(Studio::new(src, dur));
        self.touch();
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
        if let Some(r) = s.job.as_ref().and_then(|j| j.rx.try_recv().ok()) {
            s.job = None;
            match r {
                Ok(m) => s.say(&m, false),
                Err(m) => s.say(&format!("Échec : {m}"), true),
            }
            self.cmds.push(crate::app::Cmd::Video(crate::clips::Do::Refresh));
        }
        if s.busy() || s.wake.elapsed().as_millis() < 700 || s.msg.is_some() {
            ui.moving = true;
        }

        ui.block(r(0.0, 0.0, w, h), id("mo-bg"));
        let k = self.dpi / 96.0;
        let top = 60.0;
        let foot = 236.0;
        let pv = r(0.0, top, w, (h - top - foot).max(0.0));

        // L'aperçu prend la forme du format choisi : on voit tout de suite
        // l'effet d'un bouton de format.
        let frame = fit(pv.grow(-10.0), s.fmt.size());
        let px_rect = |b: R| RECT { left: (b.x * k) as i32, top: (b.y * k) as i32, right: ((b.x + b.w) * k) as i32, bottom: ((b.y + b.h) * k) as i32 };
        // Aperçu : mpv dessine dans une fenêtre fille placée sur la zone d'aperçu.
        if !s.tried && crate::mpv::on_disk() {
            s.tried = true;
            s.player = Player::open(self.hwnd, &s.src, px_rect(frame));
            // On ouvre sur la première image, sans lancer le son.
            if let Some(pl) = &s.player {
                pl.pause(true);
            }
            s.filled = false;
            // Un montage déjà commencé retrouve ses morceaux.
            s.loaded = vec![(0.0, s.dur)];
            if s.ranges() != s.loaded {
                s.apply(s.pos);
            }
        }
        // Le lecteur n'a pas pu démarrer : on le dit, au lieu d'un rectangle noir.
        if s.player.as_ref().is_some_and(|pl| pl.state().failed) {
            s.player = None;
        }
        if let Some(pl) = &s.player {
            pl.place(px_rect(frame));
            let st = pl.state();
            (s.playing, s.ended) = (st.playing, st.ended);
            // L'aperçu rogne les bords comme l'export.
            if s.filled != (s.fmt != Fmt::Original) {
                s.filled ^= true;
                pl.fill(s.filled);
            }
            let trimming = matches!(s.grab, Some(Grab::Edge { moved: true, .. }));
            if s.hold.is_some_and(|t| t.elapsed().as_millis() > 200) {
                s.hold = None;
            }
            if s.hold.is_none() && !trimming {
                if st.dur > MIN && s.loaded == [(0.0, s.dur)] {
                    s.set_dur(st.dur);
                }
                if !matches!(s.grab, Some(Grab::Head)) {
                    s.pos = st.pos.clamp(0.0, s.total());
                }
            }
            ui.moving |= st.playing;
        }

        p.with(t, |p| {
            p.fill(r(0.0, 0.0, w, h), 0.0, bg());
            // Fond de l'aperçu, sous la fenêtre mpv (visible si pas de lecteur).
            p.fill(pv, 0.0, rgb(0x05070d));
            if s.fmt != Fmt::Original {
                p.stroke(frame.grow(2.0), 6.0, 2.0, accent());
            }
            if s.player.is_none() {
                p.gray_text(true);
                p.text("Aperçu indisponible. La coupe et l'export marchent quand même.", r(pv.x, pv.mid().1 - 14.0, pv.w, 28.0), 15.0, 600, Al::M, soft());
                p.gray_text(false);
            }
            self.studio_top(ui, p, &mut s, w);
            self.studio_island(ui, p, &mut s, w, h, foot);
            self.studio_formats(ui, p, &mut s, w, h, foot);
            self.studio_timeline(ui, p, &mut s, w, h, foot);
            studio_msg(p, &mut s, w, h, foot);
        });

        self.studio_keys(ui, &mut s);
        self.montage = Some(s);
    }

    fn studio_top(&mut self, ui: &mut Ui, p: &mut P, s: &mut Studio, w: f32) {
        p.fill(r(0.0, 0.0, w, 60.0), 0.0, side());
        p.fill(r(0.0, 59.0, w, 1.0), 0.0, hair());
        if ui.icon_button(p, id("mo-x"), r(12.0, 11.0, 38.0, 38.0), Ic::Prev, fg(), true) {
            s.leave();
        }
        p.icon(Ic::Clapper, (74.0, 30.0), 20.0, accent());
        let name = s.src.file_name().unwrap_or_default().to_string_lossy().into_owned();
        p.text(&name, r(92.0, 9.0, (w - 92.0 - 344.0 - crate::app::WIN_W).max(120.0), 22.0), 14.0, 600, Al::L, fg());
        let sub = match s.fmt.size() {
            Some((a, b)) => format!("Monteur, {} en {a} × {b}", s.fmt.label()),
            None => "Monteur, format d'origine".into(),
        };
        p.text(&sub, r(92.0, 30.0, (w - 92.0 - 344.0 - crate::app::WIN_W).max(120.0), 18.0), 12.0, 400, Al::L, soft());

        // Exporter (accent) à droite, Séparer le son (discret) juste avant.
        let busy = s.busy();
        // À gauche des boutons réduire, agrandir et fermer de la fenêtre.
        let ex = r(w - crate::app::WIN_W - 152.0, 11.0, 140.0, 38.0);
        let label = if busy { "En cours" } else { "Exporter" };
        p.with(if busy { 0.5 } else { 1.0 }, |p| {
            if ui.button(p, id("mo-export"), ex, Some(Ic::Down), label, Btn::Main) && !busy {
                let ranges = s.ranges();
                if ranges.is_empty() {
                    s.say("Garde au moins un morceau avant d'exporter.", true);
                } else {
                    s.job = Some(spawn(s.src.clone(), Some(s.fmt), ranges));
                }
            }
        });
        let sep = r(ex.x - 168.0, 11.0, 160.0, 38.0);
        p.with(if busy { 0.5 } else { 1.0 }, |p| {
            if ui.button(p, id("mo-sep"), sep, Some(Ic::Sound), "Séparer le son", Btn::Plain) && !busy {
                s.job = Some(spawn(s.src.clone(), None, Vec::new()));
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
            s.play();
        }
        // Poubelle : enlève le morceau choisi.
        p.with(if s.clips.len() > 1 { 1.0 } else { 0.35 }, |p| {
            if ui.icon_button(p, id("mo-del"), slot(3), Ic::Trash, danger(), false) {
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
        let ruler = r(mg, h - foot + 120.0, w - mg * 2.0, 24.0);
        let track = r(mg, ruler.bottom(), ruler.w, 48.0);
        // L'échelle ne bouge pas pendant qu'on tire. Un montage court ne prend que la moitié de la frise.
        if s.grab.is_none() {
            s.span = (s.total() * 2.0).min(s.dur).max(s.total());
        }
        let span = s.span;
        let px = track.w / span as f32;
        let x_of = |t: f64| track.x + t as f32 * px;
        let t_of = |x: f32| ((x - track.x) / px) as f64;

        // Ce qu'il y a sous un point : la règle, un bord ou un morceau.
        let under = |s: &Studio, m: (f32, f32)| {
            let t = t_of(m.0);
            if m.1 < track.y || t < 0.0 || t >= s.total() {
                return Grab::Head;
            }
            let i = s.at(t);
            let (x0, x1) = (x_of(s.start(i)), x_of(s.start(i) + s.clips[i].len()));
            let edge = 9.0f32.min((x1 - x0) / 4.0);
            if m.0 - x0 < edge || x1 - m.0 < edge {
                return Grab::Edge { i, left: m.0 - x0 < edge, x: m.0, from: s.clips[i], moved: false };
            }
            Grab::Clip { i, x: m.0, off: t - s.start(i), moved: false }
        };

        let q = ui.zone(r(ruler.x - 10.0, ruler.y, ruler.w + 20.0, ruler.h + track.h + 6.0), id("mo-track"), false);
        let mx = ui.mouse.0;
        if q.down {
            let ready = s.wake.elapsed().as_millis() > 90;
            let mut g = s.grab.unwrap_or_else(|| under(s, ui.mouse));
            let first = s.grab.is_none();
            match &mut g {
                Grab::Head => {
                    let t = s.inside(t_of(mx));
                    // L'image suit la souris, sans noyer le lecteur d'ordres.
                    if first || ready && (t - s.pos).abs() > 0.005 {
                        s.seek(t);
                    }
                    s.pos = t;
                    s.sel = s.at(t);
                }
                Grab::Clip { i, x, off, moved } => {
                    s.sel = *i;
                    if !*moved && (mx - *x).abs() > 6.0 {
                        if s.clips.len() > 1 {
                            s.snap();
                            s.pause(true);
                            *moved = true;
                        } else {
                            g = Grab::Head;
                        }
                    } else if *moved {
                        let j = s.slot(*i, t_of(mx) - *off + s.clips[*i].len() / 2.0);
                        let c = s.clips.remove(*i);
                        s.clips.insert(j, c);
                        (*i, s.sel) = (j, j);
                        s.pos = s.start(j);
                    }
                }
                Grab::Edge { i, left, x, from, moved } => {
                    s.sel = *i;
                    if !*moved && (mx - *x).abs() > 2.0 {
                        s.snap();
                        s.pause(true);
                        *moved = true;
                        // Le lecteur montre l'image du bord, même hors du montage.
                        s.load(vec![(0.0, s.dur)], if *left { from.a } else { from.b - 0.04 });
                    }
                    if *moved {
                        s.trim(*i, *left, *from, ((mx - *x) / px) as f64);
                        let c = s.clips[*i];
                        s.pos = s.start(*i) + if *left { 0.0 } else { c.len() };
                        if ready {
                            s.wake = Instant::now();
                            if let Some(pl) = &s.player {
                                pl.seek(if *left { c.a } else { c.b - 0.04 });
                            }
                        }
                    }
                }
            }
            s.grab = Some(g);
            ui.moving = true;
        } else if let Some(g) = s.grab.take() {
            match g {
                Grab::Head => s.seek(t_of(mx)),
                Grab::Clip { moved: false, .. } | Grab::Edge { moved: false, .. } => s.seek(t_of(mx)),
                Grab::Clip { i, .. } => s.apply(s.start(i)),
                Grab::Edge { i, left, .. } => s.apply(s.start(i) + if left { 0.0 } else { s.clips[i].len() - 0.04 }),
            }
            // Reposé au même endroit : rien à annuler.
            if s.undo.last() == Some(&s.clips) {
                s.undo.pop();
            }
            ui.moving = true;
        }
        let hover = s.grab.unwrap_or_else(|| under(s, ui.mouse));
        if q.hover || s.grab.is_some() {
            ui.cursor = match hover {
                Grab::Edge { .. } => Cur::Side,
                Grab::Clip { moved: true, .. } => Cur::Move,
                _ => Cur::Arrow,
            };
        }

        // Règle : un repère tous les 70 points environ.
        let step = [0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0].into_iter().find(|t| *t as f32 * px >= 70.0).unwrap_or(3600.0);
        for n in 0..=(span / step) as usize {
            let (t, x) = (n as f64 * step, x_of(n as f64 * step));
            p.fill(r(x, ruler.bottom() - 7.0, 1.0, 5.0), 0.0, hair());
            if x + 40.0 < ruler.right() {
                let l = if step < 1.0 { format!("{t:.1}") } else { crate::clips::clock(t as u64) };
                p.text(&l, r(x + 5.0, ruler.y + 2.0, 60.0, 18.0), 11.0, 400, Al::L, soft());
            }
        }

        p.fill(track, 9.0, well());
        let drag = match s.grab {
            Some(Grab::Clip { i, off, moved: true, .. }) => Some((i, x_of(t_of(mx) - off).max(track.x))),
            _ => None,
        };
        // Bord gauche tiré : il suit la souris, et le trou se referme au lâcher.
        let (gap_at, gap) = match s.grab {
            Some(Grab::Edge { i, left: true, from, moved: true, .. }) => (i, (s.clips[i].a - from.a).max(if i == 0 { 0.0 } else { f64::MIN })),
            _ => (usize::MAX, 0.0),
        };
        let tight = matches!(s.grab, Some(Grab::Edge { .. }));
        p.clip(r(track.x - 4.0, track.y - 4.0, track.w + 8.0, track.h + 8.0), |p| {
            let mut order: Vec<usize> = (0..s.clips.len()).collect();
            order.sort_by_key(|&i| (i == s.sel, drag.is_some_and(|d| d.0 == i)));
            for i in order {
                let c = s.clips[i];
                let t0 = s.start(i) + if i >= gap_at { gap } else { 0.0 };
                let key = id("mo-clip") ^ c.id.wrapping_mul(0x9E37_79B9_7F4A_7C15);
                // Les voisins glissent à leur nouvelle place.
                let ms = if tight { 1.0 } else { 170.0 };
                let goal = ui.anim(sub(key, 1), x_of(t0), ms);
                let cw = ui.anim(sub(key, 2), c.len() as f32 * px, ms);
                let held = drag.filter(|d| d.0 == i);
                let x = held.map_or(goal, |d| d.1);
                if held.is_some() {
                    ui.jump(sub(key, 1), x);
                }
                let b = r(x + 1.0, track.y + 2.0 - if held.is_some() { 3.0 } else { 0.0 }, (cw - 2.0).max(2.0), track.h - 4.0);
                let on = i == s.sel;
                if held.is_some() {
                    p.shadow(b, 8.0, 12.0, 0.5);
                }
                p.fill(b, 7.0, if on { blend(accent(), card(), 0.25) } else { blend(accent(), card(), 0.6) });
                let hot = q.hover && matches!(hover, Grab::Clip { i: k, .. } | Grab::Edge { i: k, .. } if k == i);
                if on || hot {
                    p.stroke(b.grow(-0.5), 7.0, if on { 2.0 } else { 1.0 }, if on { accent() } else { veil(0.5) });
                    if b.w > 26.0 {
                        for gx in [b.x + 5.0, b.right() - 8.0] {
                            p.fill(r(gx, b.mid().1 - 9.0, 3.0, 18.0), 1.5, white());
                        }
                    }
                }
                if b.w > 62.0 {
                    let l = if c.len() < 60.0 { format!("{:.1} s", c.len()) } else { crate::clips::clock(c.len().round() as u64) };
                    p.text(&l, b, 12.5, 600, Al::M, white());
                }
            }
        });

        // Tête de lecture.
        let x = x_of(s.pos + if gap_at != usize::MAX { gap } else { 0.0 });
        p.fill(r(x - 1.0, ruler.y + 8.0, 2.0, track.bottom() + 3.0 - ruler.y - 8.0), 0.0, white());
        p.fill(r(x - 5.5, ruler.y + 1.0, 11.0, 14.0), 4.0, white());

        // Où on en est, et la longueur du montage.
        let y = track.bottom() + 9.0;
        let clock = |t: f64| crate::clips::clock(t as u64);
        p.text(&format!("{} / {}", clock(s.pos + 0.05), clock(s.total() + 0.5)), r(mg, y, 200.0, 18.0), 12.5, 600, Al::L, fg());
        p.text(&format!("Vidéo d'origine {}", clock(s.dur + 0.5)), r(w - mg - 200.0, y, 200.0, 18.0), 12.5, 400, Al::Rt, soft());
    }

    fn studio_keys(&mut self, ui: &mut Ui, s: &mut Studio) {
        if ui.key(0x1B, 0) {
            s.leave();
        }
        // Un clic donne le clavier au bouton : Espace le presserait une deuxième fois.
        if !ui.kbd {
            ui.focus = 0;
        }
        if ui.key(0x20, 0) && ui.focus == 0 {
            s.play();
        }
        if ui.key(0x53, 0) {
            s.cut_here();
        }
        if ui.key(0x2E, 0) || ui.key(0x08, 0) {
            s.delete_sel();
        }
        for (k, d) in [(0x25, -1.0), (0x27, 1.0)] {
            if ui.key(k, 0) {
                s.seek(s.pos + d);
            }
        }
        if ui.key(0x5A, 2) {
            s.undo();
        }
        if ui.key(0x59, 2) || ui.key(0x5A, 6) {
            s.redo();
        }
    }
}

/// L'avancement ou le dernier message, sous la frise : la vidéo ne le cache jamais.
fn studio_msg(p: &mut P, s: &mut Studio, w: f32, h: f32, foot: f32) {
    let b = r(230.0, h - foot + 200.0, (w - 460.0).max(60.0), 22.0);
    if let Some(j) = &s.job {
        let n = j.done.load(Relaxed);
        let t = if n == FETCH { "Premier usage : téléchargement de ffmpeg, 45 Mo".to_string() } else { format!("En cours, {n} %") };
        p.text(&t, b, 13.0, 600, Al::M, accent());
        let bar = r(b.x, b.bottom() + 3.0, b.w, 4.0);
        p.fill(bar, 2.0, well());
        p.fill(r(bar.x, bar.y, bar.w * n.min(100) as f32 / 100.0, bar.h), 2.0, accent());
        return;
    }
    if s.msg.as_ref().is_some_and(|m| m.2.elapsed().as_secs() >= 8) {
        s.msg = None;
    }
    match &s.msg {
        Some((text, err, _)) => p.text(text, b, 13.0, 600, Al::M, if *err { danger() } else { fg() }),
        None if s.clips.len() == 1 => p.text("Coupe avec le ciseau. Tire les bords pour raccourcir.", b, 12.5, 400, Al::M, soft()),
        None => p.text("Glisse un morceau pour le déplacer. Tire ses bords pour l'ajuster.", b, 12.5, 400, Al::M, soft()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st() -> Studio {
        Studio::new(PathBuf::from("v.mp4"), 10.0)
    }

    /// Trois morceaux : [0,3] [3,7] [7,10].
    fn trois() -> Studio {
        let mut s = st();
        for t in [3.0, 7.0] {
            s.pos = t;
            s.cut_here();
        }
        assert_eq!(s.clips.len(), 3);
        s
    }

    #[test]
    fn couper_ne_change_pas_la_video() {
        let mut s = trois();
        assert_eq!(s.sel, 2);
        assert_eq!(s.ranges(), vec![(0.0, 10.0)]);
        // Trop près d'un bord : rien ne se passe, et c'est dit.
        s.pos = 7.05;
        s.cut_here();
        assert!(s.clips.len() == 3 && s.msg.is_some());
    }

    #[test]
    fn supprimer_referme_le_trou() {
        let mut s = trois();
        s.sel = 1;
        s.pos = 8.0;
        s.delete_sel();
        assert_eq!(s.ranges(), vec![(0.0, 3.0), (7.0, 10.0)]);
        assert_eq!(s.total(), 6.0);
        // La tête reste sur la même image.
        assert_eq!(s.pos, 4.0);
        assert_eq!(s.at(s.pos), 1);
        // Jamais tout supprimer.
        s.delete_sel();
        s.delete_sel();
        assert_eq!(s.clips.len(), 1);
    }

    #[test]
    fn supprimer_le_debut() {
        let mut s = st();
        s.pos = 4.0;
        s.cut_here();
        s.sel = 0;
        s.delete_sel();
        assert_eq!(s.ranges(), vec![(4.0, 10.0)]);
        assert_eq!((s.start(0), s.pos), (0.0, 0.0));
    }

    #[test]
    fn deplacer_un_morceau() {
        let mut s = trois();
        // Le dernier, lâché tout au début, puis au milieu.
        assert_eq!(s.slot(2, 0.5), 0);
        assert_eq!(s.slot(2, 4.0), 1);
        assert_eq!(s.slot(2, 9.0), 2);
        assert_eq!(s.slot(0, 9.0), 2);
        let c = s.clips.remove(2);
        s.clips.insert(0, c);
        assert_eq!(s.ranges(), vec![(7.0, 10.0), (0.0, 7.0)]);
    }

    #[test]
    fn tirer_un_bord() {
        let mut s = trois();
        let c = s.clips[1];
        s.trim(1, true, c, 1.0);
        assert_eq!(s.ranges(), vec![(0.0, 3.0), (4.0, 10.0)]);
        s.trim(1, true, c, 50.0);
        assert!((s.clips[1].len() - MIN).abs() < 1e-9);
        // On peut rallonger, jusqu'au bout de la vidéo.
        s.trim(1, false, c, 50.0);
        assert_eq!(s.clips[1].b, 10.0);
        s.trim(1, true, c, -50.0);
        assert_eq!(s.clips[1].a, 0.0);
    }

    #[test]
    fn annuler_retablir() {
        let mut s = trois();
        s.sel = 0;
        s.delete_sel();
        assert_eq!(s.total(), 7.0);
        s.undo();
        assert_eq!(s.total(), 10.0);
        s.redo();
        assert_eq!(s.ranges(), vec![(3.0, 10.0)]);
        (0..5).for_each(|_| s.undo());
        assert_eq!(s.clips.len(), 1);
        assert_eq!(s.ranges(), vec![(0.0, 10.0)]);
    }

    #[test]
    fn duree_exacte_apres_coup() {
        let mut s = trois();
        s.set_dur(10.6);
        assert_eq!(s.ranges(), vec![(0.0, 10.6)]);
        (0..5).for_each(|_| s.undo());
        assert_eq!(s.ranges(), vec![(0.0, 10.6)]);
    }

    #[test]
    fn liste_pour_le_lecteur() {
        let f = std::path::Path::new("C:\\Vidéos\\a, b;c.mp4");
        assert_eq!(playlist(f, 10.0, &[(0.0, 10.0)]), "C:\\Vidéos\\a, b;c.mp4");
        // La longueur du nom est en octets : l'accent en compte deux.
        assert_eq!(playlist(f, 10.0, &[(7.0, 10.0), (0.0, 2.5)]), "edl://%21%C:\\Vidéos\\a, b;c.mp4,7.000,3.000;%21%C:\\Vidéos\\a, b;c.mp4,0.000,2.500");
    }

    #[test]
    fn fermer_marche() {
        let mut s = st();
        s.leave();
        assert!(s.closing.is_some());
        let mut s = st();
        s.job = Some(Job { rx: std::sync::mpsc::channel().1, done: Default::default() });
        s.leave();
        assert!(s.closing.is_none() && s.msg.is_some());
    }
}
