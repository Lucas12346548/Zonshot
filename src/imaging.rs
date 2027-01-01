//! Encodage et décodage PNG avec WIC, le codec intégré à Windows.
use windows::core::{Interface, Result, HSTRING};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;

/// Image BGRA, lignes de haut en bas.
#[derive(Clone)]
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

pub fn factory() -> Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

/// PNG sans perte, à la résolution exacte. 24 bits, ou 32 bits si l'image a de la transparence.
/// Les pixels transparents sont attendus en alpha prémultiplié.
pub fn encode_png(p: &Pixels) -> std::result::Result<Vec<u8>, png::EncodingError> {
    use std::io::Write;
    let alpha = p.px.chunks_exact(4).any(|c| c[3] != 255);
    let mut out = Vec::with_capacity(p.px.len() / 16);
    let mut e = png::Encoder::new(&mut out, p.w, p.h);
    e.set_color(if alpha { png::ColorType::Rgba } else { png::ColorType::Rgb });
    e.set_compression(png::Compression::Balanced);
    e.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut w = e.write_header()?;
    let mut s = w.stream_writer()?;
    // Ligne par ligne : pas de deuxième copie de l'image en mémoire.
    let mut row = Vec::with_capacity(p.w as usize * 4);
    for line in p.px.chunks_exact(p.w as usize * 4) {
        row.clear();
        for c in line.chunks_exact(4) {
            if alpha {
                let a = c[3] as u32;
                let u = |v: u8| if a == 0 { 0 } else { ((v as u32 * 255 + a / 2) / a).min(255) as u8 };
                row.extend_from_slice(&[u(c[2]), u(c[1]), u(c[0]), c[3]]);
            } else {
                row.extend_from_slice(&[c[2], c[1], c[0]]);
            }
        }
        s.write_all(&row)?;
    }
    s.finish()?;
    w.finish()?;
    Ok(out)
}

pub unsafe fn finish(f: &IWICImagingFactory, src: IWICBitmapSource, max: Option<(u32, u32)>, premul: bool) -> Result<Pixels> {
    let (mut w, mut h) = (0, 0);
    src.GetSize(&mut w, &mut h)?;
    // Un en-tête abîmé peut annoncer une image qui ne tiendrait pas en mémoire.
    if w == 0 || h == 0 || max.is_none() && w as u64 * h as u64 > 300_000_000 {
        return Err(windows::Win32::Foundation::E_OUTOFMEMORY.into());
    }
    let fmt = if premul { GUID_WICPixelFormat32bppPBGRA } else { GUID_WICPixelFormat32bppBGRA };
    // Convertir avant de réduire donne le même rendu quel que soit le format source.
    let conv = f.CreateFormatConverter()?;
    conv.Initialize(&src, &fmt, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
    let mut out: IWICBitmapSource = conv.cast()?;
    if let Some((mw, mh)) = max {
        // Couvre la zone mw x mh sans jamais agrandir.
        let k = (mw as f64 / w as f64).max(mh as f64 / h as f64).min(1.0);
        // Garde-fou pour les images très allongées.
        let k = k.min(2048.0 / w.max(h) as f64);
        if k < 1.0 {
            let (nw, nh) = (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1));
            let sc = f.CreateBitmapScaler()?;
            sc.Initialize(&out, nw, nh, WICBitmapInterpolationModeFant)?;
            out = sc.cast()?;
            (w, h) = (nw, nh);
        }
    }
    let mut px = vec![0u8; w as usize * h as usize * 4];
    out.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
    Ok(Pixels { w, h, px })
}

pub fn decode_file(path: &std::path::Path, max: Option<(u32, u32)>, premul: bool) -> Result<Pixels> {
    unsafe {
        let f = factory()?;
        let dec = f.CreateDecoderFromFilename(&HSTRING::from(path.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        finish(&f, dec.GetFrame(0)?.cast()?, max, premul)
    }
}

pub fn decode_mem_fit(data: &[u8], bounds: (u32,u32)) -> Result<Pixels> {
    unsafe {
        let f = factory()?;
        let s = f.CreateStream()?;
        s.InitializeFromMemory(data)?;
        let dec = f.CreateDecoderFromStream(&s, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let src: IWICBitmapSource = dec.GetFrame(0)?.cast()?;
        let (mut w,mut h)=(0,0);
        src.GetSize(&mut w,&mut h)?;
        if w==0 || h==0 {return Err(windows::Win32::Foundation::E_INVALIDARG.into())}
        let scale=(bounds.0 as f64/w as f64).min(bounds.1 as f64/h as f64).min(1.0);
        let nw=(w as f64*scale).round().max(1.0) as u32;
        let nh=(h as f64*scale).round().max(1.0) as u32;
        let scaler=f.CreateBitmapScaler()?;
        scaler.Initialize(&src,nw,nh,WICBitmapInterpolationModeFant)?;
        finish(&f,scaler.cast()?,None,true)
    }
}

pub fn decode_mem(data: &[u8], max: Option<(u32, u32)>) -> Result<Pixels> {
    unsafe {
        let f = factory()?;
        let s = f.CreateStream()?;
        s.InitializeFromMemory(data)?;
        let dec = f.CreateDecoderFromStream(&s, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        finish(&f, dec.GetFrame(0)?.cast()?, max, true)
    }
}

/// Réduction rapide par moyenne, pour l'aperçu des notifications.
pub fn preview(p: &Pixels, mw: u32, mh: u32) -> Pixels {
    let k = (mw as f64 / p.w as f64).max(mh as f64 / p.h as f64).min(1.0).min(1024.0 / p.w.max(p.h) as f64);
    let (w, h) = (((p.w as f64 * k) as u32).max(1), ((p.h as f64 * k) as u32).max(1));
    let mut px = vec![255u8; (w * h * 4) as usize];
    for y in 0..h as u64 {
        let (y0, y1) = (y * p.h as u64 / h as u64, ((y + 1) * p.h as u64 / h as u64).max(y * p.h as u64 / h as u64 + 1));
        for x in 0..w as u64 {
            let (x0, x1) = (x * p.w as u64 / w as u64, ((x + 1) * p.w as u64 / w as u64).max(x * p.w as u64 / w as u64 + 1));
            let (mut s, mut n) = ([0u32; 4], 0);
            for yy in (y0..y1).step_by(((y1 - y0) / 4).max(1) as usize) {
                for xx in (x0..x1).step_by(((x1 - x0) / 4).max(1) as usize) {
                    let i = ((yy * p.w as u64 + xx) * 4) as usize;
                    (0..4).for_each(|c| s[c] += p.px[i + c] as u32);
                    n += 1;
                }
            }
            let o = ((y * w as u64 + x) * 4) as usize;
            (0..4).for_each(|c| px[o + c] = (s[c] / n) as u8);
        }
    }
    Pixels { w, h, px }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn png_is_lossless() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        for alpha in [false, true] {
            let mut s = 9u32;
            let px: Vec<u8> = (0..123 * 77)
                .flat_map(|_| {
                    s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let a = if alpha { [0, 255][(s >> 31) as usize] } else { 255 };
                    [(s >> 24) as u8, (s >> 16) as u8, (s >> 8) as u8, 255].map(|v| if a == 0 { 0 } else { v })
                })
                .collect();
            let p = Pixels { w: 123, h: 77, px };
            assert_eq!(decode_mem(&encode_png(&p).unwrap(), None).unwrap().px, p.px);
        }
    }
}
