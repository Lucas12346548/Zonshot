//! Formats d'image : reconnaissance, dimensions et écriture.
use crate::imaging::{self, Pixels};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Png,
    Webp,
    Jpg,
    Tiff,
    Bmp,
    Gif,
}
use Format::*;

/// Extensions lues par la galerie.
const KNOWN: [(&str, Format); 11] = [
    ("png", Png),
    ("webp", Webp),
    ("jpg", Jpg),
    ("jpeg", Jpg),
    ("jpe", Jpg),
    ("jfif", Jpg),
    ("tif", Tiff),
    ("tiff", Tiff),
    ("bmp", Bmp),
    ("dib", Bmp),
    ("gif", Gif),
];

/// Au-delà, l'image ne tiendrait pas en mémoire.
pub const MAX_PIXELS: u64 = 300_000_000;

impl Format {
    pub const ALL: [Format; 6] = [Png, Webp, Jpg, Tiff, Bmp, Gif];

    pub fn name(self) -> &'static str {
        ["PNG", "WebP", "JPG", "TIFF", "BMP", "GIF"][self as usize]
    }

    pub fn ext(self) -> &'static str {
        ["png", "webp", "jpg", "tiff", "bmp", "gif"][self as usize]
    }

    pub fn mime(self) -> &'static str {
        ["image/png", "image/webp", "image/jpeg", "image/tiff", "image/bmp", "image/gif"][self as usize]
    }

    pub fn hint(self) -> &'static str {
        ["conseillé", "plus léger", "photos et jeux", "impression", "sans compression", "256 couleurs"][self as usize]
    }

    pub fn of_ext(e: &str) -> Option<Format> {
        KNOWN.iter().find(|k| k.0.eq_ignore_ascii_case(e)).map(|k| k.1)
    }

    pub fn of(p: &Path) -> Option<Format> {
        Format::of_ext(p.extension()?.to_str()?)
    }

    /// Un navigateur sait l'afficher.
    pub fn on_web(self) -> bool {
        !matches!(self, Tiff | Bmp)
    }
}

/// Le format réel, d'après les premiers octets. Un nom de fichier peut mentir.
pub fn sniff(b: &[u8]) -> Option<Format> {
    let at = |i: usize, s: &[u8]| b.get(i..i + s.len()) == Some(s);
    Some(if at(0, b"\x89PNG\r\n\x1a\n") {
        Png
    } else if at(0, b"RIFF") && at(8, b"WEBP") {
        Webp
    } else if at(0, b"\xFF\xD8\xFF") {
        Jpg
    } else if at(0, b"II*\0") || at(0, b"MM\0*") {
        Tiff
    } else if at(0, b"BM") {
        Bmp
    } else if at(0, b"GIF87a") || at(0, b"GIF89a") {
        Gif
    } else {
        return None;
    })
}

/// Format réel d'un fichier.
pub fn head(p: &Path) -> Option<Format> {
    let mut b = Vec::with_capacity(16);
    std::fs::File::open(p).ok()?.take(16).read_to_end(&mut b).ok()?;
    sniff(&b)
}

/// Lit seulement l'en-tête. `None` si le fichier n'est pas une image reconnue.
pub fn dims(path: &Path) -> Option<(u32, u32)> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut b = Vec::with_capacity(32);
    f.by_ref().take(32).read_to_end(&mut b).ok()?;
    let (w, h) = match sniff(&b)? {
        Png => (b.get(12..16)? == b"IHDR").then_some(())
            .and_then(|_| Some((u32::from_be_bytes(four(&b, 16)?), u32::from_be_bytes(four(&b, 20)?))))?,
        Gif => (le16(&b, 6)?, le16(&b, 8)?),
        Bmp => match u32::from_le_bytes(four(&b, 14)?) {
            12 => (le16(&b, 18)?, le16(&b, 20)?),
            // Une hauteur négative veut dire que l'image est rangée de haut en bas.
            _ => (i32::from_le_bytes(four(&b, 18)?).unsigned_abs(), i32::from_le_bytes(four(&b, 22)?).unsigned_abs()),
        },
        Webp => match b.get(12..16)? {
            b"VP8X" => {
                let n = |i: usize| Some(u32::from_le_bytes([*b.get(i)?, *b.get(i + 1)?, *b.get(i + 2)?, 0]) + 1);
                (n(24)?, n(27)?)
            }
            b"VP8L" => {
                let v = u32::from_le_bytes(four(&b, 21)?);
                ((v & 0x3FFF) + 1, (v >> 14 & 0x3FFF) + 1)
            }
            b"VP8 " => (le16(&b, 26)? & 0x3FFF, le16(&b, 28)? & 0x3FFF),
            _ => return None,
        },
        Jpg => jpeg_dims(&mut f)?,
        Tiff => tiff_dims(&mut f, b[0] == b'I')?,
    };
    // Une image vide ou aux dimensions impossibles n'est pas une capture.
    ((1..=100_000).contains(&w) && (1..=100_000).contains(&h)).then_some((w, h))
}

fn four(b: &[u8], i: usize) -> Option<[u8; 4]> {
    b.get(i..i + 4)?.try_into().ok()
}

fn le16(b: &[u8], i: usize) -> Option<u32> {
    Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?]) as u32)
}

fn jpeg_dims(f: &mut std::fs::File) -> Option<(u32, u32)> {
    let mut pos = 2u64;
    for _ in 0..500 {
        f.seek(SeekFrom::Start(pos)).ok()?;
        let mut m = [0u8; 9];
        let mut n = 0;
        while n < 9 {
            match f.read(&mut m[n..]).ok()? {
                0 => break,
                k => n += k,
            }
        }
        if n < 4 || m[0] != 0xFF {
            return None;
        }
        match m[1] {
            0xFF => pos += 1, // octet de remplissage
            0x01 | 0xD0..=0xD8 => pos += 2,
            // Débuts d'image. C4, C8 et CC sont des tables.
            0xC0..=0xCF if ![0xC4, 0xC8, 0xCC].contains(&m[1]) => {
                let v = |i: usize| u16::from_be_bytes([m[i], m[i + 1]]) as u32;
                return (n == 9).then(|| (v(7), v(5)));
            }
            0xD9 | 0xDA => return None,
            _ => pos += 2 + (u16::from_be_bytes([m[2], m[3]]) as u64).max(2),
        }
    }
    None
}

fn tiff_dims(f: &mut std::fs::File, little: bool) -> Option<(u32, u32)> {
    let n16 = |b: &[u8]| if little { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) };
    let n32 = |b: &[u8]| {
        let v = [b[0], b[1], b[2], b[3]];
        if little { u32::from_le_bytes(v) } else { u32::from_be_bytes(v) }
    };
    let mut b = [0u8; 4];
    f.seek(SeekFrom::Start(4)).ok()?;
    f.read_exact(&mut b).ok()?;
    f.seek(SeekFrom::Start(n32(&b) as u64)).ok()?;
    let mut c = [0u8; 2];
    f.read_exact(&mut c).ok()?;
    let mut t = Vec::new();
    f.take(n16(&c) as u64 * 12).read_to_end(&mut t).ok()?;
    let get = |tag: u16| {
        let e = t.chunks_exact(12).find(|e| n16(e) == tag)?;
        Some(if n16(&e[2..]) == 3 { n16(&e[8..]) as u32 } else { n32(&e[8..]) })
    };
    Some((get(256)?, get(257)?))
}

// ------------------------------------------------------------------ lecture

/// Miniature : l'image réduite, coupée à la zone visible. Une capture très haute ne garde que son début.
pub fn decode_thumb(path: &Path, max: (u32, u32)) -> windows::core::Result<Pixels> {
    if crate::clips::is_video(path) {
        return crate::clips::thumb(path, max);
    }
    let p = if path.extension().is_some_and(|e| e == crate::presse::EXT) {
        crate::presse::thumb(path, Some(max)).ok_or(windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?
    } else {
        decode_file(path, Some(max), true)?
    };
    let (w, h) = (p.w.min(max.0), p.h.min(max.1));
    if (w, h) == (p.w, p.h) {
        return Ok(p);
    }
    let x = ((p.w - w) / 2) as usize * 4;
    let n = w as usize * 4;
    let px = p.px.chunks_exact(p.w as usize * 4).take(h as usize).flat_map(|l| &l[x..x + n]).copied().collect();
    Ok(Pixels { w, h, px })
}

/// Décode une image de la galerie. WebP passe par son propre lecteur : Windows ne l'a pas toujours.
pub fn decode_file(path: &Path, max: Option<(u32, u32)>, premul: bool) -> windows::core::Result<Pixels> {
    let mut b = [0u8; 16];
    let head = std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut b));
    if head.is_err() || sniff(&b) != Some(Webp) {
        return imaging::decode_file(path, max, premul);
    }
    let p = read_webp(path).ok_or(windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
    unsafe {
        use windows::Win32::Graphics::Imaging::GUID_WICPixelFormat32bppBGRA;
        let f = imaging::factory()?;
        let src = f.CreateBitmapFromMemory(p.w, p.h, &GUID_WICPixelFormat32bppBGRA, p.w * 4, &p.px)?;
        drop(p);
        imaging::finish(&f, windows::core::Interface::cast(&src)?, max, premul)
    }
}

fn read_webp(path: &Path) -> Option<Pixels> {
    let f = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let mut d = image_webp::WebPDecoder::new(f).ok()?;
    let (w, h) = d.dimensions();
    if w == 0 || h == 0 || w as u64 * h as u64 > MAX_PIXELS {
        return None;
    }
    let mut v = vec![0u8; d.output_buffer_size()?];
    d.read_image(&mut v).ok()?;
    let px = if d.has_alpha() {
        v.chunks_exact_mut(4).for_each(|c| c.swap(0, 2));
        v
    } else {
        v.chunks_exact(3).flat_map(|c| [c[2], c[1], c[0], 255]).collect()
    };
    (px.len() == w as usize * h as usize * 4).then_some(Pixels { w, h, px })
}

// ------------------------------------------------------------------ écriture

/// Écrit l'image dans le format voulu. `None` si ce format ne peut pas contenir cette image.
/// Les pixels transparents sont attendus en alpha prémultiplié.
pub fn encode(p: &Pixels, f: Format, quality: u32) -> Option<Vec<u8>> {
    let (w, h) = (p.w as usize, p.h as usize);
    if w == 0 || h == 0 || p.px.len() != w * h * 4 {
        return None;
    }
    let small = p.w <= 65_535 && p.h <= 65_535;
    match f {
        Png => imaging::encode_png(p).ok(),
        Webp => webp(p),
        Jpg if small => {
            let mut out = Vec::new();
            let mut e = jpeg_encoder::Encoder::new(&mut out, quality.clamp(1, 100) as u8);
            // Une couleur par pixel : le texte coloré reste lisible.
            e.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_4_4);
            let (w, h) = (p.w as u16, p.h as u16);
            if opaque(p) {
                e.encode(&p.px, w, h, jpeg_encoder::ColorType::Bgra).ok()?;
            } else {
                e.encode(&rgb(p), w, h, jpeg_encoder::ColorType::Rgb).ok()?;
            }
            Some(out)
        }
        Gif if small => {
            // Une seule copie de l'image : `from_rgb_speed` en ferait deux.
            let mut px: Vec<u8> = Vec::with_capacity(p.px.len());
            p.px.chunks_exact(4).for_each(|c| {
                let [r, g, b] = on_white(c);
                px.extend_from_slice(&[r, g, b, 255]);
            });
            let frame = gif::Frame::from_rgba_speed(p.w as u16, p.h as u16, &mut px, 10);
            drop(px);
            let mut out = Vec::new();
            {
                let mut e = gif::Encoder::new(&mut out, p.w as u16, p.h as u16, &[]).ok()?;
                e.write_frame(&frame).ok()?;
            }
            Some(out)
        }
        Bmp => bmp(p),
        Tiff => tiff(p),
        _ => None,
    }
}

/// Comme `encode`, avec PNG en secours : une capture n'est jamais perdue à cause de son format.
pub fn encode_or_png(p: &Pixels, f: Format, quality: u32) -> Option<(Vec<u8>, Format)> {
    encode(p, f, quality).map(|d| (d, f)).or_else(|| Some((imaging::encode_png(p).ok()?, Png)))
}

/// Le transparent devient blanc.
fn on_white(c: &[u8]) -> [u8; 3] {
    let k = 255 - c[3];
    [c[2].saturating_add(k), c[1].saturating_add(k), c[0].saturating_add(k)]
}

fn opaque(p: &Pixels) -> bool {
    p.px.chunks_exact(4).all(|c| c[3] == 255)
}

/// Trois octets par pixel.
fn rgb(p: &Pixels) -> Vec<u8> {
    let mut v = Vec::with_capacity(p.px.len() / 4 * 3);
    p.px.chunks_exact(4).for_each(|c| v.extend_from_slice(&on_white(c)));
    v
}

/// Au-dessus, l'encodeur de Google prendrait plus de 100 Mo (250 Mo en 4K) pour gagner environ 12 %.
const SMALL_WEBP: u64 = 1920 * 1200;

/// Encodeur léger : 5 fois moins de mémoire, pour un poids proche de PNG.
fn webp_light(p: &Pixels) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let e = image_webp::WebPEncoder::new(&mut out);
    if opaque(p) {
        e.encode(&rgb(p), p.w, p.h, image_webp::ColorType::Rgb8).ok()?;
    } else {
        let px: Vec<u8> = p.px.chunks_exact(4).flat_map(|c| {
            let u = |v: u8| if c[3] == 0 { 0 } else { ((v as u32 * 255 + c[3] as u32 / 2) / c[3] as u32).min(255) as u8 };
            [u(c[2]), u(c[1]), u(c[0]), c[3]]
        }).collect();
        e.encode(&px, p.w, p.h, image_webp::ColorType::Rgba8).ok()?;
    }
    Some(out)
}

fn webp(p: &Pixels) -> Option<Vec<u8>> {
    use libwebp_sys::*;
    if p.w > WEBP_MAX_DIMENSION || p.h > WEBP_MAX_DIMENSION {
        return None;
    }
    if p.w as u64 * p.h as u64 > SMALL_WEBP {
        return webp_light(p);
    }
    let argb: Vec<u32> = p
        .px
        .chunks_exact(4)
        .map(|c| {
            let a = c[3] as u32;
            let u = |v: u8| match a {
                0 => 0,
                255 => v as u32,
                _ => ((v as u32 * 255 + a / 2) / a).min(255),
            };
            a << 24 | u(c[2]) << 16 | u(c[1]) << 8 | u(c[0])
        })
        .collect();
    unsafe {
        // Sans perte, niveau rapide : 35 % plus léger que PNG sur une fenêtre avec du texte.
        let mut c = WebPConfig::new().ok()?;
        if WebPConfigLosslessPreset(&mut c, 1) == 0 {
            return None;
        }
        let mut pic: WebPPicture = std::mem::zeroed();
        if !WebPPictureInit(&mut pic) {
            return None;
        }
        pic.use_argb = 1;
        pic.width = p.w as i32;
        pic.height = p.h as i32;
        // L'image reste à nous : WebPPictureFree ne libère que ce que la bibliothèque a réservé.
        pic.argb = argb.as_ptr() as *mut u32;
        pic.argb_stride = p.w as i32;
        let mut out: Vec<u8> = Vec::new();
        pic.writer = Some(push);
        pic.custom_ptr = &mut out as *mut Vec<u8> as *mut _;
        let ok = WebPEncode(&c, &mut pic) != 0;
        WebPPictureFree(&mut pic);
        ok.then_some(out)
    }
}

unsafe extern "C" fn push(data: *const u8, n: usize, pic: *const libwebp_sys::WebPPicture) -> std::ffi::c_int {
    if n > 0 {
        (*((*pic).custom_ptr as *mut Vec<u8>)).extend_from_slice(std::slice::from_raw_parts(data, n));
    }
    1
}

fn bmp(p: &Pixels) -> Option<Vec<u8>> {
    let row = (p.w as usize * 3).div_ceil(4) * 4;
    let size = row * p.h as usize;
    let total = u32::try_from(size + 54).ok()?;
    let mut v = Vec::with_capacity(size + 54);
    v.extend_from_slice(b"BM");
    for n in [total, 0, 54, 40, p.w, p.h, 24 << 16 | 1, 0, size as u32, 3780, 3780, 0, 0] {
        v.extend_from_slice(&n.to_le_bytes());
    }
    for line in p.px.chunks_exact(p.w as usize * 4).rev() {
        let at = v.len();
        line.chunks_exact(4).map(on_white).for_each(|[r, g, b]| v.extend_from_slice(&[b, g, r]));
        v.resize(at + row, 0);
    }
    Some(v)
}

/// Donne l'image ligne par ligne, préparée pour LZW : pas de deuxième image en mémoire.
struct Rows<'a> {
    left: std::slice::ChunksExact<'a, u8>,
    row: Vec<u8>,
    at: usize,
}

impl Read for Rows<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.at == self.row.len() {
            let Some(line) = self.left.next() else { return Ok(0) };
            self.row.clear();
            let mut old = [0u8; 3];
            for c in line.chunks_exact(4).map(on_white) {
                (0..3).for_each(|i| self.row.push(c[i].wrapping_sub(old[i])));
                old = c;
            }
            self.at = 0;
        }
        let n = out.len().min(self.row.len() - self.at);
        out[..n].copy_from_slice(&self.row[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// TIFF RVB, compression LZW avec prédicteur : lu par tous les logiciels de retouche.
fn tiff(p: &Pixels) -> Option<Vec<u8>> {
    // En-tête, image, puis table. Les valeurs longues suivent la table.
    let mut v = b"II*\0\0\0\0\0".to_vec();
    let rows = Rows { left: p.px.chunks_exact(p.w as usize * 4), row: Vec::new(), at: 0 };
    let mut z = weezl::encode::Encoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8);
    z.into_stream(&mut v).encode_all(std::io::BufReader::new(rows)).status.ok()?;
    if v.len() % 2 == 1 {
        v.push(0);
    }
    let ifd = u32::try_from(v.len()).ok().filter(|n| *n < u32::MAX - 1000)?;
    let n = ifd - 8;
    v[4..8].copy_from_slice(&ifd.to_le_bytes());
    const TAGS: u32 = 13;
    let extra = ifd + 2 + TAGS * 12 + 4;
    v.extend_from_slice(&(TAGS as u16).to_le_bytes());
    let tags: [(u16, u16, u32, u32); TAGS as usize] = [
        (256, 4, 1, p.w),
        (257, 4, 1, p.h),
        (258, 3, 3, extra), // 8, 8, 8 bits
        (259, 3, 1, 5),     // LZW
        (262, 3, 1, 2),     // RVB
        (273, 4, 1, 8),
        (277, 3, 1, 3),
        (278, 4, 1, p.h),
        (279, 4, 1, n),
        (282, 5, 1, extra + 6), // 96 points par pouce
        (283, 5, 1, extra + 6),
        (296, 3, 1, 2),
        (317, 3, 1, 2),
    ];
    for (tag, kind, count, val) in tags {
        v.extend_from_slice(&tag.to_le_bytes());
        v.extend_from_slice(&kind.to_le_bytes());
        v.extend_from_slice(&count.to_le_bytes());
        v.extend_from_slice(&val.to_le_bytes());
    }
    v.extend_from_slice(&0u32.to_le_bytes());
    for s in [8u16, 8, 8] {
        v.extend_from_slice(&s.to_le_bytes());
    }
    v.extend_from_slice(&96u32.to_le_bytes());
    v.extend_from_slice(&1u32.to_le_bytes());
    Some(v)
}

// ------------------------------------------------------------------ mise en ligne

/// Miniature d'une image mise en ligne : la galerie des liens n'ouvre jamais les grandes images.
pub fn make_thumb(p: &Path, dir: &Path) -> Option<String> {
    let px = decode_thumb(p, (360, 230)).ok()?;
    let data = encode(&px, Jpg, 85)?;
    std::fs::create_dir_all(dir).ok()?;
    let path = crate::store::save_unique(dir, &crate::sys::file_stamp(), "jpg", &data).ok()?;
    Some(path.file_name()?.to_string_lossy().into_owned())
}

/// Un JPG de téléphone contient souvent le lieu de la prise de vue. Renvoie un nouvel en-tête sans ces
/// informations, et l'endroit du fichier où l'image commence. L'orientation est gardée.
pub fn jpg_without_private(p: &Path) -> Option<(Vec<u8>, u64)> {
    let mut f = std::io::BufReader::new(std::fs::File::open(p).ok()?);
    let mut two = [0u8; 2];
    f.read_exact(&mut two).ok()?;
    if two != [0xFF, 0xD8] {
        return None;
    }
    let (mut pos, mut out, mut turn) = (2u64, vec![0xFF, 0xD8], 1u8);
    let mut keep = Vec::new();
    for _ in 0..2000 {
        let mut m = [0u8; 4];
        f.read_exact(&mut m).ok()?;
        if m[0] != 0xFF || matches!(m[1], 0x00 | 0x01 | 0xD0..=0xD9 | 0xFF) {
            return None;
        }
        if m[1] == 0xDA {
            if turn != 1 {
                // Exif minimal, avec la seule orientation.
                out.extend_from_slice(b"\xFF\xE1\0\x22Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0");
                out.extend_from_slice(&[turn, 0, 0, 0, 0, 0, 0]);
            }
            out.extend(keep);
            return Some((out, pos));
        }
        let n = u16::from_be_bytes([m[2], m[3]]) as usize;
        let mut body = vec![0u8; n.checked_sub(2)?];
        f.read_exact(&mut body).ok()?;
        pos += 2 + n as u64;
        match m[1] {
            0xE1 | 0xED | 0xFE => {
                if body.starts_with(b"Exif\0\0") {
                    turn = orientation(&body[6..]).unwrap_or(1);
                }
            }
            _ => {
                keep.extend_from_slice(&m);
                keep.extend_from_slice(&body);
            }
        }
    }
    None
}

fn orientation(t: &[u8]) -> Option<u8> {
    let le = t.starts_with(b"II");
    let n16 = |i: usize| t.get(i..i + 2).map(|b| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) });
    let at = four(t, 4).map(|b| if le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })? as usize;
    (0..n16(at)? as usize)
        .map(|k| at + 2 + k * 12)
        .find(|&e| n16(e) == Some(0x0112))
        .and_then(|e| n16(e + 8))
        .filter(|v| (2..=8).contains(v))
        .map(|v| v as u8)
}

// ------------------------------------------------------------------ guide

pub struct Advice {
    pub f: Format,
    pub best: &'static str,
    pub good: &'static [&'static str],
    pub bad: &'static [&'static str],
}

/// Texte du guide. Les tailles citées viennent de mesures faites avec Zonshot.
pub const GUIDE: [Advice; 6] = [
    Advice {
        f: Png,
        best: "Le meilleur choix pour presque tout",
        good: &["Image identique, au pixel près", "S'ouvre partout : Discord, sites, logiciels", "Garde la transparence"],
        bad: &["Lourd pour les photos et les jeux"],
    },
    Advice {
        f: Webp,
        best: "Le meilleur pour gagner de la place",
        good: &["Image identique, au pixel près", "Plus léger que PNG jusqu'à 1920 × 1200", "Marche sur Discord et dans les navigateurs"],
        bad: &["Certains vieux logiciels ne l'ouvrent pas", "En 4K, aussi lourd que PNG"],
    },
    Advice {
        f: Jpg,
        best: "Le meilleur pour les photos et les jeux",
        good: &["Très léger sur les images très détaillées", "S'ouvre partout"],
        bad: &["Perd des détails, surtout autour du texte", "Plus lourd que PNG sur les menus et le texte", "Pas de transparence"],
    },
    Advice {
        f: Tiff,
        best: "Pour l'impression et la retouche",
        good: &["Image identique, au pixel près", "Accepté par les logiciels de retouche"],
        bad: &["Plus lourd que PNG", "Ne s'affiche pas dans la plupart des navigateurs", "Pas de transparence avec Zonshot"],
    },
    Advice {
        f: Bmp,
        best: "Pour les très vieux logiciels",
        good: &["Image identique, au pixel près", "Lu par de très vieux logiciels"],
        bad: &["Énorme : 6 Mo pour un écran 1920 × 1080", "Pas de transparence avec Zonshot"],
    },
    Advice {
        f: Gif,
        best: "Pour filmer une petite zone",
        good: &["Le seul qui bouge : bouton GIF, à côté de Capturer", "Léger quand il y a peu de couleurs", "S'ouvre partout"],
        bad: &["256 couleurs au maximum", "Abîme les photos, les jeux et les dégradés", "Un film de plusieurs secondes pèse vite lourd"],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32, colors: u32, alpha: bool) -> Pixels {
        let mut s = 12345u32;
        let px = (0..w * h)
            .flat_map(|i| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let c = if colors == 0 { s } else { (s >> 16) % colors * 0x0003_0507 };
                if alpha && i % 7 == 0 { [0; 4] } else { [c as u8, (c >> 8) as u8, (c >> 16) as u8, 255] }
            })
            .collect();
        Pixels { w, h, px }
    }

    fn dir(n: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("zf{n}{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Écrit, puis relit avec le lecteur de la galerie : dimensions et couleurs doivent revenir justes.
    #[test]
    fn every_format_comes_back() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let d = dir("a");
        for (w, h) in [(1, 1), (3, 2), (123, 77), (640, 333)] {
            for alpha in [false, true] {
                for f in Format::ALL {
                    // Moins de 256 couleurs pour GIF, qui doit alors être exact lui aussi.
                    let p = picture(w, h, if f == Gif { 200 } else { 0 }, alpha);
                    let data = encode(&p, f, 95).unwrap();
                    assert_eq!(sniff(&data), Some(f));
                    let path = d.join(format!("{w}x{h}{alpha}.{}", f.ext()));
                    std::fs::write(&path, &data).unwrap();
                    assert_eq!(dims(&path), Some((w, h)), "{f:?}");
                    let q = decode_file(&path, None, true).unwrap();
                    assert_eq!((q.w, q.h), (w, h));
                    let want: Vec<u8> = if matches!(f, Png | Webp) {
                        p.px.clone()
                    } else {
                        rgb(&p).chunks(3).flat_map(|c| [c[2], c[1], c[0], 255]).collect()
                    };
                    if f == Jpg {
                        continue; // avec perte
                    }
                    assert!(q.px == want, "{f:?} {w}x{h} alpha {alpha}");
                }
            }
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn jpg_stays_close() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let px = (0..200 * 100u32).flat_map(|i| [(i % 200) as u8, (i / 200) as u8 * 2, 90, 255]).collect();
        let p = Pixels { w: 200, h: 100, px };
        let q = imaging::decode_mem(&encode(&p, Jpg, 92).unwrap(), None).unwrap();
        let far = p.px.iter().zip(&q.px).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(far <= 8, "écart {far}");
    }

    #[test]
    fn jpg_loses_the_place_but_not_the_side() {
        let d = dir("c");
        let p = picture(64, 48, 0, false);
        let clean = encode(&p, Jpg, 90).unwrap();
        for le in [true, false] {
            let n16 = |v: u16| if le { v.to_le_bytes() } else { v.to_be_bytes() };
            let n32 = |v: u32| if le { v.to_le_bytes() } else { v.to_be_bytes() };
            let mut t = if le { b"II*\0".to_vec() } else { b"MM\0*".to_vec() };
            t.extend(n32(8));
            t.extend(n16(2));
            for (tag, v) in [(0x0112u16, 6u16), (0x8825, 7)] {
                t.extend(n16(tag));
                t.extend(n16(3));
                t.extend(n32(1));
                t.extend(n16(v));
                t.extend([0, 0]);
            }
            t.extend(b"GPS-BASTIA-SECRET");
            let mut f = vec![0xFF, 0xD8, 0xFF, 0xE1];
            f.extend(((t.len() + 8) as u16).to_be_bytes());
            f.extend(b"Exif\0\0");
            f.extend(&t);
            f.extend(&clean[2..]);
            let path = d.join("tel.jpg");
            std::fs::write(&path, &f).unwrap();
            let (head, at) = jpg_without_private(&path).unwrap();
            let mut sent = head;
            sent.extend(&f[at as usize..]);
            assert!(!sent.windows(6).any(|w| w == b"BASTIA"));
            let i = sent.windows(6).position(|w| w == b"Exif\0\0").unwrap();
            assert_eq!(orientation(&sent[i + 6..]), Some(6));
            std::fs::write(&path, &sent).unwrap();
            assert_eq!(dims(&path), Some((64, 48)));
            let same = imaging::decode_mem(&sent, None);
            if let (Ok(a), Ok(b)) = (same, imaging::decode_mem(&clean, None)) {
                assert!(a.px == b.px);
            }
        }
        std::fs::write(d.join("x.jpg"), b"\xFF\xD8\xFF\xE1\0").unwrap();
        assert!(jpg_without_private(&d.join("x.jpg")).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Les deux encodeurs WebP doivent rendre la même image.
    #[test]
    fn light_webp_is_exact() {
        for alpha in [false, true] {
            let p = picture(211, 97, 0, alpha);
            let d = dir("w");
            let f = d.join("l.webp");
            std::fs::write(&f, webp_light(&p).unwrap()).unwrap();
            assert!(read_webp(&f).unwrap().px == p.px);
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    #[test]
    fn tall_thumbs_stay_small() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let d = dir("t");
        for (w, h) in [(300, 5000), (5000, 300), (40, 30), (1920, 1080)] {
            let f = d.join(format!("{w}.bmp"));
            std::fs::write(&f, encode(&picture(w, h, 9, false), Bmp, 0).unwrap()).unwrap();
            let t = decode_thumb(&f, (340, 210)).unwrap();
            assert!(t.w <= 340 && t.h <= 210 && t.px.len() == t.w as usize * t.h as usize * 4, "{w}x{h}");
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn too_big_falls_back_to_png() {
        let p = Pixels { w: 17_000, h: 1, px: vec![255; 17_000 * 4] };
        assert!(encode(&p, Webp, 92).is_none());
        assert_eq!(encode_or_png(&p, Webp, 92).unwrap().1, Png);
    }

    /// Des fichiers abîmés de toutes les façons ne doivent jamais faire planter la galerie.
    #[test]
    fn damaged_images_never_crash() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let d = dir("b");
        let p = picture(40, 30, 200, false);
        let mut s = 99u64;
        let mut rnd = move |n: usize| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s % n.max(1) as u64) as usize
        };
        for f in Format::ALL {
            let good = encode(&p, f, 80).unwrap();
            let path = d.join(format!("x.{}", f.ext()));
            for round in 0..400 {
                let mut b = good.clone();
                for _ in 0..1 + rnd(6) {
                    // Surtout l'en-tête, là où sont les tailles.
                    let n = if rnd(2) == 0 { b.len().min(64) } else { b.len() };
                    let i = rnd(n);
                    b[i] = rnd(256) as u8;
                }
                if round % 5 == 0 {
                    b.truncate(rnd(b.len()));
                }
                std::fs::write(&path, &b).unwrap();
                let _ = dims(&path);
                // Le lecteur Rust de WebP seulement : les autres sont ceux de Windows.
                if f == Webp {
                    let _ = decode_file(&path, Some((20, 20)), true);
                }
            }
        }
        std::fs::remove_dir_all(d).unwrap();
    }
}
