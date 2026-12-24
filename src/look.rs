//! Couleurs de l'interface : thèmes, couleur d'accent et arrondi des coins.
//!
//! Une seule palette est active à la fois. Les pages la lisent à chaque image,
//! un changement de thème peut donc se faire en fondu, sans rien recréer.
use std::sync::RwLock;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

pub type C = D2D1_COLOR_F;

pub const fn rgb(v: u32) -> C {
    rgba(v, 1.0)
}
pub const fn rgba(v: u32, a: f32) -> C {
    C { r: (v >> 16 & 255) as f32 / 255.0, g: (v >> 8 & 255) as f32 / 255.0, b: (v & 255) as f32 / 255.0, a }
}
pub fn fade(c: C, a: f32) -> C {
    C { a: c.a * a, ..c }
}
pub fn blend(a: C, b: C, t: f32) -> C {
    let f = |x: f32, y: f32| x + (y - x) * t;
    C { r: f(a.r, b.r), g: f(a.g, b.g), b: f(a.b, b.b), a: f(a.a, b.a) }
}

/// Luminance relative, de 0 (noir) à 1 (blanc).
pub fn lum(c: C) -> f32 {
    let f = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
}

/// Contraste entre deux couleurs opaques, de 1 à 21.
pub fn contrast(a: C, b: C) -> f32 {
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Éclaircit ou assombrit une couleur jusqu'à ce qu'elle se lise sur ce fond.
fn readable(c: C, on: C, want: f32) -> C {
    let to = if lum(on) > 0.4 { rgb(0x000000) } else { rgb(0xFFFFFF) };
    (0..=20).map(|i| blend(c, to, i as f32 * 0.05)).find(|c| contrast(*c, on) >= want).unwrap_or(to)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Palette {
    pub bg: C,
    pub side: C,
    pub card: C,
    pub card_hi: C,
    pub pop: C,
    pub well: C,
    pub track: C,
    pub view: C,
    pub line: C,
    pub fg: C,
    pub soft: C,
    pub accent: C,
    pub danger: C,
    pub warn: C,
    /// Voile posé au survol : blanc sur un thème sombre, foncé sur un thème clair.
    pub ink: C,
    /// Dégradé de la marque et texte posé dessus.
    pub grad: [C; 3],
    pub on: C,
    pub shadow: f32,
    pub halo: f32,
}

impl Palette {
    pub fn mix(&self, o: &Palette, t: f32) -> Palette {
        let b = |a: C, c: C| blend(a, c, t);
        let f = |x: f32, y: f32| x + (y - x) * t;
        Palette {
            bg: b(self.bg, o.bg),
            side: b(self.side, o.side),
            card: b(self.card, o.card),
            card_hi: b(self.card_hi, o.card_hi),
            pop: b(self.pop, o.pop),
            well: b(self.well, o.well),
            track: b(self.track, o.track),
            view: b(self.view, o.view),
            line: b(self.line, o.line),
            fg: b(self.fg, o.fg),
            soft: b(self.soft, o.soft),
            accent: b(self.accent, o.accent),
            danger: b(self.danger, o.danger),
            warn: b(self.warn, o.warn),
            ink: b(self.ink, o.ink),
            grad: [0, 1, 2].map(|i| b(self.grad[i], o.grad[i])),
            on: b(self.on, o.on),
            shadow: f(self.shadow, o.shadow),
            halo: f(self.halo, o.halo),
        }
    }
}

pub struct Theme {
    pub name: &'static str,
    pub light: bool,
    bg: u32,
    side: u32,
    card: u32,
    card_hi: u32,
    fg: u32,
    soft: u32,
    grad: [u32; 3],
}

const fn th(name: &'static str, light: bool, c: [u32; 6], grad: [u32; 3]) -> Theme {
    Theme { name, light, bg: c[0], side: c[1], card: c[2], card_hi: c[3], fg: c[4], soft: c[5], grad }
}

/// L'ordre est enregistré dans les réglages : un nouveau thème s'ajoute à la fin.
pub const THEMES: [Theme; 20] = [
    th("Zonshot", false, [0x0F172A, 0x0B1222, 0x172238, 0x1F2C47, 0xF5F8FE, 0xA9B6CE], [0x8B2CF5, 0x4287FF, 0x08C9E8]),
    th("Encre", false, [0x000000, 0x0B0B0E, 0x121216, 0x1E1E25, 0xF7F7FA, 0xA6A6B2], [0x6D5BFF, 0xA65BFF, 0xFF5BD0]),
    th("Charbon", false, [0x17181B, 0x101113, 0x212327, 0x2D3036, 0xF4F5F7, 0xACB0B9], [0xFF7A45, 0xFFA53D, 0xFFC94A]),
    th("Abysse", false, [0x081A20, 0x05141A, 0x0F272F, 0x183640, 0xF0FAFA, 0x9ABAC2], [0x0E8F8A, 0x1FC2A8, 0x7CF0C0]),
    th("Sapin", false, [0x0F1A14, 0x0A130E, 0x18281E, 0x23382B, 0xF2F9F3, 0xA5BDAE], [0x2E9E5B, 0x5CC66A, 0xB5E05A]),
    th("Prune", false, [0x1A1024, 0x130B1B, 0x281A38, 0x37264C, 0xFBF5FF, 0xBDADD0], [0xA12BFF, 0xE03BD0, 0xFF6FA3]),
    th("Braise", false, [0x1D1113, 0x150B0D, 0x2B1A1D, 0x3C2528, 0xFFF5F3, 0xCDAEB0], [0xE0243F, 0xFF5A3C, 0xFFA24A]),
    th("Cacao", false, [0x1B1512, 0x130F0C, 0x29201B, 0x3A2E27, 0xFBF6F0, 0xC5B2A3], [0xC47A3A, 0xE3A857, 0xF4D58A]),
    th("Papier", true, [0xF3F5FA, 0xFFFFFF, 0xFFFFFF, 0xEBEFF7, 0x141B2D, 0x55617A], [0x7A22E6, 0x3B7BF5, 0x08A9C9]),
    th("Givre", true, [0xE7F1F8, 0xF7FBFE, 0xFFFFFF, 0xE0ECF5, 0x10222F, 0x4C6375], [0x1559C9, 0x1F87E8, 0x2FB9E6]),
    th("Pêche", true, [0xFFF1E9, 0xFFFAF7, 0xFFFFFF, 0xFFE8DB, 0x33201A, 0x755648], [0xE23F62, 0xF56A3D, 0xFFA340]),
    th("Lilas", true, [0xF3EEFC, 0xFBF9FF, 0xFFFFFF, 0xECE4FA, 0x22173A, 0x605274], [0x6330E0, 0x944CF0, 0xD665E6]),
    th("Océan", false, [0x0A1824, 0x07121C, 0x12283A, 0x1C3A52, 0xEFF6FC, 0xA2B6C8], [0x1E6FE0, 0x2AA7E0, 0x53E0C8]),
    th("Minuit", false, [0x0A0F1E, 0x060A16, 0x141B30, 0x1E2742, 0xF2F5FD, 0xA6B0C8], [0x4454FF, 0x5B8CFF, 0x5BE0FF]),
    th("Néon", false, [0x0D0B1A, 0x090713, 0x181428, 0x241E3A, 0xF4F1FF, 0xADA6C6], [0xFF2EA6, 0x9B4BFF, 0x3BD4FF]),
    th("Rubis", false, [0x1A0E14, 0x12090E, 0x291722, 0x3A2231, 0xFEF2F7, 0xCDA9BC], [0xE01E5A, 0xFF4D7D, 0xFF8AB0]),
    th("Or", false, [0x1A160C, 0x120F08, 0x292213, 0x3A3120, 0xFBF7EC, 0xC6BBA0], [0xC79A2E, 0xE6C047, 0xF4E08A]),
    th("Menthe", true, [0xE9F7F0, 0xF6FDFA, 0xFFFFFF, 0xE1F2EA, 0x10281F, 0x45645A], [0x11A86B, 0x1FC28A, 0x4FD6A0]),
    th("Ciel", true, [0xEAF2FD, 0xF7FAFF, 0xFFFFFF, 0xE2ECFA, 0x12213A, 0x4C5E78], [0x2563EB, 0x3B82F6, 0x60A5FA]),
    th("Sable", true, [0xFAF4E8, 0xFFFCF5, 0xFFFFFF, 0xF2E9D5, 0x2A2213, 0x6B5C44], [0xB07D1E, 0xE0A845, 0xEFC66A]),
];

pub const ACCENTS: [(&str, [u32; 3]); 8] = [
    ("Aurore", [0x8B2CF5, 0x4287FF, 0x08C9E8]),
    ("Lagon", [0x1559C9, 0x1BA0D9, 0x35E0C0]),
    ("Pomme", [0x1F9D55, 0x57C65A, 0xC6E650]),
    ("Soleil", [0xF97316, 0xFBB324, 0xFDE047]),
    ("Corail", [0xFF4F8B, 0xFF7A59, 0xFFB24A]),
    ("Cerise", [0xC9153F, 0xEE3A68, 0xFF86B0]),
    ("Raisin", [0x6D28D9, 0xA855F7, 0xF072E0]),
    ("Acier", [0x55657F, 0x8395B3, 0xC3D0E3]),
];
/// Valeur de `Config::accent` pour la couleur choisie par l'utilisateur.
pub const CUSTOM: usize = ACCENTS.len() + 1;

/// Multiplie les rayons dessinés par les pages.
pub const ROUND: [f32; 3] = [0.85, 1.4, 2.0];

/// Les trois couleurs du dégradé, selon le thème et l'accent choisi.
pub fn gradient(theme: usize, accent: usize, custom: u32) -> [C; 3] {
    match accent {
        0 => THEMES[theme].grad.map(rgb),
        CUSTOM => {
            let c = rgb(custom);
            [blend(c, rgb(0x000000), 0.2), c, blend(c, rgb(0xFFFFFF), 0.28)]
        }
        n => ACCENTS[(n - 1).min(ACCENTS.len() - 1)].1.map(rgb),
    }
}

pub fn palette(theme: usize, accent: usize, custom: u32) -> Palette {
    let t = &THEMES[theme.min(THEMES.len() - 1)];
    let grad = gradient(theme.min(THEMES.len() - 1), accent, custom);
    let (bg, card, hi, fg) = (rgb(t.bg), rgb(t.card), rgb(t.card_hi), rgb(t.fg));
    let (black, white) = (rgb(0x000000), rgb(0xFFFFFF));
    // Le texte d'un bouton doit se lire sur tout le dégradé.
    let worst = |c: C| grad.iter().map(|g| contrast(*g, c)).fold(f32::MAX, f32::min);
    let ink = rgb(0x14101F);
    let on = if worst(white) >= 1.9 || worst(white) >= worst(ink) { white } else { ink };
    let base = if t.light { grad[1] } else { grad[2] };
    Palette {
        bg,
        side: rgb(t.side),
        card,
        card_hi: hi,
        pop: if t.light { white } else { blend(card, hi, 0.45) },
        well: if t.light { blend(bg, black, 0.05) } else { blend(bg, black, 0.38) },
        track: if t.light { blend(hi, fg, 0.12) } else { blend(hi, fg, 0.13) },
        view: if t.light { bg } else { blend(bg, black, 0.5) },
        line: if t.light { fade(fg, 0.1) } else { fade(white, 0.08) },
        fg,
        soft: rgb(t.soft),
        accent: readable(base, card, 4.0),
        danger: if t.light { rgb(0xC9264A) } else { rgb(0xFF6B81) },
        warn: if t.light { rgb(0x9A5B00) } else { rgb(0xFFC15E) },
        ink: if t.light { fg } else { white },
        grad,
        on,
        shadow: if t.light { 0.3 } else { 1.0 },
        halo: if t.light { 0.16 } else { 0.2 },
    }
}

/// Pour l'écran de capture et la barre des GIF : toujours sombres, aux couleurs du thème.
pub fn overlay(theme: usize, accent: usize, custom: u32) -> Palette {
    let own = palette(0, 0, 0);
    let grad = gradient(theme.min(THEMES.len() - 1), accent, custom);
    let on = palette(theme, accent, custom).on;
    Palette { grad, on, accent: readable(grad[2], own.card, 4.0), ..own }
}

static PAL: RwLock<Option<Palette>> = RwLock::new(None);

pub fn set_palette(p: Palette) {
    if let Ok(mut g) = PAL.write() {
        *g = Some(p);
    }
}
pub fn pal() -> Palette {
    PAL.read().ok().and_then(|g| *g).unwrap_or_else(|| {
        let p = palette(0, 0, 0);
        set_palette(p);
        p
    })
}

fn get<T>(f: impl Fn(&Palette) -> T) -> T {
    if let Ok(g) = PAL.read() {
        if let Some(p) = &*g {
            return f(p);
        }
    }
    f(&pal())
}

macro_rules! colors {
    ($($n:ident $f:ident)*) => { $(pub fn $n() -> C { get(|p| p.$f) })* };
}
colors!(bg bg side side card card card_hi card_hi pop pop well well track track view_bg view hair line fg fg soft soft accent accent danger danger warn warn on_brand on);

/// Voile léger au-dessus d'une surface.
pub fn veil(a: f32) -> C {
    get(|p| fade(p.ink, a))
}
/// Fond des petits boutons posés sur une image.
pub fn pill() -> C {
    get(|p| fade(p.card, 0.94))
}
pub fn white() -> C {
    rgb(0xFFFFFF)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_theme_is_readable() {
        for (i, t) in THEMES.iter().enumerate() {
            for a in 0..=CUSTOM {
                for custom in [0x000000, 0xFFFFFF, 0xFF3B4E, 0x808000] {
                    let p = palette(i, a, custom);
                    for back in [p.bg, p.side, p.card, p.card_hi, p.pop] {
                        assert!(contrast(p.fg, back) >= 7.0, "{} texte", t.name);
                        assert!(contrast(p.soft, back) >= 4.5, "{} discret {:.2}", t.name, contrast(p.soft, back));
                    }
                    assert!(contrast(p.accent, p.card) >= 3.9, "{} accent {a}", t.name);
                    assert!(contrast(p.warn, p.card) >= 4.5 && contrast(p.danger, p.card) >= 4.5, "{} alertes", t.name);
                    let mid = contrast(p.on, p.grad[1]);
                    assert!(mid >= 2.4, "{} bouton {a} {custom:06X} {mid:.2}", t.name);
                }
            }
        }
    }
    #[test]
    fn mix_ends_are_exact() {
        let (a, b) = (palette(0, 0, 0), palette(8, 3, 0));
        assert_eq!(a.mix(&b, 0.0), a);
        assert!(contrast(a.mix(&b, 1.0).bg, b.bg) < 1.001);
    }
}
