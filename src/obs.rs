//! Les fonctions de libobs dont Zonshot se sert, cherchées dans `obs.dll` au lancement du moteur.
//! Rien n'est lié à la compilation : sans moteur installé, Zonshot n'en voit rien.
#![allow(non_camel_case_types)]
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use windows::core::{HSTRING, PCSTR};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

pub type Ptr = *mut c_void;
pub type Str = *const c_char;
pub type Signal = unsafe extern "C" fn(Ptr, *mut CallData);
pub type Log = unsafe extern "C" fn(c_int, Str, Ptr, Ptr);
pub type Task = unsafe extern "C" fn(Ptr);

#[repr(C)]
pub struct CallData {
    stack: *mut u8,
    size: usize,
    capacity: usize,
    fixed: bool,
}

impl CallData {
    pub fn new() -> CallData {
        CallData { stack: std::ptr::null_mut(), size: 0, capacity: 0, fixed: false }
    }
    pub unsafe fn free(self, obs: &Obs) {
        if !self.fixed && !self.stack.is_null() {
            (obs.bfree)(self.stack as Ptr);
        }
    }
}

#[repr(C)]
pub struct VideoInfo {
    pub graphics: Str,
    pub fps_num: u32,
    pub fps_den: u32,
    pub base_w: u32,
    pub base_h: u32,
    pub out_w: u32,
    pub out_h: u32,
    pub format: c_int,
    pub adapter: u32,
    pub gpu: bool,
    pub space: c_int,
    pub range: c_int,
    pub scale: c_int,
}

/// Début de `obs_source_info` (libobs/obs-source.h). OBS lit la taille donnée et met le reste à zéro.
#[repr(C)]
pub struct SourceInfo {
    pub id: Str,
    /// 0 : source d'entrée.
    pub kind: c_int,
    pub flags: u32,
    pub get_name: unsafe extern "C" fn(Ptr) -> Str,
    pub create: unsafe extern "C" fn(Ptr, Ptr) -> Ptr,
    pub destroy: unsafe extern "C" fn(Ptr),
    pub get_width: unsafe extern "C" fn(Ptr) -> u32,
    pub get_height: unsafe extern "C" fn(Ptr) -> u32,
    /// get_defaults, get_properties, update, activate, deactivate, show, hide, video_tick.
    pub unused: [usize; 8],
    pub video_render: unsafe extern "C" fn(Ptr, Ptr),
}
/// OBS_SOURCE_VIDEO | OBS_SOURCE_SRGB.
pub const SOURCE_VIDEO_SRGB: u32 = 1 | 1 << 15;
/// GS_BGRA et GS_DYNAMIC.
pub const BGRA: c_int = 5;
pub const DYNAMIC: u32 = 2;

#[repr(C)]
pub struct AudioInfo {
    pub rate: u32,
    pub speakers: c_int,
}

macro_rules! api {
    ($($name:ident($($t:ty),*) $(-> $r:ty)?;)*) => {
        pub struct Obs { $(pub $name: unsafe extern "C" fn($($t),*) $(-> $r)?,)* }
        impl Obs {
            /// `Err` : ce qui manque.
            pub unsafe fn load(dll: &std::path::Path) -> Result<Obs, String> {
                let m = LoadLibraryW(&HSTRING::from(dll.as_os_str())).map_err(|e| format!("obs.dll : {}", e.message()))?;
                Ok(Obs { $($name: {
                    let f = GetProcAddress(m, PCSTR(concat!(stringify!($name), "\0").as_ptr())).ok_or(concat!("obs.dll : ", stringify!($name)))?;
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn($($t),*) $(-> $r)?>(f)
                },)* })
            }
        }
    };
}

api! {
    base_set_log_handler(Log, Ptr);
    bfree(Ptr);
    obs_startup(Str, Str, Ptr) -> bool;
    obs_shutdown();
    obs_wait_for_destroy_queue() -> bool;
    obs_set_ui_task_handler(unsafe extern "C" fn(Task, Ptr, bool));
    obs_reset_video(*mut VideoInfo) -> c_int;
    obs_reset_audio(*const AudioInfo) -> bool;
    obs_get_video() -> Ptr;
    obs_get_audio() -> Ptr;
    obs_open_module(*mut Ptr, Str, Str) -> c_int;
    obs_init_module(Ptr) -> bool;
    obs_post_load_modules();
    obs_enum_encoder_types(usize, *mut Str) -> bool;
    obs_set_output_source(u32, Ptr);
    obs_get_lagged_frames() -> u32;
    obs_get_total_frames() -> u32;
    obs_data_create() -> Ptr;
    obs_data_release(Ptr);
    obs_data_set_string(Ptr, Str, Str);
    obs_data_set_int(Ptr, Str, i64);
    obs_data_set_bool(Ptr, Str, bool);
    obs_source_create(Str, Str, Ptr, Ptr) -> Ptr;
    obs_source_release(Ptr);
    obs_source_filter_add(Ptr, Ptr);
    obs_source_set_volume(Ptr, f32);
    obs_source_set_audio_mixers(Ptr, u32);
    obs_scene_create(Str) -> Ptr;
    obs_scene_release(Ptr);
    obs_scene_get_source(Ptr) -> Ptr;
    obs_scene_add(Ptr, Ptr) -> Ptr;
    obs_sceneitem_set_pos(Ptr, *const [f32; 2]);
    obs_register_source_s(*const SourceInfo, usize);
    obs_source_draw(Ptr, c_int, c_int, u32, u32, bool);
    obs_enter_graphics();
    obs_leave_graphics();
    gs_texture_create(u32, u32, c_int, u32, *const *const u8, u32) -> Ptr;
    gs_texture_set_image(Ptr, *const u8, u32, bool);
    gs_texture_destroy(Ptr);
    obs_sceneitem_set_bounds_type(Ptr, c_int);
    obs_sceneitem_set_bounds(Ptr, *const [f32; 2]);
    obs_video_encoder_create(Str, Str, Ptr, Ptr) -> Ptr;
    obs_audio_encoder_create(Str, Str, Ptr, usize, Ptr) -> Ptr;
    obs_encoder_set_video(Ptr, Ptr);
    obs_encoder_set_audio(Ptr, Ptr);
    obs_encoder_release(Ptr);
    obs_output_create(Str, Str, Ptr, Ptr) -> Ptr;
    obs_output_release(Ptr);
    obs_output_set_video_encoder(Ptr, Ptr);
    obs_output_set_audio_encoder(Ptr, Ptr, usize);
    obs_output_set_mixers(Ptr, usize);
    obs_output_start(Ptr) -> bool;
    obs_output_stop(Ptr);
    obs_output_force_stop(Ptr);
    obs_output_active(Ptr) -> bool;
    obs_output_get_last_error(Ptr) -> Str;
    obs_output_get_signal_handler(Ptr) -> Ptr;
    obs_output_get_proc_handler(Ptr) -> Ptr;
    signal_handler_connect(Ptr, Str, Signal, Ptr);
    proc_handler_call(Ptr, Str, *mut CallData) -> bool;
    calldata_get_data(*const CallData, Str, Ptr, usize) -> bool;
    calldata_get_string(*const CallData, Str, *mut Str) -> bool;
}

pub fn c(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

pub unsafe fn text(p: Str) -> String {
    if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
}

pub enum V<'a> {
    S(&'a str),
    I(i64),
    B(bool),
}

/// Réglages d'une source, d'un encodeur ou d'une sortie.
pub struct Data<'a>(pub Ptr, &'a Obs);

impl Obs {
    pub unsafe fn data(&self, list: &[(&str, V)]) -> Data<'_> {
        let d = (self.obs_data_create)();
        for (k, v) in list {
            let k = c(k);
            match v {
                V::S(s) => (self.obs_data_set_string)(d, k.as_ptr(), c(s).as_ptr()),
                V::I(i) => (self.obs_data_set_int)(d, k.as_ptr(), *i),
                V::B(b) => (self.obs_data_set_bool)(d, k.as_ptr(), *b),
            }
        }
        Data(d, self)
    }

    pub unsafe fn source(&self, id: &str, set: &[(&str, V)]) -> Option<Ptr> {
        let d = self.data(set);
        let p = (self.obs_source_create)(c(id).as_ptr(), c(&format!("zonshot {id}")).as_ptr(), d.0, std::ptr::null_mut());
        (!p.is_null()).then_some(p)
    }

    pub unsafe fn output(&self, id: &str, set: &[(&str, V)]) -> Option<Ptr> {
        let d = self.data(set);
        let p = (self.obs_output_create)(c(id).as_ptr(), c(&format!("zonshot {id}")).as_ptr(), d.0, std::ptr::null_mut());
        (!p.is_null()).then_some(p)
    }

    pub unsafe fn encoders(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut p: Str = std::ptr::null();
        while (self.obs_enum_encoder_types)(out.len(), &mut p) {
            out.push(text(p));
        }
        out
    }
}

impl Drop for Data<'_> {
    fn drop(&mut self) {
        unsafe { (self.1.obs_data_release)(self.0) }
    }
}
