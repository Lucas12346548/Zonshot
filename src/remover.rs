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
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::Networking::WinHttp::*,
};

const REV: &str = "aac41a2f9b42a1a43b6b386f938c8dfbad41e91f";
const HASH: &str = "7d0e39e5daf93491f0266424908e6abd9ae1871bca5780459d347e2bea69576a";
const SIDE: usize = 1024;
type Rst<T> = Result<T, String>;

fn base() -> PathBuf {
    sys::local_dir().join("BiRefNet-V2")
}

fn fetch(host: &str, path: &str, output: &Path, limit: u64, hash: Option<&str>) -> Option<()> {
    use crate::update::{Handle, Sha};
    let checked = |h: *mut core::ffi::c_void| (!h.is_null()).then(|| Handle(h));
    unsafe {
        let net = checked(WinHttpOpen(
            w!("Zonshot"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            None,
            None,
            0,
        ))?;
        WinHttpSetTimeouts(net.0, 10000, 10000, 30000, 90000).ok()?;
        let conn = checked(WinHttpConnect(net.0, &HSTRING::from(host), 443, 0))?;
        let req = checked(WinHttpOpenRequest(
            conn.0,
            w!("GET"),
            &HSTRING::from(path),
            None,
            None,
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        WinHttpSendRequest(req.0, None, None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut()).ok()?;
        let mut status = 0u32;
        let mut len = 4;
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut len,
            std::ptr::null_mut(),
        )
        .ok()?;
        if status != 200 {
            return None;
        }
        let mut tmp = output.as_os_str().to_os_string();
        tmp.push(".part");
        let mut file = fs::File::create(&tmp).ok()?;
        let mut digest = Sha::new()?;
        let mut buf = vec![0; 256 * 1024];
        let mut total = 0;
        loop {
            let mut n = 0;
            WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n).ok()?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > limit || !digest.add(&buf[..n as usize]) {
                return None;
            }
            file.write_all(&buf[..n as usize]).ok()?;
        }
        if total == 0 || hash.is_some_and(|s| digest.done() != crate::update::hex(s)) {
            return None;
        }
        drop(file);
        sys::move_new(Path::new(&tmp), output).ok()
    }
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

fn install(root: &Path) -> Rst<PathBuf> {
    fs::create_dir_all(root).map_err(|e| sys::why(&e))?;
    let hub = format!("/ZhengPeng7/BiRefNet-V2-DIS5K/resolve/{REV}");
    for name in ["LICENSE", "LICENSE-DINOv3.md", "onnx/model.onnx"] {
        let target = root.join(name.rsplit('/').next().unwrap());
        if target.is_file() {
            continue;
        }
        let model = name.ends_with(".onnx");
        if model {
            worker::post(Msg::MaskStatus("Téléchargement de BiRefNet-V2 · 1,25 Go"));
        }
        fetch(
            "huggingface.co",
            &format!("{hub}/{name}"),
            &target,
            if model { 1251744247 } else { 65536 },
            model.then_some(HASH),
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
            fetch("github.com", &path, &archive, 300000000, Some(hash))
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

fn session(root: &Path, gpu: bool) -> Rst<ort::session::Session> {
    let dll = install(root)?;
    ort::init_from(dll).map_err(|e| e.to_string())?.commit();
    let mut builder = ort::session::Session::builder()
        .map_err(|e| e.to_string())?
        .with_optimization_level(ort::session::builder::GraphOptimizationLevel::Level1)
        .map_err(|e| e.to_string())?
        .with_config_entry("session.disable_prepacking", "1")
        .map_err(|e| e.to_string())?
        .with_intra_threads(4)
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
        .run(ort::inputs![tensor])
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

fn segment(input: &Pixels, root: &Path, gpu: bool) -> Rst<Vec<u8>> {
    let mut session = session(root, gpu)?;
    let (w, h) = (input.w as usize, input.h as usize);
    let global = predict(&mut session, input, 0, 0, w, h)?;
    let mut alpha = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            alpha[y * w + x] = (sample(&global, x, y, w, h) * 255.0).round() as u8;
        }
    }
    if w.max(h) <= 1600 {
        return Ok(alpha);
    }
    // Raffinement local uniquement près des contours. Le masque global reste
    // la référence aux bords des tuiles, pour conserver le contexte du sujet.
    let mut sums = vec![0u16; w * h];
    let mut weights = vec![0u8; w * h];
    for y in (0..h).step_by(768) {
        for x in (0..w).step_by(768) {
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
            let tile = predict(&mut session, input, x, y, tw, th)?;
            for j in 0..th {
                for i in 0..tw {
                    let k = (y + j) * w + x + i;
                    let weight = (i.min(j).min(tw - i - 1).min(th - j - 1).min(128) / 16) as u8;
                    sums[k] += weight as u16 * (sample(&tile, i, j, tw, th) * 255.0) as u16;
                    weights[k] += weight;
                }
            }
        }
    }
    for k in 0..alpha.len() {
        let weight = weights[k] as u16;
        alpha[k] = ((alpha[k] as u16 * 8 + sums[k]) / (8 + weight)) as u8;
    }
    Ok(alpha)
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
    let mut tmp = vec![0u8; alpha.len()];
    for y in 0..h {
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
    for x in 0..w {
        let mut sum: u32 = (0..(r + 1).min(h)).map(|j| tmp[j * w + x] as u32).sum();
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
                sum -= tmp[(y - r) * w + x] as u32;
            }
            if y + r + 1 < h {
                sum += tmp[(y + r + 1) * w + x] as u32;
            }
        }
    }
    out
}

fn process(source: PathBuf, root: &Path) -> Rst<ResultImage> {
    let input = imaging::decode_file(&source, None, false)
        .map_err(|_| "Image illisible ou trop grande.")?;
    worker::post(Msg::MaskStatus("Analyse des contours…"));
    let alpha = if crate::screens::has_gpu("VEN_10DE") && cuda_ready() {
        segment(&input, root, true).or_else(|_| segment(&input, root, false))?
    } else {
        segment(&input, root, false)?
    };
    let preview = imaging::preview(&input, 1024, 1024);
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
    tool: usize,
    strokes: Vec<Stroke>,
    center: Option<(f32, f32)>,
    pub status: String,
    busy: bool,
    result: Option<Arc<ResultImage>>,
    preview: Option<Pixels>,
    softness: u32,
    color: Option<u32>,
    zoom: u32,
}
impl Panel {
    pub fn release_graphics(&mut self) {
        self.bitmaps = Default::default();
        self.preview = None;
    }
    pub fn start(&mut self, path: PathBuf) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = "Préparation de l’image…".into();
        self.result = None;
        self.bitmaps = Default::default();
        self.preview = None;
        self.zoom = 1;
        self.center = None;
        self.strokes.clear();
        self.tool = 0;
        worker::spawn(move || {
            let result = process(path, &base());
            worker::post(Msg::Mask(result));
        });
    }
    pub fn finish(&mut self, r: Rst<ResultImage>) {
        self.busy = false;
        match r {
            Ok(image) => {
                self.status = format!("{} × {} px · PNG", image.input.w, image.input.h);
                self.result = Some(Arc::new(image));
                self.preview = None;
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
        if ui.button(
            p,
            id("mask-open"),
            r(right - 170.0, 54.0, 170.0, 38.0),
            Some(Ic::Folder),
            "Choisir une image",
            Btn::Plain,
        ) && !self.busy
        {
            if let Some(path) = crate::drop::pick(hwnd).into_iter().next() {
                self.start(path);
            }
        }
        let status = if self.status.is_empty() {
            "Glisse une image ici · Premier usage : téléchargement du modèle local (1,25 Go)"
        } else {
            &self.status
        };
        p.text(status, r(x, 104.0, w, 30.0), 14.0, 400, Al::L, soft());
        let Some(image) = &self.result else { return };
        let footer = area.bottom() - 68.0;
        let width = (w - 14.0) * 0.5;
        let height = (footer - 224.0).max(1.0);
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
        if ui.button(
            p,
            id("mask-color"),
            r(x + 240.0, footer, 106.0, 40.0),
            None,
            "Fond",
            Btn::Plain,
        ) {
            if self.color.is_some() {
                self.color = None;
            } else {
                self.color = sys::pick_color(hwnd, 0xffffff);
            }
            changed = true;
        }
        if ui.button(
            p,
            id("mask-save"),
            r(right - 204.0, footer, 204.0, 42.0),
            Some(Ic::Down),
            "Télécharger en PNG",
            Btn::Main,
        ) {
            let folder = image.source.parent().unwrap_or(Path::new("."));
            if let Some(dir) = sys::pick_folder(hwnd, "Enregistrer le PNG", folder) {
                let src = image.clone();
                let (soft, color) = (self.softness, self.color);
                let strokes = self.strokes.clone();
                worker::spawn(move || {
                    let mut alpha = src.alpha.clone();
                    correct(
                        &mut alpha,
                        src.input.w as usize,
                        src.input.h as usize,
                        &strokes,
                    );
                    let out = render(&src.input, &alpha, soft, color);
                    let result = imaging::encode_png(&out)
                        .map_err(|e| e.to_string())
                        .and_then(|png| {
                            let stem = src.source.file_stem().unwrap_or_default().to_string_lossy();
                            crate::store::save_unique(
                                &dir,
                                &format!("{stem} - détouré"),
                                "png",
                                &png,
                            )
                            .map_err(|e| sys::why(&e))
                        });
                    worker::post(Msg::MaskSaved(result));
                });
            }
        }
        if self.preview.is_none() {
            let mut mask = image.mask.clone();
            correct(
                &mut mask,
                image.preview.w as usize,
                image.preview.h as usize,
                &self.strokes,
            );
            self.preview = Some(render(&image.preview, &mask, self.softness, self.color));
        }
        for (i, px) in [&image.preview, self.preview.as_ref().unwrap()]
            .into_iter()
            .enumerate()
        {
            let b = r(x + i as f32 * (width + 14.0), 152.0, width, height);
            p.text(
                if i == 0 { "Original" } else { "Résultat" },
                r(b.x, 138.0, b.w, 26.0),
                14.0,
                600,
                Al::L,
                fg(),
            );
            let frame = r(b.x, b.y + 20.0, b.w, b.h);
            debug_assert!(frame.bottom() <= footer - 38.0);
            p.fill(frame, 10.0, card());
            if frame.has(ui.mouse) && ui.wheel != 0.0 {
                self.zoom = (self.zoom as i32 + ui.wheel.signum() as i32).clamp(1, 8) as u32;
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
            let hit = ui.zone(frame, sub(id("mask-frame"), i as u64), false);
            if frame.has(ui.mouse) && at.has(ui.mouse) {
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
            p.clip(frame, |p| {
                if i == 1 {
                    for yy in 0..(frame.h / 16.0).ceil() as usize {
                        for xx in 0..(frame.w / 16.0).ceil() as usize {
                            p.fill(
                                r(
                                    frame.x + xx as f32 * 16.0,
                                    frame.y + yy as f32 * 16.0,
                                    16.0,
                                    16.0,
                                ),
                                0.0,
                                rgb(if (yy + xx) % 2 == 0 {
                                    0xaaaaaa
                                } else {
                                    0xdddddd
                                }),
                            );
                        }
                    }
                }
                if self.bitmaps[i].is_none() {
                    self.bitmaps[i] = p.bitmap(px).ok();
                }
                if let Some(bmp) = &self.bitmaps[i] {
                    p.image(bmp, at, frame, 0.0, 1.0);
                }
            });
        }
        if changed {
            self.bitmaps[1] = None;
            self.preview = None;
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
            fs::write(root.join(format!("{file}.png")), png).unwrap();
        }
    }
}
