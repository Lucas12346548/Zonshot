//! Menus contextuels et boîtes de dialogue.
use crate::app::{App, Cmd, View};
use crate::config::Sort;
use crate::format::Format;
use crate::gfx::*;
use crate::library::NAME_MAX;
use crate::ui::*;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Clone, PartialEq)]
pub enum Of {
    Shot(PathBuf),
    Clip(PathBuf),
    Col(u32),
    Sort,
    SaveImage,
    /// Format des prochaines captures.
    Format,
    /// Copie d'une capture dans un autre format.
    Convert(PathBuf),
    /// Choix de l'écran pour le fond d'écran.
    Wallpaper(PathBuf),
    /// Écran à filmer, micro à enregistrer.
    Screens,
    CardScreen,
    Mics,
}

pub struct Menu {
    pub at: (f32, f32),
    pub of: Of,
    pub t0: Instant,
}

#[derive(Clone, PartialEq)]
pub enum Dialog {
    FirstLink(PathBuf),
    /// Images déposées avant d'avoir accepté l'avertissement.
    FirstSend(Vec<PathBuf>),
    /// Retire un lien de la liste.
    DropLink(String),
    Purge(PathBuf),
    EmptyBin,
    DropCol(u32),
    /// Nom d'une collection : nouvelle, ou existante à renommer. Avec une capture à y ranger.
    Name(Option<u32>, Option<PathBuf>),
    Pick(PathBuf),
    Replace,
    LeaveEditor,
    QuitApp,
    DropEngine,
}

#[derive(Clone)]
enum Do {
    Cmd(Cmd),
    Open(PathBuf),
    Link(PathBuf),
    Fav(PathBuf),
    Pin(PathBuf),
    Pick(PathBuf),
    Leave(PathBuf, u32),
    Ask(Dialog),
    Name(u32),
    Sort(Sort),
    Format(Format),
    Convert(PathBuf),
    /// Ouvre le choix de l'écran, ou pose le fond tout de suite s'il n'y a qu'un écran.
    Wall(PathBuf),
    Screen(String),
    CardScreen(String),
    Mic(String),
    Nothing,
}

struct It {
    ic: Ic,
    name: String,
    act: Do,
    red: bool,
    on: bool,
}

fn it(ic: Ic, name: &str, act: Do) -> Option<It> {
    Some(It { ic, name: name.into(), act, red: false, on: false })
}

fn red(name: &str, act: Do) -> Option<It> {
    Some(It { ic: Ic::Trash, name: name.into(), act, red: true, on: false })
}

const IDEAS: [&str; 5] = ["Gaming", "Travail", "Discord", "Projets", "Autres"];

impl App {
    pub fn open_menu(&mut self, at: (f32, f32), of: Of) {
        self.menu = Some(Menu { at, of, t0: Instant::now() });
    }

    pub fn ask(&mut self, ui: &mut Ui, d: Dialog) {
        self.dialog = Some((d, Instant::now()));
        ui.focus = 0;
    }

    pub fn ask_name(&mut self, ui: &mut Ui, col: Option<u32>, shot: Option<PathBuf>) {
        self.name = col.and_then(|c| self.lib.name(c)).map(Input::of).unwrap_or_default();
        self.name.all = col.is_some();
        self.name_err = "";
        self.ask(ui, Dialog::Name(col, shot));
        ui.focus = id("name");
    }

    fn items(&self, of: &Of) -> Vec<Option<It>> {
        match of {
            Of::Sort => Sort::ALL
                .iter()
                .map(|(s, n)| Some(It { ic: Ic::Check, name: n.to_string(), act: Do::Sort(*s), red: false, on: self.cfg.sort == *s }))
                .collect(),
            Of::Format => Format::ALL
                .iter()
                .map(|f| Some(It { ic: Ic::Check, name: format!("{}, {}", f.name(), f.hint()), act: Do::Format(*f), red: false, on: self.cfg.format == *f }))
                .collect(),
            Of::Screens => {
                let v = &self.cfg.video.screen;
                let list = self.video.info.as_ref().map(|i| i.screens.as_slice()).unwrap_or(&[]);
                let known = list.iter().any(|s| s.id == *v);
                list.iter()
                    .map(|s| {
                        // L'écran principal est suivi, même si on le change dans Windows.
                        let id = if s.main { String::new() } else { s.id.clone() };
                        let on = if known { s.id == *v } else { s.main };
                        Some(It { ic: Ic::Check, name: format!("{}, {} × {}", s.name, s.size.0, s.size.1), act: Do::Screen(id), red: false, on })
                    })
                    .collect()
            }
            Of::CardScreen => {
                let v = &self.cfg.film_screen;
                let list = self.video.info.as_ref().map(|i| i.screens.as_slice()).unwrap_or(&[]);
                let known = list.iter().any(|s| s.id == *v);
                std::iter::once(It { ic: Ic::Check, name: "L'écran où je joue".into(), act: Do::CardScreen(String::new()), red: false, on: !known })
                    .chain(list.iter().map(|s| It {
                        ic: Ic::Check,
                        name: format!("{}, {} × {}{}", s.name, s.size.0, s.size.1, if s.main { ", principal" } else { "" }),
                        act: Do::CardScreen(s.id.clone()),
                        red: false,
                        on: s.id == *v,
                    }))
                    .map(Some)
                    .collect()
            }
            Of::Mics => {
                let v = &self.cfg.video.mic_id;
                let list = self.video.info.as_ref().map(|i| i.mics.as_slice()).unwrap_or(&[]);
                let known = list.iter().any(|m| m.0 == *v);
                std::iter::once(("", "Celui de Windows"))
                    .chain(list.iter().map(|m| (m.0.as_str(), m.1.as_str())))
                    .map(|(id, name)| Some(It { ic: Ic::Check, name: name.into(), act: Do::Mic(id.into()), red: false, on: if known { id == v } else { id.is_empty() } }))
                    .collect()
            }
            Of::Convert(p) => Format::ALL
                .iter()
                .filter(|f| Format::of(p) != Some(**f))
                .map(|f| it(Ic::Gallery, &format!("{}, {}", f.name(), f.hint()), Do::Cmd(Cmd::Convert(p.clone(), *f))))
                .collect(),
            Of::Wallpaper(p) => std::iter::once(it(Ic::Grid, "Tous les écrans", Do::Cmd(Cmd::Wallpaper(p.clone(), None))))
                .chain(
                    self.wall_screens
                        .iter()
                        .map(|(label, id)| it(Ic::Screen, label, Do::Cmd(Cmd::Wallpaper(p.clone(), Some(id.clone()))))),
                )
                .collect(),
            Of::Col(c) => vec![
                it(Ic::Edit, "Renommer", Do::Name(*c)),
                None,
                red("Supprimer la collection", Do::Ask(Dialog::DropCol(*c))),
            ],
            Of::SaveImage => vec![
                it(Ic::Plus, "Comme nouvelle image", Do::Cmd(Cmd::EditorSave(false))),
                it(Ic::Refresh, "Remplacer l'original", Do::Ask(Dialog::Replace)),
            ],
            Of::Shot(p) if self.binned(p).is_some() => vec![
                it(Ic::Eye, "Ouvrir l'image", Do::Open(p.clone())),
                it(Ic::Undo, "Restaurer", Do::Cmd(Cmd::Restore(p.clone()))),
                None,
                red("Effacer définitivement", Do::Ask(Dialog::Purge(p.clone()))),
            ],
            Of::Shot(p) => {
                let c = |c: Cmd| Do::Cmd(c);
                let m = self.lib.get(p).cloned().unwrap_or_default();
                let mut v = vec![
                    it(Ic::Eye, "Ouvrir l'image", Do::Open(p.clone())),
                    it(Ic::Edit, "Modifier", c(Cmd::LoadEditor(p.clone()))),
                    it(Ic::Copy, "Copier l'image", c(Cmd::CopyImage(p.clone()))),
                    it(Ic::Refresh, "Convertir en…", Do::Convert(p.clone())),
                    it(Ic::Info, "Informations complètes", c(Cmd::FileInfo(p.clone()))),
                    it(Ic::Link, "Partager en local", c(Cmd::LocalShare(p.clone()))),
                    it(Ic::Path, "Copier le chemin", c(Cmd::CopyPath(p.clone()))),
                    it(Ic::Folder, "Ouvrir le dossier", c(Cmd::Reveal(p.clone()))),
                    it(Ic::Screen, "Définir en fond d'écran", Do::Wall(p.clone())),
                    None,
                ];
                if crate::drive::is_connected() {
                    v.push(it(Ic::Link, "Transférer vers Google Drive", c(Cmd::DriveSend(p.clone(), false))));
                }
                if crate::onedrive::is_connected() {
                    v.push(it(Ic::Link, "Transférer vers OneDrive", c(Cmd::OneDriveSend(p.clone(), false))));
                }
                if crate::dropbox::is_connected() {
                    v.push(it(Ic::Link, "Transférer vers Dropbox", c(Cmd::DropboxSend(p.clone(), false))));
                }
                if self.uploads.contains_key(p) {
                    v.push(it(Ic::Link, "Envoi en cours", Do::Nothing));
                } else if self.shot(p).is_some_and(|s| self.links.live(s).is_some()) {
                    v.push(it(Ic::Link, "Copier le lien", c(Cmd::CopyLink(p.clone()))));
                    v.push(it(Ic::Refresh, "Créer un nouveau lien", c(Cmd::MakeLink(p.clone()))));
                } else {
                    v.push(it(Ic::Link, "Créer un lien", Do::Link(p.clone())));
                }
                v.push(None);
                v.push(it(Ic::Star, if m.fav { "Retirer des favoris" } else { "Ajouter aux favoris" }, Do::Fav(p.clone())));
                v.push(it(Ic::Pin, if m.pin { "Détacher" } else { "Épingler" }, Do::Pin(p.clone())));
                v.push(it(Ic::Stack, "Collections", Do::Pick(p.clone())));
                if let View::Col(id) = self.view {
                    if m.cols.contains(&id) {
                        v.push(it(Ic::Close, "Retirer de la collection", Do::Leave(p.clone(), id)));
                    }
                }
                v.push(None);
                v.push(red("Supprimer", c(Cmd::Trash(p.clone()))));
                v
            }
            Of::Clip(p) => {
                let c = |c: Cmd| Do::Cmd(c);
                let mut v = vec![
                    it(Ic::Play, "Lire la vidéo", c(Cmd::Play(p.clone()))),
                    it(Ic::Clapper, "Monter la vidéo", c(Cmd::Montage(p.clone()))),
                    it(Ic::Clapper, "Monteur classique", c(Cmd::MontageClassique(p.clone()))),
                    it(Ic::Copy, "Copier le fichier", c(Cmd::CopyFile(p.clone()))),
                    it(Ic::Info, "Informations complètes", c(Cmd::FileInfo(p.clone()))),
                    it(Ic::Link, "Partager en local", c(Cmd::LocalShare(p.clone()))),
                    it(Ic::Path, "Copier le chemin", c(Cmd::CopyPath(p.clone()))),
                    it(Ic::Folder, "Ouvrir le dossier", c(Cmd::Reveal(p.clone()))),
                    None,
                ];
                if crate::drive::is_connected() {
                    v.push(it(Ic::Link, "Transférer vers Google Drive", c(Cmd::DriveSend(p.clone(), false))));
                }
                if crate::onedrive::is_connected() {
                    v.push(it(Ic::Link, "Transférer vers OneDrive", c(Cmd::OneDriveSend(p.clone(), false))));
                }
                if crate::dropbox::is_connected() {
                    v.push(it(Ic::Link, "Transférer vers Dropbox", c(Cmd::DropboxSend(p.clone(), false))));
                }
                if self.uploads.contains_key(p) {
                    v.push(it(Ic::Link, "Envoi en cours", Do::Nothing));
                } else {
                    v.push(it(Ic::Link, "Créer un lien", Do::Link(p.clone())));
                }
                v.push(None);
                v.push(red("Supprimer", c(Cmd::Trash(p.clone()))));
                v
            }
        }
    }

    pub fn menu(&mut self, ui: &mut Ui, p: &mut P, w: f32, h: f32) {
        let Some(m) = &self.menu else { return };
        let (of, at, t0) = (m.of.clone(), m.at, m.t0);
        let items = self.items(&of);
        let mw = if matches!(of, Of::Screens | Of::CardScreen | Of::Mics | Of::Wallpaper(_)) { 340.0 } else { 236.0 };
        let mh = items.iter().map(|i| if i.is_some() { 34.0 } else { 11.0 }).sum::<f32>() + 12.0;
        let x = if at.0 + mw > w - 8.0 { at.0 - mw } else { at.0 }.max(8.0);
        let y = if at.1 + mh > h - 8.0 { (at.1 - mh).max((h - mh - 8.0).clamp(8.0, at.1)) } else { at.1 };
        let t = ui.since(t0, 0.0, 140.0);
        let out = ui.block(r(0.0, 0.0, w, h), id("menu-out"));
        let b = r(x, y - (1.0 - t) * 8.0, mw, mh);
        ui.zone(b, id("menu-in"), false);
        let mut close = out.clicked || out.right || ui.key(0x1B, 0) || ui.wheel != 0.0;
        // Flèches haut et bas
        let n = items.iter().flatten().count();
        if ui.key(0x28, 0) || ui.key(0x26, 0) {
            let cur = (0..n).position(|i| ui.focus == sub(id("mi"), i as u64));
            let j = match (cur, ui.key(0x28, 0)) {
                (None, true) => 0,
                (None, false) => n - 1,
                (Some(i), true) => (i + 1) % n,
                (Some(i), false) => (i + n - 1) % n,
            };
            ui.focus = sub(id("mi"), j as u64);
            ui.kbd = true;
        }
        let mut run = None;
        p.with(t, |p| {
            p.shadow(b, 12.0, 20.0, 0.6);
            p.fill(b, 12.0, pop());
            p.stroke(b, 12.0, 1.0, veil(0.13));
            let mut y = b.y + 6.0;
            let mut k = 0;
            for item in &items {
                let Some(i) = item else {
                    p.fill(r(b.x + 12.0, y + 5.0, mw - 24.0, 1.0), 0.0, hair());
                    y += 11.0;
                    continue;
                };
                let me = sub(id("mi"), k);
                k += 1;
                let row = r(b.x + 6.0, y, mw - 12.0, 34.0);
                y += 34.0;
                let q = ui.zone(row, me, true);
                let off = matches!(i.act, Do::Nothing);
                let hv = ui.anim(sub(me, 1), (q.hover || ui.focused(me)) as u8 as f32, 90.0);
                if !off {
                    p.fill(row, 8.0, if i.red { fade(danger(), 0.18 * hv) } else { veil(0.09 * hv) });
                }
                let c = if i.red { danger() } else if off { soft() } else { fg() };
                let m = (row.x + 20.0, row.mid().1);
                if !matches!(of, Of::Sort | Of::Format | Of::Screens | Of::CardScreen | Of::Mics) || i.on {
                    p.icon(i.ic, m, 18.0, if i.on { accent() } else if i.red || off { c } else { blend(soft(), accent(), hv) });
                }
                p.text(&i.name, r(row.x + 40.0, row.y, row.w - 48.0, 33.0), 14.0, 400, Al::L, c);
                if q.clicked && !off {
                    run = Some(i.act.clone());
                }
            }
        });
        if run.is_some() {
            close = true;
        }
        if close {
            self.menu = None;
            ui.focus = 0;
            ui.moving = true;
        }
        match run {
            Some(Do::Cmd(c)) => self.cmds.push(c),
            Some(Do::Open(f)) => self.open_viewer(f, r(at.0 - 60.0, at.1 - 40.0, 120.0, 80.0)),
            Some(Do::Link(f)) => self.link_action(f),
            Some(Do::Fav(f)) => self.mark(&f, |m| m.fav ^= true),
            Some(Do::Pin(f)) => self.mark(&f, |m| m.pin ^= true),
            Some(Do::Leave(f, c)) => self.mark(&f, |m| m.cols.retain(|x| *x != c)),
            Some(Do::Pick(f)) => {
                if self.lib.cols.is_empty() {
                    self.ask_name(ui, None, Some(f));
                } else {
                    self.scroll[5] = Default::default();
                    self.ask(ui, Dialog::Pick(f));
                }
            }
            Some(Do::Ask(d)) => self.ask(ui, d),
            Some(Do::Name(c)) => self.ask_name(ui, Some(c), None),
            Some(Do::Sort(s)) => {
                self.cfg.sort = s;
                self.scroll[1].to = 0.0;
                self.touch();
                self.cmds.push(Cmd::Save);
            }
            Some(Do::Format(f)) => {
                self.cfg.format = f;
                self.cmds.push(Cmd::Save);
            }
            Some(Do::Convert(f)) => self.open_menu(at, Of::Convert(f)),
            Some(Do::Wall(f)) => {
                self.wall_screens = crate::wallpaper::monitors();
                // Un seul écran : inutile de demander, on pose le fond tout de suite.
                if self.wall_screens.len() <= 1 {
                    self.cmds.push(Cmd::Wallpaper(f, None));
                } else {
                    self.open_menu(at, Of::Wallpaper(f));
                }
            }
            Some(Do::CardScreen(s)) => {
                self.cfg.film_screen = s;
                self.cmds.extend([Cmd::Save, Cmd::TryCard]);
            }
            Some(Do::Screen(s)) => {
                self.cfg.video.screen = s;
                self.cmds.push(Cmd::Save);
            }
            Some(Do::Mic(s)) => {
                self.cfg.video.mic_id = s;
                self.cmds.push(Cmd::Save);
            }
            Some(Do::Nothing) | None => {}
        }
    }

    // ---------------------------------------------------------------- dialogues

    pub fn dialog(&mut self, ui: &mut Ui, p: &mut P, w: f32, h: f32) {
        let Some((d, t0)) = self.dialog.clone() else { return };
        // La touche qui vient d'ouvrir la boîte ne doit pas aussi la valider.
        if t0.elapsed().as_millis() < 60 {
            ui.keys.clear();
            ui.chars.clear();
        }
        let t = ui.since(t0, 0.0, 170.0);
        let out = ui.block(r(0.0, 0.0, w, h), id("dlg-out"));
        p.fill(r(0.0, 0.0, w, h), 0.0, rgba(0x050914, 0.62 * t));
        let close = out.clicked || ui.key(0x1B, 0);
        match d {
            Dialog::Name(col, shot) => self.name_dialog(ui, p, w, h, t, close, col, shot),
            Dialog::Pick(f) => self.pick_dialog(ui, p, w, h, t, close, f),
            _ => self.confirm(ui, p, w, h, t, close, d),
        }
    }

    fn sheet(&self, ui: &mut Ui, p: &P, w: f32, h: f32, t: f32, bw: f32, bh: f32, title: &str) -> R {
        let b = r((w - bw) / 2.0, (h - bh) / 2.0 + (1.0 - t) * 14.0, bw, bh);
        ui.zone(b, id("dlg-in"), false);
        p.shadow(b, 16.0, 26.0, 0.6);
        p.fill(b, 16.0, pop());
        p.stroke(b, 16.0, 1.0, veil(0.13));
        p.text(title, r(b.x + 28.0, b.y + 24.0, bw - 56.0, 32.0), 19.0, 600, Al::L, fg());
        b
    }

    fn end_dialog(&mut self, ui: &mut Ui) {
        self.dialog = None;
        ui.focus = 0;
        ui.moving = true;
    }

    #[allow(clippy::too_many_arguments)]
    fn confirm(&mut self, ui: &mut Ui, p: &mut P, w: f32, h: f32, t: f32, close: bool, d: Dialog) {
        let n = self.bin.len();
        let (title, body, yes, kind) = match &d {
            Dialog::Purge(f) => (
                "Effacer définitivement ?",
                format!("{} sera perdue. Cette action est sans retour.", self.shot(f).map_or("Cette image", |s| &s.name)),
                "Effacer",
                Btn::Danger,
            ),
            Dialog::EmptyBin => (
                "Vider la corbeille ?",
                if n == 1 {
                    "1 capture sera perdue. Cette action est sans retour.".to_string()
                } else {
                    format!("{n} captures seront perdues. Cette action est sans retour.")
                },
                "Vider",
                Btn::Danger,
            ),
            Dialog::DropCol(c) => (
                "Supprimer cette collection ?",
                format!("« {} » disparaît de la liste. Les captures restent dans la galerie.", self.lib.name(*c).unwrap_or("")),
                "Supprimer",
                Btn::Danger,
            ),
            Dialog::Replace => (
                "Remplacer l'original ?",
                "L'image modifiée prend sa place. L'ancienne version va dans la corbeille de Zonshot, tu pourras la restaurer.".to_string(),
                "Remplacer",
                Btn::Main,
            ),
            Dialog::DropLink(k) => (
                "Retirer ce lien ?",
                format!("« {} » reste en ligne, mais son lien disparaît de Zonshot. Copie-le avant si tu en as besoin.", self.links.get(k).map_or("Cette image", |l| &l.name)),
                "Retirer",
                Btn::Danger,
            ),
            Dialog::LeaveEditor => (
                "Quitter sans enregistrer ?",
                "Tes modifications seront perdues. L'image d'origine ne change pas.".to_string(),
                "Quitter",
                Btn::Danger,
            ),
            Dialog::DropEngine => (
                "Supprimer le moteur vidéo ?",
                "La vidéo et le replay s'arrêtent. Tes vidéos restent dans leur dossier. Tu pourras réinstaller le moteur ici.".to_string(),
                "Supprimer",
                Btn::Danger,
            ),
            Dialog::QuitApp => (
                "Quitter Zonshot ?",
                "Une image est en cours de modification. Tes changements seront perdus.".to_string(),
                "Quitter",
                Btn::Danger,
            ),
            _ => (
                "Mettre ce fichier en ligne ?",
                "Toute personne qui a le lien pourra voir l'image ou la vidéo. Une fois en ligne, Zonshot ne peut plus la retirer. Évite les mots de passe et les infos privées. Ce message ne s'affichera plus.".to_string(),
                "Créer le lien",
                Btn::Main,
            ),
        };
        let bw = 440.0f32.min(w - 40.0);
        let th = p.f.measure(&body, 14.0, 400, Some(bw - 56.0)).1;
        let mut go = ui.focus == 0 && ui.key(0x0D, 0);
        let mut no = close;
        p.with(t, |p| {
            let b = self.sheet(ui, p, w, h, t, bw, 166.0 + th, title);
            p.para(&body, b.x + 28.0, b.y + 66.0, bw - 56.0, 14.0, soft());
            let y = b.bottom() - 62.0;
            no |= ui.button(p, id("dlg-no"), r(b.right() - 28.0 - 272.0, y, 124.0, 40.0), None, "Annuler", Btn::Plain);
            go |= ui.button(p, id("dlg-yes"), r(b.right() - 28.0 - 136.0, y, 136.0, 40.0), None, yes, kind);
        });
        if !go && !no {
            return;
        }
        self.end_dialog(ui);
        if !go {
            if let Dialog::FirstSend(v) = d {
                self.cmds.push(Cmd::DropTemp(v));
            }
            return;
        }
        match d {
            Dialog::Purge(f) => self.cmds.push(Cmd::Purge(f)),
            Dialog::EmptyBin => self.cmds.push(Cmd::EmptyBin),
            Dialog::DropCol(c) => {
                self.lib.remove(c);
                if self.view == View::Col(c) {
                    self.set_view(View::All);
                }
                self.touch();
                self.cmds.push(Cmd::SaveLib);
            }
            Dialog::Replace => self.cmds.push(Cmd::EditorSave(true)),
            Dialog::LeaveEditor => self.close_editor(),
            Dialog::DropEngine => self.cmds.push(Cmd::Video(crate::clips::Do::Remove)),
            Dialog::QuitApp => {
                self.editor = None;
                self.cmds.push(Cmd::Quit);
            }
            Dialog::DropLink(k) => {
                self.links.remove(&k);
                ui.moving = true;
            }
            Dialog::FirstSend(v) => {
                self.cfg.link_ok = true;
                self.cmds.push(Cmd::Save);
                self.cmds.push(Cmd::Send(v));
            }
            Dialog::FirstLink(f) => {
                self.cfg.link_ok = true;
                self.cmds.push(Cmd::Save);
                self.cmds.push(Cmd::MakeLink(f));
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn name_dialog(&mut self, ui: &mut Ui, p: &mut P, w: f32, h: f32, t: f32, close: bool, col: Option<u32>, shot: Option<PathBuf>) {
        let fresh = col.is_none();
        let ideas: Vec<&str> =
            if fresh { IDEAS.iter().filter(|n| self.lib.check_name(n, None).is_ok()).copied().collect() } else { vec![] };
        let extra = if ideas.is_empty() { 0.0 } else { 46.0 };
        if ui.focus == 0 {
            ui.focus = id("name");
        }
        let mut go = ui.focus == id("name") && ui.key(0x0D, 0);
        let mut no = close;
        p.with(t, |p| {
            let title = if fresh { "Nouvelle collection" } else { "Renommer la collection" };
            let b = self.sheet(ui, p, w, h, t, 440.0, 216.0 + extra, title);
            let x = b.x + 28.0;
            let mut f = std::mem::take(&mut self.name);
            if ui.field(p, id("name"), r(x, b.y + 68.0, b.w - 56.0, 42.0), &mut f, "Nom de la collection", None, self.hwnd) {
                self.name_err = "";
                if f.text.chars().count() > NAME_MAX {
                    f = Input::of(&f.text.chars().take(NAME_MAX).collect::<String>());
                }
            }
            self.name = f;
            let mut ix = x;
            for (i, n) in ideas.iter().enumerate() {
                let me = sub(id("idea"), i as u64);
                let c = r(ix, b.y + 122.0, p.width(n, 13.0, 600) + 24.0, 30.0);
                ix += c.w + 8.0;
                let q = ui.zone(c, me, true);
                let hv = ui.anim(sub(me, 1), q.hover as u8 as f32, 120.0);
                p.fill(c, 15.0, blend(card_hi(), fg(), 0.08 * hv));
                p.text(n, r(c.x, c.y, c.w, c.h - 1.0), 13.0, 600, Al::M, blend(soft(), fg(), hv));
                if q.clicked {
                    self.name = Input::of(n);
                    self.name_err = "";
                    ui.focus = id("name");
                }
            }
            p.text(self.name_err, r(x, b.y + 112.0 + extra, b.w - 56.0, 22.0), 13.0, 400, Al::L, warn());
            let y = b.bottom() - 62.0;
            no |= ui.button(p, id("dlg-no"), r(b.right() - 28.0 - 272.0, y, 124.0, 40.0), None, "Annuler", Btn::Plain);
            go |= ui.button(p, id("dlg-yes"), r(b.right() - 28.0 - 136.0, y, 136.0, 40.0), None, if fresh { "Créer" } else { "Renommer" }, Btn::Main);
        });
        if no {
            self.end_dialog(ui);
            return;
        }
        if !go {
            return;
        }
        match self.lib.check_name(&self.name.text, col) {
            Err(e) => {
                self.name_err = e;
                ui.moving = true;
            }
            Ok(n) => {
                self.end_dialog(ui);
                match col {
                    Some(c) => self.lib.rename(c, n),
                    None => {
                        let c = self.lib.create(n);
                        self.scroll[4].to = f32::MAX;
                        match shot {
                            Some(f) => {
                                self.mark(&f, |m| m.cols.push(c));
                                self.ask(ui, Dialog::Pick(f));
                            }
                            None => self.set_view(View::Col(c)),
                        }
                    }
                }
                self.touch();
                self.cmds.push(Cmd::SaveLib);
            }
        }
    }

    /// Cases à cocher : une capture peut être dans plusieurs collections.
    #[allow(clippy::too_many_arguments)]
    fn pick_dialog(&mut self, ui: &mut Ui, p: &mut P, w: f32, h: f32, t: f32, close: bool, f: PathBuf) {
        let cols = self.lib.cols.clone();
        let rows = (cols.len() as f32).min(((h - 260.0) / 42.0).floor().max(2.0)).min(7.0);
        let mut no = close || ui.focus == 0 && ui.key(0x0D, 0);
        let mut new = false;
        p.with(t, |p| {
            let b = self.sheet(ui, p, w, h, t, 400.0, 152.0 + rows * 42.0, "Collections");
            let area = r(b.x + 16.0, b.y + 66.0, b.w - 32.0, rows * 42.0);
            ui.set_clip(Some(area));
            p.clip(area, |p| {
                let s = self.scroller(ui, p, 5, area, cols.len() as f32 * 42.0, true);
                let mine = self.lib.get(&f).map(|m| m.cols.clone()).unwrap_or_default();
                for (i, (c, name)) in cols.iter().enumerate() {
                    let row = r(area.x, area.y + i as f32 * 42.0 - s, area.w - 10.0, 40.0);
                    if row.bottom() < area.y || row.y > area.bottom() {
                        continue;
                    }
                    let me = sub(id("pick"), *c as u64);
                    let q = ui.zone(row, me, true);
                    let hv = ui.anim(sub(me, 1), q.hover as u8 as f32, 110.0);
                    let on = ui.anim(sub(me, 2), mine.contains(c) as u8 as f32, 150.0);
                    p.fill(row, 9.0, veil(0.07 * hv));
                    let k = r(row.x + 12.0, row.y + 10.0, 20.0, 20.0);
                    p.stroke(k, 6.0, 1.5, veil(0.35));
                    p.with(on, |p| {
                        p.fill_brand(k, 6.0);
                        p.icon(Ic::Check, k.mid(), 15.0, on_brand());
                    });
                    p.text(name, r(row.x + 46.0, row.y, row.w - 56.0, 39.0), 14.0, 600, Al::L, fg());
                    if ui.focused(me) {
                        p.stroke(row, 9.0, 2.0, accent());
                    }
                    if q.clicked {
                        let c = *c;
                        self.mark(&f, |m| {
                            if m.cols.contains(&c) {
                                m.cols.retain(|x| *x != c)
                            } else {
                                m.cols.push(c)
                            }
                        });
                        ui.moving = true;
                    }
                }
            });
            ui.set_clip(None);
            let y = b.bottom() - 62.0;
            new = ui.button(p, id("pick-new"), r(b.x + 28.0, y, 196.0, 40.0), Some(Ic::Plus), "Nouvelle collection", Btn::Plain);
            no |= ui.button(p, id("dlg-yes"), r(b.right() - 28.0 - 116.0, y, 116.0, 40.0), None, "Terminé", Btn::Main);
        });
        if new {
            self.ask_name(ui, None, Some(f));
        } else if no {
            self.end_dialog(ui);
        }
    }
}
