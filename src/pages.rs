//! Accueil, statistiques, apparence et page de bienvenue.
use crate::app::{App, Cmd, Page, View, GAP, PAD};
use crate::format::Format;
use crate::gfx::*;
use crate::panels::Of;
use crate::store::Shot;
use crate::sys;
use crate::ui::*;
use std::time::Instant;

const MONTHS: [&str; 12] = ["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."];
const DAYS: [&str; 7] = ["Lun", "Mar", "Mer", "Jeu", "Ven", "Sam", "Dim"];
/// Jours gardés pour l'activité : un an et la semaine en cours.
const SPAN: usize = 371;

fn day_label(n: i64) -> String {
    let (_, m, d) = sys::civil(n);
    format!("{d} {}", MONTHS[(m - 1) as usize])
}

/// Taille en gros chiffres : le nombre, puis l'unité.
fn big_size(b: f32) -> (String, &'static str) {
    let f = |v: f32| if v < 100.0 { format!("{v:.1}").replace('.', ",") } else { format!("{v:.0}") };
    if b < 1024.0 * 1024.0 {
        (format!("{:.0}", b / 1024.0), "Ko")
    } else if b < 1024.0 * 1024.0 * 1024.0 {
        (f(b / 1048576.0), "Mo")
    } else {
        (f(b / 1073741824.0), "Go")
    }
}

/// Résumé de la galerie, fait en un seul passage sur la liste déjà en mémoire.
#[derive(Default, Debug, PartialEq)]
pub struct Stats {
    pub today: i64,
    pub dow: usize,
    pub total: usize,
    pub bytes: u64,
    pub gifs: usize,
    /// Captures par jour, d'aujourd'hui vers le passé.
    pub days: Vec<u32>,
    /// Captures par mois, du mois en cours vers le passé.
    pub months: [u32; 12],
    pub month: usize,
    pub hours: [u32; 24],
    pub formats: [(u32, u64); 6],
    pub streak: usize,
    pub best_streak: usize,
    pub best_day: (i64, u32),
    pub heavy: Option<usize>,
    pub wide: Option<usize>,
    pub oldest: Option<usize>,
}

impl Stats {
    pub fn of(shots: &[Shot], now: i64) -> Stats {
        let t = sys::day(now);
        let mut s = Stats { today: t.n, dow: t.dow as usize, days: vec![0; SPAN], month: t.month.1.clamp(1, 12) as usize - 1, ..Default::default() };
        let mut all: Vec<i64> = Vec::with_capacity(shots.len());
        for (i, x) in shots.iter().enumerate() {
            let d = sys::day(x.created);
            s.total += 1;
            s.bytes += x.size;
            if let Some(f) = Format::of(&x.path) {
                s.formats[f as usize].0 += 1;
                s.formats[f as usize].1 += x.size;
                s.gifs += (f == Format::Gif) as usize;
            }
            s.hours[(d.hour as usize).min(23)] += 1;
            let ago = t.n - d.n;
            if (0..SPAN as i64).contains(&ago) {
                s.days[ago as usize] += 1;
            }
            let m = (t.month.0 as i64 - d.month.0 as i64) * 12 + t.month.1 as i64 - d.month.1 as i64;
            if (0..12).contains(&m) {
                s.months[m as usize] += 1;
            }
            all.push(d.n);
            if s.heavy.is_none_or(|k| x.size > shots[k].size) {
                s.heavy = Some(i);
            }
            let area = |s: &Shot| s.w as u64 * s.h as u64;
            if s.wide.is_none_or(|k| area(x) > area(&shots[k])) {
                s.wide = Some(i);
            }
            if s.oldest.is_none_or(|k| x.created < shots[k].created) {
                s.oldest = Some(i);
            }
        }
        // Séries de jours d'affilée et meilleur jour.
        all.sort_unstable();
        let (mut run, mut same, mut last) = (0, 0, i64::MIN);
        for n in all {
            if n == last {
                same += 1;
            } else {
                run = if n == last.saturating_add(1) { run + 1 } else { 1 };
                same = 1;
            }
            last = n;
            s.best_streak = s.best_streak.max(run);
            if same > s.best_day.1 {
                s.best_day = (n, same);
            }
        }
        // La série tient encore si la dernière capture date d'hier.
        s.streak = if (t.n - 1..=t.n).contains(&last) { run } else { 0 };
        s
    }

    fn week(&self) -> u32 {
        self.days[..=self.dow].iter().sum()
    }

    /// Barres du graphique : étiquette, valeur, et titre au survol.
    fn bars(&self, period: usize) -> Vec<(String, u32, String)> {
        let day = |i: usize| {
            let dow = (self.dow + 7 - i % 7) % 7;
            let full = if i == 0 { "Aujourd'hui".into() } else { format!("{} {}", DAYS[dow], day_label(self.today - i as i64)) };
            (dow, full)
        };
        match period {
            0 => (0..7).rev().map(|i| {
                let (dow, full) = day(i);
                (if i == 0 { "Auj.".to_string() } else { DAYS[dow].to_string() }, self.days[i], full)
            }).collect(),
            1 => (0..30).rev().map(|i| {
                let l = if i % 7 == 0 { day_label(self.today - i as i64) } else { String::new() };
                (l, self.days[i], day(i).1)
            }).collect(),
            _ => (0..12).rev().map(|i| {
                let m = MONTHS[(self.month + 12 - i) % 12];
                (m.to_string(), self.months[i], m.to_string())
            }).collect(),
        }
    }
}

/// Page de bienvenue, au tout premier lancement.
pub struct Welcome {
    pub draft: Option<crate::config::Video>,
    mics: Option<Vec<(String,String)>>,
    meter: Option<windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation>,
    meter_error: bool,
    auto: Option<bool>,
    step: usize,
    dir: f32,
    t0: Instant,
    step_t0: Instant,
    leaving: Option<Instant>,
}

impl Default for Welcome {
    fn default() -> Self {
        Welcome { draft: None, mics: None, meter: None, meter_error: false, auto: None, step: 0, dir: 1.0, t0: Instant::now(), step_t0: Instant::now(), leaving: None }
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n < 2 { format!("{n} {one}") } else { format!("{n} {many}") }
}

impl App {
    /// Deux lueurs aux couleurs du thème. Elles glissent quand on change de page.
    pub(crate) fn halo(&mut self, ui: &mut Ui, p: &mut P, w: f32, h: f32) {
        let k = match self.page {
            _ if self.welcome.is_some() => 0.5,
            Page::Home => 0.72,
            Page::Gallery => 0.95,
            Page::Links => 0.6,
            Page::Stats => 0.85,
            Page::Look => 0.5,
            _ => 0.78,
        };
        let x = ui.anim(id("halo"), k, 420.0);
        let a = pal().halo;
        p.glow(0, (w * x, -h * 0.06), w * 0.42, a);
        p.glow(1, (w * (1.32 - x * 0.75), h * 1.12), w * 0.38, a * 0.75);
    }

    fn stats_now(&mut self) -> Box<Stats> {
        let now = sys::now_unix();
        match self.stats.take() {
            Some(s) if s.today == sys::day(now).n => s,
            _ => Box::new(Stats::of(&self.shots, now)),
        }
    }

    // ---------------------------------------------------------------- accueil

    pub(crate) fn home(&mut self, ui: &mut Ui, p: &mut P, a: R, oy: f32) {
        let x = a.x + PAD;
        let w = a.w - 2.0 * PAD;
        let hero = r(x, 56.0 + oy, w, 250.0);
        p.fill(hero, 18.0, card());
        p.with(0.10, |p| p.fill_brand(hero, 18.0));
        p.stroke(hero, 18.0, 1.0, hair());

        // À droite : la dernière capture, cadrée par les coins du logo.
        let last = self.shots.first().cloned();
        let fw = (w * 0.42).min(400.0);
        let left_w = w - fw - 100.0;
        let grow = ui.since(self.page_t0, 120.0, 520.0);
        let frame = r(hero.right() - fw - 34.0, hero.y + 34.0, fw, hero.h - 68.0);
        let inner = frame.grow(-12.0);
        let edge = frame.grow(26.0 * (1.0 - grow));
        if let Some(s) = &last {
            let i = sub(id("hero"), 0);
            let q = ui.zone(inner, i, true);
            let hv = ui.anim(i, q.hover as u8 as f32, 160.0);
            self.thumb(ui, p, s, inner, 8.0);
            p.fill(inner, 8.0, rgba(0xFFFFFF, 0.06 * hv));
            p.with(grow, |p| p.brackets(edge.grow(4.0 * hv), 34.0, 6.0));
            if ui.focused(i) {
                p.stroke(inner.grow(3.0), 11.0, 2.0, accent());
            }
            if q.clicked {
                self.open_viewer(s.path.clone(), inner);
            }
            if q.right {
                self.open_menu(ui.mouse, Of::Shot(s.path.clone()));
            }
        } else {
            p.with(grow, |p| p.brackets(edge, 34.0, 6.0));
            p.text("Ta première capture s'affichera ici", inner, 14.0, 400, Al::M, soft());
        }

        let lx = hero.x + 34.0;
        p.text("Prêt à capturer", r(lx, hero.y + 38.0, left_w, 42.0), 30.0, 700, Al::L, fg());
        let msg = if self.key_ok[0] {
            format!("Appuie sur {} depuis n'importe quelle application, puis dessine la zone à garder.", self.cfg.hotkey.label())
        } else {
            format!("{} est déjà pris par une autre application. Choisis un autre raccourci dans les paramètres.", self.cfg.hotkey.label())
        };
        p.para(&msg, lx, hero.y + 88.0, left_w.min(400.0), 15.0, if self.key_ok[0] { soft() } else { warn() });
        if ui.button(p, id("new"), r(lx, hero.bottom() - 84.0, 212.0, 50.0), Some(Ic::Shot), "Nouvelle capture", Btn::Main) {
            self.cmds.push(Cmd::Capture);
        }
        if ui.button(p, id("new-gif"), r(lx + 224.0, hero.bottom() - 84.0, 92.0, 50.0), None, "GIF", Btn::Plain) {
            self.cmds.push(Cmd::Film);
        }

        // Trois chiffres, qui ouvrent les statistiques.
        let s = self.stats_now();
        let y = hero.bottom() + 16.0;
        let tw = (w - 2.0 * 14.0) / 3.0;
        let tiles = [
            (Ic::Shot, s.days[0] as f32, "aujourd'hui"),
            (Ic::Chart, s.week() as f32, "cette semaine"),
            (Ic::Bolt, s.streak as f32, if s.streak < 2 { "jour d'affilée" } else { "jours d'affilée" }),
        ];
        for (i, (ic, v, t)) in tiles.into_iter().enumerate() {
            let me = sub(id("home-tile"), i as u64);
            let e = ui.since(self.page_t0, 90.0 + i as f32 * 60.0, 360.0);
            let b = r(x + i as f32 * (tw + 14.0), y + oy + (1.0 - e) * 18.0, tw, 66.0);
            let q = ui.zone(b, me, true);
            let hv = ui.anim(sub(me, 1), q.hover as u8 as f32, 140.0);
            p.with(e, |p| {
                p.fill(b, 14.0, blend(card(), card_hi(), hv));
                p.stroke(b, 14.0, 1.0, hair());
                let c = r(b.x + 14.0, b.y + 14.0, 38.0, 38.0);
                p.with(0.22 + 0.2 * hv, |p| p.fill_brand(c, 9.0));
                p.icon(ic, c.mid(), 20.0, accent());
                let v = ui.count(sub(me, 2), v, 700.0);
                let n = format!("{v:.0}");
                let nw = p.width(&n, 22.0, 700);
                p.text(&n, r(b.x + 66.0, b.y, nw + 4.0, b.h - 1.0), 22.0, 700, Al::L, fg());
                p.text(t, r(b.x + 74.0 + nw, b.y + 1.0, b.w - 84.0 - nw, b.h), 13.5, 400, Al::L, soft());
                if ui.focused(me) {
                    p.stroke(b.grow(3.0), 17.0, 2.0, accent());
                }
            });
            if q.clicked {
                self.set_page(Page::Stats);
            }
        }
        self.stats = Some(s);

        let y = y + 66.0 + 22.0 + oy;
        if last.is_none() {
            return;
        }
        p.text("Dernières captures", r(x, y, 300.0, 28.0), 18.0, 600, Al::L, fg());
        if ui.button(p, id("all"), r(x + w - 122.0, y - 3.0, 122.0, 34.0), None, "Tout afficher", Btn::Plain) {
            self.set_view(View::All);
        }
        let cols = (((w + GAP) / (220.0 + GAP)) as usize).max(1);
        let cw = (w - GAP * (cols - 1) as f32) / cols as f32;
        let v: Vec<Shot> = self.shots.iter().take(cols).cloned().collect();
        for (i, s) in v.iter().enumerate() {
            let b = r(x + i as f32 * (cw + GAP), y + 44.0, cw, cw * 0.6 + 66.0);
            self.card(ui, p, s, b, i);
        }
    }

    // ---------------------------------------------------------------- statistiques

    pub(crate) fn stats_page(&mut self, ui: &mut Ui, p: &mut P, a: R, oy: f32) {
        let x = a.x + PAD;
        let w = (a.w - 2.0 * PAD).min(1240.0);
        p.text("Statistiques", r(x, 50.0, 400.0, 40.0), 28.0, 700, Al::L, fg());
        if !self.scanned {
            return;
        }
        let view = r(a.x, 104.0, a.w, a.h - 104.0);
        if self.shots.is_empty() {
            let m = view.mid();
            let b = r(m.0 - 220.0, m.1 - 135.0, 440.0, 230.0);
            p.brackets(b, 40.0, 7.0);
            p.text("Pas encore de chiffres", r(b.x, b.y + 60.0, b.w, 32.0), 20.0, 600, Al::M, fg());
            p.text("Fais une capture et cette page prend vie.", r(b.x, b.y + 94.0, b.w, 24.0), 14.0, 400, Al::M, soft());
            if ui.button(p, id("st-new"), r(m.0 - 100.0, b.y + 134.0, 200.0, 46.0), Some(Ic::Shot), "Nouvelle capture", Btn::Main) {
                self.cmds.push(Cmd::Capture);
            }
            return;
        }
        let s = self.stats_now();
        const G: f32 = 14.0;
        let wide = w >= 720.0;
        let (lw, rw) = if wide { ((w - G) * 0.62, (w - G) * 0.38) } else { (w, w) };
        let tile_rows = if wide { 1.0 } else { 2.0 };
        let heights = [88.0 * tile_rows + G * (tile_rows - 1.0), 282.0, 262.0, 236.0];
        let content = if wide {
            heights.iter().sum::<f32>() + 3.0 * G + 24.0
        } else {
            heights[0] + 2.0 * (heights[1] + heights[2] + heights[3]) + 6.0 * G + 24.0
        };
        let on = !self.overlay_open();
        let mut tip: Option<((f32, f32), String)> = None;
        ui.set_clip(Some(view));
        p.clip(view, |p| {
            let sc = self.scroller(ui, p, Page::Stats as usize, view, content, on);
            let mut y = view.y - sc + oy;
            let t0 = self.page_t0;

            // Quatre chiffres
            let (n, tw) = if wide { (4, (w - 3.0 * G) / 4.0) } else { (2, (w - G) / 2.0) };
            let (bn, bu) = {
                let v = ui.count(id("st-b"), s.bytes as f32, 900.0);
                big_size(v)
            };
            let tiles = [
                (Ic::Gallery, "Captures", None, s.total as f32),
                (Ic::Folder, "Espace utilisé", Some((bn, bu)), 0.0),
                (Ic::Shot, "GIF", None, s.gifs as f32),
                (Ic::Link, "Liens en ligne", None, self.links.recent().iter().filter(|l| l.1.works()).count() as f32),
            ];
            for (i, (ic, name, own, v)) in tiles.into_iter().enumerate() {
                let (b, e) = rise(ui, t0, i, r(x + (i % n) as f32 * (tw + G), y + (i / n) as f32 * (88.0 + G), tw, 88.0));
                p.with(e, |p| {
                    p.fill(b, 14.0, card());
                    p.stroke(b, 14.0, 1.0, hair());
                    let c = r(b.x + 14.0, b.y + 14.0, 30.0, 30.0);
                    p.with(0.24, |p| p.fill_brand(c, 7.0));
                    p.icon(ic, c.mid(), 17.0, accent());
                    p.text(name, r(b.x + 54.0, b.y + 14.0, b.w - 64.0, 29.0), 13.5, 600, Al::L, soft());
                    let (n, u) = own.unwrap_or_else(|| (format!("{:.0}", ui.count(sub(id("st-n"), i as u64), v, 900.0)), ""));
                    let nw = p.width(&n, 26.0, 700);
                    p.text(&n, r(b.x + 16.0, b.y + 47.0, nw + 4.0, 34.0), 26.0, 700, Al::L, fg());
                    p.text(u, r(b.x + 22.0 + nw, b.y + 52.0, 40.0, 28.0), 14.0, 600, Al::L, soft());
                });
            }
            y += heights[0] + G;

            let mut next = {
                let mut left = true;
                move |y: &mut f32, h: f32| {
                    let b = if wide { r(if left { x } else { x + lw + G }, *y, if left { lw } else { rw }, h) } else { r(x, *y, w, h) };
                    if !wide || !left {
                        *y += h + G;
                    }
                    left = !left;
                    b
                }
            };

            // Captures dans le temps
            let (b, e) = rise(ui, t0, 4, next(&mut y, heights[1]));
            p.with(e, |p| {
                panel(p, b, "Captures", "");
                if let Some(i) = ui.segment(p, id("st-per"), r(b.right() - 256.0, b.y + 13.0, 242.0, 34.0), &["7 jours", "30 jours", "12 mois"], self.period) {
                    self.period = i;
                    self.page_t0 = t0;
                }
                self.bars(ui, p, r(b.x + 18.0, b.y + 62.0, b.w - 36.0, b.h - 78.0), &s, &mut tip);
            });

            // Formats
            let (b, e) = rise(ui, t0, 5, next(&mut y, heights[1]));
            p.with(e, |p| {
                panel(p, b, "Formats", "");
                formats(ui, p, b, &s);
            });

            // Activité
            let (b, e) = rise(ui, t0, 6, next(&mut y, heights[2]));
            p.with(e, |p| {
                let run = if s.best_streak > 1 { format!("Série : {}, record : {}", plural(s.streak, "jour", "jours"), plural(s.best_streak, "jour", "jours")) } else { String::new() };
                panel(p, b, "Activité", &run);
                heat(ui, p, b, &s, t0, &mut tip);
            });

            // Heures
            let (b, e) = rise(ui, t0, 7, next(&mut y, heights[2]));
            p.with(e, |p| {
                panel(p, b, "Tes heures", "");
                dial(ui, p, b, &s, t0, &mut tip);
            });

            // Collections
            let (b, e) = rise(ui, t0, 8, next(&mut y, heights[3]));
            p.with(e, |p| {
                let mut v: Vec<(u32, String, usize)> =
                    self.lib.cols.iter().map(|(c, n)| (*c, n.clone(), self.counts.2.get(c).copied().unwrap_or(0))).filter(|c| c.2 > 0).collect();
                v.sort_by_key(|c| std::cmp::Reverse(c.2));
                panel(p, b, "Collections", "");
                if v.is_empty() {
                    p.text("Range une capture dans une collection pour la voir ici.", r(b.x + 18.0, b.y + 62.0, b.w - 36.0, 24.0), 13.5, 400, Al::L, soft());
                }
                let most = v.first().map_or(1, |c| c.2) as f32;
                for (i, (c, name, n)) in v.iter().take(5).enumerate() {
                    let me = sub(id("st-col"), *c as u64);
                    let row = r(b.x + 10.0, b.y + 54.0 + i as f32 * 34.0, b.w - 20.0, 32.0);
                    let q = ui.zone(row, me, true);
                    let hv = ui.anim(sub(me, 1), q.hover as u8 as f32, 130.0);
                    p.fill(row, 8.0, veil(0.05 * hv));
                    let nw = (b.w * 0.3).min(190.0);
                    p.text(name, r(row.x + 10.0, row.y, nw, 31.0), 13.5, 600, Al::L, fg());
                    let bar = r(row.x + nw + 20.0, row.y + 12.0, row.w - nw - 74.0, 8.0);
                    p.fill(bar, 4.0, track());
                    let g = ui.anim_from(sub(me, 2), 0.0, *n as f32 / most, 700.0);
                    p.fill_brand(r(bar.x, bar.y, (bar.w * g).max(8.0), 8.0), 4.0);
                    p.text(&n.to_string(), r(row.right() - 50.0, row.y, 40.0, 31.0), 13.5, 600, Al::Rt, soft());
                    if ui.focused(me) {
                        p.stroke(row, 8.0, 2.0, accent());
                    }
                    if q.clicked {
                        self.set_view(View::Col(*c));
                    }
                }
            });

            // Records
            let (b, e) = rise(ui, t0, 9, next(&mut y, heights[3]));
            p.with(e, |p| {
                panel(p, b, "Records", "");
                let shot = |i: Option<usize>| i.and_then(|i| self.shots.get(i)).cloned();
                let (h, l, o) = (shot(s.heavy), shot(s.wide), shot(s.oldest));
                let rows: [(&str, String, Option<Shot>); 4] = [
                    ("La plus lourde", h.as_ref().map(|s| sys::pretty_size(s.size)).unwrap_or_default(), h),
                    ("La plus grande", l.as_ref().map(|s| format!("{} × {}", s.w, s.h)).unwrap_or_default(), l),
                    ("La plus ancienne", o.as_ref().map(|x| day_label(sys::day(x.created).n)).unwrap_or_default(), o),
                    ("Meilleur jour", format!("{}, le {}", plural(s.best_day.1 as usize, "capture", "captures"), day_label(s.best_day.0)), None),
                ];
                for (i, (t, v, s)) in rows.into_iter().enumerate() {
                    let me = sub(id("st-rec"), i as u64);
                    let row = r(b.x + 10.0, b.y + 56.0 + i as f32 * 42.0, b.w - 20.0, 40.0);
                    let click = s.is_some();
                    let q = if click { ui.zone(row, me, true) } else { Resp::default() };
                    let hv = ui.anim(sub(me, 1), q.hover as u8 as f32, 130.0);
                    p.fill(row, 8.0, veil(0.05 * hv));
                    p.text(t, r(row.x + 10.0, row.y, row.w * 0.5, 39.0), 13.5, 400, Al::L, soft());
                    p.text(&v, r(row.x + row.w * 0.34, row.y, row.w * 0.66 - 10.0 - 22.0 * click as u8 as f32, 39.0), 14.0, 600, Al::Rt, fg());
                    if click {
                        p.icon(Ic::Next, (row.right() - 14.0, row.mid().1), 14.0, blend(soft(), accent(), hv));
                    }
                    if ui.focused(me) {
                        p.stroke(row, 8.0, 2.0, accent());
                    }
                    if let Some(s) = s.filter(|_| q.clicked) {
                        self.open_viewer(s.path, row);
                    }
                }
            });
        });
        ui.set_clip(None);
        self.stats = Some(s);
        if let Some((m, t)) = tip.filter(|_| on) {
            let tw = p.width(&t, 13.0, 600) + 24.0;
            let b = r((m.0 - tw / 2.0).clamp(a.x + 8.0, a.right() - tw - 8.0), m.1 - 40.0, tw, 30.0);
            p.shadow(b, 9.0, 8.0, 0.4);
            p.fill(b, 9.0, pop());
            p.stroke(b, 9.0, 1.0, veil(0.14));
            p.text(&t, r(b.x, b.y, b.w, 29.0), 13.0, 600, Al::M, fg());
        }
    }

    fn bars(&mut self, ui: &mut Ui, p: &mut P, b: R, s: &Stats, tip: &mut Option<((f32, f32), String)>) {
        let v = s.bars(self.period);
        let most = v.iter().map(|x| x.1).max().unwrap_or(0).max(1) as f32;
        let n = v.len() as f32;
        let step = b.w / n;
        let bw = (step * 0.58).min(54.0);
        let base = b.bottom() - 24.0;
        let room = base - b.y - 22.0;
        for k in 0..4 {
            p.fill(r(b.x, base - room * k as f32 / 3.0, b.w, 1.0), 0.0, fade(hair(), 0.7));
        }
        let me = sub(id("st-bar"), self.period as u64);
        for (i, (label, n, full)) in v.iter().enumerate() {
            let col = r(b.x + i as f32 * step, b.y, step, b.h);
            let q = ui.zone(col, sub(me, i as u64), false);
            let hv = ui.anim(sub(me, 100 + i as u64), q.hover as u8 as f32, 120.0);
            // Les barres montent l'une après l'autre.
            let g = ui.anim_from(sub(me, 200 + i as u64), -0.03 * i as f32, *n as f32 / most, 620.0).max(0.0);
            let h = (room * g).max(5.0);
            let q = r(col.x + (step - bw) / 2.0, base - h, bw, h);
            if *n == 0 {
                p.fill(r(q.x, base - 5.0, bw, 5.0), 2.5, track());
            } else {
                p.with(0.78 + 0.22 * hv, |p| p.fill_brand(q, 7.0));
            }
            if v.len() <= 12 {
                p.text(&n.to_string(), r(col.x, q.y - 22.0, step, 20.0), 12.5, 600, Al::M, if *n == 0 { soft() } else { fg() });
            }
            let lw = if v.len() > 12 { step * 7.0 } else { step + 8.0 };
            p.text(label, r(col.mid().0 - lw / 2.0, base + 6.0, lw, 18.0), 12.0, 400, Al::M, soft());
            if hv > 0.5 && ui.hot == sub(me, i as u64) {
                *tip = Some(((col.mid().0, q.y - if v.len() <= 12 { 16.0 } else { 0.0 }), format!("{full} : {}", plural(*n as usize, "capture", "captures"))));
            }
        }
    }

    // ---------------------------------------------------------------- apparence

    /// Aperçu d'un thème : une petite fenêtre à ses couleurs.
    fn theme_tile(&mut self, ui: &mut Ui, p: &mut P, b: R, i: usize) {
        let t = &THEMES[i];
        let c = palette(i, 0, 0);
        let me = sub(id("theme"), i as u64);
        let q = ui.zone(b, me, true);
        let hv = ui.anim(sub(me, 1), q.hover as u8 as f32, 150.0);
        let on = ui.anim(sub(me, 2), (self.cfg.theme == i) as u8 as f32, 200.0);
        let v = r(b.x, b.y - 3.0 * hv, b.w, b.h - 28.0);
        if hv > 0.02 {
            p.with(hv, |p| p.shadow(v, 12.0, 10.0, 0.4));
        }
        p.fill(v, 12.0, c.bg);
        p.stroke(v, 12.0, 1.0, veil(0.14));
        let s = r(v.x + 7.0, v.y + 7.0, v.w * 0.26, v.h - 14.0);
        p.fill(s, 7.0, c.side);
        p.stroke(s, 7.0, 1.0, c.line);
        p.fill_grad(r(s.x + 6.0, s.y + 7.0, s.w - 12.0, 9.0), 4.5, c.grad);
        for k in 0..2 {
            p.fill(r(s.x + 6.0, s.y + 24.0 + k as f32 * 9.0, (s.w - 12.0) * (0.8 - 0.2 * k as f32), 3.0), 1.5, fade(c.soft, 0.6));
        }
        let m = r(s.right() + 7.0, v.y + 7.0, v.right() - s.right() - 14.0, v.h - 14.0);
        p.fill(m, 7.0, c.card);
        p.fill(r(m.x + 8.0, m.y + 9.0, m.w * 0.42, 5.0), 2.5, c.fg);
        p.fill(r(m.x + 8.0, m.y + 20.0, m.w - 16.0, 3.0), 1.5, fade(c.soft, 0.6));
        p.fill(r(m.x + 8.0, m.bottom() - 17.0, m.w * 0.36, 9.0), 4.5, c.card_hi);
        p.fill_grad(r(m.right() - 8.0 - m.w * 0.36, m.bottom() - 17.0, m.w * 0.36, 9.0), 4.5, c.grad);
        if on > 0.01 {
            p.with(on, |p| {
                p.stroke_brand(v.grow(3.0), 14.5, 2.5);
                let k = (v.right() - 6.0, v.y + 6.0);
                p.fill_brand(r(k.0 - 11.0, k.1 - 11.0, 22.0, 22.0), 11.0);
                p.icon(Ic::Check, k, 14.0, on_brand());
            });
        }
        if ui.focused(me) {
            p.stroke(v.grow(5.0), 16.0, 2.0, accent());
        }
        p.text(t.name, r(b.x, b.bottom() - 24.0, b.w, 22.0), 13.0, 600, Al::M, blend(soft(), fg(), on.max(hv)));
        if q.clicked && self.cfg.theme != i {
            self.set_look(i, self.cfg.accent);
            ui.moving = true;
        }
    }

    pub(crate) fn look_page(&mut self, ui: &mut Ui, p: &mut P, a: R, oy: f32) {
        let x = a.x + PAD;
        let w = (a.w - 2.0 * PAD).min(980.0);
        p.text("Apparence", r(x, 50.0, 400.0, 40.0), 28.0, 700, Al::L, fg());
        let view = r(a.x, 104.0, a.w, a.h - 104.0);
        let on = !self.overlay_open();
        let cols = ((w / 190.0) as usize).clamp(3, 6);
        const TG: f32 = 16.0;
        const TH: f32 = 122.0;
        let tw = (w - 40.0 - TG * (cols - 1) as f32) / cols as f32;
        let dark = THEMES.iter().filter(|t| !t.light).count();
        let rows = |n: usize| n.div_ceil(cols) as f32;
        let themes_h = 52.0 + 30.0 + rows(dark) * (TH + 14.0) + 34.0 + rows(THEMES.len() - dark) * (TH + 14.0) + 8.0;
        let content = themes_h + 16.0 + 134.0 + 16.0 + 3.0 * 66.0 + 30.0;
        ui.set_clip(Some(view));
        p.clip(view, |p| {
            let s = self.scroller(ui, p, Page::Look as usize, view, content, on);
            let t0 = self.page_t0;
            let (b, e) = rise(ui, t0, 0, r(x, view.y - s + oy, w, themes_h));
            p.with(e, |p| {
                panel(p, b, "Thème", "");
                let mut y = b.y + 48.0;
                for (name, light) in [("Sombres", false), ("Clairs", true)] {
                    p.text(name, r(b.x + 20.0, y, 200.0, 24.0), 13.0, 600, Al::L, soft());
                    y += 32.0;
                    let list: Vec<usize> = (0..THEMES.len()).filter(|i| THEMES[*i].light == light).collect();
                    for (k, i) in list.iter().enumerate() {
                        let c = r(b.x + 20.0 + (k % cols) as f32 * (tw + TG), y + (k / cols) as f32 * (TH + 14.0), tw, TH);
                        self.theme_tile(ui, p, c, *i);
                    }
                    y += rows(list.len()) * (TH + 14.0) + 2.0;
                }
            });

            // Couleur d'accent
            let (b, e) = rise(ui, t0, 1, r(x, b.bottom() + 16.0, w, 134.0));
            p.with(e, |p| {
                panel(p, b, "Couleur", "");
                p.text("Boutons, sélection, cadre de capture et notifications.", r(b.x + 20.0, b.y + 38.0, b.w - 40.0, 22.0), 12.5, 400, Al::L, soft());
                let mut cx = b.x + 20.0;
                for k in 0..=CUSTOM {
                    let me = sub(id("acc"), k as u64);
                    let auto = k == 0;
                    let q = r(cx, b.y + 74.0, if auto { 76.0 } else { 40.0 }, 40.0);
                    cx += q.w + 12.0;
                    let z = ui.zone(q, me, true);
                    let hv = ui.anim(sub(me, 1), z.hover as u8 as f32, 130.0);
                    let sel = ui.anim(sub(me, 2), (self.cfg.accent == k) as u8 as f32, 200.0);
                    let c = q.grow(-4.0 * sel + hv * (1.0 - sel));
                    p.fill_grad(c, 20.0, gradient(self.cfg.theme, k, self.cfg.custom));
                    let ink = palette(self.cfg.theme, k, self.cfg.custom).on;
                    if auto {
                        p.text("Auto", r(c.x, c.y, c.w, c.h - 1.0), 13.5, 600, Al::M, ink);
                    } else if k == CUSTOM {
                        p.icon(Ic::Plus, c.mid(), 17.0, ink);
                    }
                    if sel > 0.01 {
                        p.with(sel, |p| p.stroke(q, 20.0, 2.0, fg()));
                    }
                    if ui.focused(me) {
                        p.stroke(q.grow(3.0), 23.0, 2.0, accent());
                    }
                    if z.hover {
                        let n = if auto { "Celle du thème" } else if k == CUSTOM { "Ta couleur" } else { ACCENTS[k - 1].0 };
                        p.text(n, r(b.right() - 180.0, b.y + 12.0, 160.0, 26.0), 13.0, 600, Al::Rt, soft());
                    }
                    if z.clicked {
                        if k == CUSTOM {
                            self.cmds.push(Cmd::PickColor);
                        } else if self.cfg.accent != k {
                            self.set_look(self.cfg.theme, k);
                            ui.moving = true;
                        }
                    }
                }
            });

            // Forme, animations, bienvenue
            const RH: f32 = 66.0;
            let (b, e) = rise(ui, t0, 2, r(x, b.bottom() + 16.0, w, 3.0 * RH));
            p.with(e, |p| {
                p.fill(b, 14.0, card());
                p.stroke(b, 14.0, 1.0, hair());
                let rx = b.right() - 20.0;
                let row = |p: &mut P, i: usize, t: &str, d: &str| {
                    let y = b.y + i as f32 * RH;
                    if i > 0 {
                        p.fill(r(b.x + 20.0, y, b.w - 40.0, 1.0), 0.0, hair());
                    }
                    p.text(t, r(b.x + 20.0, y + 11.0, b.w - 340.0, 22.0), 14.0, 600, Al::L, fg());
                    p.text(d, r(b.x + 20.0, y + 33.0, b.w - 340.0, 20.0), 12.5, 400, Al::L, soft());
                    y
                };
                let y = row(p, 0, "Coins", "L'arrondi des cartes et des boutons.");
                if let Some(i) = ui.segment(p, id("corners"), r(rx - 270.0, y + 14.0, 270.0, 38.0), &["Discrets", "Ronds", "Très ronds"], self.cfg.corners) {
                    self.cfg.corners = i;
                    self.toasts.round = ROUND[i];
                    ui.moving = true;
                    self.cmds.push(Cmd::Save);
                }
                let y = row(p, 1, "Animations", "Coupe-les sur un PC peu puissant.");
                if ui.toggle(p, id("t-anims"), rx - 44.0, y + 21.0, self.cfg.anims) {
                    self.cfg.anims ^= true;
                    ui.still = !self.cfg.anims || !sys::animations_enabled();
                    self.toasts.still = !self.cfg.anims;
                    self.cmds.push(Cmd::Save);
                }
                let y = row(p, 2, "Configuration initiale", "Microphone, qualité et raccourcis.");
                if ui.button(p, id("again"), r(rx - 110.0, y + 14.0, 110.0, 38.0), None, "Revoir", Btn::Plain) {
                    self.welcome = Some(Welcome::default());
                    ui.focus = 0;
                    ui.moving = true;
                }
            });
        });
        ui.set_clip(None);
    }

    // ---------------------------------------------------------------- bienvenue

    pub(crate) fn welcome(&mut self, ui: &mut Ui, p: &mut P, g: &crate::app::Gfx, w: f32, h: f32) {
        let Some(mut v) = self.welcome.take() else { return };
        let out = v.leaving.map_or(0.0, |t| ui.since(t, 0.0, 260.0));
        if out >= 1.0 {
            self.cfg.welcomed = true;
            self.cmds.push(Cmd::Save);
            self.set_page(Page::Home);
            ui.focus = 0;
            ui.moving = true;
            return;
        }
        let draft = v.draft.get_or_insert_with(|| self.cfg.video.clone());
        let open = ui.since(v.t0, 0.0, 420.0) * (1.0 - out);
        let b = r((w-720.0)/2.0,(h-500.0)/2.0+12.0*(1.0-open),720.0,500.0);
        ui.block(r(0.0,0.0,w,h),id("welcome"));
        p.fill(r(0.0,0.0,w,h),0.0,rgba(0,0.62*open));
        p.shadow(b,22.0,30.0,0.5);
        p.fill(b,22.0,card());
        p.stroke(b,22.0,1.0,hair());
        let t=ui.since(v.step_t0,0.0,260.0);
        let x=b.x+38.0+(1.0-t)*22.0*v.dir;
        let y=b.y+42.0;
        let row=|dy:f32,dh:f32|r(x,y+dy,644.0,dh);
        let mut go=None;
        let mut leave=false;
        let titles=["Bienvenue sur ZonShot !","Votre microphone","Qualité des enregistrements","Raccourcis clavier","Démarrage avec Windows","Récapitulatif","Votre ZonShot est prêt !"];
        let progress=ui.anim(id("welcome-progress"),(v.step+1) as f32/7.0,240.0);
        p.fill(r(b.x+38.0,b.y+22.0,644.0,4.0),2.0,track());
        p.fill_brand(r(b.x+38.0,b.y+22.0,644.0*progress,4.0),2.0);
        let center=matches!(v.step,0|6);
        if center {
            if let Some(logo)=&g.logo {
                let at=r(b.mid().0-46.0,y+42.0,92.0,92.0);
                p.image(logo,at,at,20.0,1.0);
            }
        }
        p.text(titles[v.step],row(if center {160.0}else{0.0},45.0),28.0,700,if center {Al::M}else{Al::L},fg());
        let detail=|p:&P,dy:f32,text:&str|p.text(text,row(dy,30.0),14.0,400,if center {Al::M}else{Al::L},soft());
        match v.step {
            0 => {
                detail(p,216.0,"Configurons ensemble votre expérience pour que vous puissiez commencer");
                detail(p,244.0,"à enregistrer et créer vos clips.");
            }
            1 => {
                detail(p,50.0,"Sélectionnez le microphone que vous souhaitez utiliser pendant vos enregistrements.");
                let devices=v.mics.get_or_insert_with(crate::screens::mics);
                let mut current=devices.iter().position(|(id,_)|id==&draft.mic_id).unwrap_or(0);
                let name=devices.get(current).map_or("Aucun microphone",|m|m.1.as_str());
                p.text(name,row(104.0,36.0),16.0,600,Al::L,fg());
                if !devices.is_empty() {
                    if ui.button(p,id("mic-next"),r(x+494.0,y+104.0,150.0,36.0),None,"Micro suivant",Btn::Plain) {
                        current=(current+1)%devices.len();
                        draft.mic_id=devices[current].0.clone();
                        v.meter=None;
                    }
                    detail(p,156.0,"Activer le microphone");
                    if ui.toggle(p,id("mic-on"),x+600.0,y+159.0,draft.mic) {
                        draft.mic ^= true;
                        draft.mic_id=devices[current].0.clone();
                        v.meter=None;
                    }
                    detail(p,206.0,&format!("Volume d’entrée · {} %",draft.mic_vol));
                    if let Some(vol)=ui.slider(p,id("mic-vol"),r(x+320.0,y+206.0,324.0,30.0),draft.mic_vol,0,200) {draft.mic_vol=vol;}
                    if ui.button(p,id("test-mic"),r(x,y+265.0,182.0,40.0),None,if v.meter.is_some(){"Arrêter le test"}else{"Tester le microphone"},Btn::Plain) {
                        v.meter=if v.meter.is_some(){None}else{crate::screens::meter(&devices[current].0)};
                        v.meter_error=v.meter.is_none();
                    }
                    if let Some(m)=&v.meter {
                        let level=unsafe{m.GetPeakValue()}.unwrap_or(0.0).clamp(0.0,1.0);
                        p.fill(r(x+204.0,y+279.0,440.0,12.0),6.0,track());
                        if level>0.0 {p.fill_brand(r(x+204.0,y+279.0,440.0*level,12.0),6.0);}
                        ui.moving=true;
                    } else if v.meter_error {detail(p,315.0,"Impossible de lire le niveau du microphone.");}
                }
            }
            2 => {
                let screen=crate::screens::pick(&draft.screen).map_or((1920,1080),|s|s.size);
                let (height,fps,quality)=draft.plan();
                let mut resolutions=vec![720,1080,1440,2160];
                resolutions.retain(|n|*n<=screen.1 && *n as u64*screen.0 as u64<=4096*screen.1 as u64);
                if resolutions.is_empty(){resolutions.push(720);}
                detail(p,38.0,if crate::moteur::ready() {"Activer l’enregistrement vidéo"}else{"Activer la vidéo · Téléchargement du moteur OBS à la validation"});
                if ui.toggle(p,id("wizard-video"),x+600.0,y+40.0,draft.on) {draft.on ^= true;}
                let names:Vec<_>=resolutions.iter().map(|n|format!("{n}p")).collect();
                let labels:Vec<_>=names.iter().map(String::as_str).collect();
                let choices=[("Résolution · détail de l’image",labels.as_slice(),resolutions.iter().position(|n|*n==height).unwrap_or(0)),
                    ("Images/s · fluidité",&["30 FPS","60 FPS"][..],usize::from(fps>=60)),
                    ("Qualité · débit vidéo",&["Économique","Équilibrée","Élevée","Maximale"][..],quality.min(3))];
                for (i,(label,options,current)) in choices.into_iter().enumerate() {
                    let dy=86.0+i as f32*58.0;
                    detail(p,dy,label);
                    if let Some(k)=ui.segment(p,sub(id("quality"),i as u64),r(x+226.0,y+dy-3.0,418.0,38.0),options,current) {
                        draft.preset=crate::config::CUSTOM_PRESET;
                        draft.height=if i==0 {resolutions[k]}else{height};
                        draft.fps=if i==1 {[30,60][k]}else{fps};
                        draft.quality=if i==2 {k}else{quality};
                        draft.on=true;
                    }
                }
                detail(p,258.0,"MP4 · H.264 · Encodeur choisi automatiquement par le moteur OBS");
                detail(p,299.0,&format!("Espace estimé pour 1 minute · {:.0} Mo",draft.kbps(screen) as f64*0.0075));
            }
            3 => {
                detail(p,48.0,"Une même touche démarre et arrête l’enregistrement, même en arrière-plan.");
                for (i,label) in ["Démarrer / arrêter","Créer un clip instantané"].iter().enumerate() {
                    let dy=112.0+i as f32*80.0;
                    let key=if i==0{draft.rec_key}else{draft.clip_key};
                    let rec=self.recording && self.rec_key==i+2;
                    detail(p,dy,label);
                    p.text(&if rec {"Appuyez sur une touche".into()}else{key.label()},r(x+250.0,y+dy,240.0,30.0),15.0,600,Al::L,fg());
                    if ui.button(p,sub(id("setup-key"),i as u64),r(x+516.0,y+dy-5.0,128.0,40.0),None,"Modifier",Btn::Plain) {
                        self.recording=true;
                        self.rec_key=i+2;
                    }
                }
                if ui.button(p,id("reset-record"),r(x,y+278.0,220.0,40.0),None,"Rétablir les raccourcis",Btn::Plain) {
                    let defaults=crate::config::Video::default();
                    draft.rec_key=defaults.rec_key;
                    draft.clip_key=defaults.clip_key;
                }
            }
            4 => {
                detail(p,66.0,"Souhaitez-vous que ZonShot démarre automatiquement avec Windows ?");
                detail(p,102.0,"ZonShot se lancera à l’ouverture de votre session si vous choisissez Oui.");
                if sys::packaged() {detail(p,165.0,"Cette option se règle dans les paramètres de démarrage de Windows.");}
                for (i,label) in ["Oui, démarrer ZonShot avec Windows","Non, démarrer ZonShot manuellement"].iter().enumerate().filter(|_|!sys::packaged()) {
                    if ui.button(p,sub(id("auto"),i as u64),row(160.0+70.0*i as f32,50.0),None,label,if v.auto==Some(i==0){Btn::Main}else{Btn::Plain}) {v.auto=Some(i==0);}
                }
            }
            5 => {
                let (res,fps,q)=draft.plan();
                let mic=if draft.mic {v.mics.as_ref().and_then(|list|list.iter().find(|m|m.0==draft.mic_id)).map_or("Micro par défaut",|m|m.1.as_str())}else{"Désactivé"};
                let lines=[(1,format!("Microphone · {mic}")),(2,format!("{} · {res}p · {fps} FPS · MP4 / H.264",["Économique","Équilibrée","Élevée","Maximale"][q.min(3)])),
                    (3,format!("Enregistrement {} · Clip {}",draft.rec_key.label(),draft.clip_key.label())),
                    (4,format!("Démarrage avec Windows · {}",if v.auto.unwrap_or(self.cfg.autostart){"Oui"}else{"Non"}))];
                for (i,(step,label)) in lines.iter().enumerate() {
                    let dy=66.0+65.0*i as f32;
                    p.text(label,r(x,y+dy,500.0,38.0),14.0,500,Al::L,fg());
                    if ui.button(p,sub(id("revise"),i as u64),r(x+520.0,y+dy,124.0,38.0),None,"Modifier",Btn::Plain){go=Some(*step);}
                }
            }
            _ => {
                detail(p,216.0,"Votre environnement est configuré. Vous pouvez maintenant enregistrer");
                detail(p,244.0,"vos vidéos, créer des clips et profiter de toutes les fonctionnalités de ZonShot.");
            }
        }
        let foot=b.bottom()-68.0;
        if ui.button(p,id("w-back"),r(b.x+30.0,foot,112.0,44.0),None,if v.step==0{"Passer"}else{"Retour"},Btn::Plain) {
            if v.step==0 {leave=true;}else{go=Some(v.step-1);}
        }
        let title=match v.step {0=>"Commencer la configuration",5=>"Valider",6=>"Lancer ZonShot",_=>"Continuer"};
        if ui.button(p,id("w-next"),r(b.right()-278.0,foot,248.0,44.0),None,title,Btn::Main) && !self.recording {
            if v.step==6 {leave=true;}else{
                if v.step==5 {
                    self.cfg.video=draft.clone();
                    if draft.on && !crate::moteur::ready() { self.cmds.push(Cmd::Video(crate::clips::Do::Install)); }
                    if let Some(on)=v.auto.filter(|b|*b!=self.cfg.autostart) {
                        self.cfg.autostart=on;
                        self.cmds.push(Cmd::ApplyAutostart);
                    }
                    self.cmds.push(Cmd::Save);
                }
                go=Some(v.step+1);
            }
        }
        if let Some(n)=go {
            v.dir=if n>v.step {1.0}else{-1.0};
            v.step=n;
            v.step_t0=Instant::now();
            v.meter=None;
            self.recording=false;
            ui.focus=0;
            ui.moving=true;
        }
        if leave && v.leaving.is_none() {
            self.recording=false;
            v.leaving=Some(Instant::now());
            ui.moving=true;
        }
        self.welcome=Some(v);
    }
}

/// Un bloc entre en montant, un peu après le précédent.
fn rise(ui: &mut Ui, t0: Instant, i: usize, b: R) -> (R, f32) {
    let e = ui.since(t0, i as f32 * 45.0, 420.0);
    (b.dy((1.0 - e) * 24.0), e)
}

fn panel(p: &mut P, b: R, title: &str, right: &str) {
    p.fill(b, 14.0, card());
    p.stroke(b, 14.0, 1.0, hair());
    p.text(title, r(b.x + 20.0, b.y + 13.0, b.w * 0.5, 32.0), 16.0, 600, Al::L, fg());
    p.text(right, r(b.x + b.w * 0.3, b.y + 13.0, b.w * 0.7 - 20.0, 32.0), 12.5, 400, Al::Rt, soft());
}

/// Anneau des formats : une part par format, puis la légende.
fn formats(ui: &mut Ui, p: &mut P, b: R, s: &Stats) {
    let mut v: Vec<(usize, u32, u64)> = (0..6).map(|i| (i, s.formats[i].0, s.formats[i].1)).filter(|f| f.1 > 0).collect();
    v.sort_by_key(|f| std::cmp::Reverse(f.1));
    let c = pal().grad;
    let colors: [C; 6] = [c[0], c[1], c[2], blend(c[0], fg(), 0.5), blend(c[1], fg(), 0.55), soft()];
    let m = (b.mid().0, b.y + 126.0);
    let rad = 58.0;
    p.circle(m, rad, Some(17.0), track());
    let total: u32 = v.iter().map(|f| f.1).sum::<u32>().max(1);
    let grow = ui.anim_from(id("st-ring"), 0.0, 1.0, 1100.0);
    let mut at = 0.0;
    let gap = if v.len() > 1 { 9.5 } else { 0.0 };
    // Une toute petite part reste visible : un point. Les grandes lui laissent la place.
    let least = if v.len() > 1 { 20.0 } else { 0.0 };
    let raw: Vec<f32> = v.iter().map(|f| f.1 as f32 / total as f32 * 360.0).collect();
    let (small, big) = raw.iter().fold((0.0, 0.0), |a, x| if *x < least { (a.0 + least, a.1) } else { (a.0, a.1 + x) });
    for (k, x) in raw.iter().enumerate() {
        let part = if *x < least { least } else { (x * (360.0 - small) / big).max(least) };
        let (from, to) = ((at + gap) * grow, (at + part - gap) * grow);
        p.arc(m, rad, from, to.max(from + 0.5), 17.0, colors[k]);
        at += part;
    }
    let top = v.first().map_or(0, |f| f.1);
    p.text(&format!("{:.0} %", top as f32 / total as f32 * 100.0 * grow), r(m.0 - 60.0, m.1 - 24.0, 120.0, 30.0), 21.0, 700, Al::M, fg());
    p.text(v.first().map_or("", |f| Format::ALL[f.0].name()), r(m.0 - 60.0, m.1 + 4.0, 120.0, 20.0), 12.5, 600, Al::M, soft());
    // Légende sur deux colonnes
    let cw = (b.w - 40.0) / 2.0;
    for (k, f) in v.iter().take(6).enumerate() {
        let q = r(b.x + 20.0 + (k % 2) as f32 * cw, b.y + 206.0 + (k / 2) as f32 * 22.0, cw, 20.0);
        p.circle((q.x + 6.0, q.mid().1 + 1.0), 4.5, None, colors[k]);
        p.text(Format::ALL[f.0].name(), r(q.x + 18.0, q.y, 50.0, 20.0), 12.5, 600, Al::L, fg());
        p.text(&format!("{}, {}", f.1, sys::pretty_size(f.2)), r(q.x + 60.0, q.y, q.w - 66.0, 20.0), 12.0, 400, Al::L, soft());
    }
}

/// Un carré par jour, une colonne par semaine.
fn heat(ui: &mut Ui, p: &mut P, b: R, s: &Stats, t0: Instant, tip: &mut Option<((f32, f32), String)>) {
    const LEFT: f32 = 46.0;
    let room = b.w - LEFT - 20.0;
    let cell = 21.0f32.min((b.h - 122.0) / 7.0);
    let weeks = ((room / cell) as usize).min(SPAN / 7);
    let cell = room / weeks as f32;
    let cell = cell.min(22.0);
    let q = cell - 4.0;
    let (x0, y0) = (b.x + LEFT, b.y + 74.0);
    let most = s.days.iter().copied().max().unwrap_or(0).max(1) as f32;
    let c = pal().grad;
    for (k, l) in [(0, "Lun"), (2, "Mer"), (4, "Ven")] {
        p.text(l, r(b.x + 16.0, y0 + k as f32 * cell - 2.0, 28.0, q + 4.0), 11.0, 400, Al::L, soft());
    }
    let all = ui.since(t0, 200.0, 900.0);
    let mut month = 0;
    for w in 0..weeks {
        let k = w as f32 / (weeks - 1).max(1) as f32;
        let hue = if k < 0.5 { blend(c[0], c[1], k * 2.0) } else { blend(c[1], c[2], k * 2.0 - 1.0) };
        for d in 0..7 {
            let ago = (weeks - 1 - w) as i64 * 7 + s.dow as i64 - d as i64;
            if ago < 0 {
                continue;
            }
            let day = s.today - ago;
            if d == 0 {
                let m = sys::civil(day).1;
                if m != month && w + 2 < weeks {
                    if month != 0 || sys::civil(day).2 < 15 {
                        p.text(MONTHS[(m - 1) as usize], r(x0 + w as f32 * cell, y0 - 23.0, 60.0, 18.0), 11.0, 400, Al::L, soft());
                    }
                    month = m;
                }
            }
            let n = s.days.get(ago as usize).copied().unwrap_or(0);
            let at = r(x0 + w as f32 * cell, y0 + d as f32 * cell, q, q);
            // Une vague traverse la grille à l'ouverture.
            let e = ((all * 1.6 - (k + d as f32 * 0.03) * 0.6) * 1.0).clamp(0.0, 1.0);
            let at = at.grow(-(1.0 - e) * q * 0.4);
            p.fill(at, 3.5, veil(0.07));
            if n > 0 {
                let level = 0.38 + 0.62 * (n as f32 / most).sqrt();
                p.fill(at, 3.5, fade(hue, level * e));
            }
            if ago == 0 {
                p.stroke(at.grow(2.0), 4.5, 1.5, fg());
            }
            let hit = r(x0 + w as f32 * cell - 2.0, y0 + d as f32 * cell - 2.0, cell, cell);
            if hit.has(ui.mouse) && ui.hot == 0 {
                let dow = (s.dow as i64 - ago).rem_euclid(7) as usize;
                *tip = Some(((at.mid().0, at.y), format!("{} {} : {}", DAYS[dow], day_label(day), plural(n as usize, "capture", "captures"))));
            }
        }
    }
    let y = b.bottom() - 33.0;
    let x = b.right() - 20.0;
    p.text("Moins", r(x - 176.0, y, 44.0, 18.0), 11.5, 400, Al::Rt, soft());
    for i in 0..5 {
        let q = r(x - 124.0 + i as f32 * 17.0, y + 3.0, 13.0, 13.0);
        p.fill(q, 3.0, veil(0.07));
        if i > 0 {
            p.fill(q, 3.0, fade(c[1], 0.38 + 0.62 * (i as f32 / 4.0)));
        }
    }
    p.text("Plus", r(x - 34.0, y, 34.0, 18.0), 11.5, 400, Al::Rt, soft());
}

/// Cadran de 24 heures : chaque rayon s'allonge avec le nombre de captures.
fn dial(ui: &mut Ui, p: &mut P, b: R, s: &Stats, t0: Instant, tip: &mut Option<((f32, f32), String)>) {
    let m = (b.mid().0, b.y + 148.0);
    let (r0, r1) = (42.0f32, 82.0f32);
    let most = s.hours.iter().copied().max().unwrap_or(0).max(1);
    let peak = s.hours.iter().position(|n| *n == most).unwrap_or(0);
    let c = pal().grad;
    let (dx, dy) = (ui.mouse.0 - m.0, ui.mouse.1 - m.1);
    let dist = (dx * dx + dy * dy).sqrt();
    let over = (r0 - 6.0..r1 + 12.0).contains(&dist).then(|| ((dy.atan2(dx).to_degrees() + 90.0 + 7.5).rem_euclid(360.0) / 15.0) as usize % 24);
    for i in 0..24 {
        let n = s.hours[i];
        let e = ui.since(t0, 260.0 + i as f32 * 22.0, 460.0);
        let hv = ui.anim(sub(id("st-hour"), i as u64), (over == Some(i) && ui.hot == 0) as u8 as f32, 120.0);
        let t = (i as f32 * 15.0 - 90.0).to_radians();
        let at = |q: f32| (m.0 + q * t.cos(), m.1 + q * t.sin());
        p.line(at(r0), at(r1), 5.0, veil(0.08));
        if n > 0 {
            let k = i as f32 / 23.0;
            let hue = if k < 0.5 { blend(c[0], c[1], k * 2.0) } else { blend(c[1], c[2], k * 2.0 - 1.0) };
            let len = r0 + (r1 - r0) * (0.12 + 0.88 * n as f32 / most as f32) * e;
            p.line(at(r0), at(len), 6.0 + 2.0 * hv, hue);
        }
        if i % 6 == 0 {
            let q = at(r1 + 17.0);
            p.text(&format!("{i} h"), r(q.0 - 22.0, q.1 - 10.0, 44.0, 20.0), 11.5, 400, Al::M, soft());
        }
        if over == Some(i) && ui.hot == 0 {
            *tip = Some((at(r1), format!("{i} h : {}", plural(n as usize, "capture", "captures"))));
        }
    }
    p.text(&format!("{peak} h"), r(m.0 - 40.0, m.1 - 20.0, 80.0, 26.0), 19.0, 700, Al::M, fg());
    p.text("pic", r(m.0 - 40.0, m.1 + 4.0, 80.0, 16.0), 11.5, 400, Al::M, soft());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn shot(n: usize, created: i64, size: u64, w: u32, ext: &str) -> Shot {
        Shot { path: PathBuf::from(format!("C:\\z\\{n}.{ext}")), name: format!("{n}.{ext}"), created, order: 0, mtime: 0, size, w, h: 100 }
    }

    #[test]
    fn stats_count_what_is_there() {
        let now = sys::now_unix();
        const D: i64 = 86_400;
        let v = [
            shot(0, now, 5_000, 300, "png"),
            shot(1, now, 9_000, 200, "gif"),
            shot(2, now - D, 1_000, 900, "png"),
            shot(3, now - 2 * D, 1_000, 100, "webp"),
            shot(4, now - 40 * D, 1_000, 100, "jpg"),
            // Date dans le futur ou très ancienne : comptée, sans déborder.
            shot(5, now + 400 * D, 10, 10, "png"),
            shot(6, 0, 10, 10, "png"),
        ];
        let s = Stats::of(&v, now);
        assert_eq!((s.total, s.bytes, s.gifs), (7, 17_020, 1));
        assert_eq!((s.days[0], s.days[1], s.days[2], s.days[40]), (2, 1, 1, 1));
        assert_eq!(s.hours.iter().sum::<u32>(), 7);
        assert_eq!(s.best_streak, 3);
        assert_eq!(s.best_day.1, 2);
        assert_eq!((s.heavy, s.wide, s.oldest), (Some(1), Some(2), Some(6)));
        assert_eq!(s.formats[Format::Png as usize].0, 4);
        for k in 0..3 {
            assert_eq!(s.bars(k).len(), [7, 30, 12][k]);
        }
        assert_eq!(s.bars(0).last().unwrap().1, 2);
    }

    #[test]
    fn streak_survives_until_tomorrow() {
        let now = sys::now_unix();
        let day = |k: i64| shot(k as usize, now - k * 86_400, 1, 1, "png");
        assert_eq!(Stats::of(&[day(0), day(1), day(2)], now).streak, 3);
        assert_eq!(Stats::of(&[day(1), day(2)], now).streak, 2);
        assert_eq!(Stats::of(&[day(2), day(3)], now).streak, 0);
        assert_eq!(Stats::of(&[], now), Stats { today: sys::day(now).n, ..Stats::of(&[], now) });
    }

    #[test]
    fn dates_go_both_ways() {
        for n in [-719_468i64, 0, 59, 60, 20_446, 20_811, 100_000] {
            let (y, m, d) = sys::civil(n);
            assert_eq!(sys::day_number(y, m, d), n);
        }
        assert_eq!(sys::civil(0), (1970, 1, 1));
    }
}
