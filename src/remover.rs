//! Segmentation locale. Le réseau ne reçoit que les données RGB en mémoire.
//! Le modèle et le moteur sont vérifiés avant installation.
use crate::{
    gfx::*,
    imaging::{self, Pixels},
    sys,
    ui::*,
    worker::{self, Msg},
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicBool, Ordering}},
};

const REV: &str = "aac41a2f9b42a1a43b6b386f938c8dfbad41e91f";
const HASH: &str = "7d0e39e5daf93491f0266424908e6abd9ae1871bca5780459d347e2bea69576a";
const SIDE: usize = 1024;
type Rst<T> = Result<T, String>;

fn base() -> PathBuf {
    sys::local_dir().join("BiRefNet-V2")
}

fn cuda_ready() -> bool {
    // CUDA 12 et cuDNN 9, dépendances du fournisseur ONNX Runtime 1.24.
    let paths = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<_> = std::env::split_paths(&paths)
        .filter(|p| p.is_absolute())
        .collect();
    ["cudnn64_9.dll", "cublas64_12.dll", "cudart64_12.dll"]
        .iter()
        .all(|name| dirs.iter().any(|dir| dir.join(name).is_file()))
}

fn check_cancel(cancel: &AtomicBool) -> Rst<()> {
    if cancel.load(Ordering::Relaxed) { Err("Traitement annulé.".into()) } else { Ok(()) }
}

fn install(root: &Path, cancel: &AtomicBool) -> Rst<PathBuf> {
    check_cancel(cancel)?;
    fs::create_dir_all(root).map_err(|e| sys::why(&e))?;
    let hub = format!("/ZhengPeng7/BiRefNet-V2-DIS5K/resolve/{REV}");
    for name in ["LICENSE", "LICENSE-DINOv3.md", "onnx/model.onnx"] {
        check_cancel(cancel)?;
        let target = root.join(name.rsplit('/').next().unwrap());
        if target.is_file() {
            continue;
        }
        let model = name.ends_with(".onnx");
        if model {
            worker::post(Msg::MaskStatus("Téléchargement de BiRefNet-V2 · 1,25 Go"));
        }
        crate::update::fetch_file_cancel(
            "huggingface.co",
            &format!("{hub}/{name}"),
            &target,
            if model { 1251744247 } else { 65536 },
            model.then_some(HASH),
            Some(cancel),
        )
        .ok_or("Téléchargement du modèle ou de sa licence impossible.")?;
    }
    let gpu = crate::screens::has_gpu("VEN_10DE") && cuda_ready();
    let variant = if gpu { "win-x64-gpu" } else { "win-x64" };
    let version = "1.24.2";
    let dll = root.join("onnxruntime.dll");
    if !dll.exists() {
        let path=format!("/microsoft/onnxruntime/releases/download/v{version}/onnxruntime-{variant}-{version}.zip");
        let hash = if gpu {
            "4152b67ea67405cf642fdc484a4e24fb1d9bfda7a78dfd5f756c73812a40bdcd"
        } else {
            "8e3e9c826375352e29cb2614fe44f3d7a4b0ff7b8028ad7a456af9d949a7e8b0"
        };
        let archive = root.join("ort.zip");
        if !archive.exists() {
            crate::update::fetch_file_cancel("github.com", &path, &archive, 300000000, Some(hash), Some(cancel))
                .ok_or("Téléchargement d’ONNX Runtime impossible.")?;
        }
        let zip = fs::read(&archive).map_err(|e| sys::why(&e))?;
        if crate::update::sha256(&zip) != crate::update::hex(hash) {
            return Err("Archive ONNX Runtime invalide.".into());
        }
        let mut files = vec!["LICENSE", "ThirdPartyNotices.txt"];
        if gpu {
            files.extend([
                "lib/onnxruntime_providers_shared.dll",
                "lib/onnxruntime_providers_cuda.dll",
            ]);
        }
        files.push("lib/onnxruntime.dll");
        for name in files {
            let raw = crate::ffmpeg::extract(&zip, name)?;
            let target = root.join(if name == "LICENSE" {
                "ORT-LICENSE"
            } else {
                name.rsplit('/').next().unwrap()
            });
            fs::write(target, raw).map_err(|e| sys::why(&e))?;
        }
        let _ = fs::remove_file(archive);
    }
    Ok(dll)
}

fn session(root: &Path, gpu: bool, cancel: &AtomicBool) -> Rst<ort::session::Session> {
    let dll = install(root, cancel)?;
    check_cancel(cancel)?;
    ort::init_from(dll).map_err(|e| e.to_string())?.commit();
    let mut builder = ort::session::Session::builder()
        .map_err(|e| e.to_string())?
        .with_optimization_level(ort::session::builder::GraphOptimizationLevel::Level1)
        .map_err(|e| e.to_string())?
        .with_config_entry("session.disable_prepacking", "1")
        .map_err(|e| e.to_string())?
        .with_config_entry("session.intra_op.allow_spinning", "0")
        .map_err(|e| e.to_string())?
        .with_intra_threads(2)
        .map_err(|e| e.to_string())?;
    if gpu {
        builder = builder
            .with_execution_providers([ort::ep::CUDA::default().build().error_on_failure()])
            .map_err(|e| e.to_string())?;
    }
    builder
        .commit_from_file(root.join("model.onnx"))
        .map_err(|e| e.to_string())
}

fn predict(
    session: &mut ort::session::Session,
    options: &ort::session::RunOptions,
    input: &Pixels,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
) -> Rst<Vec<f32>> {
    let mut data = vec![0f32; 3 * SIDE * SIDE];
    let mean = [0.485, 0.456, 0.406];
    let sd = [0.229, 0.224, 0.225];
    for j in 0..SIDE {
        let sy = (j as f32 + 0.5) * h as f32 / SIDE as f32 - 0.5;
        let dy = sy.max(0.0).fract();
        let top = sy.max(0.0) as usize;
        for i in 0..SIDE {
            let sx = (i as f32 + 0.5) * w as f32 / SIDE as f32 - 0.5;
            let dx = sx.max(0.0).fract();
            let left = sx.max(0.0) as usize;
            let at =
                |u: usize, v: usize| 4 * ((y + v.min(h - 1)) * input.w as usize + x + u.min(w - 1));
            let (a, b, c, d) = (
                at(left, top),
                at(left + 1, top),
                at(left, top + 1),
                at(left + 1, top + 1),
            );
            for channel in 0..3 {
                let read = |k: usize| input.px[k + 2 - channel] as f32 / 255.0;
                let val = (read(a) * (1.0 - dx) + read(b) * dx) * (1.0 - dy)
                    + (read(c) * (1.0 - dx) + read(d) * dx) * dy;
                data[channel * SIDE * SIDE + j * SIDE + i] = (val - mean[channel]) / sd[channel];
            }
        }
    }
    let tensor = ort::value::Tensor::from_array(([1usize, 3, SIDE, SIDE], data))
        .map_err(|e| e.to_string())?;
    let output = session
        .run_with_options(ort::inputs![tensor], options)
        .map_err(|e| e.to_string())?;
    let (_, logits) = output[0]
        .try_extract_tensor::<f32>()
        .map_err(|e| e.to_string())?;
    if logits.len() != SIDE * SIDE {
        return Err("Masque incompatible.".into());
    }
    Ok(logits.iter().map(|&v| 1.0 / (1.0 + (-v).exp())).collect())
}

fn sample(mask: &[f32], x: usize, y: usize, w: usize, h: usize) -> f32 {
    let sx = ((x as f32 + 0.5) * SIDE as f32 / w as f32 - 0.5).clamp(0.0, 1023.0);
    let sy = ((y as f32 + 0.5) * SIDE as f32 / h as f32 - 0.5).clamp(0.0, 1023.0);
    let (a, b) = (sx as usize, sy as usize);
    let at = |u: usize, v: usize| mask[v.min(1023) * SIDE + u.min(1023)];
    let (dx, dy) = (sx.fract(), sy.fract());
    (at(a, b) * (1.0 - dx) + at(a + 1, b) * dx) * (1.0 - dy)
        + (at(a, b + 1) * (1.0 - dx) + at(a + 1, b + 1) * dx) * dy
}

fn segment(input: &Pixels, root: &Path, gpu: bool, cancel: &AtomicBool) -> Rst<Vec<u8>> {
    check_cancel(cancel)?;
    let mut session = session(root, gpu, cancel)?;
    check_cancel(cancel)?;
    let options = ort::session::RunOptions::new().map_err(|e| e.to_string())?;
    // Interrompt aussi une inférence ONNX déjà en cours lorsque l'utilisateur annule.
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let done_ref = &done;
        let opts = &options;
        let watcher = scope.spawn(move || {
            while !done_ref.load(Ordering::Relaxed) {
                if cancel.load(Ordering::Relaxed) { let _ = opts.terminate(); break; }
                std::thread::park_timeout(std::time::Duration::from_millis(50));
            }
        });
        let result = (|| {
    let (w, h) = (input.w as usize, input.h as usize);
    let global = predict(&mut session, &options, input, 0, 0, w, h)?;
    let mut alpha = vec![0u8; w * h];
    for y in 0..h {
        if y % 64 == 0 { check_cancel(cancel)?; }
        for x in 0..w {
            alpha[y * w + x] = (sample(&global, x, y, w, h) * 255.0).round() as u8;
        }
    }
    if w.max(h) <= 1600 {
        return Ok(alpha);
    }
    // Raffinement local uniquement près des contours. Le masque global reste
    // la référence aux bords des tuiles, pour conserver le contexte du sujet.
    // Une seule carte de poids en plus du masque global. Les tuiles sont
    // fusionnées au fur et à mesure pour limiter la mémoire des images 4K.
    let mut weights = vec![0u8; w * h];
    for y in (0..h).step_by(768) {
        for x in (0..w).step_by(768) {
            check_cancel(cancel)?;
            let tw = (w - x).min(SIDE);
            let th = (h - y).min(SIDE);
            let edge = (0..th).step_by(8).any(|j| {
                (0..tw)
                    .step_by(8)
                    .any(|i| matches!(alpha[(y + j) * w + x + i], 3..=252))
            });
            if !edge {
                continue;
            }
            let tile = predict(&mut session, &options, input, x, y, tw, th)?;
            for j in 0..th {
                for i in 0..tw {
                    let k = (y + j) * w + x + i;
                    let weight = (i.min(j).min(tw - i - 1).min(th - j - 1).min(128) / 16) as u8;
                    if weight == 0 { continue; }
                    let prior = 8 + weights[k] as u16;
                    let value = (sample(&tile, i, j, tw, th) * 255.0).round() as u16;
                    alpha[k] = ((alpha[k] as u16 * prior + value * weight as u16) / (prior + weight as u16)) as u8;
                    weights[k] += weight;
                }
            }
        }
    }
    Ok(alpha)
        })();
        done.store(true, Ordering::Relaxed);
        watcher.thread().unpark();
        result
    })
}

pub struct ResultImage {
    input: Pixels,
    alpha: Vec<u8>,
    source: PathBuf,
    preview: Pixels,
    mask: Vec<u8>,
}

fn render(px: &Pixels, alpha: &[u8], softness: u32, background: Option<u32>) -> Pixels {
    let mut out = px.clone();
    let w = px.w as usize;
    let h = px.h as usize;
    let r = softness as usize;
    let mut tmp = if r == 0 { Vec::new() } else { vec![0u8; alpha.len()] };
    if r > 0 { for y in 0..h {
        let row = &alpha[y * w..(y + 1) * w];
        let mut sum: u32 = row[..(r + 1).min(w)].iter().map(|&a| a as u32).sum();
        for x in 0..w {
            tmp[y * w + x] = (sum / (1 + (w - 1 - x).min(r) + x.min(r)) as u32) as u8;
            if x >= r {
                sum -= row[x - r] as u32;
            }
            if x + r + 1 < w {
                sum += row[x + r + 1] as u32;
            }
        }
    }
    }
    let blurred: &[u8] = if r == 0 {alpha} else {&tmp};
    for x in 0..w {
        let mut sum: u32 = (0..(r + 1).min(h)).map(|j| blurred[j * w + x] as u32).sum();
        for y in 0..h {
            let k = y * w + x;
            let a = (sum / (1 + (h - 1 - y).min(r) + y.min(r)) as u32).min(255);
            let a = (a * px.px[4 * k + 3] as u32 + 127) / 255;
            for c in 0..3 {
                let mut v = px.px[k * 4 + c] as u32;
                // Réduit la contamination des contours par un fond blanc.
                if (12..245).contains(&a) && px.px[4 * k..4 * k + 3].iter().all(|&b| b > 175) {
                    let nearest = [
                        k.checked_sub(1),
                        (k + 1 < alpha.len()).then_some(k + 1),
                        k.checked_sub(w),
                        (k + w < alpha.len()).then_some(k + w),
                    ]
                    .into_iter()
                    .flatten()
                    .max_by_key(|&i| alpha[i]);
                    if let Some(i) = nearest.filter(|&i| alpha[i] as u32 > a + 24) {
                        v = (v + px.px[4 * i + c] as u32) / 2;
                    }
                }
                let bg = background.map_or(0, |b| b >> (8 * c) & 255);
                out.px[4 * k + c] = ((v * a + bg * (255 - a) + 127) / 255) as u8;
            }
            out.px[4 * k + 3] = if background.is_some() { 255 } else { a as u8 };
            if y >= r {
                sum -= blurred[(y - r) * w + x] as u32;
            }
            if y + r + 1 < h {
                sum += blurred[(y + r + 1) * w + x] as u32;
            }
        }
    }
    out
}

fn display_preview(px: &Pixels) -> Pixels {
    let mut image = px.clone();
    for c in image.px.chunks_exact_mut(4) {
        let alpha = c[3] as u16;
        for v in &mut c[..3] {
            *v = ((*v as u16 * alpha + 127) / 255) as u8;
        }
    }
    image
}

fn process(source: PathBuf, root: &Path) -> Rst<ResultImage> {
    process_cancel(source, root, &AtomicBool::new(false))
}

fn process_cancel(source: PathBuf, root: &Path, cancel: &AtomicBool) -> Rst<ResultImage> {
    check_cancel(cancel)?;
    let input = crate::format::decode_file(&source, None, false)
        .map_err(|_| "Image illisible ou trop grande.")?;
    check_cancel(cancel)?;
    let preview = imaging::preview(&input, 1024, 1024);
    worker::post(Msg::MaskPreview(display_preview(&preview)));
    worker::post(Msg::MaskStatus("Détourage local en cours…"));
    let alpha = if crate::screens::has_gpu("VEN_10DE") && cuda_ready() {
        segment(&input, root, true, cancel).or_else(|_| segment(&input, root, false, cancel))?
    } else {
        segment(&input, root, false, cancel)?
    };
    check_cancel(cancel)?;
    let mut mask = Vec::with_capacity((preview.w * preview.h) as usize);
    for y in 0..preview.h {
        for x in 0..preview.w {
            mask.push(
                alpha[(y as usize * input.h as usize / preview.h as usize) * input.w as usize
                    + x as usize * input.w as usize / preview.w as usize],
            );
        }
    }
    Ok(ResultImage {
        input,
        alpha,
        source,
        preview,
        mask,
    })
}

#[derive(Clone, Copy)]
struct Stroke {
    x: f32,
    y: f32,
    radius: f32,
    value: u8,
}

fn correct(mask: &mut [u8], w: usize, h: usize, strokes: &[Stroke]) {
    for s in strokes {
        let x = s.x * w as f32;
        let y = s.y * h as f32;
        let radius = (s.radius * w as f32).max(1.0);
        for j in (y - radius).max(0.0) as usize..((y + radius + 1.0) as usize).min(h) {
            for i in (x - radius).max(0.0) as usize..((x + radius + 1.0) as usize).min(w) {
                if (i as f32 - x).powi(2) + (j as f32 - y).powi(2) <= radius * radius {
                    mask[j * w + i] = s.value;
                }
            }
        }
    }
}

#[derive(Default)]
pub struct Panel {
    bitmaps: [Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap>; 2],
    checker: Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap>,
    pending: Option<Pixels>,
    started: Option<std::time::Instant>,
    completed: Option<std::time::Instant>,
    duration: f32,
    split: f32,
    installed: Option<bool>,
    tool: usize,
    strokes: Vec<Stroke>,
    center: Option<(f32, f32)>,
    pub status: String,
    busy: bool,
    cancel: Option<Arc<AtomicBool>>,
    result: Option<Arc<ResultImage>>,
    softness: u32,
    color: Option<u32>,
    zoom: u32,
}
impl Panel {
    pub fn animating(&self) -> bool {
        self.busy
    }
    pub fn set_pending(&mut self, px: Pixels) {
        self.pending = Some(px);
    }
    pub fn release_graphics(&mut self) {
        self.bitmaps = Default::default();
        self.checker = None;
    }
    pub fn cancel(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Relaxed);
            self.status = "Annulation en cours…".into();
        }
    }
    pub fn start(&mut self, path: PathBuf) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.pending = None;
        self.started = Some(std::time::Instant::now());
        self.split = 0.5;
        self.completed = None;
        self.status = "Préparation de l’image…".into();
        self.result = None;
        self.bitmaps = Default::default();
        self.zoom = 1;
        self.center = None;
        self.strokes.clear();
        self.tool = 0;
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        worker::spawn(move || {
            let result = process_cancel(path, &base(), &cancel);
            worker::post(Msg::Mask(result));
        });
    }
    pub fn finish(&mut self, r: Rst<ResultImage>) {
        let cancelled = self.cancel.take().is_some_and(|c| c.load(Ordering::Relaxed));
        self.busy = false;
        if cancelled {
            self.pending = None;
            self.result = None;
            self.bitmaps = Default::default();
            self.status = "Traitement annulé.".into();
            return;
        }
        self.pending = None;
        self.bitmaps = Default::default();
        self.completed = Some(std::time::Instant::now());
        self.duration = self.started.map_or(0.0, |t| t.elapsed().as_secs_f32());
        self.installed = None;
        match r {
            Ok(image) => {
                self.status = format!(
                    "{}   ·   {} × {} px   ·   {:.1} s",
                    image
                        .source
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy(),
                    image.input.w,
                    image.input.h,
                    self.duration
                );
                self.result = Some(Arc::new(image));
            }
            Err(e) => self.status = e,
        }
    }
    pub fn draw(
        &mut self,
        ui: &mut Ui,
        p: &mut P,
        area: R,
        hwnd: windows::Win32::Foundation::HWND,
    ) {
        let x = area.x + 24.0;
        let w = area.w - 48.0;
        let right = x + w;
        p.text(
            "Background Remover",
            r(x, 52.0, w - 184.0, 42.0),
            26.0,
            700,
            Al::L,
            fg(),
        );
        if self.busy && ui.button(
            p, id("mask-cancel"), r(right - 150.0, 54.0, 150.0, 38.0),
            Some(Ic::Close), "Annuler", Btn::Plain,
        ) { self.cancel(); }
        if !self.busy && ui.button(
            p,
            id("mask-open"),
            r(right - 170.0, 54.0, 170.0, 38.0),
            Some(Ic::Folder),
            "Choisir une image",
            Btn::Plain,
        )
        {
            if let Some(path) = crate::drop::pick(hwnd).into_iter().next() {
                self.start(path);
            }
        }
        let installed = *self.installed.get_or_insert_with(|| {
            let root = base();
            root.join("onnxruntime.dll").is_file()
                && root
                    .join("model.onnx")
                    .metadata()
                    .is_ok_and(|m| m.len() == 1251744247)
        });
        let subtitle = if self.status.is_empty() {
            if installed {
                "Moteur installé sur ce PC"
            } else {
                "Premier détourage · téléchargement unique du modèle (1,25 Go)"
            }
        } else {
            &self.status
        };
        p.text(subtitle, r(x, 100.0, w, 26.0), 14.0, 400, Al::L, soft());
        let Some(image) = self.result.clone() else {
            let hero = r(x, 142.0, w, (area.bottom() - 166.0).max(64.0));
            p.fill_grad(hero, 20.0, [rgb(0x0b1325), rgb(0x10213e), rgb(0x172b52)]);
            p.stroke(hero, 20.0, 1.0, hair());
            let (cx, cy) = hero.mid();
            if let Some(px) = &self.pending {
                if self.bitmaps[0].is_none() {
                    self.bitmaps[0] = p.bitmap(px).ok();
                }
                let space = r(
                    hero.x + 18.0,
                    hero.y + 16.0,
                    hero.w - 36.0,
                    (hero.h - 84.0).max(8.0),
                );
                let k = (space.w / px.w as f32).min(space.h / px.h as f32);
                let (iw, ih) = (px.w as f32 * k, px.h as f32 * k);
                let at = r(cx - iw / 2.0, space.mid().1 - ih / 2.0, iw, ih);
                if let Some(bmp) = &self.bitmaps[0] {
                    p.image(bmp, at, space, 8.0, 0.86);
                }
                if !ui.still {
                    let t = self.started.map_or(0.0, |t| t.elapsed().as_secs_f32());
                    let scan = at.y + at.h * (0.5 + 0.48 * (t * 2.0).sin());
                    p.line((at.x, scan), (at.right(), scan), 2.0, accent());
                }
                p.text(
                    subtitle,
                    r(x, hero.bottom() - 58.0, w, 40.0),
                    16.0,
                    600,
                    Al::M,
                    fg(),
                );
            } else {
                p.icon(Ic::Gallery, (cx, cy - 74.0), 68.0, accent());
                p.text(
                    "Supprimez votre arrière-plan",
                    r(x, cy - 26.0, w, 44.0),
                    25.0,
                    700,
                    Al::M,
                    fg(),
                );
                p.text(
                    if self.busy {
                        subtitle
                    } else {
                        "Glissez-déposez une image ici"
                    },
                    r(x, cy + 18.0, w, 30.0),
                    15.0,
                    500,
                    Al::M,
                    soft(),
                );
                if !self.busy
                    && ui.button(
                        p,
                        id("mask-pick"),
                        r(cx - 105.0, cy + 63.0, 210.0, 44.0),
                        Some(Ic::Folder),
                        "Sélectionner une image",
                        Btn::Main,
                    )
                {
                    if let Some(path) = crate::drop::pick(hwnd).into_iter().next() {
                        self.start(path);
                    }
                }
            }
            return;
        };
        let footer = area.bottom() - 62.0;
        let frame = r(x, 142.0, w, (footer - 238.0).max(1.0));
        let mut changed = false;
        if let Some(i) = ui.segment(
            p,
            id("mask-tools"),
            r(right - 314.0, footer - 42.0, 314.0, 36.0),
            &["Zoom", "Effacer", "Restaurer"],
            self.tool,
        ) {
            self.tool = i;
        }
        if ui.button(
            p,
            id("mask-reset"),
            r(right - 438.0, footer - 42.0, 114.0, 36.0),
            None,
            "Réinitialiser",
            Btn::Plain,
        ) {
            self.strokes.clear();
            self.center = None;
            self.zoom = 1;
            changed = true;
        }
        if let Some(v) = ui.slider(
            p,
            id("mask-soft"),
            r(x + 105.0, footer, 120.0, 34.0),
            self.softness,
            0,
            8,
        ) {
            self.softness = v;
            changed = true;
        }
        p.text("Douceur", r(x, footer, 100.0, 34.0), 14.0, 500, Al::L, fg());
        if let Some(i) = ui.segment(
            p,
            id("mask-back"),
            r(x + 236.0, footer, (w - 236.0).min(362.0), 36.0),
            &["Transparent", "Blanc", "Noir", "Couleur"],
            match self.color {
                None => 0,
                Some(0xffffff) => 1,
                Some(0) => 2,
                _ => 3,
            },
        ) {
            self.color = match i {
                0 => None,
                1 => Some(0xffffff),
                2 => Some(0),
                _ => sys::pick_color(hwnd, self.color.unwrap_or(0xffffff)).or(self.color),
            };
            changed = true;
        }
        let row = frame.bottom() + 7.0;
        let step = (w / 4.0).min(175.0);
        for (i, label) in ["PNG transparent", "JPG", "Copier", "Recommencer"]
            .iter()
            .enumerate()
        {
            if !ui.button(
                p,
                sub(id("mask-output"), i as u64),
                r(x + i as f32 * step, row, step - 5.0, 34.0),
                None,
                label,
                if i == 0 { Btn::Main } else { Btn::Plain },
            ) {
                continue;
            }
            if i == 3 {
                self.start(image.source.clone());
                return;
            }
            let dir = if i == 2 {
                None
            } else {
                let Some(dir) = sys::pick_folder(
                    hwnd,
                    "Enregistrer l’image",
                    image.source.parent().unwrap_or(Path::new(".")),
                ) else {
                    continue;
                };
                Some(dir)
            };
            let src = image.clone();
            let soft = self.softness;
            let bg = if i == 1 {
                Some(self.color.unwrap_or(0xffffff))
            } else {
                None
            };
            let strokes = self.strokes.clone();
            worker::spawn(move || {
                let owned;
                let alpha = if strokes.is_empty() {
                    &src.alpha
                } else {
                    owned = {
                        let mut a = src.alpha.clone();
                        correct(&mut a, src.input.w as usize, src.input.h as usize, &strokes);
                        a
                    };
                    &owned
                };
                let pixels = render(&src.input, alpha, soft, bg);
                let fmt = if i == 1 {
                    crate::format::Format::Jpg
                } else {
                    crate::format::Format::Png
                };
                let Some(data) = crate::format::encode(&pixels, fmt, 100) else {
                    worker::post(Msg::MaskSaved(Err("Encodage impossible.".into())));
                    return;
                };
                if let Some(dir) = dir {
                    let stem = src.source.file_stem().unwrap_or_default().to_string_lossy();
                    worker::post(Msg::MaskSaved(
                        crate::store::save_unique(
                            &dir,
                            &format!("{stem} - détouré"),
                            fmt.ext(),
                            &data,
                        )
                        .map_err(|e| sys::why(&e)),
                    ));
                } else {
                    worker::post(Msg::ImageReady {
                        px: pixels,
                        png: data,
                    });
                }
            });
        }
        if self.bitmaps[0].is_none() {
            self.bitmaps[0] = p.bitmap(&display_preview(&image.preview)).ok();
        }
        if self.bitmaps[1].is_none() {
            let mut mask = image.mask.clone();
            correct(
                &mut mask,
                image.preview.w as usize,
                image.preview.h as usize,
                &self.strokes,
            );
            self.bitmaps[1] = p
                .bitmap(&render(&image.preview, &mask, self.softness, self.color))
                .ok();
        }
        if self.checker.is_none() {
            let mut checker = Pixels {
                w: 64,
                h: 64,
                px: Vec::with_capacity(64 * 64 * 4),
            };
            for y in 0..64 {
                for x in 0..64 {
                    let c = if (y + x) % 2 == 0 { 176 } else { 219 };
                    checker.px.extend([c, c, c, 255]);
                }
            }
            self.checker = p.bitmap(&checker).ok();
        }
        let px = &image.preview;
        for i in 0..2 {
            let cut = frame.x + self.split * frame.w;
            let side = if i == 0 {
                r(frame.x, frame.y, cut - frame.x, frame.h)
            } else {
                r(cut, frame.y, frame.right() - cut, frame.h)
            };
            if i == 0 {
                p.fill(frame, 10.0, card());
                if frame.has(ui.mouse) && ui.wheel != 0.0 {
                    self.zoom = (self.zoom as i32 + ui.wheel.signum() as i32).clamp(1, 8) as u32;
                }
            }
            let scale = (frame.w / px.w as f32).min(frame.h / px.h as f32) * self.zoom as f32;
            let (dw, dh) = (scale * px.w as f32, scale * px.h as f32);
            let (cx, cy) = frame.mid();
            let (fx, fy) = self.center.unwrap_or((0.5, 0.5));
            let left = if dw > frame.w {
                (cx - dw * fx).clamp(frame.right() - dw, frame.x)
            } else {
                cx - dw / 2.0
            };
            let top = if dh > frame.h {
                (cy - dh * fy).clamp(frame.bottom() - dh, frame.y)
            } else {
                cy - dh / 2.0
            };
            let at = r(left, top, dw, dh);
            let hit = ui.zone(side, sub(id("mask-frame"), i as u64), false);
            if side.has(ui.mouse) && at.has(ui.mouse) {
                let x = (ui.mouse.0 - at.x) / dw;
                let y = (ui.mouse.1 - at.y) / dh;
                if self.tool == 0 && hit.clicked {
                    self.center = Some((x, y));
                    ui.moving = true;
                }
                if i == 1 && self.tool != 0 {
                    p.circle(ui.mouse, 11.0, Some(1.5), accent());
                    if hit.down || hit.clicked {
                        self.strokes.push(Stroke {
                            x,
                            y,
                            radius: 11.0 / dw,
                            value: if self.tool == 1 { 0 } else { 255 },
                        });
                        changed = true;
                        ui.moving = true;
                    }
                }
            }
            p.clip(side, |p| {
                if i == 1 && self.color.is_none() {
                    if let Some(checker) = &self.checker {
                        p.image_plain(checker, r(frame.x, frame.y, 1024., 1024.), 1., true);
                        if frame.w > 1024. || frame.h > 1024. {
                            for y in 0..(frame.h / 1024.).ceil() as usize {
                                for x in 0..(frame.w / 1024.).ceil() as usize {
                                    if x + y > 0 {
                                        p.image_plain(
                                            checker,
                                            r(
                                                frame.x + x as f32 * 1024.,
                                                frame.y + y as f32 * 1024.,
                                                1024.,
                                                1024.,
                                            ),
                                            1.,
                                            true,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(bmp) = &self.bitmaps[i] {
                    let fade = self.completed.map_or(1.0, |t| ui.since(t, 0.0, 200.0));
                    p.image(bmp, at, side, 0.0, fade);
                }
            });
        }
        let cut = frame.x + self.split * frame.w;
        let slider = ui.zone(
            r(cut - 13.0, frame.y, 26.0, frame.h),
            id("mask-divider"),
            false,
        );
        if slider.down || slider.clicked {
            self.split = ((ui.mouse.0 - frame.x) / frame.w).clamp(0.01, 0.99);
            ui.moving = true;
        }
        p.line((cut, frame.y), (cut, frame.bottom()), 2.0, accent());
        p.circle((cut, frame.mid().1), 12.0, None, accent());
        if changed {
            self.bitmaps[1] = None;
            ui.moving = true;
        }
        p.text(
            &format!("Molette · zoom ×{}", self.zoom),
            r(x, footer - 30.0, w, 24.0),
            13.0,
            400,
            Al::L,
            soft(),
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancellation_is_checked() {
        let cancel=AtomicBool::new(false);
        assert!(check_cancel(&cancel).is_ok());
        cancel.store(true, Ordering::Relaxed);
        assert!(check_cancel(&cancel).is_err());
        assert!(process_cancel(PathBuf::from("absent.png"), Path::new("."), &cancel).is_err());
    }
    #[test]
    fn alpha_preserves_dimensions() {
        let px = Pixels {
            w: 2,
            h: 1,
            px: vec![0, 20, 255, 255, 200, 40, 0, 255],
        };
        let out = render(&px, &[0, 128], 0, None);
        assert_eq!((out.w, out.h), (2, 1));
        assert_eq!(out.px, [0, 0, 0, 0, 100, 20, 0, 128]);
        assert_eq!(render(&px, &[0, 128], 0, Some(0xffffff)).px[0..4], [255; 4]);
    }

    #[test]
    #[ignore]
    fn official_model() {
        let root = Path::new("../ai");
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_MULTITHREADED,
            );
        }
        for file in [
            "lena.jpg",
            "baboon.jpg",
            "fruits.jpg",
            "graf1.png",
            "smarties.png",
        ] {
            let result = process(root.join(file), root).unwrap();
            let out = render(&result.input, &result.alpha, 0, None);
            let png = imaging::encode_png(&out).unwrap();
            let decoded = imaging::decode_mem(&png, None).unwrap();
            assert_eq!((decoded.w, decoded.h), (result.input.w, result.input.h));
            let (mut transparent, mut solid, mut partial) = (0, 0, 0);
            for &a in &result.alpha {
                match a {
                    0 => transparent += 1,
                    255 => solid += 1,
                    _ => partial += 1,
                }
            }
            println!("{file}: transparent={transparent} solid={solid} partial={partial}");

        }
    }
}
