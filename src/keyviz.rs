//! Visualiseur de frappe, style Medal. Un petit clavier compact et une souris
//! dans un coin de la vidéo, les touches s'allument quand on les presse.
//!
//! Rien ne s'affiche à l'écran : le panneau est dessiné en mémoire, et le
//! moteur d'OBS le pose dans l'image filmée (voir `video`).
//!
//! Points d'optimisation : objets GDI créés une seule fois, étiquettes
//! pré-encodées en UTF-16, et redessin uniquement quand une touche change,
//! jamais en continu. L'allumage se fait par position physique (scancode),
//! donc juste quelle que soit la disposition.
use crate::capture::Dib;
use std::cell::RefCell;
use std::sync::Mutex;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::*;

// ---------------------------------------------------------------- dispositions

/// Les 10 dispositions, les plus connues d'abord. Trois rangées de lettres
/// (haut, milieu, bas). L'allumage ne dépend pas de ces lettres, elles ne font
/// qu'étiqueter les touches.
pub const LAYOUTS: [(&str, [&str; 3]); 10] = [
    ("QWERTY", ["QWERT", "ASDFG", "ZXCVB"]),
    ("AZERTY", ["AZERT", "QSDFG", "WXCVB"]),
    ("QWERTZ", ["QWERT", "ASDFG", "YXCVB"]),
    ("Dvorak", ["',.PY", "AOEUI", ";QJKX"]),
    ("Colemak", ["QWFPG", "ARSTD", "ZXCVB"]),
    ("Colemak-DH", ["QWFPB", "ARSTG", "ZXCDV"]),
    ("Workman", ["QDRWB", "ASHTG", "ZXMCV"]),
    ("QZERTY", ["QWERT", "ASDFG", "ZXCVB"]),
    ("Dvorak prog.", ["',.PY", "AOEUI", ";QJKX"]),
    ("Norman", ["QWDFK", "ASETG", "ZXCVB"]),
];

// ---------------------------------------------------------------- grille

#[derive(Clone)]
struct Key {
    code: u32,
    alt: u32, // code secondaire (droite) pour Maj/Ctrl/Alt, sinon 0
    label: Vec<u16>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

enum Lab {
    Txt(&'static str),
    Letter(usize, usize),
}

// Une touche de description : code physique, code secondaire, largeur en unités,
// étiquette.
struct Spec(u32, u32, f32, Lab);

fn rows() -> [Vec<Spec>; 5] {
    [
        vec![
            Spec(0x01, 0, 1.3, Lab::Txt("Esc")),
            Spec(0x02, 0, 1.0, Lab::Txt("1")),
            Spec(0x03, 0, 1.0, Lab::Txt("2")),
            Spec(0x04, 0, 1.0, Lab::Txt("3")),
            Spec(0x05, 0, 1.0, Lab::Txt("4")),
            Spec(0x06, 0, 1.0, Lab::Txt("5")),
        ],
        vec![
            Spec(0x0F, 0, 1.5, Lab::Txt("Tab")),
            Spec(0x10, 0, 1.0, Lab::Letter(0, 0)),
            Spec(0x11, 0, 1.0, Lab::Letter(0, 1)),
            Spec(0x12, 0, 1.0, Lab::Letter(0, 2)),
            Spec(0x13, 0, 1.0, Lab::Letter(0, 3)),
            Spec(0x14, 0, 1.0, Lab::Letter(0, 4)),
        ],
        vec![
            Spec(0x3A, 0, 1.75, Lab::Txt("Caps")),
            Spec(0x1E, 0, 1.0, Lab::Letter(1, 0)),
            Spec(0x1F, 0, 1.0, Lab::Letter(1, 1)),
            Spec(0x20, 0, 1.0, Lab::Letter(1, 2)),
            Spec(0x21, 0, 1.0, Lab::Letter(1, 3)),
            Spec(0x22, 0, 1.0, Lab::Letter(1, 4)),
        ],
        vec![
            Spec(0x2A, 0x36, 2.1, Lab::Txt("Shift")),
            Spec(0x2C, 0, 1.0, Lab::Letter(2, 0)),
            Spec(0x2D, 0, 1.0, Lab::Letter(2, 1)),
            Spec(0x2E, 0, 1.0, Lab::Letter(2, 2)),
            Spec(0x2F, 0, 1.0, Lab::Letter(2, 3)),
            Spec(0x30, 0, 1.0, Lab::Letter(2, 4)),
        ],
        vec![
            Spec(0x1D, 0xE01D, 1.5, Lab::Txt("Ctrl")),
            Spec(0xE05B, 0, 1.25, Lab::Txt("Win")),
            Spec(0x38, 0xE038, 1.25, Lab::Txt("Alt")),
            Spec(0x39, 0, 3.0, Lab::Txt("")),
        ],
    ]
}

/// Construit la grille en pixels et la taille du panneau.
fn build(layout: usize, k: f32, mouse: bool) -> (Vec<Key>, i32, i32, i32, i32, i32) {
    let lay = LAYOUTS.get(layout).unwrap_or(&LAYOUTS[0]).1;
    let u = (30.0 * k).round() as i32;
    let g = (4.0 * k).round() as i32;
    let pad = (12.0 * k).round() as i32;
    let (kb_x, kb_y) = (pad, pad);

    let mut keys = Vec::new();
    let mut kb_w = 0;
    for (ri, row) in rows().into_iter().enumerate() {
        let mut x = kb_x;
        let y = kb_y + ri as i32 * (u + g);
        for Spec(code, alt, wu, lab) in row {
            let w = (wu * u as f32).round() as i32;
            let label: Vec<u16> = match lab {
                Lab::Txt(t) => t.encode_utf16().collect(),
                Lab::Letter(r, c) => lay[r].chars().nth(c).map(|ch| vec![ch as u16]).unwrap_or_default(),
            };
            keys.push(Key { code, alt, label, x, y, w, h: u });
            x += w + g;
        }
        kb_w = kb_w.max(x - g - kb_x);
    }
    let kb_h = 5 * u + 4 * g;
    let (mut pw, ph) = (pad + kb_w + pad, pad + kb_h + pad);
    // Place de la souris à droite du clavier.
    let mouse_w = (2.9 * u as f32) as i32;
    if mouse {
        pw += (14.0 * k) as i32 + mouse_w;
    }
    (keys, pw, ph, kb_x + kb_w, kb_y, mouse_w)
}


// ---------------------------------------------------------------- état

struct Viz {
    hwnd: HWND,
    kb_hook: HHOOK,
    ms_hook: HHOOK,
    keys: Vec<Key>,
    pw: i32,
    ph: i32,
    mouse_x: i32,
    mouse_y: i32,
    mouse_w: i32,
    mouse_h: i32,
    down: Vec<u32>,
    mouse: u8,          // bits : gauche, droite, milieu, pouce arrière, pouce avant
    wheel: Option<bool>, // molette récente, true = haut
    show_mouse: bool,
    kb_on: bool,
    mouse_on: bool,
    /// Échelle du grand dessin.
    k: f32,
    // objets GDI gardés
    mem: Dib,
    /// Opacité de chaque point : coins arrondis, fond un peu transparent.
    mask: Vec<u8>,
    font: HFONT,
    small: HFONT,
    /// Fond, touche, arête du haut, ombre du bas, puis les trois mêmes pour une touche pressée.
    br: [HBRUSH; 7],
}

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}
const BG: COLORREF = rgb(15, 17, 23);
const KEY: COLORREF = rgb(40, 44, 55);
const EDGE: COLORREF = rgb(70, 76, 92);
const LOW: COLORREF = rgb(25, 28, 36);
const HI: COLORREF = rgb(60, 120, 255);
const HI_TOP: COLORREF = rgb(130, 170, 255);
const HI_LOW: COLORREF = rgb(32, 74, 190);

thread_local! {
    static VIZ: RefCell<Option<Viz>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&mut Viz) -> T) -> Option<T> {
    VIZ.with(|v| v.try_borrow_mut().ok().and_then(|mut v| v.as_mut().map(f)))
}

const CLASS: PCWSTR = w!("ZonshotKeyViz");

/// Le panneau prêt à poser dans la vidéo, en BGRA. `turn` change à chaque dessin.
pub struct Panel {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
    pub turn: u32,
}

/// Lu par le fil graphique d'OBS, écrit par celui qui écoute le clavier.
pub static PANEL: Mutex<Panel> = Mutex::new(Panel { w: 0, h: 0, px: Vec::new(), turn: 0 });

/// Le dessin se fait trois fois plus grand, puis se réduit : bords et lettres sont lisses.
const BIG: i32 = 3;

/// Opacité du panneau : 225 au milieu, coins arrondis lissés.
fn mask(w: i32, h: i32, rad: f32) -> Vec<u8> {
    let mut v = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let d = |p: i32, n: i32| (rad - (p as f32 + 0.5)).max(p as f32 + 0.5 - (n as f32 - rad)).max(0.0);
            let (dx, dy) = (d(x, w), d(y, h));
            let edge = (rad + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
            v.push((225.0 * edge) as u8);
        }
    }
    v
}

/// Écoute le clavier et la souris, et dessine le panneau en mémoire. Rend sa
/// taille en pixels.
pub fn start(k: f32, layout: usize, show_mouse: bool) -> Option<(u32, u32)> {
    unsafe { start_inner(k, layout, show_mouse) }
}

unsafe fn start_inner(k: f32, layout: usize, show_mouse: bool) -> Option<(u32, u32)> {
    let inst: HINSTANCE = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).ok()?.into();
    let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: CLASS, ..Default::default() };
    RegisterClassW(&wc);

    let (keys, pw, ph, kb_right, kb_y, mouse_w) = build(layout, k, show_mouse);

    // Fenêtre de messages : elle porte les minuteries et n'est jamais visible.
    let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), CLASS, w!("Zonshot"), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(inst), None).ok()?;

    // Image en mémoire créée une fois.
    let screen = GetDC(None);
    let mem = Dib::new(screen, pw * BIG, ph * BIG);
    ReleaseDC(None, screen);
    let Some(mem) = mem else {
        let _ = DestroyWindow(hwnd);
        return None;
    };

    let kb = k * BIG as f32;
    let pitch = (FF_DONTCARE.0 | VARIABLE_PITCH.0) as u32;
    let face = |size: f32| CreateFontW((size * kb) as i32, 0, 0, 0, FW_SEMIBOLD.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, pitch, w!("Segoe UI"));

    let viz = Viz {
        hwnd,
        kb_hook: HHOOK::default(),
        ms_hook: HHOOK::default(),
        keys,
        pw,
        ph,
        mouse_x: kb_right + (14.0 * k) as i32,
        mouse_y: kb_y,
        mouse_w,
        mouse_h: ph - 2 * kb_y,
        k: kb,
        down: Vec::new(),
        mouse: 0,
        wheel: None,
        show_mouse,
        kb_on: true,
        mouse_on: true,
        mem,
        mask: mask(pw, ph, 14.0 * k),
        font: face(17.0),
        small: face(13.0),
        br: [BG, KEY, EDGE, LOW, HI, HI_TOP, HI_LOW].map(|c| CreateSolidBrush(c)),
    };
    VIZ.with(|v| *v.borrow_mut() = Some(viz));

    // Écoutes clavier et souris globales. Elles tournent sur ce fil, qui a une
    // boucle de messages (le processus d'enregistrement).
    let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_hook), Some(inst), 0).ok();
    let ms = SetWindowsHookExW(WH_MOUSE_LL, Some(ms_hook), Some(inst), 0).ok();
    with(|v| {
        v.kb_hook = kb.unwrap_or_default();
        v.ms_hook = ms.unwrap_or_default();
    });

    refresh_devices();
    with(|v| v.render());
    SetTimer(Some(hwnd), 9, 1000, None); // sondage branchement périphériques
    Some((pw as u32, ph as u32))
}

/// Arrête l'affichage et libère tout.
pub fn stop() {
    VIZ.with(|cell| {
        if let Some(v) = cell.borrow_mut().take() {
            unsafe {
                if !v.kb_hook.is_invalid() {
                    let _ = UnhookWindowsHookEx(v.kb_hook);
                }
                if !v.ms_hook.is_invalid() {
                    let _ = UnhookWindowsHookEx(v.ms_hook);
                }
                let _ = KillTimer(Some(v.hwnd), 9);
                let _ = DeleteObject(v.font.into());
                let _ = DeleteObject(v.small.into());
                for b in v.br {
                    let _ = DeleteObject(b.into());
                }
                let _ = DestroyWindow(v.hwnd);
            }
        }
    });
}

/// Touches enfoncées et masque souris, pour les tests.
#[allow(dead_code)]
pub fn pressed() -> (Vec<u32>, u8) {
    with(|v| (v.down.clone(), v.mouse)).unwrap_or_default()
}

fn active(v: &Viz, key: &Key) -> bool {
    v.down.iter().any(|&c| c == key.code || (key.alt != 0 && c == key.alt))
}

impl Viz {
    /// Réduit le dessin et le donne à la vidéo, avec son opacité.
    fn publish(&self) {
        let mut p = PANEL.lock().unwrap_or_else(|e| e.into_inner());
        (p.w, p.h) = (self.pw as u32, self.ph as u32);
        p.px.clear();
        let (big, wide, n) = (self.mem.pixels(), (self.pw * BIG) as usize, BIG as usize);
        for y in 0..self.ph as usize {
            for x in 0..self.pw as usize {
                // Rouge et bleu s'additionnent ensemble, le vert à part.
                let (mut rb, mut g) = (0u32, 0u32);
                for row in 0..n {
                    let at = (y * n + row) * wide + x * n;
                    for c in &big[at..at + n] {
                        rb += c & 0x00FF_00FF;
                        g += c >> 8 & 0xFF;
                    }
                }
                let m = (n * n) as u32;
                let (r, b) = ((rb >> 16) / m, (rb & 0xFFFF) / m);
                p.px.push(b | (g / m) << 8 | r << 16 | (self.mask[y * self.pw as usize + x] as u32) << 24);
            }
        }
        p.turn = p.turn.wrapping_add(1);
    }

    /// Un rectangle plein aux coins ronds.
    unsafe fn block(&self, r: RECT, rad: f32, br: HBRUSH) {
        let dc = self.mem.dc;
        SelectObject(dc, GetStockObject(NULL_PEN));
        SelectObject(dc, br.into());
        let d = (rad * 2.0 * self.k) as i32;
        // Sans contour, GDI oublie la dernière ligne et la dernière colonne.
        let _ = RoundRect(dc, r.left, r.top, r.right + 1, r.bottom + 1, d, d);
    }

    /// Une touche en relief. Pressée, elle s'allume et s'enfonce.
    unsafe fn cap(&self, r: RECT, rad: f32, on: bool) -> RECT {
        let u = self.k;
        let [_, key, edge, low, hi, hi_top, hi_low] = self.br;
        let (face, top, under) = if on { (hi, hi_top, hi_low) } else { (key, edge, low) };
        let depth = if on { 1.0 } else { 2.5 } * u;
        let sink = if on { 1.5 * u } else { 0.0 } as i32;
        self.block(r, rad, under);
        let f = RECT { top: r.top + sink, bottom: r.bottom - depth as i32, ..r };
        self.block(f, rad, top);
        let line = (1.0 * u) as i32;
        let inner = RECT { left: f.left + line, top: f.top + line, right: f.right - line, bottom: f.bottom };
        self.block(inner, (rad - 1.0).max(1.0), face);
        inner
    }

    unsafe fn label(&self, text: &[u16], mut r: RECT, small: bool, c: COLORREF) {
        if text.is_empty() {
            return;
        }
        let dc = self.mem.dc;
        SelectObject(dc, if small { self.small } else { self.font }.into());
        SetTextColor(dc, c);
        DrawTextW(dc, &mut text.to_vec(), &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOCLIP);
    }

    fn render(&self) {
        unsafe {
            let dc = self.mem.dc;
            FillRect(dc, &RECT { left: 0, top: 0, right: self.pw * BIG, bottom: self.ph * BIG }, self.br[0]);
            SetBkMode(dc, TRANSPARENT);
            let big = |x: i32, y: i32, w: i32, h: i32| RECT { left: x * BIG, top: y * BIG, right: (x + w) * BIG, bottom: (y + h) * BIG };
            for key in &self.keys {
                let on = active(self, key);
                let face = self.cap(big(key.x, key.y, key.w, key.h), 6.0, on);
                let c = if on { rgb(255, 255, 255) } else { rgb(226, 230, 240) };
                self.label(&key.label, face, key.label.len() > 1, c);
            }
            if self.show_mouse {
                self.draw_mouse(big(self.mouse_x, self.mouse_y, self.mouse_w, self.mouse_h));
            }
            let kb = big(self.keys[0].x, self.keys[0].y, self.mouse_x - self.keys[0].x, self.mouse_h);
            for (off, area, t) in [(!self.kb_on, kb, "Clavier déconnecté"), (self.show_mouse && !self.mouse_on, big(self.mouse_x, self.mouse_y, self.mouse_w, self.mouse_h), "Débranchée")] {
                if off {
                    let mid = (area.top + area.bottom) / 2;
                    let h = (13.0 * self.k) as i32;
                    self.block(RECT { top: mid - h, bottom: mid + h, ..area }, 6.0, self.br[0]);
                    self.label(&t.encode_utf16().collect::<Vec<_>>(), RECT { top: mid - h, bottom: mid + h, ..area }, true, rgb(255, 96, 96));
                }
            }
            let _ = GdiFlush();
        }
        self.publish();
    }

    /// La souris vue de dessus : deux boutons, la molette et les deux boutons du pouce.
    unsafe fn draw_mouse(&self, r: RECT) {
        let dc = self.mem.dc;
        let u = self.k;
        let [bg, key, edge, low, hi, _, _] = self.br;
        let side = (5.0 * u) as i32;
        let b = RECT { left: r.left + side, ..r };
        let (w, h) = (b.right - b.left, b.bottom - b.top);
        // Boutons du pouce, à gauche, un peu sortis du corps.
        for (bit, y) in [(16u8, 0.40), (8, 0.54)] {
            let top = b.top + (h as f32 * y) as i32;
            let t = RECT { left: r.left, top, right: b.left + (8.0 * u) as i32, bottom: top + (h as f32 * 0.12) as i32 };
            self.block(t, 2.5, if self.mouse & bit != 0 { hi } else { edge });
        }
        let round = w as f32 / u * 0.46;
        self.block(b, round, low);
        let body = RECT { bottom: b.bottom - (2.5 * u) as i32, ..b };
        self.block(body, round, edge);
        let line = (1.0 * u) as i32;
        let inner = RECT { left: body.left + line, top: body.top + line, right: body.right - line, bottom: body.bottom };
        self.block(inner, round - 1.0, key);
        // Boutons : la couleur suit la forme du corps.
        let d = ((round - 1.0) * 2.0 * u) as i32;
        let clip = CreateRoundRectRgn(inner.left, inner.top, inner.right + 1, inner.bottom + 1, d, d);
        SelectClipRgn(dc, Some(clip));
        let mid = (inner.left + inner.right) / 2;
        let split = inner.top + (h as f32 * 0.40) as i32;
        let half = (1.0 * u) as i32;
        if self.mouse & 1 != 0 {
            FillRect(dc, &RECT { right: mid, bottom: split, ..inner }, hi);
        }
        if self.mouse & 2 != 0 {
            FillRect(dc, &RECT { left: mid, bottom: split, ..inner }, hi);
        }
        FillRect(dc, &RECT { left: mid - half / 2, top: inner.top, right: mid + half - half / 2, bottom: split }, low);
        FillRect(dc, &RECT { top: split, bottom: split + half, ..inner }, low);
        SelectClipRgn(dc, None);
        let _ = DeleteObject(clip.into());
        // Molette, avec le sens quand elle tourne.
        let (ww, wt, wb) = ((5.0 * u) as i32, inner.top + (h as f32 * 0.10) as i32, inner.top + (h as f32 * 0.31) as i32);
        let wheel = RECT { left: mid - ww, top: wt, right: mid + ww, bottom: wb };
        self.block(wheel, 5.0, bg);
        let pad = (1.5 * u) as i32;
        let core = RECT { left: wheel.left + pad, top: wt + pad, right: wheel.right - pad, bottom: wb - pad };
        let half_h = (core.bottom - core.top) / 2;
        let lit = match self.wheel {
            Some(true) => RECT { bottom: core.bottom - half_h, ..core },
            Some(false) => RECT { top: core.top + half_h, ..core },
            None => core,
        };
        self.block(core, 3.5, edge);
        if self.mouse & 4 != 0 || self.wheel.is_some() {
            self.block(lit, 3.5, hi);
        }
    }
}

// ---------------------------------------------------------------- écoutes

fn set_key(code: u32, down: bool) {
    with(|v| {
        let had = v.down.iter().position(|&c| c == code);
        let changed = if down {
            if had.is_none() {
                v.down.push(code);
                true
            } else {
                false
            }
        } else if let Some(i) = had {
            v.down.swap_remove(i);
            true
        } else {
            false
        };
        if changed {
            v.render();
        }
    });
}

fn set_mouse(bit: u8, down: bool) {
    with(|v| {
        let before = v.mouse;
        if down {
            v.mouse |= bit;
        } else {
            v.mouse &= !bit;
        }
        if v.mouse != before {
            v.render();
        }
    });
}

fn set_wheel(up: bool) {
    with(|v| {
        v.wheel = Some(up);
        v.render();
        unsafe {
            SetTimer(Some(v.hwnd), 8, 200, None);
        }
    });
}

fn refresh_devices() {
    let (kb, ms) = device_counts();
    with(|v| {
        let changed = v.kb_on != (kb > 0) || v.mouse_on != (ms > 0);
        v.kb_on = kb > 0;
        v.mouse_on = ms > 0;
        if changed {
            v.render();
        }
    });
}

/// Nombre de claviers et de souris branchés, via la liste des périphériques
/// bruts de Windows.
pub fn device_counts() -> (u32, u32) {
    unsafe {
        let mut n = 0u32;
        let sz = std::mem::size_of::<RAWINPUTDEVICELIST>() as u32;
        if GetRawInputDeviceList(None, &mut n, sz) == u32::MAX || n == 0 {
            return (1, 1); // en cas de doute, on considère tout branché
        }
        let mut list = vec![RAWINPUTDEVICELIST::default(); n as usize];
        let got = GetRawInputDeviceList(Some(list.as_mut_ptr()), &mut n, sz);
        if got == u32::MAX {
            return (1, 1);
        }
        let (mut kb, mut ms) = (0, 0);
        for d in &list[..got as usize] {
            match d.dwType {
                RIM_TYPEKEYBOARD => kb += 1,
                RIM_TYPEMOUSE => ms += 1,
                _ => {}
            }
        }
        (kb, ms)
    }
}

unsafe extern "system" fn kb_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
        let c = k.scanCode | if k.flags.0 & 0x01 != 0 { 0xE000 } else { 0 };
        match wp.0 as u32 {
            0x100 | 0x104 => set_key(c, true),  // WM_KEYDOWN / WM_SYSKEYDOWN
            0x101 | 0x105 => set_key(c, false), // WM_KEYUP / WM_SYSKEYUP
            _ => {}
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

unsafe extern "system" fn ms_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        match wp.0 as u32 {
            0x201 => set_mouse(1, true),
            0x202 => set_mouse(1, false),
            0x204 => set_mouse(2, true),
            0x205 => set_mouse(2, false),
            0x207 => set_mouse(4, true),
            0x208 => set_mouse(4, false),
            // Boutons du pouce.
            m @ (0x20B | 0x20C) => {
                let n = (*(lp.0 as *const MSLLHOOKSTRUCT)).mouseData >> 16;
                set_mouse(if n == 1 { 8 } else { 16 }, m == 0x20B);
            }
            0x20A => {
                let m = &*(lp.0 as *const MSLLHOOKSTRUCT);
                set_wheel((m.mouseData >> 16) as i16 > 0);
            }
            _ => {}
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_TIMER => {
                match wp.0 {
                    9 => refresh_devices(),
                    8 => {
                        let _ = KillTimer(Some(h), 8);
                        with(|v| {
                            v.wheel = None;
                            v.render();
                        });
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispositions_bien_formees() {
        assert_eq!(LAYOUTS.len(), 10);
        assert_eq!(LAYOUTS[0].0, "QWERTY");
        for (name, rows) in LAYOUTS {
            assert!(!name.is_empty());
            for r in rows {
                assert_eq!(r.chars().count(), 5, "{name}: rangée {r:?} doit faire 5 lettres");
            }
        }
    }

    #[test]
    fn grille() {
        let (keys, pw, ph, _, _, _) = build(0, 1.0, true);
        // 6 + 6 + 6 + 6 + 4 = 28 touches.
        assert_eq!(keys.len(), 28);
        assert!(pw > 0 && ph > 0);
        // La touche W (scancode 0x11) existe et porte "W" en QWERTY.
        let w = keys.iter().find(|k| k.code == 0x11).unwrap();
        assert_eq!(w.label, vec!['W' as u16]);
        // En AZERTY, la même position physique porte "Z".
        let (keys2, ..) = build(1, 1.0, true);
        let w2 = keys2.iter().find(|k| k.code == 0x11).unwrap();
        assert_eq!(w2.label, vec!['Z' as u16]);
    }

    #[test]
    fn panneau_pour_la_video() {
        let (w, h) = start(1.5, 1, true).expect("panneau");
        set_key(0x11, true);
        set_key(0x2A, true);
        set_mouse(1 | 16, true);
        set_wheel(true);
        let blue = |p: &Panel| p.px.iter().filter(|c| **c & 0xFF_FFFF == 0x3C78FF).count();
        {
            let p = PANEL.lock().unwrap();
            assert_eq!((p.w, p.h, p.px.len()), (w, h, (w * h) as usize));
            assert_eq!(p.px[0] >> 24, 0, "le coin doit être transparent");
            assert_eq!(p.px[(h / 2 * w + 4) as usize] >> 24, 225);
            assert!(blue(&p) > 100, "la touche pressée doit être bleue");
            if let Ok(d) = std::env::var("ZONSHOT_NOTIF") {
                let px: Vec<u8> = p.px.iter().flat_map(|c| c.to_le_bytes()).collect();
                std::fs::write(format!("{d}/clavier-{w}x{h}.bgra"), px).unwrap();
            }
        }
        set_key(0x11, false);
        set_key(0x2A, false);
        set_mouse(1 | 16, false);
        with(|v| v.wheel = None);
        with(|v| v.render());
        assert_eq!(blue(&PANEL.lock().unwrap()), 0);
        // Aucune fenêtre visible : le panneau n'existe que dans la vidéo.
        unsafe { assert!(!IsWindowVisible(with(|v| v.hwnd).unwrap()).as_bool()) };
        stop();
        let (narrow, ..) = start(1.5, 1, false).expect("sans souris");
        assert!(narrow < w);
        stop();
    }

    // Vrai test clavier + souris, seulement sur le Windows de la CI. On installe
    // les écoutes, on injecte une touche et un clic par programme, et on vérifie
    // que l'affichage les reçoit. Ignoré sous Wine et en local.
    #[test]
    fn clavier_souris_sur_windows() {
        if std::env::var("GITHUB_ACTIONS").is_err() {
            return;
        }
        use std::time::Instant;
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        unsafe {
            assert!(start(1.0, 0, true).is_some(), "démarrage du panneau");

            let pump = || {
                let mut m = MSG::default();
                let end = Instant::now() + std::time::Duration::from_millis(300);
                while Instant::now() < end {
                    while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&m);
                        DispatchMessageW(&m);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            };

            // Injecte la touche W (scancode 0x11) par scancode.
            let key = |scan: u16, up: bool| {
                let mut f = KEYEVENTF_SCANCODE;
                if up {
                    f |= KEYEVENTF_KEYUP;
                }
                let inp = INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: scan, dwFlags: f, time: 0, dwExtraInfo: 0 } },
                };
                SendInput(&[inp], std::mem::size_of::<INPUT>() as i32);
            };
            key(0x11, false);
            pump();
            let (down, _) = pressed();
            assert!(down.contains(&0x11), "la touche W n'a pas été captée : {down:?}");
            key(0x11, true);
            pump();
            assert!(!pressed().0.contains(&0x11), "la touche W est restée enfoncée");

            // Injecte un clic gauche.
            let mouse = |flag: MOUSE_EVENT_FLAGS| {
                let inp = INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: flag, time: 0, dwExtraInfo: 0 } },
                };
                SendInput(&[inp], std::mem::size_of::<INPUT>() as i32);
            };
            mouse(MOUSEEVENTF_LEFTDOWN);
            pump();
            assert!(pressed().1 & 1 != 0, "le clic gauche n'a pas été capté");
            mouse(MOUSEEVENTF_LEFTUP);
            pump();
            assert!(pressed().1 & 1 == 0, "le clic gauche est resté enfoncé");

            // La détection de périphériques répond.
            let (kb, ms) = device_counts();
            assert!(kb >= 1 && ms >= 1, "périphériques non détectés");

            stop();
        }
    }
}
