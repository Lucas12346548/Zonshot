//! Petit moteur d'interface : zones cliquables, clavier, animations et composants de base.
//!
//! Rien ne tourne en continu. Une image n'est dessinée que si quelque chose change
//! ou si une animation est en cours.
use crate::gfx::*;
use std::collections::HashMap;
use windows::Win32::Foundation::HWND;

pub type Id = u64;

/// Identifiant stable à partir d'un nom.
pub fn id(s: &str) -> Id {
    s.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}
pub fn sub(a: Id, n: u64) -> Id {
    (a ^ n.wrapping_add(0x9E3779B97F4A7C15)).wrapping_mul(0x100000001b3).rotate_left(23)
}

#[derive(Default, Clone, Copy)]
pub struct Resp {
    pub hover: bool,
    pub down: bool,
    pub clicked: bool,
    pub right: bool,
    pub double: bool,
}

#[derive(Default)]
pub struct Ui {
    pub mouse: (f32, f32),
    pub hot: Id,
    pub active: Id,
    pub clicked: Id,
    pub right: Id,
    pub double: Id,
    pub focus: Id,
    pub kbd: bool,
    pub wheel: f32,
    /// Touches pressées depuis la dernière image : code et modificateurs.
    pub keys: Vec<(u32, u32)>,
    pub chars: String,
    zones: Vec<(R, Id, bool)>,
    next: Vec<(R, Id, bool)>,
    anims: HashMap<Id, (f32, f32, f32, u64)>, // valeur, vitesse, cible, dernière image
    pub dt: f32,
    pub frame: u64,
    pub moving: bool,
    pub still: bool, // animations réduites par Windows
    clip: Option<R>,
    /// Champs qui prennent le clavier au clic. `true` pour un champ de texte.
    pub fields: Vec<(Id, bool)>,
    fields_next: Vec<(Id, bool)>,
    /// Positions de la souris bouton enfoncé, pour un tracé fidèle.
    pub trail: Vec<(f32, f32)>,
    pub mid: bool,
    pub cursor: Cur,
}

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Cur {
    #[default]
    Arrow,
    Text,
    Cross,
    Move,
}

impl Ui {
    pub fn begin(&mut self, dt: f32) {
        self.dt = dt;
        self.frame += 1;
        self.moving = false;
        self.next.clear();
        self.fields_next.clear();
        self.cursor = Cur::Arrow;
    }

    pub fn end(&mut self) {
        std::mem::swap(&mut self.zones, &mut self.next);
        std::mem::swap(&mut self.fields, &mut self.fields_next);
        self.trail.clear();
        let f = self.frame;
        self.anims.retain(|_, a| a.3 + 2 > f);
        // Une action a pu changer la page après son dessin : on redessine une fois, même souris immobile.
        if self.clicked | self.right | self.double != 0 || !self.keys.is_empty() || !self.chars.is_empty() {
            self.moving = true;
        }
        self.clicked = 0;
        self.right = 0;
        self.double = 0;
        self.wheel = 0.0;
        self.keys.clear();
        self.chars.clear();
        // La mise en page a pu bouger sous le curseur.
        let hot = self.hit(self.mouse);
        if hot != self.hot {
            self.hot = hot;
            self.moving = true;
        }
    }

    /// La dernière zone dessinée est au-dessus des autres.
    pub fn hit(&self, p: (f32, f32)) -> Id {
        self.zones.iter().rev().find(|z| z.0.has(p)).map_or(0, |z| z.1)
    }

    pub fn set_clip(&mut self, c: Option<R>) {
        self.clip = c;
    }

    pub fn zone(&mut self, b: R, i: Id, focusable: bool) -> Resp {
        let v = self.clip.map_or(b, |c| c.inter(&b));
        if v.w > 0.0 && v.h > 0.0 {
            self.next.push((v, i, focusable));
        }
        let enter = self.focus == i && focusable && self.keys.iter().any(|k| matches!(k.0, 0x0D | 0x20));
        Resp {
            hover: self.hot == i && (self.active == 0 || self.active == i),
            down: self.active == i,
            clicked: self.clicked == i || enter,
            right: self.right == i,
            double: self.double == i,
        }
    }

    pub fn takes_focus(&mut self, i: Id, text: bool) {
        self.fields_next.push((i, text));
    }

    /// Un champ de texte a le clavier.
    pub fn typing(&self) -> bool {
        self.fields.iter().any(|f| f.1 && f.0 == self.focus)
    }

    pub fn focused(&self, i: Id) -> bool {
        self.kbd && self.focus == i
    }

    pub fn tab(&mut self, back: bool) {
        let v: Vec<Id> = self.zones.iter().filter(|z| z.2).map(|z| z.1).collect();
        // Une couche modale bloque tout ce qui se trouve dessous.
        if v.is_empty() {
            return;
        }
        let n = v.len();
        let i = v.iter().position(|&x| x == self.focus);
        self.focus = v[match (i, back) {
            (None, false) => 0,
            (None, true) => n - 1,
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
        }];
        self.kbd = true;
    }

    /// Une couche au-dessus de tout : les zones précédentes ne reçoivent plus ni clic ni clavier.
    pub fn block(&mut self, b: R, i: Id) -> Resp {
        self.next.iter_mut().for_each(|z| z.2 = false);
        self.zone(b, i, false)
    }

    /// Rapproche une valeur de sa cible, sans à-coups et indépendamment de la fréquence d'écran.
    pub fn anim(&mut self, i: Id, target: f32, ms: f32) -> f32 {
        self.anim_from(i, target, target, ms)
    }

    pub fn anim_from(&mut self, i: Id, start: f32, target: f32, ms: f32) -> f32 {
        let (still, f, dt) = (self.still, self.frame, self.dt);
        let a = self.anims.entry(i).or_insert((start, 0.0, target, f));
        a.2 = target;
        a.3 = f;
        if still {
            a.0 = target;
            a.1 = 0.0;
        } else if a.0 != target || a.1 != 0.0 {
            // Ressort à amortissement critique : accélère puis freine en douceur, sans rebond.
            // Plus fluide que l'ancien lissage, et toujours un seul exp par image.
            let w = 6000.0 / ms.max(1.0);
            let e = (-w * dt).exp();
            let (d, v) = (a.0 - target, a.1);
            a.0 = target + e * ((1.0 + w * dt) * d + dt * v);
            a.1 = e * (-(w * w) * dt * d + (1.0 - w * dt) * v);
            // On s'arrête quand la position et la vitesse sont assez proches de zéro.
            let thr = if target.abs() > 8.0 || d.abs() > 8.0 { 0.25 } else { 0.004 };
            if (a.0 - target).abs() < thr && a.1.abs() < thr * w.max(1.0) {
                a.0 = target;
                a.1 = 0.0;
            } else {
                self.moving = true;
            }
        }
        a.0
    }

    /// Place une valeur animée sans passer par les étapes.
    pub fn jump(&mut self, i: Id, v: f32) {
        self.anims.insert(i, (v, 0.0, v, self.frame));
    }

    pub fn value(&self, i: Id) -> Option<f32> {
        self.anims.get(&i).map(|a| a.0)
    }

    /// Nombre qui défile jusqu'à sa valeur, avec une fin exacte.
    pub fn count(&mut self, i: Id, target: f32, ms: f32) -> f32 {
        let v = self.anim_from(i, 0.0, 1.0, ms);
        target * v
    }

    /// Progression 0 à 1 depuis un instant donné, avec un arrêt en douceur.
    pub fn since(&mut self, t0: std::time::Instant, delay: f32, ms: f32) -> f32 {
        if self.still {
            return 1.0;
        }
        let t = ((t0.elapsed().as_secs_f32() * 1000.0 - delay) / ms).clamp(0.0, 1.0);
        if t < 1.0 {
            self.moving = true;
        }
        1.0 - (1.0 - t).powi(3)
    }

    pub fn key(&self, vk: u32, mods: u32) -> bool {
        self.keys.contains(&(vk, mods))
    }

    fn ring(&self, p: &P, b: R, rad: f32, i: Id) {
        if self.focused(i) {
            p.stroke(b.grow(3.0), rad + 3.0, 2.0, accent());
        }
    }

    // ------------------------------------------------------------ composants

    pub fn button(&mut self, p: &mut P, i: Id, b: R, ic: Option<Ic>, label: &str, kind: Btn) -> bool {
        let q = self.zone(b, i, true);
        let h = self.anim(sub(i, 1), q.hover as u8 as f32, 130.0);
        let d = self.anim(sub(i, 2), q.down as u8 as f32, 70.0);
        let v = b.grow(-2.0 * d).dy(-1.0 * h * (1.0 - d));
        let rad = 10.0;
        let ink = match kind {
            Btn::Main => {
                // Le bouton principal se soulève et s'éclaire au survol.
                if h > 0.02 {
                    p.with(0.3 * h, |p| p.fill_brand(v.grow(3.0).dy(3.0), rad + 3.0));
                }
                p.fill_brand(v, rad);
                p.fill(v, rad, rgba(0xFFFFFF, 0.14 * h));
                on_brand()
            }
            Btn::Plain => {
                p.fill(v, rad, blend(card_hi(), fg(), 0.08 * h));
                p.stroke(v, rad, 1.0, hair());
                fg()
            }
            Btn::Danger => {
                p.fill(v, rad, blend(rgb(0xC9304A), rgb(0xE0405B), h));
                white()
            }
        };
        p.fill(v, rad, rgba(0x000000, 0.18 * d));
        let size = if b.h > 46.0 { 16.0 } else { 14.0 };
        let tw = p.width(label, size, 600);
        let iw = if ic.is_some() { size + 14.0 } else { 0.0 };
        let x = v.x + (v.w - tw - iw) / 2.0;
        if let Some(k) = ic {
            p.icon(k, (x + size / 2.0 + 1.0, v.mid().1), size + 5.0, ink);
        }
        p.text(label, r(x + iw, v.y, tw + 4.0, v.h - 1.0), size, 600, Al::L, ink);
        self.ring(p, b, rad, i);
        q.clicked
    }

    pub fn icon_button(&mut self, p: &mut P, i: Id, b: R, ic: Ic, c: C, on: bool) -> bool {
        let q = self.zone(b, i, true);
        let h = self.anim(sub(i, 1), q.hover as u8 as f32, 130.0);
        let d = self.anim(sub(i, 2), q.down as u8 as f32, 70.0);
        p.fill(b, 8.0, veil(if on { 0.12 } else { 0.10 * h }));
        p.icon(ic, b.mid(), 18.0 * (1.0 - 0.1 * d), if on { fg() } else { blend(c, fg(), h) });
        self.ring(p, b, 8.0, i);
        q.clicked
    }

    pub fn toggle(&mut self, p: &mut P, i: Id, x: f32, y: f32, on: bool) -> bool {
        let b = r(x, y, 44.0, 24.0);
        let q = self.zone(b.grow(4.0), i, true);
        let t = self.anim(sub(i, 1), on as u8 as f32, 170.0);
        let h = self.anim(sub(i, 2), q.hover as u8 as f32, 130.0);
        p.fill(b, 12.0, blend(track(), fg(), 0.1 * h));
        p.with(t, |p| p.fill_brand(b, 12.0));
        // Le bouton s'étire pendant le trajet.
        let s = 5.0 * (t * std::f32::consts::PI).sin() + 2.0 * q.down as u8 as f32;
        let k = 8.0 + 0.6 * h;
        let m = x + 12.0 + 20.0 * t;
        p.fill(r(m - k - s * t, y + 12.0 - k, 2.0 * k + s, 2.0 * k), k, white());
        self.ring(p, b, 12.0, i);
        q.clicked
    }

    /// Choix exclusif entre quelques mots. Renvoie le nouveau choix.
    pub fn segment(&mut self, p: &mut P, i: Id, b: R, names: &[&str], cur: usize) -> Option<usize> {
        p.fill(b, 10.0, well());
        p.stroke(b, 10.0, 1.0, hair());
        let w = (b.w - 6.0) / names.len() as f32;
        // Les deux bords n'ont pas la même vitesse : le repère s'étire puis se pose.
        let goal = b.x + 3.0 + cur as f32 * w;
        let (x0, x1) = (self.anim(sub(i, 98), goal, 150.0), self.anim(sub(i, 99), goal, 260.0));
        p.fill_brand(r(x0.min(x1), b.y + 3.0, w + (x0 - x1).abs(), b.h - 6.0), 8.0);
        let mut pick = None;
        for (k, n) in names.iter().enumerate() {
            let me = sub(i, k as u64);
            let c = r(b.x + 3.0 + k as f32 * w, b.y + 3.0, w, b.h - 6.0);
            let q = self.zone(c, me, true);
            let h = self.anim(sub(me, 1), q.hover as u8 as f32, 130.0);
            let on = self.anim(sub(me, 2), (k == cur) as u8 as f32, 170.0);
            p.text(n, r(c.x, c.y, c.w, c.h - 1.0), 13.5, 600, Al::M, blend(blend(soft(), fg(), h), on_brand(), on));
            self.ring(p, c, 8.0, me);
            if q.clicked && k != cur {
                pick = Some(k);
            }
        }
        pick
    }

    /// Curseur de réglage. Renvoie la nouvelle valeur si elle change.
    pub fn slider(&mut self, p: &mut P, i: Id, b: R, v: u32, lo: u32, hi: u32) -> Option<u32> {
        let q = self.zone(b.grow(4.0), i, true);
        self.takes_focus(i, false);
        let step = ((hi - lo) / 20).max(1);
        let mut n = v;
        if q.down {
            let t = ((self.mouse.0 - b.x - 8.0) / (b.w - 16.0)).clamp(0.0, 1.0);
            n = (lo as f32 + t * (hi - lo) as f32).round() as u32;
        }
        if self.focus == i {
            if self.key(0x25, 0) {
                n = n.saturating_sub(step).max(lo);
            }
            if self.key(0x27, 0) {
                n = (n + step).min(hi);
            }
        }
        let t = (n - lo) as f32 / (hi - lo) as f32;
        let h = self.anim(sub(i, 1), (q.hover || q.down) as u8 as f32, 130.0);
        let y = b.mid().1;
        let kx = b.x + 8.0 + t * (b.w - 16.0);
        p.fill(r(b.x, y - 2.5, b.w, 5.0), 2.5, track());
        p.fill_brand(r(b.x, y - 2.5, kx - b.x, 5.0), 2.5);
        p.circle((kx, y), 9.0 + h, None, white());
        p.circle((kx, y), 9.0 + h, Some(1.0), veil(0.18));
        self.ring(p, b, 8.0, i);
        (n != v).then_some(n)
    }
}

impl Ui {
    /// Champ de texte sur une ligne. Renvoie `true` quand le texte change.
    #[allow(clippy::too_many_arguments)]
    pub fn field(&mut self, p: &mut P, me: Id, b: R, t: &mut Input, hint: &str, ic: Option<Ic>, hwnd: HWND) -> bool {
        let q = self.zone(b, me, true);
        self.takes_focus(me, true);
        if q.hover {
            self.cursor = Cur::Text;
        }
        if q.clicked {
            self.focus = me;
            t.all = false;
        }
        let on = self.focus == me;
        let before = t.text.clone();
        if on {
            t.feed(self, hwnd);
        }
        let changed = t.text != before;
        let f = self.anim(sub(me, 1), on as u8 as f32, 150.0);
        p.fill(b, 10.0, card());
        p.stroke(b, 10.0, 1.0, hair());
        p.with(f, |p| p.stroke_brand(b, 10.0, 1.5));
        let left = if let Some(ic) = ic {
            p.icon(ic, (b.x + 19.0, b.mid().1), 17.0, soft());
            36.0
        } else {
            14.0
        };
        let tb = r(b.x + left, b.y, b.w - left - 30.0, b.h - 1.0);
        if t.text.is_empty() {
            p.text(hint, tb, 14.0, 400, Al::L, soft());
        }
        let head: String = t.text.chars().take(t.at).collect();
        let cx = p.width(&head, 14.0, 400);
        let shift = (cx - tb.w + 4.0).max(0.0);
        p.clip(tb, |p| {
            if t.all {
                let w = p.width(&t.text, 14.0, 400);
                p.fill(r(tb.x - shift, b.y + 9.0, w, b.h - 18.0), 3.0, fade(accent(), 0.4));
            }
            if !t.text.is_empty() {
                p.text(&t.text, r(tb.x - shift, tb.y, 2000.0, tb.h), 14.0, 400, Al::L, fg());
            }
            if on && !t.all {
                p.fill(r(tb.x + cx - shift, b.y + 10.0, 1.5, b.h - 20.0), 0.0, accent());
            }
        });
        changed
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Btn {
    Main,
    Plain,
    Danger,
}

/// Texte modifiable : un curseur, tout sélectionner, plusieurs lignes si `multi`.
#[derive(Default, Clone)]
pub struct Input {
    pub text: String,
    pub at: usize, // position en caractères
    pub all: bool,
    pub multi: bool,
}

impl Input {
    pub fn of(s: &str) -> Input {
        Input { text: s.into(), at: s.chars().count(), ..Default::default() }
    }

    /// Applique les touches et les caractères reçus depuis la dernière image.
    pub fn feed(&mut self, ui: &mut Ui, hwnd: HWND) {
        for (vk, m) in ui.keys.clone() {
            if vk == 0x56 && m == 2 {
                if let Some(t) = crate::clipboard::get_text(hwnd) {
                    self.insert(&t.replace("\r\n", "\n"));
                }
            } else if vk == 0x0D && self.multi {
                self.insert("\n");
            } else {
                self.key(vk, m);
            }
        }
        if !ui.chars.is_empty() {
            self.insert(&ui.chars.clone());
        }
    }

    fn byte(&self, n: usize) -> usize {
        self.text.char_indices().nth(n).map_or(self.text.len(), |x| x.0)
    }
    pub fn insert(&mut self, s: &str) {
        if self.all {
            self.text.clear();
            self.at = 0;
            self.all = false;
        }
        let (multi, max) = (self.multi, if self.multi { 2000 } else { 80 });
        for c in s.chars().filter(|c| !c.is_control() || multi && *c == '\n') {
            if self.text.chars().count() < max {
                let b = self.byte(self.at);
                self.text.insert(b, c);
                self.at += 1;
            }
        }
    }
    /// Traite une touche. Renvoie `true` si elle a servi.
    pub fn key(&mut self, vk: u32, mods: u32) -> bool {
        let len = self.text.chars().count();
        if self.all && matches!(vk, 0x08 | 0x2E) {
            self.text.clear();
            self.at = 0;
            self.all = false;
            return true;
        }
        match (vk, mods) {
            (0x08, _) if self.at > 0 => {
                let b = self.byte(self.at - 1);
                self.text.remove(b);
                self.at -= 1;
            }
            (0x2E, _) if self.at < len => {
                let b = self.byte(self.at);
                self.text.remove(b);
            }
            (0x25, _) => self.at = self.at.saturating_sub(1),
            (0x27, _) => self.at = (self.at + 1).min(len),
            (0x24, _) => self.at = 0,
            (0x23, _) => self.at = len,
            (0x41, 2) => {
                self.all = len > 0;
                self.at = len;
                return true;
            }
            (0x08 | 0x2E, _) => {}
            _ => return false,
        }
        self.all = false;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn input_edits_accents() {
        let mut i = Input::default();
        i.insert("été");
        i.key(0x25, 0);
        i.key(0x08, 0);
        assert_eq!(i.text, "éé");
        i.insert("\u{8}x");
        assert_eq!(i.text, "éxé");
        i.key(0x41, 2);
        i.insert("a");
        assert_eq!(i.text, "a");
    }
}
