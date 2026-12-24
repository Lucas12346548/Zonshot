//! Surface d'un GIF en cours de lecture, gardée par la carte graphique.
use crate::anim::Sheet;
use crate::gfx::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// Image d'un GIF en cours de lecture. Elle vit sur la carte graphique : la mémoire du programme n'en garde pas de copie.
#[derive(Default)]
pub struct Reel {
    canvas: Option<(ID2D1BitmapRenderTarget, ID2D1Bitmap)>,
    /// Bande de quelques lignes, par où passent les nouveaux pixels.
    strip: Option<(ID2D1Bitmap, u32)>,
    saved: Option<ID2D1Bitmap>,
    /// Change à chaque nouvelle image.
    pub turn: u32,
}

/// Hauteur d'une bande.
const STRIP: u32 = 96;

impl Reel {
    pub fn new(p: &P, w: u32, h: u32) -> Option<Reel> {
        let size = D2D_SIZE_U { width: w, height: h };
        let dip = D2D_SIZE_F { width: w as f32, height: h as f32 };
        unsafe {
            let c = p
                .target()
                .CreateCompatibleRenderTarget(
                    Some(&dip),
                    Some(&size),
                    Some(&D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }),
                    D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE,
                )
                .ok()?;
            let b = c.GetBitmap().ok()?;
            let strip = Self::empty(&c, w, STRIP.min(h))?;
            Some(Reel { canvas: Some((c, b)), strip: Some((strip, STRIP.min(h))), saved: None, turn: 0 })
        }
    }

    fn empty(rt: &ID2D1RenderTarget, w: u32, h: u32) -> Option<ID2D1Bitmap> {
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        unsafe { rt.CreateBitmap(D2D_SIZE_U { width: w, height: h }, None, 0, &props).ok() }
    }

    pub fn bitmap(&self) -> Option<ID2D1Bitmap> {
        self.canvas.as_ref().map(|c| c.1.clone())
    }
}

impl Sheet for Reel {
    fn begin(&mut self) {
        if let Some((c, _)) = &self.canvas {
            unsafe { c.BeginDraw() };
        }
    }

    fn clear(&mut self, [x, y, w, h]: [u32; 4]) {
        let Some((c, _)) = &self.canvas else { return };
        unsafe {
            c.PushAxisAlignedClip(&r(x as f32, y as f32, w as f32, h as f32).d2d(), D2D1_ANTIALIAS_MODE_ALIASED);
            c.Clear(Some(&rgba(0, 0.0)));
            c.PopAxisAlignedClip();
        }
    }

    fn save(&mut self, [x, y, w, h]: [u32; 4]) {
        let Some((c, b)) = &self.canvas else { return };
        unsafe {
            let _ = c.Flush(None, None);
            self.saved = Self::empty(c, w, h).filter(|s| s.CopyFromBitmap(None, b, Some(&D2D_RECT_U { left: x, top: y, right: x + w, bottom: y + h })).is_ok());
        }
    }

    fn restore(&mut self, [x, y, w, h]: [u32; 4]) {
        self.clear([x, y, w, h]);
        if let (Some((c, _)), Some(s)) = (&self.canvas, self.saved.take()) {
            unsafe { c.DrawBitmap(&s, Some(&r(x as f32, y as f32, w as f32, h as f32).d2d()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None) }
        }
    }

    fn lines(&self) -> usize {
        self.strip.as_ref().map_or(1, |s| s.1 as usize)
    }

    fn rows(&mut self, [x, y, w, h]: [u32; 4], px: &[u8]) {
        let (Some((c, _)), Some((s, _))) = (&self.canvas, &self.strip) else { return };
        unsafe {
            if s.CopyFromMemory(Some(&D2D_RECT_U { left: 0, top: 0, right: w, bottom: h }), px.as_ptr() as *const _, w * 4).is_ok() {
                let from = r(0.0, 0.0, w as f32, h as f32).d2d();
                c.DrawBitmap(s, Some(&r(x as f32, y as f32, w as f32, h as f32).d2d()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, Some(&from));
                // La bande resservira tout de suite : ce dessin doit être fait avant.
                let _ = c.Flush(None, None);
            }
        }
    }

    fn end(&mut self) {
        if let Some((c, _)) = &self.canvas {
            let _ = unsafe { c.EndDraw(None, None) };
        }
        self.turn = self.turn.wrapping_add(1);
    }
}
