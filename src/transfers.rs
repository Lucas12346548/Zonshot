//! Les octets sont comptés après chaque écriture WinHTTP. Seule la réponse
//! finale du service valide l'envoi, y compris pour un fichier vide.
use crate::{
    gfx::*,
    ui::*,
    worker::{self, Msg},
};
use std::{
    cell::RefCell,
    path::Path,
    time::{Duration, Instant},
};

pub enum Event {
    Progress(u64, u64, u64, f64),
    End(u64, bool),
    Failed(u64, String),
}
struct Writer {
    id: u64,
    prefix: u64,
    offset: u64,
    total: u64,
    start: Instant,
    last: Instant,
}
thread_local! { static CURRENT: RefCell<Option<Writer>> = const { RefCell::new(None) }; }

pub fn send(id: u64, f: impl FnOnce() -> Result<String, String>) -> Result<String, String> {
    let now = Instant::now();
    CURRENT.set(Some(Writer {
        id,
        prefix: 0,
        offset: 0,
        total: 0,
        start: now,
        last: now,
    }));
    let result = f();
    CURRENT.set(None);
    worker::post(Msg::Transfer(match &result {
        Ok(_) => Event::End(id, true),
        Err(e) => Event::Failed(id, e.clone()),
    }));
    result
}

pub fn begin(prefix: u64, total: u64) {
    CURRENT.with_borrow_mut(|current| {
        if let Some(w) = current {
            w.prefix = prefix;
            w.offset = 0;
            w.total = total;
            w.start = Instant::now();
            w.last = w.start;
            worker::post(Msg::Transfer(Event::Progress(w.id, 0, total, 0.0)));
        }
    });
}

/// Commence un fragment en conservant la progression du fichier entier.
pub fn chunk(offset: u64, total: u64) {
    if offset == 0 { begin(0, total); }
    CURRENT.with_borrow_mut(|current| {
        if let Some(w) = current { w.offset = offset; }
    });
}

pub fn written(bytes: u64) {
    CURRENT.with_borrow_mut(|current| {
        let Some(w) = current else { return };
        if w.total == 0 {
            return;
        }
        let sent = w.offset.saturating_add(bytes.saturating_sub(w.prefix)).min(w.total);
        if sent == 0 || (sent < w.total && w.last.elapsed() < Duration::from_millis(120)) {
            return;
        }
        let rate = sent as f64 / w.start.elapsed().as_secs_f64().max(0.001);
        w.last = Instant::now();
        worker::post(Msg::Transfer(Event::Progress(w.id, sent, w.total, rate)));
        if sent == w.total {
            w.total = 0;
        }
    });
}

struct Row {
    id: u64,
    name: String,
    service: &'static str,
    total: u64,
    sent: u64,
    rate: f64,
    started: bool,
    end: Option<(Instant, bool)>,
    error: Option<String>,
}

fn failure_label(error: Option<&str>) -> &'static str {
    let text = error.unwrap_or_default().to_lowercase();
    if text.contains("trop volumineux") || text.contains("trop gros") {
        "Fichier trop gros"
    } else if text.contains("espace insuffisant") {
        "Espace insuffisant"
    } else if text.contains("réseau") {
        "Connexion interrompue"
    } else if text.contains("pas connecté") {
        "Service déconnecté"
    } else if text.contains("refusé") {
        "Envoi refusé"
    } else {
        "Erreur de transfert"
    }
}
#[derive(Default)]
pub struct Panel {
    seq: u64,
    rows: Vec<Row>,
    open: bool,
    scroll: usize,
}

impl Panel {
    pub fn add(&mut self, path: &Path, service: &'static str) -> u64 {
        self.seq += 1;
        self.open = true;
        self.scroll = 0;
        self.rows.insert(
            0,
            Row {
                id: self.seq,
                name: path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into(),
                service,
                total: path.metadata().map_or(0, |m| m.len()),
                sent: 0,
                rate: 0.0,
                started: false,
                end: None,
                error: None,
            },
        );
        self.seq
    }

    pub fn update(&mut self, event: Event) {
        let id = match event {
            Event::Progress(id, ..) | Event::End(id, _) | Event::Failed(id, _) => id,
        };
        let Some(row) = self.rows.iter_mut().find(|r| r.id == id) else {
            return;
        };
        match event {
            Event::Progress(_, sent, total, rate) => {
                row.started = true;
                row.total = total;
                row.sent = sent;
                row.rate = rate;
            }
            Event::End(_, ok) => {
                row.end = Some((Instant::now(), ok));
                if ok {
                    row.sent = row.total;
                }
            }
            Event::Failed(_, error) => {
                row.end = Some((Instant::now(), false));
                row.error = Some(error);
            }
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, p: &mut P, w: f32, h: f32) {
        self.rows.retain(|r| {
            r.end
                .is_none_or(|(t, ok)| t.elapsed().as_secs() < if ok { 5 } else { 12 })
        });
        let active = self.rows.iter().filter(|r| r.end.is_none()).count();
        if self.rows.is_empty() {
            self.open = false;
            return;
        }
        if self.rows.iter().any(|r| r.end.is_some()) {
            ui.moving = true;
        }
        if !self.open {
            // Le panneau réduit reste accessible tant que des transferts sont affichés.
            if ui.button(p, id("transfers"), r(w - 190.0, h - 48.0, 172.0, 34.0),
                None, &format!("Transferts · {active} en cours"), Btn::Plain) {
                self.open = true;
            }
            return;
        }
        let count = self.rows.len().min(3);
        let b = r(
            w - 376.0,
            h - 24.0 - 50.0 - count as f32 * 84.0,
            358.0,
            50.0 + count as f32 * 84.0,
        );
        ui.block(b, id("transfers-panel"));
        p.shadow(b, 20.0, 22.0, 0.5);
        p.fill(b, 20.0, card());
        p.stroke(b, 20.0, 1.0, hair());
        p.text(
            &format!("Transferts · {active} en cours"),
            r(b.x + 18.0, b.y + 6.0, 260.0, 36.0),
            15.0,
            600,
            Al::L,
            fg(),
        );
        if ui.icon_button(
            p,
            id("min-transfers"),
            r(b.right() - 48.0, b.y + 6.0, 34.0, 34.0),
            Ic::Min,
            soft(),
            false,
        ) {
            self.open = false;
        }
        if b.has(ui.mouse) && ui.wheel != 0.0 {
            self.scroll = self
                .scroll
                .saturating_add_signed(-ui.wheel.signum() as isize);
        }
        self.scroll = self.scroll.min(self.rows.len() - count);
        for (i, row) in self.rows.iter().skip(self.scroll).take(count).enumerate() {
            let x = b.x + 16.0;
            let y = b.y + 44.0 + i as f32 * 84.0;
            let frac = if row.end.is_some_and(|(_, ok)| ok) {
                1.0
            } else {
                (row.sent as f32 / row.total.max(1) as f32).min(0.999)
            };
            let state = match row.end {
                Some((_, true)) => "Terminé".into(),
                Some((_, false)) => failure_label(row.error.as_deref()).into(),
                None if !row.started => "En attente".into(),
                None if row.sent == row.total => "Validation en cours".into(),
                None => format!(
                    "{} % · {:.1} Mo/s · {:.0} s",
                    (frac * 100.0) as u32,
                    row.rate / 1e6,
                    (row.total - row.sent) as f64 / row.rate.max(1.0)
                ),
            };
            p.text(&row.name, r(x, y, 276.0, 22.0), 14.0, 600, Al::L, fg());
            p.text(
                &format!("{} · {}", row.service, state),
                r(x, y + 22.0, 304.0, 20.0),
                12.5,
                500,
                Al::L,
                soft(),
            );
            p.text(
                &format!(
                    "{} / {}",
                    crate::sys::pretty_size(row.sent),
                    crate::sys::pretty_size(row.total)
                ),
                r(x, y + 42.0, 300.0, 19.0),
                12.0,
                400,
                Al::L,
                soft(),
            );
            let m = (b.right() - 32.0, y + 17.0);
            let f = ui.anim(sub(id("send-bar"), row.id), frac, 180.0);
            p.circle(m, 12.0, Some(2.0), track());
            if f > 0.0 {
                p.arc(m, 12.0, 0.0, 359.9 * f, 2.0, accent());
            }
            if let Some((t, true)) = row.end {
                let k = ui.since(t, 0.0, 220.0);
                p.poly_line(
                    &[
                        (m.0 - 6.0 * k, m.1),
                        (m.0 - 1.0 * k, m.1 + 4.0 * k),
                        (m.0 + 6.0 * k, m.1 - 5.0 * k),
                    ],
                    2.0,
                    accent(),
                );
            }
            p.fill(r(x, y + 65.0, 326.0, 5.0), 2.5, track());
            if f > 0.0 {
                p.fill_brand(r(x, y + 65.0, 326.0 * f, 5.0), 2.5);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_distingue_taille_quota_et_reseau() {
        for service in ["Google Drive", "OneDrive", "Dropbox"] {
            let error = crate::cloud::upload_error(service, 413, "");
            assert_eq!(failure_label(Some(&error)), "Fichier trop gros");
            let quota = crate::cloud::upload_error(service, 507, "");
            assert_eq!(failure_label(Some(&quota)), "Espace insuffisant");
        }
        assert_eq!(failure_label(Some("Problème réseau. Vérifie ta connexion.")), "Connexion interrompue");
        assert_eq!(failure_label(None), "Erreur de transfert");
    }
    #[test]
    fn confirmed_only_after_response() {
        let mut panel = Panel::default();
        let id = panel.add(Path::new("one.mp4"), "Google Drive");
        let second = panel.add(Path::new("two.png"), "Dropbox");
        panel.update(Event::Progress(id, 100, 100, 50.0));
        assert!(panel.rows[1].end.is_none());
        assert_eq!(panel.rows[0].sent, 0);
        panel.update(Event::End(second, false));
        panel.update(Event::End(id, true));
        assert!(panel.rows[0].end.is_some_and(|(_, success)| !success));
        assert!(panel.rows[1].end.is_some_and(|(_, success)| success));
    }
}
