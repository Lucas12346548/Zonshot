//! Enregistrement de l'écran et replay, avec le moteur d'OBS Studio.
//!
//! Le moteur vit dans son propre programme, `Zonshot-video.exe`, posé à côté des fichiers d'OBS.
//! Il n'est lancé que pour filmer ou garder les dernières secondes, puis il se ferme : la RAM du moteur
//! est rendue en entier. Aucune fenêtre d'OBS n'existe, tout se règle dans Zonshot.
use crate::config::{Config, Video};
use crate::link::{self, send_text};
use crate::obs::{c, text, AudioInfo, CallData, Obs, Ptr, Str, Task, VideoInfo, V};
use crate::{moteur, screens, sys};
use std::cell::RefCell;
use std::ffi::c_int;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: windows::core::PCWSTR = w!("ZonshotVideo");
/// Commence ou termine un enregistrement.
pub const RECORD: u32 = WM_APP + 1;
/// Garde les dernières secondes dans un fichier.
pub const CLIP: u32 = WM_APP + 2;
/// Volumes changés.
pub const SOUND: u32 = WM_APP + 3;
/// Démarre (1) ou arrête (0) le replay.
pub const REPLAY: u32 = WM_APP + 4;
/// Fichiers fermés proprement, puis fin.
pub const QUIT: u32 = WM_APP + 5;
const SAVED: u32 = WM_APP + 10;
const STOPPED: u32 = WM_APP + 11;

const TICK: usize = 1;
const TRIM: usize = 2;

/// Suivi d'une sortie : fichier en cours et heure de départ.
struct Film {
    out: Ptr,
    path: PathBuf,
    t0: Instant,
    ending: Option<Instant>,
}

struct Engine {
    obs: Obs,
    cfg: Video,
    screen: (u32, u32),
    /// Coin haut-gauche de l'écran filmé : il donne son échelle.
    at: (i32, i32),
    scene: Ptr,
    /// Son du PC, micro.
    sounds: [Option<Ptr>; 2],
    video: Option<Ptr>,
    audio: Vec<Ptr>,
    encoder: &'static str,
    film: Option<Film>,
    replay: Option<Film>,
    /// Un clip est demandé, on attend son fichier.
    clip: Option<Instant>,
    quitting: bool,
    keyviz_on: bool,
}

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
}
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);
/// Dernière erreur dite par le moteur, pour l'expliquer.
static WHY: Mutex<String> = Mutex::new(String::new());

fn with<T>(f: impl FnOnce(&mut Engine) -> T) -> Option<T> {
    ENGINE.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

fn post(m: u32, a: usize, b: isize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(WINDOW.load(Relaxed) as *mut _)), m, WPARAM(a), LPARAM(b));
    }
}

// ------------------------------------------------------------------ journal

pub fn log_path() -> PathBuf {
    moteur::root().join("journal.txt")
}

fn note(line: &str) {
    use std::io::Write;
    if let Some(f) = LOG.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let _ = writeln!(f, "{line}");
    }
}

type Format = unsafe extern "C" fn(u64, *mut u8, usize, Str, Ptr, Ptr) -> c_int;

unsafe extern "C" fn log(level: c_int, format: Str, args: Ptr, print: Ptr) {
    // La mise en forme de Windows 10, la même que celle utilisée par OBS.
    let print: Format = std::mem::transmute(print);
    let mut b = [0u8; 2048];
    const LEGACY_NUL: u64 = 2;
    print(LEGACY_NUL, b.as_mut_ptr(), b.len(), format, std::ptr::null_mut(), args);
    b[b.len() - 1] = 0;
    let s = text(b.as_ptr() as Str);
    if level <= 300 {
        note(&s);
    }
    if level <= 100 {
        *WHY.lock().unwrap_or_else(|e| e.into_inner()) = s;
    }
}

unsafe extern "C" fn ui_task(task: Task, param: Ptr, _wait: bool) {
    task(param)
}

// ------------------------------------------------------------------ moteur

/// Encodeurs possibles, du meilleur au plus sûr. Les trois premiers sont dans la carte graphique :
/// ils laissent le processeur au jeu.
const ENCODERS: [(&str, &str); 4] =
    [("obs_nvenc_h264_tex", "NVIDIA"), ("h264_texture_amf", "AMD"), ("obs_qsv11_v2", "Intel"), ("obs_x264", "processeur")];

impl Engine {
    unsafe fn start(cfg: &Video) -> Result<Engine, String> {
        let bin = moteur::bin();
        if !moteur::runtime_ok() {
            return Err("Il manque un composant de Microsoft : Visual C++. Installe-le depuis les paramètres vidéo.".into());
        }
        // OBS cherche ses fichiers à partir du dossier courant.
        std::env::set_current_dir(&bin).map_err(|e| sys::why(&e))?;
        let obs = Obs::load(&bin.join("obs.dll"))?;
        if let Ok(p) = sys::system_fn(w!("ucrtbase.dll"), windows::core::s!("__stdio_common_vsprintf")) {
            (obs.base_set_log_handler)(log, p as Ptr);
        }
        let store = c(&moteur::root().join("reglages").display().to_string().replace('\\', "/"));
        if !(obs.obs_startup)(c("en-US").as_ptr(), store.as_ptr(), std::ptr::null_mut()) {
            return Err("Le moteur vidéo n'a pas démarré.".into());
        }
        (obs.obs_set_ui_task_handler)(ui_task);
        let screen = screens::pick(&cfg.screen).ok_or("Aucun écran trouvé.")?;
        let ((_, fps, _), (w, h)) = (cfg.plan(), cfg.size(screen.size));
        let d3d = c("libobs-d3d11");
        let mut v = VideoInfo {
            graphics: d3d.as_ptr(),
            fps_num: fps,
            fps_den: 1,
            base_w: screen.size.0 & !1,
            base_h: screen.size.1 & !1,
            out_w: w,
            out_h: h,
            format: 2, // NV12
            adapter: 0,
            gpu: true,
            space: 2, // Rec. 709
            range: 1,
            scale: if cfg.plan().2 == 0 { 3 } else { 2 }, // bilinéaire, sinon bicubique
        };
        match (obs.obs_reset_video)(&mut v) {
            0 => {}
            n => return Err(format!("La carte graphique a refusé l'enregistrement (code {n}).")),
        }
        if !(obs.obs_reset_audio)(&AudioInfo { rate: 48_000, speakers: 2 }) {
            return Err("Le son n'a pas pu démarrer.".into());
        }
        // Seulement les modules utiles. Ceux d'une carte absente ne sont même pas chargés.
        let driver = |dll: &str| std::env::var_os("SystemRoot").is_some_and(|r| Path::new(&r).join("System32").join(dll).exists());
        let mut mods = vec!["win-capture", "obs-ffmpeg", "obs-outputs", "obs-x264"];
        if cfg.desk || cfg.mic {
            mods.push("win-wasapi");
        }
        if cfg.mic && cfg.denoise {
            mods.push("obs-filters");
        }
        if driver("nvEncodeAPI64.dll") {
            mods.push("obs-nvenc");
        } else if screens::has_gpu("VEN_8086") {
            mods.push("obs-qsv11");
        }
        for m in mods {
            let base = format!("../../core/{m}");
            let mut p: Ptr = std::ptr::null_mut();
            // Sans dossier de données, ce module ne contacte pas le site d'OBS pour chercher ses mises à jour,
            // et n'installe pas la capture qui s'injecte dans les jeux : aucun risque avec un anti-triche.
            let data = if m == "win-capture" { format!("{base}/aucun") } else { format!("{base}/data") };
            let code = (obs.obs_open_module)(&mut p, c(&format!("{base}/{m}.dll")).as_ptr(), c(&data).as_ptr());
            let ok = code == 0 && (obs.obs_init_module)(p);
            note(&format!("zonshot: module {m}: {code} {ok}"));
            if !ok && matches!(m, "win-capture" | "obs-ffmpeg" | "obs-outputs") {
                return Err(format!("Le module {m} du moteur ne s'est pas chargé."));
            }
        }
        (obs.obs_post_load_modules)();

        // L'image : l'écran, ajusté si sa définition change en cours de route (un jeu qui passe en plein écran).
        let src = obs
            .source("monitor_capture", &[("monitor_id", V::S(&screen.id)), ("method", V::I(0)), ("capture_cursor", V::B(cfg.cursor))])
            .ok_or("La capture de l'écran est impossible.")?;
        let scene = (obs.obs_scene_create)(c("zonshot").as_ptr());
        let item = (obs.obs_scene_add)(scene, src);
        (obs.obs_sceneitem_set_bounds_type)(item, 2);
        (obs.obs_sceneitem_set_bounds)(item, &[v.base_w as f32, v.base_h as f32]);
        (obs.obs_source_release)(src);
        (obs.obs_set_output_source)(0, (obs.obs_scene_get_source)(scene));

        let mut e = Engine {
            obs,
            cfg: cfg.clone(),
            screen: screen.size,
            at: screen.at,
            scene,
            sounds: [None; 2],
            video: None,
            audio: Vec::new(),
            encoder: "",
            film: None,
            replay: None,
            clip: None,
            quitting: false,
            keyviz_on: false,
        };
        e.sound();
        Ok(e)
    }

    /// Piste 1 : tout. Pistes 2 et 3 : son du PC et micro, séparés.
    unsafe fn sound(&mut self) {
        let o = &self.obs;
        let split = self.cfg.sounds() == 3;
        if self.cfg.desk {
            self.sounds[0] = o.source("wasapi_output_capture", &[("device_id", V::S("default"))]);
        }
        if self.cfg.mic {
            let id = if self.cfg.mic_id.is_empty() { "default" } else { &self.cfg.mic_id };
            self.sounds[1] = o.source("wasapi_input_capture", &[("device_id", V::S(id))]);
            if let Some(mic) = self.sounds[1].filter(|_| self.cfg.denoise) {
                if let Some(f) = o.source("noise_suppress_filter", &[("method", V::S("rnnoise"))]) {
                    (o.obs_source_filter_add)(mic, f);
                    (o.obs_source_release)(f);
                }
            }
        }
        for (i, s) in self.sounds.iter().enumerate() {
            if let Some(s) = *s {
                (o.obs_source_set_audio_mixers)(s, if split { 1 | 2 << i } else { 1 });
                (o.obs_set_output_source)(1 + 2 * i as u32, s);
            }
        }
        self.volumes();
    }

    unsafe fn volumes(&self) {
        // L'oreille suit une courbe : la moitié du curseur sonne deux fois moins fort.
        let gain = |v: u32| if v > 100 { v as f32 / 100.0 } else { (v as f32 / 100.0).powi(2) };
        for (s, v) in self.sounds.iter().zip([self.cfg.desk_vol, self.cfg.mic_vol]) {
            if let Some(s) = *s {
                (self.obs.obs_source_set_volume)(s, gain(v));
            }
        }
    }

    unsafe fn make_encoder(&self, id: &str) -> Option<Ptr> {
        let (_, _, q) = self.cfg.plan();
        let rate = self.cfg.kbps(self.screen) as i64;
        let light = q == 0;
        let set: Vec<(&str, V)> = match id {
            "obs_nvenc_h264_tex" => vec![
                ("rate_control", V::S("VBR")),
                ("bitrate", V::I(rate * 4 / 5)),
                ("max_bitrate", V::I(rate)),
                // Préréglage plus efficace : même débit, meilleure image. Le GPU encaisse sans effort.
                ("preset", V::S(if light { "p4" } else { "p6" })),
                ("multipass", V::S(if light { "disabled" } else { "qres" })),
                ("lookahead", V::B(false)),
            ],
            "h264_texture_amf" => {
                vec![("rate_control", V::S("VBR_LAT")), ("bitrate", V::I(rate)), ("preset", V::S(if light { "balanced" } else { "quality" })), ("bf", V::I(0))]
            }
            "obs_qsv11_v2" => vec![
                ("rate_control", V::S("VBR")),
                ("bitrate", V::I(rate * 4 / 5)),
                ("max_bitrate", V::I(rate)),
                ("target_usage", V::S(if light { "TU6" } else { "TU4" })),
            ],
            // Qualité constante, avec le débit pour plafond : une image fixe ne pèse presque rien.
            _ => vec![
                ("rate_control", V::S("VBR")),
                ("crf", V::I([26, 23, 20][q.min(2)])),
                ("bitrate", V::I(rate)),
                ("preset", V::S(if light { "ultrafast" } else { "superfast" })),
                // Moins d'images d'avance gardées en RAM.
                ("x264opts", V::S("rc-lookahead=8 sync-lookahead=0")),
            ],
        };
        let d = self.obs.data(&set);
        (self.obs.obs_data_set_int)(d.0, c("keyint_sec").as_ptr(), 2);
        (self.obs.obs_data_set_string)(d.0, c("profile").as_ptr(), c("high").as_ptr());
        let p = (self.obs.obs_video_encoder_create)(c(id).as_ptr(), c("zonshot video").as_ptr(), d.0, std::ptr::null_mut());
        if p.is_null() {
            return None;
        }
        (self.obs.obs_encoder_set_video)(p, (self.obs.obs_get_video)());
        Some(p)
    }

    /// Démarre une sortie. Si la carte graphique refuse d'encoder, le choix suivant prend le relais.
    unsafe fn launch(&mut self, out: Ptr) -> Result<(), String> {
        if self.audio.is_empty() {
            for i in 0..self.cfg.sounds() {
                let d = self.obs.data(&[("bitrate", V::I(160))]);
                let a = (self.obs.obs_audio_encoder_create)(c("ffmpeg_aac").as_ptr(), c(&format!("zonshot son {i}")).as_ptr(), d.0, i, std::ptr::null_mut());
                if a.is_null() {
                    return Err("Le son n'a pas pu être encodé.".into());
                }
                (self.obs.obs_encoder_set_audio)(a, (self.obs.obs_get_audio)());
                self.audio.push(a);
            }
        }
        // Dire à la sortie quelles pistes écrire, sinon OBS n'en garde qu'une (la piste mixée).
        (self.obs.obs_output_set_mixers)(out, (1usize << self.cfg.sounds()) - 1);
        for (i, a) in self.audio.iter().enumerate() {
            (self.obs.obs_output_set_audio_encoder)(out, *a, i);
        }
        if let Some(v) = self.video {
            (self.obs.obs_output_set_video_encoder)(out, v);
            return if (self.obs.obs_output_start)(out) { Ok(()) } else { Err(self.reason(out)) };
        }
        let have = self.obs.encoders();
        let mut why = String::from("Aucun encodeur vidéo ne marche sur ce PC.");
        for (id, name) in ENCODERS {
            if !have.iter().any(|h| h == id) {
                continue;
            }
            let Some(v) = self.make_encoder(id) else { continue };
            (self.obs.obs_output_set_video_encoder)(out, v);
            if (self.obs.obs_output_start)(out) {
                note(&format!("zonshot: encodeur {id}"));
                (self.video, self.encoder) = (Some(v), name);
                return Ok(());
            }
            why = self.reason(out);
            note(&format!("zonshot: {id} refusé : {why}"));
            (self.obs.obs_output_set_video_encoder)(out, std::ptr::null_mut());
            (self.obs.obs_encoder_release)(v);
        }
        Err(why)
    }

    unsafe fn reason(&self, out: Ptr) -> String {
        let s = text((self.obs.obs_output_get_last_error)(out));
        let s = if s.is_empty() { WHY.lock().unwrap_or_else(|e| e.into_inner()).clone() } else { s };
        if s.is_empty() { "Le moteur vidéo a refusé de démarrer.".into() } else { s.replace(['\r', '\n'], " ") }
    }

    unsafe fn watch(&self, out: Ptr, which: usize) {
        let sh = (self.obs.obs_output_get_signal_handler)(out);
        (self.obs.signal_handler_connect)(sh, c("stop").as_ptr(), stopped, which as Ptr);
        if which == 1 {
            (self.obs.signal_handler_connect)(sh, c("saved").as_ptr(), saved, std::ptr::null_mut());
        }
    }

    unsafe fn record(&mut self) -> Result<(), String> {
        std::fs::create_dir_all(&self.cfg.dir).map_err(|e| sys::why(&e))?;
        let path = free_name(&self.cfg.dir, &sys::file_stamp(), "mp4");
        // Écriture directe par le module MP4 d'OBS : le fichier reste lisible même après une coupure de courant.
        let out = self.obs.output("mp4_output", &[("path", V::S(&path.display().to_string().replace('\\', "/")))]).ok_or("L'écriture en MP4 est impossible.")?;
        self.watch(out, 0);
        if let Err(e) = self.launch(out) {
            (self.obs.obs_output_release)(out);
            return Err(e);
        }
        self.film = Some(Film { out, path, t0: Instant::now(), ending: None });
        Ok(())
    }

    unsafe fn keep(&mut self) -> Result<(), String> {
        std::fs::create_dir_all(&self.cfg.dir).map_err(|e| sys::why(&e))?;
        let dir = self.cfg.dir.display().to_string().replace('\\', "/");
        let out = self
            .obs
            .output(
                "replay_buffer",
                &[
                    ("directory", V::S(&dir)),
                    ("format", V::S("Zonshot_clip_%CCYY-%MM-%DD_%hh-%mm-%ss")),
                    ("extension", V::S("mp4")),
                    ("allow_spaces", V::B(false)),
                    ("max_time_sec", V::I(self.cfg.secs as i64)),
                    // Plafond de RAM : au-delà, les plus vieilles images partent.
                    ("max_size_mb", V::I(self.cfg.replay_mb(self.screen) as i64 + 4)),
                ],
            )
            .ok_or("Le replay est impossible.")?;
        self.watch(out, 1);
        if let Err(e) = self.launch(out) {
            (self.obs.obs_output_release)(out);
            return Err(e);
        }
        self.replay = Some(Film { out, path: PathBuf::new(), t0: Instant::now(), ending: None });
        Ok(())
    }

    unsafe fn stop(&mut self, which: usize) {
        let f = if which == 0 { &mut self.film } else { &mut self.replay };
        if let Some(f) = f.as_mut().filter(|f| f.ending.is_none()) {
            f.ending = Some(Instant::now());
            (self.obs.obs_output_stop)(f.out);
        }
    }

    unsafe fn save_clip(&mut self) -> Result<(), String> {
        let Some(r) = self.replay.as_ref().filter(|r| r.ending.is_none()) else { return Err("Le replay n'est pas en marche.".into()) };
        if r.t0.elapsed() < Duration::from_millis(1500) {
            return Err("Le replay vient de démarrer. Réessaie dans une seconde.".into());
        }
        if self.clip.is_none() {
            self.clip = Some(Instant::now());
            let mut cd = CallData::new();
            (self.obs.proc_handler_call)((self.obs.obs_output_get_proc_handler)(r.out), c("save").as_ptr(), &mut cd);
        }
        Ok(())
    }

    unsafe fn last_clip(&self) -> Option<PathBuf> {
        let (r, mut cd, mut p) = (self.replay.as_ref()?, CallData::new(), std::ptr::null());
        (self.obs.proc_handler_call)((self.obs.obs_output_get_proc_handler)(r.out), c("get_last_replay").as_ptr(), &mut cd);
        let s = if (self.obs.calldata_get_string)(&cd, c("path").as_ptr(), &mut p) { text(p) } else { String::new() };
        cd.free(&self.obs);
        (!s.is_empty()).then(|| PathBuf::from(s.replace('/', "\\")))
    }

    /// Pose le clavier et la souris dans un coin de l'image filmée. Rien ne
    /// s'affiche à l'écran : c'est une source d'OBS, pas une fenêtre.
    unsafe fn keys(&mut self, cfg: &Config, at: (i32, i32)) {
        if cfg.keyviz == 0 {
            return;
        }
        use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONEAREST};
        use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
        let mon = MonitorFromPoint(POINT { x: at.0 + 1, y: at.1 + 1 }, MONITOR_DEFAULTTONEAREST);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let k = dx as f32 / 96.0;
        let Some((w, h)) = crate::keyviz::start(k, cfg.keyviz as usize - 1, cfg.keyviz_mouse) else { return };
        self.keyviz_on = true;
        let o = &self.obs;
        let _ = DRAW.set(Draw { draw: o.obs_source_draw, create: o.gs_texture_create, set: o.gs_texture_set_image, destroy: o.gs_texture_destroy, enter: o.obs_enter_graphics, leave: o.obs_leave_graphics });
        let info = crate::obs::SourceInfo {
            id: KEYS_ID.as_ptr(),
            kind: 0,
            flags: crate::obs::SOURCE_VIDEO_SRGB,
            get_name: keys_name,
            create: keys_create,
            destroy: keys_destroy,
            get_width: keys_width,
            get_height: keys_height,
            unused: [0; 8],
            video_render: keys_render,
        };
        (o.obs_register_source_s)(&info, std::mem::size_of_val(&info));
        let Some(src) = o.source("zonshot_touches", &[]) else {
            note("zonshot: le visualiseur de frappe n'a pas pu se poser dans l'image");
            return;
        };
        let item = (o.obs_scene_add)(self.scene, src);
        (o.obs_source_release)(src);
        let m = 10.0 * k;
        let (sw, sh) = (self.screen.0 as f32, self.screen.1 as f32);
        let x = if cfg.keyviz_corner & 1 == 0 { m } else { sw - w as f32 - m };
        let y = if cfg.keyviz_corner & 2 == 0 { m } else { sh - h as f32 - m };
        (o.obs_sceneitem_set_pos)(item, &[x.max(0.0), y.max(0.0)]);
    }

    unsafe fn end(&mut self) {
        if self.keyviz_on {
            crate::keyviz::stop();
            self.keyviz_on = false;
        }
        for f in [self.film.take(), self.replay.take()].into_iter().flatten() {
            (self.obs.obs_output_release)(f.out);
        }
        for ch in [0, 1, 3] {
            (self.obs.obs_set_output_source)(ch, std::ptr::null_mut());
        }
        for e in self.video.take().into_iter().chain(self.audio.drain(..)) {
            (self.obs.obs_encoder_release)(e);
        }
        for s in self.sounds.iter_mut().filter_map(|s| s.take()) {
            (self.obs.obs_source_release)(s);
        }
        (self.obs.obs_scene_release)(self.scene);
        // Les sources se ferment dans un autre fil : on l'attend avant d'arrêter le moteur.
        // Une fermeture peut en demander une autre.
        for _ in 0..8 {
            if !(self.obs.obs_wait_for_destroy_queue)() {
                break;
            }
        }
        note(&format!("zonshot: {} images en retard sur {}", (self.obs.obs_get_lagged_frames)(), (self.obs.obs_get_total_frames)()));
        (self.obs.obs_shutdown)();
    }
}

// ------------------------------------------------------------------ clavier dans l'image

const KEYS_ID: &std::ffi::CStr = c"zonshot_touches";

/// Ce que le fil graphique d'OBS appelle pour dessiner le panneau.
struct Draw {
    draw: unsafe extern "C" fn(Ptr, c_int, c_int, u32, u32, bool),
    create: unsafe extern "C" fn(u32, u32, c_int, u32, *const *const u8, u32) -> Ptr,
    set: unsafe extern "C" fn(Ptr, *const u8, u32, bool),
    destroy: unsafe extern "C" fn(Ptr),
    enter: unsafe extern "C" fn(),
    leave: unsafe extern "C" fn(),
}
static DRAW: std::sync::OnceLock<Draw> = std::sync::OnceLock::new();

/// La texture du panneau et le dessin qu'elle contient.
struct Keys {
    tex: Ptr,
    turn: u32,
}

unsafe extern "C" fn keys_name(_: Ptr) -> Str {
    KEYS_ID.as_ptr()
}
unsafe extern "C" fn keys_create(_: Ptr, _: Ptr) -> Ptr {
    Box::into_raw(Box::new(Keys { tex: std::ptr::null_mut(), turn: 0 })) as Ptr
}
unsafe extern "C" fn keys_destroy(p: Ptr) {
    let k = Box::from_raw(p as *mut Keys);
    if let Some(d) = DRAW.get().filter(|_| !k.tex.is_null()) {
        (d.enter)();
        (d.destroy)(k.tex);
        (d.leave)();
    }
}
unsafe extern "C" fn keys_width(_: Ptr) -> u32 {
    crate::keyviz::PANEL.lock().unwrap_or_else(|e| e.into_inner()).w
}
unsafe extern "C" fn keys_height(_: Ptr) -> u32 {
    crate::keyviz::PANEL.lock().unwrap_or_else(|e| e.into_inner()).h
}
/// À chaque image : la texture n'est renvoyée à la carte que si une touche a changé.
unsafe extern "C" fn keys_render(p: Ptr, _: Ptr) {
    let (k, Some(d)) = (&mut *(p as *mut Keys), DRAW.get()) else { return };
    {
        let v = crate::keyviz::PANEL.lock().unwrap_or_else(|e| e.into_inner());
        if v.px.is_empty() {
            return;
        }
        let bits = v.px.as_ptr() as *const u8;
        if k.tex.is_null() {
            k.tex = (d.create)(v.w, v.h, crate::obs::BGRA, 1, &bits, crate::obs::DYNAMIC);
        } else if k.turn != v.turn {
            (d.set)(k.tex, bits, v.w * 4, false);
        }
        k.turn = v.turn;
    }
    if !k.tex.is_null() {
        (d.draw)(k.tex, 0, 0, 0, 0, false);
    }
}

unsafe extern "C" fn stopped(which: Ptr, cd: *mut CallData) {
    // Appelé par un fil du moteur.
    let code = with_code(cd);
    post(STOPPED, which as usize, code as isize);
}

unsafe extern "C" fn saved(_: Ptr, _: *mut CallData) {
    post(SAVED, 0, 0);
}

static GET: std::sync::OnceLock<unsafe extern "C" fn(*const CallData, Str, Ptr, usize) -> bool> = std::sync::OnceLock::new();

unsafe fn with_code(cd: *mut CallData) -> i64 {
    let mut code = 0i64;
    if let Some(get) = GET.get() {
        get(cd, c("code").as_ptr(), &mut code as *mut _ as Ptr, 8);
    }
    code
}

fn code_text(code: i64) -> &'static str {
    match code {
        -1 => "Le dossier des vidéos est inaccessible.",
        -7 => "Le disque est plein.",
        -8 => "La carte graphique a arrêté d'encoder.",
        _ => "L'enregistrement s'est arrêté.",
    }
}

fn free_name(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    (1..).map(|n| dir.join(if n == 1 { format!("{stem}.{ext}") } else { format!("{stem}_{n}.{ext}") })).find(|p| !p.exists()).unwrap_or_default()
}

// ------------------------------------------------------------------ processus

/// Un pilote graphique peut bloquer le démarrage pour toujours. Passé ce délai, le programme se ferme seul.
fn guard(secs: u64) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let ok = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let o = ok.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(secs));
        if !o.load(Relaxed) {
            note("zonshot: le moteur ne répond pas");
            std::process::exit(3);
        }
    });
    ok
}

/// Ordre donné au lancement, par le gardien : `--video <replay> <film>`.
pub fn run(args: &[String]) {
    unsafe {
        let _ = std::fs::create_dir_all(moteur::root());
        *LOG.lock().unwrap_or_else(|e| e.into_inner()) = std::fs::File::create(log_path()).ok();
        let on = |i: usize| args.get(i).is_some_and(|a| a == "1");
        if FindWindowW(CLASS, None).is_ok() {
            return;
        }
        let Ok(inst) = GetModuleHandleW(None).map(HINSTANCE::from) else { return };
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: CLASS, ..Default::default() });
        let Ok(hwnd) = CreateWindowExW(WS_EX_TOOLWINDOW, CLASS, w!("Zonshot"), WS_POPUP, 0, 0, 0, 0, None, None, Some(inst), None) else { return };
        WINDOW.store(hwnd.0 as isize, Relaxed);
        let cfg = Config::load();
        // Les lettres d'une erreur de carte graphique ne doivent pas ouvrir de fenêtre par-dessus un jeu.
        use windows::Win32::System::Diagnostics::Debug::{SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX};
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
        let started = guard(30);
        match Engine::start(&cfg.video) {
            Ok(mut e) => {
                started.store(true, Relaxed);
                e.keys(&cfg, e.at);
                let _ = GET.set(e.obs.calldata_get_data);
                ENGINE.with(|x| *x.borrow_mut() = Some(e));
            }
            Err(e) => {
                note(&format!("zonshot: {e}"));
                tell(&format!("err\n{e}"));
                return;
            }
        }
        if on(0) {
            replay(true);
        }
        if on(1) {
            record();
        }
        SetTimer(Some(hwnd), TICK, 500, None);
        // Le démarrage laisse beaucoup de pages inutiles derrière lui.
        SetTimer(Some(hwnd), TRIM, 6000, None);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        ENGINE.with(|x| {
            if let Some(mut e) = x.borrow_mut().take() {
                e.end();
            }
        });
        note("zonshot: fin");
    }
}

/// Prévient le gardien.
fn tell(s: &str) {
    note(&format!("zonshot> {}", s.replace('\n', " | ")));
    if let Some(core) = link::core() {
        send_text(core, HWND(WINDOW.load(Relaxed) as *mut _), &format!("video\n{s}"));
    }
}

fn state() {
    if let Some(s) = with(|e| {
        let on = |f: &Option<Film>| f.as_ref().is_some_and(|f| f.ending.is_none()) as u8;
        format!("etat\n{}\n{}\n{}", on(&e.replay), on(&e.film), e.encoder)
    }) {
        tell(&s);
    }
}

fn record() {
    let r = with(|e| unsafe {
        match &e.film {
            Some(_) => {
                e.stop(0);
                Ok(())
            }
            None if e.quitting => Ok(()),
            None => e.record(),
        }
    });
    if let Some(Err(e)) = r {
        tell(&format!("err\n{e}"));
    }
    state();
}

fn replay(on: bool) {
    let r = with(|e| unsafe {
        match (&e.replay, on) {
            (None, true) if !e.quitting => e.keep(),
            (Some(_), false) => {
                e.stop(1);
                Ok(())
            }
            _ => Ok(()),
        }
    });
    if let Some(Err(e)) = r {
        tell(&format!("err\n{e}"));
    }
    state();
}

/// Une sortie est finie : son fichier est fermé.
fn finished(which: usize, code: i64) {
    let Some(f) = with(|e| if which == 0 { e.film.take() } else { e.replay.take() }).flatten() else { return };
    let ms = f.ending.unwrap_or_else(Instant::now).duration_since(f.t0).as_millis();
    with(|e| unsafe {
        (e.obs.obs_output_release)(f.out);
        if which == 1 {
            e.clip = None;
        }
    });
    if which == 0 {
        match std::fs::metadata(&f.path) {
            Ok(m) if m.len() > 0 => tell(&format!("film\n{}\n{ms}", f.path.display())),
            _ if code == 0 => tell("err\nLa vidéo est vide."),
            _ => {}
        }
    }
    if code != 0 {
        tell(&format!("err\n{}", code_text(code)));
    }
    state();
}

fn tick(h: HWND) {
    // Le gardien a disparu : on ferme les fichiers proprement au lieu de filmer pour rien.
    if link::core().is_none() {
        with(|e| e.quitting = true);
    }
    let done = with(|e| unsafe {
        for f in [&e.film, &e.replay].into_iter().flatten() {
            if f.ending.is_some_and(|t| t.elapsed().as_secs() > 6) {
                (e.obs.obs_output_force_stop)(f.out);
            }
        }
        if e.quitting {
            e.stop(0);
            if e.clip.is_none() {
                e.stop(1);
            }
        }
        if e.clip.is_some_and(|t| t.elapsed().as_secs() > 60) {
            e.clip = None;
        }
        e.film.is_none() && e.replay.is_none()
    });
    // Plus rien à filmer : toute la RAM du moteur est rendue.
    if done == Some(true) {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match m {
            RECORD => record(),
            REPLAY => replay(wp.0 == 1),
            CLIP => {
                if let Some(Err(e)) = with(|e| e.save_clip()) {
                    tell(&format!("err\n{e}"));
                }
            }
            SOUND => {
                let v = Config::load().video;
                with(|e| {
                    (e.cfg.desk_vol, e.cfg.mic_vol) = (v.desk_vol, v.mic_vol);
                    e.volumes();
                });
            }
            SAVED => {
                if let Some(p) = with(|e| {
                    e.clip = None;
                    e.last_clip()
                })
                .flatten()
                {
                    tell(&format!("clip\n{}", p.display()));
                }
                tick(h);
            }
            STOPPED => {
                finished(wp.0, lp.0 as i64);
                tick(h);
            }
            QUIT => {
                with(|e| e.quitting = true);
                tick(h);
            }
            WM_ENDSESSION if wp.0 != 0 => {
                // Windows s'éteint : le film est fermé avant.
                with(|e| e.quitting = true);
                tick(h);
                std::thread::sleep(Duration::from_millis(1500));
            }
            WM_TIMER if wp.0 == TICK => tick(h),
            WM_TIMER if wp.0 == TRIM => {
                let _ = KillTimer(Some(h), TRIM);
                sys::trim_memory();
            }
            WM_DESTROY => PostQuitMessage(0),
            _ => return DefWindowProcW(h, m, wp, lp),
        }
        LRESULT(0)
    }
}

// ------------------------------------------------------------------ essai

/// `--video-essai` : filme trois secondes dans un fichier temporaire. Écrit l'encodeur utilisé, ou la raison de l'échec.
pub fn run_test() -> i32 {
    use std::io::Write;
    unsafe {
        let _ = std::fs::create_dir_all(moteur::root());
        *LOG.lock().unwrap_or_else(|e| e.into_inner()) = std::fs::File::create(moteur::root().join("journal-essai.txt")).ok();
        let mut cfg = Config::load().video;
        cfg.dir = std::env::temp_dir().join("Zonshot-essai");
        let _limit = guard(45);
        let r = (|| {
            let mut e = Engine::start(&cfg)?;
            let _ = GET.set(e.obs.calldata_get_data);
            let r = e.record();
            let Some(f) = e.film.as_ref() else {
                e.end();
                return Err(r.err().unwrap_or_default());
            };
            let (out, path) = (f.out, f.path.clone());
            std::thread::sleep(Duration::from_secs(3));
            (e.obs.obs_output_stop)(out);
            let t = Instant::now();
            while (e.obs.obs_output_active)(out) && t.elapsed().as_secs() < 8 {
                std::thread::sleep(Duration::from_millis(50));
            }
            let (late, all) = ((e.obs.obs_get_lagged_frames)(), (e.obs.obs_get_total_frames)().max(1));
            let (name, (w, h), fps) = (e.encoder, cfg.size(e.screen), cfg.plan().1);
            e.end();
            let size = std::fs::metadata(&path).map_or(0, |m| m.len());
            if size < 1000 {
                return Err("La vidéo d'essai est vide.".to_string());
            }
            Ok(format!("ok\n{name}\n{w} × {h}, {fps} images par seconde\n{}\n{size}", late * 100 / all))
        })();
        let _ = std::fs::remove_dir_all(&cfg.dir);
        let (code, s) = match r {
            Ok(s) => (0, s),
            Err(e) => (1, format!("err\n{e}")),
        };
        note(&s);
        let _ = std::io::stdout().write_all(s.as_bytes());
        code
    }
}
