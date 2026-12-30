//! Dessin avec Direct2D et DirectWrite, les moteurs graphiques natifs de Windows.
use crate::imaging::Pixels;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use windows::core::{s, w, Interface, Result, GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub fn r(x: f32, y: f32, w: f32, h: f32) -> R {
    R { x, y, w, h }
}

impl R {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn has(&self, p: (f32, f32)) -> bool {
        p.0 >= self.x && p.0 < self.right() && p.1 >= self.y && p.1 < self.bottom()
    }
    pub fn grow(&self, n: f32) -> R {
        r(self.x - n, self.y - n, self.w + 2.0 * n, self.h + 2.0 * n)
    }
    pub fn inter(&self, o: &R) -> R {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        r(x, y, (self.right().min(o.right()) - x).max(0.0), (self.bottom().min(o.bottom()) - y).max(0.0))
    }
    pub fn union(&self, o: &R) -> R {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        r(x, y, self.right().max(o.right()) - x, self.bottom().max(o.bottom()) - y)
    }
    pub fn dy(&self, d: f32) -> R {
        r(self.x, self.y + d, self.w, self.h)
    }
    pub fn mid(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub fn lerp(&self, o: &R, t: f32) -> R {
        let f = |a: f32, b: f32| a + (b - a) * t;
        r(f(self.x, o.x), f(self.y, o.y), f(self.w, o.w), f(self.h, o.h))
    }
    pub fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.right(), bottom: self.bottom() }
    }
}

pub use crate::look::*;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Al {
    L,
    M,
    Rt,
}

/// Objets partagés, créés à l'ouverture de la fenêtre et libérés quand elle est masquée.
pub struct Fonts {
    pub d2d: ID2D1Factory,
    dw: IDWriteFactory,
    round: ID2D1StrokeStyle,
    family: PCWSTR,
    fmts: RefCell<HashMap<(u32, u32, Al, bool), IDWriteTextFormat>>,
    /// Textes déjà mis en page. Les refaire à chaque image coûtait le plus gros du temps de dessin.
    texts: RefCell<HashMap<u64, (IDWriteTextLayout, u32)>>,
    sizes: RefCell<HashMap<u64, ((f32, f32), u32)>>,
    frame: std::cell::Cell<u32>,
}

impl Fonts {
    pub fn new() -> Result<Fonts> {
        unsafe {
            // Chargés ici et non au lancement : le gardien n'en a jamais besoin.
            type D2d = unsafe extern "system" fn(i32, *const GUID, *const c_void, *mut *mut c_void) -> HRESULT;
            type Dw = unsafe extern "system" fn(i32, *const GUID, *mut *mut c_void) -> HRESULT;
            let f: D2d = std::mem::transmute(crate::sys::system_fn(w!("d2d1.dll"), s!("D2D1CreateFactory"))?);
            let mut p = std::ptr::null_mut();
            f(D2D1_FACTORY_TYPE_SINGLE_THREADED.0, &ID2D1Factory::IID, std::ptr::null(), &mut p).ok()?;
            let d2d = ID2D1Factory::from_raw(p);
            let f: Dw = std::mem::transmute(crate::sys::system_fn(w!("dwrite.dll"), s!("DWriteCreateFactory"))?);
            let mut p = std::ptr::null_mut();
            f(DWRITE_FACTORY_TYPE_SHARED.0, &IDWriteFactory::IID, &mut p).ok()?;
            let dw = IDWriteFactory::from_raw(p);
            let round = d2d.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    dashStyle: D2D1_DASH_STYLE_SOLID,
                    dashOffset: 0.0,
                },
                None,
            )?;
            Ok(Fonts { d2d, dw, round, family: w!("Segoe UI"), fmts: Default::default(), texts: Default::default(), sizes: Default::default(), frame: Default::default() })
        }
    }

    /// Une image commence. De temps en temps, les textes qui ne sont plus affichés sont oubliés.
    pub fn tick(&self) {
        let now = self.frame.get().wrapping_add(1);
        self.frame.set(now);
        if now % 32 == 0 {
            self.forget(48);
        }
    }

    /// Oublie les textes absents des dernières images.
    pub fn forget(&self, keep: u32) {
        let now = self.frame.get();
        self.texts.borrow_mut().retain(|_, t| now.wrapping_sub(t.1) <= keep);
        self.sizes.borrow_mut().retain(|_, t| now.wrapping_sub(t.1) <= keep);
        if keep == 0 {
            self.texts.borrow_mut().shrink_to_fit();
            self.sizes.borrow_mut().shrink_to_fit();
        }
    }

    fn key(s: &str, size: f32, weight: u32, al: Al, w: f32, h: f32) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut k = std::collections::hash_map::DefaultHasher::new();
        (s, size.to_bits(), weight, al, w.to_bits(), h.to_bits()).hash(&mut k);
        k.finish()
    }

    /// Texte mis en page pour cette zone.
    fn layout(&self, s: &str, size: f32, weight: u32, al: Al, wrap: bool, w: f32, h: f32) -> Result<IDWriteTextLayout> {
        let key = Self::key(s, if wrap { -size } else { size }, weight, al, w, h);
        let now = self.frame.get();
        if let Some(t) = self.texts.borrow_mut().get_mut(&key) {
            t.1 = now;
            return Ok(t.0.clone());
        }
        let v: Vec<u16> = s.encode_utf16().collect();
        let l = unsafe { self.dw.CreateTextLayout(&v, &self.format(size, weight, al, wrap)?, w.max(0.0), h.max(0.0))? };
        self.texts.borrow_mut().insert(key, (l.clone(), now));
        Ok(l)
    }

    fn format(&self, size: f32, weight: u32, al: Al, wrap: bool) -> Result<IDWriteTextFormat> {
        let key = ((size * 10.0) as u32, weight, al, wrap);
        if let Some(f) = self.fmts.borrow().get(&key) {
            return Ok(f.clone());
        }
        unsafe {
            let f = self.dw.CreateTextFormat(
                self.family,
                None,
                DWRITE_FONT_WEIGHT(weight as i32),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("fr-FR"),
            )?;
            f.SetTextAlignment(match al {
                Al::L => DWRITE_TEXT_ALIGNMENT_LEADING,
                Al::M => DWRITE_TEXT_ALIGNMENT_CENTER,
                Al::Rt => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            if wrap {
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
                f.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, size * 1.5, size * 1.15)?;
            } else {
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                if let Ok(sign) = self.dw.CreateEllipsisTrimmingSign(&f) {
                    let t = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
                    let _ = f.SetTrimming(&t, &sign);
                }
            }
            self.fmts.borrow_mut().insert(key, f.clone());
            Ok(f)
        }
    }

    fn free_layout(&self, s: &str, size: f32, font: &str) -> Result<IDWriteTextLayout> {
        unsafe {
            let f = self.dw.CreateTextFormat(
                &windows::core::HSTRING::from(font),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("fr-FR"),
            )?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let v: Vec<u16> = s.encode_utf16().collect();
            self.dw.CreateTextLayout(&v, &f, 1.0e6, 1.0e6)
        }
    }

    pub fn free_measure(&self, s: &str, size: f32, font: &str) -> (f32, f32) {
        unsafe {
            let mut m = DWRITE_TEXT_METRICS::default();
            match self.free_layout(s, size, font).and_then(|l| l.GetMetrics(&mut m)) {
                Ok(()) => (m.widthIncludingTrailingWhitespace, m.height),
                Err(_) => (s.len() as f32 * size * 0.55, size * 1.33),
            }
        }
    }

    pub fn has_font(&self, name: &str) -> bool {
        unsafe {
            let mut col = None;
            if self.dw.GetSystemFontCollection(&mut col, false).is_err() {
                return false;
            }
            let (mut i, mut ok) = (0, windows::core::BOOL(0));
            col.is_some_and(|c| c.FindFamilyName(&windows::core::HSTRING::from(name), &mut i, &mut ok).is_ok()) && ok.as_bool()
        }
    }

    pub fn measure(&self, s: &str, size: f32, weight: u32, wrap: Option<f32>) -> (f32, f32) {
        let key = Self::key(s, size, weight, Al::L, wrap.unwrap_or(-1.0), 0.0);
        let now = self.frame.get();
        if let Some(t) = self.sizes.borrow_mut().get_mut(&key) {
            t.1 = now;
            return t.0;
        }
        let m = self.measure_now(s, size, weight, wrap);
        self.sizes.borrow_mut().insert(key, (m, now));
        m
    }

    fn measure_now(&self, s: &str, size: f32, weight: u32, wrap: Option<f32>) -> (f32, f32) {
        unsafe {
            let v: Vec<u16> = s.encode_utf16().collect();
            let go = || -> Result<(f32, f32)> {
                let f = self.format(size, weight, Al::L, wrap.is_some())?;
                let l = self.dw.CreateTextLayout(&v, &f, wrap.unwrap_or(4000.0), 2000.0)?;
                let mut m = DWRITE_TEXT_METRICS::default();
                l.GetMetrics(&mut m)?;
                Ok((m.widthIncludingTrailingWhitespace, m.height))
            };
            go().unwrap_or((s.len() as f32 * size * 0.55, size * 1.5))
        }
    }
}

pub fn window_target(f: &Fonts, hwnd: HWND, w: u32, h: u32, dpi: f32) -> Result<ID2D1HwndRenderTarget> {
    unsafe {
        let mk = |kind: D2D1_RENDER_TARGET_TYPE| {
            f.d2d.CreateHwndRenderTarget(
                &D2D1_RENDER_TARGET_PROPERTIES { r#type: kind, dpiX: dpi, dpiY: dpi, ..Default::default() },
                &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd,
                    pixelSize: D2D_SIZE_U { width: w, height: h },
                    // L'image précédente est gardée : seules les zones qui changent sont redessinées.
                    presentOptions: D2D1_PRESENT_OPTIONS_RETAIN_CONTENTS,
                },
            )
        };
        // Matériel si dispo, sinon rendu logiciel : marche même sans carte
        // graphique, en VM, en bureau à distance ou avec un pilote cassé.
        mk(D2D1_RENDER_TARGET_TYPE_DEFAULT).or_else(|_| mk(D2D1_RENDER_TARGET_TYPE_SOFTWARE))
    }
}

/// Vide les réserves de Direct2D (copies d'images, surfaces de travail). Il les refait au besoin.
pub fn trim_target(rt: &ID2D1HwndRenderTarget) {
    use windows::core::Interface;
    if let Ok(c) = rt.cast::<ID2D1DeviceContext>() {
        unsafe {
            if let Ok(d) = c.GetDevice() {
                d.ClearResources(0);
            }
        }
    }
}

/// Cible logicielle pour les notifications : aucun pilote graphique chargé en arrière-plan.
pub fn dc_target(f: &Fonts, dpi: f32) -> Result<ID2D1DCRenderTarget> {
    unsafe {
        f.d2d.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: dpi,
            dpiY: dpi,
            ..Default::default()
        })
    }
}

/// Légère diagonale, comme sur le logo.
fn stretch(g: &ID2D1LinearGradientBrush, b: R, a: f32) {
    let ((cx, cy), (dx, dy)) = (b.mid(), (b.w * 0.5, b.h * 0.35));
    unsafe {
        g.SetStartPoint(Vector2 { X: cx - dx, Y: cy - dy });
        g.SetEndPoint(Vector2 { X: cx + dx, Y: cy + dy });
        g.SetOpacity(a);
    }
}

/// Pinceaux créés une seule fois par cible, puis réutilisés pour chaque élément et chaque image.
#[derive(Clone)]
pub struct Kit {
    rt: ID2D1RenderTarget,
    solid: ID2D1SolidColorBrush,
    grad: ID2D1LinearGradientBrush,
    /// Lueurs du fond, créées par la fenêtre principale seulement.
    pub glow: [Option<ID2D1Bitmap>; 2],
}

impl Kit {
    pub fn new(rt: ID2D1RenderTarget) -> Result<Kit> {
        unsafe {
            let solid = rt.CreateSolidColorBrush(&white(), None)?;
            let grad = Self::linear(&rt, pal().grad)?;
            Ok(Kit { rt, solid, grad, glow: Default::default() })
        }
    }

    fn linear(rt: &ID2D1RenderTarget, c: [C; 3]) -> Result<ID2D1LinearGradientBrush> {
        unsafe {
            let g = |position, color| D2D1_GRADIENT_STOP { position, color };
            let stops = rt.CreateGradientStopCollection(&[g(0.0, c[0]), g(0.55, c[1]), g(1.0, c[2])], D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            rt.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES::default(), None, &stops)
        }
    }

    /// Pinceau dégradé étendu sur `b`.
    fn grad_on(&self, b: R, a: f32) -> &ID2D1LinearGradientBrush {
        stretch(&self.grad, b, a);
        &self.grad
    }

    /// Reprend les couleurs de la palette active.
    pub fn recolor(&mut self) {
        if let Ok(g) = Self::linear(&self.rt, pal().grad) {
            self.grad = g;
        }
        self.glow = Default::default();
    }
}

/// Surface transparente pour une fenêtre aux bords libres : notifications, installateur.
pub struct Canvas {
    pub size: (i32, i32),
    pub dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    pub fonts: Fonts,
    pub rt: ID2D1DCRenderTarget,
    pub kit: Kit,
}

impl Canvas {
    pub fn new(k: f32, w: i32, h: i32) -> Option<Canvas> {
        unsafe {
            let fonts = Fonts::new().ok()?;
            let rt = dc_target(&fonts, 96.0 * k).ok()?;
            let kit = Kit::new(as_rt(&rt).ok()?).ok()?;
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, bmp.into());
            Some(Canvas { size: (w, h), dc, bmp, old, fonts, rt, kit })
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bmp.into());
        }
    }
}

include!("tape.rs");

pub struct P<'a> {
    rt: ID2D1RenderTarget,
    /// Fenêtre principale : les dessins sont notés, puis comparés à l'image précédente.
    tape: Option<&'a Tape>,
    pub f: &'a Fonts,
    kit: Kit,
    /// Opacité appliquée à tout ce qui suit.
    pub a: f32,
    /// Arrondi des coins choisi dans Apparence. L'éditeur le remet à 1 pour dessiner sur l'image.
    pub round: Cell<f32>,
}

impl<'a> P<'a> {
    pub fn new(kit: &Kit, f: &'a Fonts) -> P<'a> {
        f.tick();
        P { rt: kit.rt.clone(), tape: None, f, kit: kit.clone(), a: 1.0, round: Cell::new(1.0) }
    }

    /// Note les dessins au lieu de les faire. `Tape::play` les fera ensuite.
    pub fn on_tape(kit: &Kit, f: &'a Fonts, tape: &'a Tape) -> P<'a> {
        P { tape: Some(tape), ..P::new(kit, f) }
    }

    #[allow(dead_code)]
    pub fn target(&self) -> &ID2D1RenderTarget {
        &self.rt
    }

    fn put(&self, k: Ink) {
        match self.tape {
            Some(t) => t.add(k),
            None => k.draw(&self.rt, &self.kit, self.f),
        }
    }

    fn c(&self, c: C) -> C {
        fade(c, self.a)
    }

    pub fn with<T>(&mut self, a: f32, f: impl FnOnce(&mut Self) -> T) -> T {
        let old = self.a;
        self.a *= a;
        let v = f(self);
        self.a = old;
        v
    }

    #[allow(dead_code)]
    fn grad(&self, b: R) -> &ID2D1LinearGradientBrush {
        self.kit.grad_on(b, self.a)
    }

    fn rr(b: R, rad: f32) -> D2D1_ROUNDED_RECT {
        let q = rad.min(b.w / 2.0).min(b.h / 2.0).max(0.0);
        D2D1_ROUNDED_RECT { rect: b.d2d(), radiusX: q, radiusY: q }
    }

    /// Rayon tel qu'il sera dessiné. Les tout petits rayons ne changent pas.
    fn rad(&self, rad: f32) -> f32 {
        if rad >= 5.0 { rad * self.round.get() } else { rad }
    }

    /// Arrondi exact, sans tenir compte du réglage des coins.
    pub fn fill_plain(&self, b: R, rad: f32, c: C) {
        self.put(Ink::Box(Self::rr(b, rad), 0.0, self.c(c)))
    }

    pub fn fill(&self, b: R, rad: f32, c: C) {
        let rad = self.rad(rad);
        self.put(Ink::Box(Self::rr(b, rad), 0.0, self.c(c)));
    }

    pub fn stroke(&self, b: R, rad: f32, w: f32, c: C) {
        let rad = self.rad(rad).min(b.w / 2.0).min(b.h / 2.0);
        self.put(Ink::Box(Self::rr(b.grow(-w / 2.0), rad - w / 2.0), w, self.c(c)))
    }

    pub fn fill_brand(&self, b: R, rad: f32) {
        let rad = self.rad(rad);
        self.put(Ink::Brand(Self::rr(b, rad), 0.0, b, self.a))
    }

    pub fn stroke_brand(&self, b: R, rad: f32, w: f32) {
        let rad = self.rad(rad).min(b.w / 2.0).min(b.h / 2.0);
        self.put(Ink::Brand(Self::rr(b.grow(-w / 2.0), rad - w / 2.0), w, b, self.a))
    }

    /// Ombre douce : quelques contours très transparents, bien moins coûteux qu'un flou.
    pub fn shadow(&self, b: R, rad: f32, size: f32, a: f32) {
        let n = 6;
        let (a, rad) = (a * pal().shadow, self.rad(rad));
        for i in 0..n {
            let g = size * (i + 1) as f32 / n as f32;
            let b = b.grow(g).dy(size * 0.35);
            self.put(Ink::Box(Self::rr(b, rad + g), 0.0, self.c(rgba(0x020611, a / n as f32))));
        }
    }

    /// Lueur ronde aux couleurs du thème, derrière les pages. `k` : première ou dernière couleur.
    /// Une petite image de 48 Ko suffit : elle est étirée, et reste douce.
    pub fn glow(&mut self, k: usize, m: (f32, f32), rad: f32, a: f32) {
        const N: u32 = 110;
        if self.kit.glow[k].is_none() {
            let c = pal().grad[k * 2];
            let mut px = Vec::with_capacity((N * N * 4) as usize);
            for y in 0..N {
                for x in 0..N {
                    let f = |v: u32| (v as f32 + 0.5) / N as f32 * 2.0 - 1.0;
                    let d = (f(x).powi(2) + f(y).powi(2)).sqrt().min(1.0);
                    let e = 1.0 - d * d * (3.0 - 2.0 * d);
                    px.extend([c.b * e, c.g * e, c.r * e, e].map(|v| (v * 255.0).round() as u8));
                }
            }
            self.kit.glow[k] = self.bitmap(&Pixels { w: N, h: N, px }).ok();
        }
        if let Some(b) = &self.kit.glow[k] {
            self.image_plain(b, r(m.0 - rad, m.1 - rad, 2.0 * rad, 2.0 * rad), a, false);
        }
    }

    /// Lueurs déjà créées, à garder pour l'image suivante.
    pub fn glows(self) -> [Option<ID2D1Bitmap>; 2] {
        self.kit.glow
    }

    /// Forme remplie d'un dégradé précis, pour les aperçus de thèmes et de couleurs.
    pub fn fill_grad(&self, b: R, rad: f32, c: [C; 3]) {
        self.put(Ink::Shade(Self::rr(b, self.rad(rad)), b, c, self.a));
    }

    /// Arc de cercle épais aux bouts ronds. Angles en degrés, 0 en haut, dans le sens des aiguilles d'une montre.
    pub fn arc(&self, m: (f32, f32), rad: f32, from: f32, to: f32, w: f32, c: C) {
        let n = (((to - from).abs() / 5.0).ceil() as usize).max(1);
        let v: Vec<_> = (0..=n)
            .map(|i| (from + (to - from) * i as f32 / n as f32 - 90.0).to_radians())
            .map(|t| (m.0 + rad * t.cos(), m.1 + rad * t.sin()))
            .collect();
        self.poly_line(&v, w, c);
    }

    /// Contour en pointillés, pour une zone où déposer un fichier.
    pub fn dashes(&self, b: R, rad: f32, w: f32, c: C) {
        let (hx, hy) = (b.w - 2.0 * rad, b.h - 2.0 * rad);
        let side = |from: (f32, f32), dir: (f32, f32), len: f32| {
            let n = (len / 16.0).round().max(1.0);
            let step = len / n;
            for i in 0..n as i32 {
                let (s, e) = ((i as f32 + 0.22) * step, (i as f32 + 0.78) * step);
                self.line((from.0 + dir.0 * s, from.1 + dir.1 * s), (from.0 + dir.0 * e, from.1 + dir.1 * e), w, c);
            }
        };
        side((b.x + rad, b.y), (1.0, 0.0), hx);
        side((b.x + rad, b.bottom()), (1.0, 0.0), hx);
        side((b.x, b.y + rad), (0.0, 1.0), hy);
        side((b.right(), b.y + rad), (0.0, 1.0), hy);
        for (cx, cy, a0) in [(b.x + rad, b.y + rad, 180.0f32), (b.right() - rad, b.y + rad, 270.0), (b.right() - rad, b.bottom() - rad, 0.0), (b.x + rad, b.bottom() - rad, 90.0)] {
            let v: Vec<_> = (0..=8).map(|i| (a0 + 12.0 + i as f32 * 8.25).to_radians()).map(|t| (cx + rad * t.cos(), cy + rad * t.sin())).collect();
            self.poly_line(&v, w, c);
        }
    }

    pub fn line(&self, a: (f32, f32), b: (f32, f32), w: f32, c: C) {
        self.put(Ink::Line(a, b, w, self.c(c)));
    }

    pub fn ellipse(&self, b: R, w: f32, c: C) {
        let b = b.grow(-w / 2.0);
        let m = b.mid();
        self.put(Ink::Oval(m, (b.w.max(0.0) / 2.0, b.h.max(0.0) / 2.0), w, self.c(c)));
    }

    #[allow(dead_code)]
    fn path(&self, v: &[(f32, f32)], closed: bool) -> Result<ID2D1PathGeometry> {
        path(self.f, v, closed)
    }

    /// Forme pleine, d'un seul tenant : l'opacité reste régulière.
    pub fn poly_fill(&self, v: &[(f32, f32)], c: C) {
        if v.len() > 2 {
            self.put(Ink::Poly(v.into(), 0.0, self.c(c)));
        }
    }

    pub fn poly_line(&self, v: &[(f32, f32)], w: f32, c: C) {
        if v.len() > 1 {
            self.put(Ink::Poly(v.into(), w, self.c(c)));
        }
    }

    /// Repère de dessin : un point (x, y) s'affiche en (x * s + dx, y * s + dy).
    pub fn space(&self, s: f32, dx: f32, dy: f32) {
        self.put(Ink::Space(s, dx, dy))
    }

    /// Texte lissé en gris, pour ce qui est posé sur une image.
    pub fn gray_text(&self, on: bool) {
        self.put(Ink::Gray(on))
    }

    /// Texte libre de l'éditeur, sur plusieurs lignes, dans la police choisie.
    pub fn free_text(&self, s: &str, x: f32, y: f32, size: f32, font: &str, c: C) {
        if let Ok(l) = self.f.free_layout(s, size, font) {
            self.put(Ink::Text(l, (x, y), None, self.c(c)));
        }
    }

    /// Étoile à cinq branches, pleine selon `on` (0 à 1).
    pub fn star(&self, m: (f32, f32), size: f32, on: f32, c: C) {
        let pts: Vec<(f32, f32)> = (0..=10)
            .map(|i| {
                let a = (i as f32 * 36.0 - 90.0).to_radians();
                let q = size / 2.0 * if i % 2 == 0 { 1.0 } else { 0.46 };
                (m.0 + q * a.cos(), m.1 + size * 0.03 + q * a.sin())
            })
            .collect();
        if on > 0.01 {
            self.poly_fill(&pts, fade(rgb(0xFFB72B), on));
        }
        let line = blend(c, rgb(0xFFB72B), on);
        for q in pts.windows(2) {
            self.line(q[0], q[1], (size / 13.0).max(1.2), line);
        }
    }

    pub fn circle(&self, m: (f32, f32), rad: f32, w: Option<f32>, c: C) {
        self.put(Ink::Oval(m, (rad, rad), w.unwrap_or(0.0), self.c(c)));
    }

    /// Les quatre coins du logo Zonshot, la signature visuelle de l'application.
    pub fn brackets(&self, b: R, len: f32, w: f32) {
        let rad = len * 0.45;
        let steps = 10;
        for (cx, cy, sx, sy) in
            [(b.x, b.y, 1.0, 1.0), (b.right(), b.y, -1.0, 1.0), (b.x, b.bottom(), 1.0, -1.0), (b.right(), b.bottom(), -1.0, -1.0)]
        {
            let mut pts = vec![(cx, cy + sy * len)];
            for i in 0..=steps {
                let t = i as f32 / steps as f32 * std::f32::consts::FRAC_PI_2;
                pts.push((cx + sx * rad * (1.0 - t.cos()), cy + sy * rad * (1.0 - t.sin())));
            }
            pts.push((cx + sx * len, cy));
            for q in pts.windows(2) {
                self.put(Ink::BrandLine(q[0], q[1], w, b, self.a));
            }
        }
    }

    pub fn text(&self, s: &str, b: R, size: f32, weight: u32, al: Al, c: C) {
        if s.is_empty() {
            return;
        }
        if let Ok(l) = self.f.layout(s, size, weight, al, false, b.w, b.h) {
            self.put(Ink::Text(l, (b.x, b.y), Some((b.w, b.h)), self.c(c)));
        }
    }

    /// Texte violet, bleu et cyan. Utilisé par l'installateur.
    #[allow(dead_code)]
    pub fn text_brand(&self, s: &str, b: R, size: f32, weight: u32) {
        if let Ok(f) = self.f.format(size, weight, Al::L, false) {
            let v: Vec<u16> = s.encode_utf16().collect();
            unsafe { self.rt.DrawText(&v, &f, &b.d2d(), self.grad(b), D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL) }
        }
    }

    /// Forme remplie d'un dégradé libre entre deux points. Utilisé par l'installateur.
    #[allow(dead_code)]
    pub fn poly_grad(&self, v: &[(f32, f32)], line: Option<f32>, from: (f32, f32), to: (f32, f32), c0: C, c1: C) {
        let go = || -> Result<()> {
            unsafe {
                let g = |position, color| D2D1_GRADIENT_STOP { position, color };
                let stops = self.rt.CreateGradientStopCollection(&[g(0.0, c0), g(1.0, c1)], D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
                let pr = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Vector2 { X: from.0, Y: from.1 },
                    endPoint: Vector2 { X: to.0, Y: to.1 },
                };
                let b = self.rt.CreateLinearGradientBrush(&pr, None, &stops)?;
                b.SetOpacity(self.a);
                match line {
                    Some(w) => self.rt.DrawGeometry(&self.path(v, false)?, &b, w, &self.f.round),
                    None => self.rt.FillGeometry(&self.path(v, true)?, &b, None),
                }
                Ok(())
            }
        };
        let _ = go();
    }

    /// Paragraphe avec retour à la ligne. Renvoie sa hauteur.
    pub fn para(&self, s: &str, x: f32, y: f32, w: f32, size: f32, c: C) -> f32 {
        let h = self.f.measure(s, size, 400, Some(w)).1;
        if let Ok(l) = self.f.layout(s, size, 400, Al::L, true, w, h + 4.0) {
            self.put(Ink::Text(l, (x, y), None, self.c(c)));
        }
        h
    }

    pub fn width(&self, s: &str, size: f32, weight: u32) -> f32 {
        self.f.measure(s, size, weight, None).0.ceil()
    }

    pub fn clip<T>(&mut self, b: R, f: impl FnOnce(&mut Self) -> T) -> T {
        self.put(Ink::Clip(b));
        let v = f(self);
        self.put(Ink::Unclip);
        v
    }

    pub fn bitmap(&self, p: &Pixels) -> Result<ID2D1Bitmap> {
        unsafe {
            self.rt.CreateBitmap(
                D2D_SIZE_U { width: p.w, height: p.h },
                Some(p.px.as_ptr() as *const _),
                p.w * 4,
                &D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                    dpiX: 96.0,
                    dpiY: 96.0,
                },
            )
        }
    }

    pub fn max_bitmap(&self) -> u32 {
        unsafe { self.rt.GetMaximumBitmapSize() }
    }

    /// Dessine l'image placée en `at`, découpée par le rectangle arrondi `b`.
    pub fn image(&self, bmp: &ID2D1Bitmap, at: R, b: R, rad: f32, a: f32) {
        let v = at.inter(&b);
        self.put(Ink::Photo(bmp.clone(), at, Self::rr(v, self.rad(rad)), a * self.a));
    }

    /// Image pleine taille. `sharp` garde les pixels nets quand on zoome.
    pub fn image_plain(&self, bmp: &ID2D1Bitmap, at: R, a: f32, sharp: bool) {
        self.put(Ink::Image(bmp.clone(), at, a * self.a, sharp, 0));
    }

    /// Image dont le contenu change sur place : `turn` est différent à chaque changement.
    pub fn image_live(&self, bmp: &ID2D1Bitmap, at: R, a: f32, sharp: bool, turn: u32) {
        self.put(Ink::Image(bmp.clone(), at, a * self.a, sharp, turn));
    }

    pub fn icon(&self, i: Ic, m: (f32, f32), size: f32, c: C) {
        let k = size / 24.0;
        let (ox, oy) = (m.0 - size / 2.0, m.1 - size / 2.0);
        let w = (1.75 * k).max(1.2);
        let p = |x: f32, y: f32| (ox + x * k, oy + y * k);
        let poly = |v: &[(f32, f32)]| v.windows(2).for_each(|q| self.line(p(q[0].0, q[0].1), p(q[1].0, q[1].1), w, c));
        let ring = |x: f32, y: f32, q: f32| self.circle(p(x, y), q * k, Some(w), c);
        let bx = |x: f32, y: f32, ww: f32, h: f32, q: f32| {
            let (a, b) = p(x, y);
            self.put(Ink::Box(Self::rr(r(a, b, ww * k, h * k), q * k), w, self.c(c)))
        };
        let arc = |x: f32, y: f32, q: f32, a0: f32, a1: f32| {
            let n = 14;
            let v: Vec<_> = (0..=n)
                .map(|i| (a0 + (a1 - a0) * i as f32 / n as f32).to_radians())
                .map(|t| (x + q * t.cos(), y + q * t.sin()))
                .collect();
            poly(&v)
        };
        match i {
            Ic::Home => {
                poly(&[(3.5, 11.5), (12.0, 4.0), (20.5, 11.5)]);
                poly(&[(5.5, 10.0), (5.5, 20.0), (18.5, 20.0), (18.5, 10.0)]);
                poly(&[(10.0, 20.0), (10.0, 14.5), (14.0, 14.5), (14.0, 20.0)]);
            }
            Ic::Gallery => {
                bx(3.5, 4.5, 17.0, 15.0, 3.0);
                ring(8.5, 9.5, 1.6);
                poly(&[(4.0, 17.5), (9.5, 13.0), (12.5, 15.5), (16.0, 11.5), (20.0, 15.0)]);
            }
            Ic::Shot => {
                poly(&[(4.0, 9.0), (4.0, 6.5), (4.8, 4.8), (6.5, 4.0), (9.0, 4.0)]);
                poly(&[(15.0, 4.0), (17.5, 4.0), (19.2, 4.8), (20.0, 6.5), (20.0, 9.0)]);
                poly(&[(20.0, 15.0), (20.0, 17.5), (19.2, 19.2), (17.5, 20.0), (15.0, 20.0)]);
                poly(&[(9.0, 20.0), (6.5, 20.0), (4.8, 19.2), (4.0, 17.5), (4.0, 15.0)]);
                poly(&[(9.2, 9.2), (14.8, 9.2), (9.2, 14.8), (14.8, 14.8)]);
            }
            Ic::Sliders => {
                poly(&[(4.0, 7.5), (12.5, 7.5)]);
                poly(&[(17.5, 7.5), (20.0, 7.5)]);
                ring(15.0, 7.5, 2.5);
                poly(&[(4.0, 16.5), (6.5, 16.5)]);
                poly(&[(11.5, 16.5), (20.0, 16.5)]);
                ring(9.0, 16.5, 2.5);
            }
            Ic::Chart => {
                poly(&[(4.0, 4.0), (4.0, 20.0), (20.0, 20.0)]);
                for (x, y) in [(8.5, 13.0), (13.0, 8.0), (17.5, 10.5)] {
                    self.line(p(x, 16.2), p(x, y), w * 1.7, c);
                }
            }
            Ic::Palette => {
                let v: Vec<_> = (0..=20)
                    .map(|i| (-20.0f32 - i as f32 * 14.6).to_radians())
                    .map(|t| (12.0 + 8.6 * t.cos(), 12.0 + 8.2 * t.sin()))
                    .chain([(13.6, 19.6), (13.0, 17.6), (14.0, 15.6), (16.2, 15.0), (18.6, 15.0), (20.2, 13.2), (20.1, 9.2)])
                    .collect();
                poly(&v);
                for (x, y) in [(8.0, 12.6), (9.6, 8.4), (14.0, 7.6)] {
                    self.circle(p(x, y), 1.25 * k, None, c);
                }
            }
            Ic::Bolt => poly(&[(13.0, 3.5), (5.0, 13.5), (11.2, 13.5), (10.6, 20.5), (19.0, 10.2), (12.6, 10.2), (13.0, 3.5)]),
            Ic::Film => {
                bx(3.0, 6.5, 12.5, 11.0, 2.4);
                poly(&[(15.5, 11.0), (21.0, 7.8), (21.0, 16.2), (15.5, 13.0)]);
            }
            Ic::Tube => {
                bx(2.5, 5.5, 19.0, 13.0, 4.0);
                poly(&[(10.2, 9.2), (15.0, 12.0), (10.2, 14.8)]);
            }
            Ic::Board => {
                bx(4.6, 4.8, 14.8, 16.0, 2.6);
                bx(8.6, 2.8, 6.8, 4.2, 1.6);
                poly(&[(8.4, 12.0), (15.6, 12.0)]);
                poly(&[(8.4, 16.0), (13.2, 16.0)]);
            }
            Ic::Rec => {
                ring(12.0, 12.0, 8.6);
                self.circle(p(12.0, 12.0), 4.4 * k, None, c);
            }
            Ic::Clip => {
                self.arc(p(12.0, 12.0), 8.4 * k, -66.0, 232.0, (1.7 * k).max(1.2), c);
                poly(&[(3.4, 5.6), (4.1, 9.6), (8.1, 8.9)]);
                poly(&[(12.0, 7.6), (12.0, 12.2), (15.0, 14.0)]);
            }
            Ic::Play => self.poly_fill(&[p(8.0, 5.0), p(19.0, 12.0), p(8.0, 19.0)], c),
            Ic::Power => {
                arc(12.0, 12.8, 7.6, -52.0, 232.0);
                poly(&[(12.0, 3.8), (12.0, 11.4)]);
            }
            Ic::Pause => {
                bx(6.2, 4.6, 4.0, 14.8, 1.4);
                bx(13.8, 4.6, 4.0, 14.8, 1.4);
            }
            Ic::Screen => {
                bx(3.2, 4.6, 17.6, 11.8, 2.4);
                poly(&[(8.4, 20.0), (15.6, 20.0)]);
                poly(&[(12.0, 16.4), (12.0, 20.0)]);
            }
            Ic::Sound => {
                self.poly_fill(&[p(3.5, 9.5), p(7.0, 9.5), p(11.0, 5.5), p(11.0, 18.5), p(7.0, 14.5), p(3.5, 14.5)], c);
                arc(11.5, 12.0, 3.6, -46.0, 46.0);
                arc(11.5, 12.0, 6.4, -46.0, 46.0);
            }
            Ic::Mute => {
                self.poly_fill(&[p(3.5, 9.5), p(7.0, 9.5), p(11.0, 5.5), p(11.0, 18.5), p(7.0, 14.5), p(3.5, 14.5)], c);
                poly(&[(14.5, 9.5), (20.0, 15.0)]);
                poly(&[(20.0, 9.5), (14.5, 15.0)]);
            }
            Ic::Expand => {
                poly(&[(4.0, 8.5), (4.0, 4.0), (8.5, 4.0)]);
                poly(&[(15.5, 4.0), (20.0, 4.0), (20.0, 8.5)]);
                poly(&[(20.0, 15.5), (20.0, 20.0), (15.5, 20.0)]);
                poly(&[(8.5, 20.0), (4.0, 20.0), (4.0, 15.5)]);
            }
            Ic::Collapse => {
                poly(&[(8.5, 4.0), (8.5, 8.5), (4.0, 8.5)]);
                poly(&[(15.5, 4.0), (15.5, 8.5), (20.0, 8.5)]);
                poly(&[(20.0, 15.5), (15.5, 15.5), (15.5, 20.0)]);
                poly(&[(4.0, 15.5), (8.5, 15.5), (8.5, 20.0)]);
            }
            Ic::Clapper => {
                // Le bas : l'ardoise. Le haut : la claquette avec ses rayures droites.
                bx(3.5, 8.8, 17.0, 11.2, 2.0);
                bx(3.5, 4.6, 17.0, 3.8, 1.0);
                for x in [8.0, 12.5, 17.0] {
                    poly(&[(x, 4.6), (x - 2.6, 8.4)]);
                }
            }
            Ic::Scissors => {
                // Deux anneaux en bas, deux lames croisées qui montent.
                ring(8.6, 17.4, 2.3);
                ring(15.4, 17.4, 2.3);
                poly(&[(10.3, 15.8), (18.6, 5.2)]);
                poly(&[(13.7, 15.8), (5.4, 5.2)]);
                self.circle(p(12.0, 11.0), 0.9 * k, None, c);
            }
            Ic::Up => {
                poly(&[(12.0, 15.5), (12.0, 4.5)]);
                poly(&[(7.2, 9.2), (12.0, 4.4), (16.8, 9.2)]);
                poly(&[(4.2, 14.5), (4.2, 18.2), (5.4, 19.4), (18.6, 19.4), (19.8, 18.2), (19.8, 14.5)]);
            }
            Ic::Book => {
                poly(&[(12.0, 6.6), (9.5, 5.2), (6.5, 4.8), (3.5, 5.2), (3.5, 18.2), (6.5, 17.8), (9.5, 18.2), (12.0, 19.6)]);
                poly(&[(12.0, 6.6), (14.5, 5.2), (17.5, 4.8), (20.5, 5.2), (20.5, 18.2), (17.5, 17.8), (14.5, 18.2), (12.0, 19.6)]);
                poly(&[(12.0, 6.6), (12.0, 19.6)]);
            }
            Ic::Info => {
                ring(12.0, 12.0, 8.5);
                poly(&[(12.0, 11.2), (12.0, 16.2)]);
                self.circle(p(12.0, 8.0), 1.15 * k, None, c);
            }
            Ic::Search => {
                ring(10.8, 10.8, 6.3);
                poly(&[(15.4, 15.4), (20.0, 20.0)]);
            }
            Ic::Grid => {
                for (x, y) in [(4.0, 4.0), (13.5, 4.0), (4.0, 13.5), (13.5, 13.5)] {
                    bx(x, y, 6.5, 6.5, 1.6);
                }
            }
            Ic::List => {
                for y in [6.0, 12.0, 18.0] {
                    poly(&[(9.0, y), (20.0, y)]);
                    self.circle(p(4.8, y), 1.2 * k, None, c);
                }
            }
            Ic::Refresh => {
                arc(12.0, 12.0, 7.8, -20.0, -200.0);
                arc(12.0, 12.0, 7.8, 160.0, -20.0 + 40.0);
                poly(&[(19.8, 4.6), (19.4, 9.3), (14.8, 9.0)]);
                poly(&[(4.2, 19.4), (4.6, 14.7), (9.2, 15.0)]);
            }
            Ic::Copy => {
                bx(8.5, 8.5, 11.5, 11.5, 2.6);
                poly(&[(5.5, 15.4), (4.6, 14.9), (4.0, 13.6), (4.0, 6.5), (4.8, 4.7), (6.5, 4.0), (13.4, 4.0), (14.8, 4.6), (15.4, 5.6)]);
            }
            Ic::Link => {
                // Deux maillons inclinés à 45 degrés.
                let cap = |cx: f32, cy: f32, dir: f32| {
                    let q = 3.6;
                    let u = std::f32::consts::FRAC_1_SQRT_2;
                    let half = 3.4;
                    let mut v = Vec::new();
                    v.push((cx - dir * u * half * 0.7 + u * q, cy + dir * u * half * 0.7 + u * q));
                    for i in 0..=10 {
                        let t = (i as f32 * 18.0 - 90.0).to_radians();
                        let (a, b) = (half + q * t.cos(), -q * t.sin());
                        v.push((cx + dir * u * a + u * b, cy - dir * u * a + u * b));
                    }
                    v.push((cx - dir * u * half * 0.7 - u * q, cy + dir * u * half * 0.7 - u * q));
                    poly(&v);
                };
                cap(14.2, 9.8, 1.0);
                cap(9.8, 14.2, -1.0);
                poly(&[(9.6, 14.4), (14.4, 9.6)]);
            }
            Ic::Trash => {
                poly(&[(4.5, 6.8), (19.5, 6.8)]);
                poly(&[(9.0, 6.6), (9.6, 4.0), (14.4, 4.0), (15.0, 6.6)]);
                poly(&[(6.3, 7.0), (7.1, 18.6), (8.3, 20.0), (15.7, 20.0), (16.9, 18.6), (17.7, 7.0)]);
                poly(&[(10.2, 11.0), (10.4, 16.0)]);
                poly(&[(13.8, 11.0), (13.6, 16.0)]);
            }
            Ic::Folder => poly(&[
                (4.6, 19.0), (3.6, 18.0), (3.6, 6.2), (4.6, 5.2), (9.2, 5.2), (11.4, 7.8), (19.4, 7.8), (20.4, 8.8), (20.4, 18.0), (19.4, 19.0), (4.6, 19.0),
            ]),
            Ic::Open => {
                poly(&[(14.0, 4.2), (19.8, 4.2), (19.8, 10.0)]);
                poly(&[(19.6, 4.4), (12.0, 12.0)]);
                poly(&[(10.0, 5.6), (5.6, 5.6), (4.4, 6.8), (4.4, 18.4), (5.6, 19.6), (17.2, 19.6), (18.4, 18.4), (18.4, 14.0)]);
            }
            Ic::Eye => {
                poly(&[(3.0, 12.0), (5.8, 8.4), (9.0, 6.6), (12.0, 6.1), (15.0, 6.6), (18.2, 8.4), (21.0, 12.0), (18.2, 15.6), (15.0, 17.4), (12.0, 17.9), (9.0, 17.4), (5.8, 15.6), (3.0, 12.0)]);
                ring(12.0, 12.0, 2.7);
            }
            Ic::Path => {
                poly(&[(8.0, 6.0), (3.5, 12.0), (8.0, 18.0)]);
                poly(&[(16.0, 6.0), (20.5, 12.0), (16.0, 18.0)]);
                poly(&[(13.5, 5.0), (10.5, 19.0)]);
            }
            Ic::Close => {
                poly(&[(6.0, 6.0), (18.0, 18.0)]);
                poly(&[(18.0, 6.0), (6.0, 18.0)]);
            }
            Ic::Check => poly(&[(5.0, 12.6), (10.0, 17.4), (19.2, 7.0)]),
            Ic::Warn => {
                poly(&[(12.0, 4.0), (21.0, 19.5), (3.0, 19.5), (12.0, 4.0)]);
                poly(&[(12.0, 10.0), (12.0, 14.0)]);
                self.circle(p(12.0, 16.8), 1.1 * k, None, c);
            }
            Ic::Prev => poly(&[(14.8, 5.5), (8.3, 12.0), (14.8, 18.5)]),
            Ic::Next => poly(&[(9.2, 5.5), (15.7, 12.0), (9.2, 18.5)]),
            Ic::Pin => {
                poly(&[(8.5, 4.0), (15.5, 4.0)]);
                poly(&[(9.6, 4.2), (9.6, 9.6), (6.6, 13.6), (17.4, 13.6), (14.4, 9.6), (14.4, 4.2)]);
                poly(&[(12.0, 13.8), (12.0, 20.4)]);
            }
            Ic::Star => self.star(p(12.0, 12.0), 18.5 * k, 0.0, c),
            Ic::Stack => {
                poly(&[(12.0, 3.8), (20.4, 8.2), (12.0, 12.6), (3.6, 8.2), (12.0, 3.8)]);
                poly(&[(3.6, 12.2), (12.0, 16.6), (20.4, 12.2)]);
                poly(&[(3.6, 16.0), (12.0, 20.4), (20.4, 16.0)]);
            }
            Ic::Plus => {
                poly(&[(12.0, 5.0), (12.0, 19.0)]);
                poly(&[(5.0, 12.0), (19.0, 12.0)]);
            }
            Ic::Edit => {
                poly(&[(4.4, 19.6), (5.4, 15.4), (15.8, 5.0), (19.0, 8.2), (8.6, 18.6), (4.4, 19.6)]);
                poly(&[(13.2, 7.6), (16.4, 10.8)]);
            }
            Ic::Undo | Ic::Redo => {
                let m = |x: f32| if i == Ic::Undo { x } else { 24.0 - x };
                poly(&[(m(8.2), 4.8), (m(4.0), 9.0), (m(8.2), 13.2)]);
                let v: Vec<_> = (0..=12)
                    .map(|q| (q as f32 * 15.0 - 90.0).to_radians())
                    .map(|t| (m(14.6 + 5.2 * t.cos()), 14.2 + 5.2 * t.sin()))
                    .collect();
                poly(&[(m(4.4), 9.0), (m(14.6), 9.0)]);
                poly(&v);
                poly(&[(m(14.6), 19.4), (m(10.0), 19.4)]);
            }
            Ic::Sort => {
                poly(&[(7.5, 5.0), (7.5, 19.0)]);
                poly(&[(4.0, 15.6), (7.5, 19.0), (11.0, 15.6)]);
                poly(&[(13.5, 6.5), (20.5, 6.5)]);
                poly(&[(13.5, 12.0), (18.5, 12.0)]);
                poly(&[(13.5, 17.5), (16.5, 17.5)]);
            }
            Ic::Cursor => poly(&[(6.0, 4.0), (6.0, 18.4), (9.8, 14.9), (12.4, 20.4), (15.0, 19.2), (12.5, 13.9), (17.8, 13.7), (6.0, 4.0)]),
            Ic::Crop => {
                poly(&[(7.0, 3.5), (7.0, 17.0), (20.5, 17.0)]);
                poly(&[(3.5, 7.0), (17.0, 7.0), (17.0, 20.5)]);
            }
            Ic::Text => {
                poly(&[(5.0, 7.6), (5.0, 5.0), (19.0, 5.0), (19.0, 7.6)]);
                poly(&[(12.0, 5.0), (12.0, 19.0)]);
                poly(&[(9.2, 19.0), (14.8, 19.0)]);
            }
            Ic::Pen => {
                let v: Vec<_> = (0..=24)
                    .map(|q| q as f32 / 24.0)
                    .map(|t| (4.0 + 16.0 * t, 12.0 - 6.0 * (t * std::f32::consts::TAU).sin() * (1.1 - t * 0.5)))
                    .collect();
                poly(&v);
            }
            Ic::Arrow => {
                poly(&[(5.0, 19.0), (18.6, 5.4)]);
                poly(&[(10.0, 5.0), (19.0, 5.0), (19.0, 14.0)]);
            }
            Ic::Square => bx(4.0, 5.5, 16.0, 13.0, 1.5),
            Ic::Circle => ring(12.0, 12.0, 8.0),
            Ic::Marker => {
                poly(&[(8.5, 13.0), (15.5, 4.5), (19.5, 8.0), (12.4, 16.4), (8.6, 16.6), (8.5, 13.0)]);
                poly(&[(4.5, 20.0), (19.5, 20.0)]);
            }
            Ic::Blur => {
                for (a, y) in [5.5f32, 12.0, 18.5].into_iter().enumerate() {
                    for (b, x) in [5.5f32, 12.0, 18.5].into_iter().enumerate() {
                        self.circle(p(x, y), if (a + b) % 2 == 0 { 2.1 } else { 1.2 } * k, None, c);
                    }
                }
            }
            Ic::Number => {
                ring(12.0, 12.0, 8.5);
                poly(&[(10.2, 9.6), (12.4, 8.0), (12.4, 16.0)]);
            }
            Ic::Down => poly(&[(6.5, 9.5), (12.0, 15.0), (17.5, 9.5)]),
            Ic::Min => poly(&[(6.0, 12.5), (18.0, 12.5)]),
            Ic::Max => bx(6.5, 6.5, 11.0, 11.0, 1.8),
            Ic::Restore => {
                bx(5.5, 8.5, 10.0, 10.0, 1.8);
                poly(&[(9.0, 5.6), (16.6, 5.6), (18.4, 7.4), (18.4, 15.0)]);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Ic {
    Home,
    Gallery,
    Shot,
    Sliders,
    Info,
    Search,
    Grid,
    List,
    Refresh,
    Copy,
    Link,
    Trash,
    Folder,
    Open,
    Eye,
    Path,
    Close,
    Check,
    Warn,
    Prev,
    Next,
    Min,
    Max,
    Restore,
    Pin,
    Star,
    Stack,
    Plus,
    Edit,
    Undo,
    Redo,
    Sort,
    Cursor,
    Crop,
    Text,
    Pen,
    Arrow,
    Square,
    Circle,
    Marker,
    Blur,
    Number,
    Down,
    Book,
    Up,
    Chart,
    Palette,
    Bolt,
    Power,
    Film,
    Tube,
    Board,
    Rec,
    Clip,
    Play,
    Pause,
    Screen,
    Sound,
    Mute,
    Expand,
    Collapse,
    Clapper,
    Scissors,
}

pub fn as_rt<T: Interface>(t: &T) -> Result<ID2D1RenderTarget> {
    t.cast()
}


/// Tests seulement : nombre d'objets Direct2D encore vivants (chacun garde une référence sur la fabrique).
#[cfg(any(test, feature = "e2e"))]
pub fn refs<T: Interface>(t: &T) -> u32 {
    unsafe {
        let v = *(t.as_raw() as *const *const windows::core::IUnknown_Vtbl);
        ((*v).AddRef)(t.as_raw());
        ((*v).Release)(t.as_raw())
    }
}

/// Mémoire privée du programme, en octets.
#[cfg(feature = "e2e")]
pub fn private_bytes() -> usize {
    use windows::Win32::System::ProcessStatus::*;
    let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
    let n = std::mem::size_of_val(&m) as u32;
    unsafe {
        let _ = GetProcessMemoryInfo(windows::Win32::System::Threading::GetCurrentProcess(), &mut m as *mut _ as *mut _, n);
    }
    m.PrivateUsage
}

#[cfg(test)]
mod leak {
    use super::*;
    use windows::Win32::System::ProcessStatus::*;

    fn private() -> usize {
        let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
        let n = std::mem::size_of_val(&m) as u32;
        unsafe {
            let _ = GetProcessMemoryInfo(windows::Win32::System::Threading::GetCurrentProcess(), &mut m as *mut _ as *mut _, n);
        }
        m.PrivateUsage
    }

    /// Chaque opération de dessin est répétée. Les objets partagés doivent retrouver leur compte de départ.
    #[test]
    #[ignore]
    fn drawing_releases_everything() {
        unsafe {
            let f = Fonts::new().unwrap();
            let rt = dc_target(&f, 96.0).unwrap();
            let dc = CreateCompatibleDC(None);
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER { biSize: 40, biWidth: 400, biHeight: -300, biPlanes: 1, biBitCount: 32, ..Default::default() },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let b = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            SelectObject(dc, b.into());
            let rc = windows::Win32::Foundation::RECT { left: 0, top: 0, right: 400, bottom: 300 };
            let px = Pixels { w: 64, h: 64, px: vec![255; 64 * 64 * 4] };
            let kit = Kit::new(as_rt(&rt).unwrap()).unwrap();
            let keep = P::new(&kit, &f).bitmap(&px).unwrap();
            let k = r(10.0, 10.0, 200.0, 100.0);
            type Op<'a> = (&'a str, Box<dyn Fn(&P) + 'a>);
            let ops: Vec<Op> = vec![
                ("rien (image vide)", Box::new(|_| {})),
                ("rectangle", Box::new(|p| p.fill(k, 0.0, card()))),
                ("rectangle arrondi", Box::new(|p| p.fill(k, 10.0, card()))),
                ("contour", Box::new(|p| p.stroke(k, 10.0, 1.0, card()))),
                ("degrade", Box::new(|p| p.fill_brand(k, 10.0))),
                ("ligne", Box::new(|p| p.line((1.0, 1.0), (90.0, 80.0), 2.0, fg()))),
                ("cercle", Box::new(|p| p.circle((50.0, 50.0), 20.0, None, fg()))),
                ("forme", Box::new(|p| p.poly_fill(&[(1.0, 1.0), (90.0, 5.0), (40.0, 80.0)], fg()))),
                ("texte", Box::new(|p| p.text("Bonjour", k, 14.0, 400, Al::L, fg()))),
                ("mesure", Box::new(|p| { p.width("Bonjour", 14.0, 400); })),
                ("image", Box::new(|p| p.image(&keep, k, k, 8.0, 1.0))),
            ];
            for (name, op) in &ops {
                let run = |n: usize| {
                    for _ in 0..n {
                        rt.BindDC(dc, &rc).unwrap();
                        let p = P::new(&kit, &f);
                        rt.BeginDraw();
                        op(&p);
                        rt.EndDraw(None, None).unwrap();
                    }
                };
                run(200);
                println!("MARK {name}");
                std::thread::sleep(std::time::Duration::from_millis(700));
                let (a, r0) = (private(), (refs(&rt), refs(&f.d2d), refs(&f.dw), refs(&f.round), refs(&keep)));
                run(3000);
                println!("END {name}");
                std::thread::sleep(std::time::Duration::from_millis(700));
                for t in 2..5 {
                    println!("MARK {name}");
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    run(3000);
                    println!("END {name} tour {t}");
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
                let (z, r1) = (private(), (refs(&rt), refs(&f.d2d), refs(&f.dw), refs(&f.round), refs(&keep)));
                println!("{name:20} {:+6} Ko   references {r0:?} -> {r1:?}", (z as i64 - a as i64) / 1024);
                assert_eq!(r0, r1, "{name}");
            }
        }
    }
}
