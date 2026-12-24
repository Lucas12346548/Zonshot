//! Lecteur vidéo intégré. Media Foundation décode avec la carte graphique (EVR), donc fluide et presque rien en CPU.
//!
//! Tout le travail Media Foundation se passe sur un seul fil, qui possède les objets COM et reçoit les ordres par un canal.
//! L'interface lit l'avancement dans `Shared`, sans toucher aux objets COM : pas de partage d'objets COM entre fils.
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use windows::core::{Interface, GUID, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

enum Cmd {
    Toggle,
    Seek(f64),
    Volume(f32),
    Resize(RECT),
    Quit,
}

/// Ce que l'interface lit à chaque image. Que des nombres, jamais d'objet COM.
#[derive(Default, Clone, Copy)]
pub struct Shared {
    /// Position et durée, en secondes.
    pub pos: f64,
    pub dur: f64,
    pub playing: bool,
    pub ended: bool,
    pub ready: bool,
    pub failed: bool,
}

pub struct Player {
    /// Fenêtre fille où la vidéo se dessine.
    pub hwnd: HWND,
    tx: Sender<Cmd>,
    shared: Arc<Mutex<Shared>>,
    thread: Option<JoinHandle<()>>,
}

const CLASS: PCWSTR = windows::core::w!("ZonshotVideo");

extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = windows::Win32::Graphics::Gdi::PAINTSTRUCT::default();
                let dc = windows::Win32::Graphics::Gdi::BeginPaint(h, &mut ps);
                let br = windows::Win32::Graphics::Gdi::CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x000000));
                windows::Win32::Graphics::Gdi::FillRect(dc, &ps.rcPaint, br);
                let _ = windows::Win32::Graphics::Gdi::DeleteObject(br.into());
                let _ = windows::Win32::Graphics::Gdi::EndPaint(h, &ps);
                LRESULT(0)
            }
            _ => DefWindowProcW(h, m, w, l),
        }
    }
}

fn register() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: hinst.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
    });
}

impl Player {
    pub fn open(parent: HWND, path: &Path, area: RECT) -> Option<Player> {
        register();
        let hwnd = unsafe {
            let hinst = GetModuleHandleW(None).ok()?;
            CreateWindowExW(
                Default::default(),
                CLASS,
                PCWSTR::null(),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
                area.left,
                area.top,
                area.right - area.left,
                area.bottom - area.top,
                Some(parent),
                None,
                Some(hinst.into()),
                None,
            )
            .ok()?
        };
        let (tx, rx) = channel();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let url = HSTRING::from(path.as_os_str());
        let child = hwnd.0 as isize;
        let sh = shared.clone();
        let thread = std::thread::spawn(move || run(HWND(child as *mut _), url, sh, rx));
        Some(Player { hwnd, tx, shared, thread: Some(thread) })
    }

    pub fn toggle(&self) {
        let _ = self.tx.send(Cmd::Toggle);
    }
    pub fn seek(&self, secs: f64) {
        let _ = self.tx.send(Cmd::Seek(secs.max(0.0)));
    }
    pub fn volume(&self, v: f32) {
        let _ = self.tx.send(Cmd::Volume(v.clamp(0.0, 1.0)));
    }
    pub fn place(&self, area: RECT) {
        unsafe {
            let _ = SetWindowPos(self.hwnd, None, area.left, area.top, area.right - area.left, area.bottom - area.top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        let _ = self.tx.send(Cmd::Resize(RECT { left: 0, top: 0, right: area.right - area.left, bottom: area.bottom - area.top }));
    }
    pub fn state(&self) -> Shared {
        *self.shared.lock().unwrap()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// Récupère un service du lecteur (affichage, volume) par son identifiant.
unsafe fn service<T: Interface>(session: &IMFMediaSession, svc: &GUID) -> windows::core::Result<T> {
    let mut raw = std::ptr::null_mut();
    unsafe { MFGetService(session, svc, &T::IID, &mut raw)? };
    unsafe { Ok(T::from_raw(raw)) }
}

struct Pipe {
    session: IMFMediaSession,
    source: IMFMediaSource,
    display: IMFVideoDisplayControl,
    volume: Option<IMFSimpleAudioVolume>,
    clock: IMFPresentationClock,
    dur: f64,
}

unsafe fn build(child: HWND, url: &HSTRING) -> windows::core::Result<Pipe> {
    unsafe {
        let session = MFCreateMediaSession(None)?;
        let resolver = MFCreateSourceResolver()?;
        let mut otype = MF_OBJECT_TYPE::default();
        let mut obj = None;
        resolver.CreateObjectFromURL(PCWSTR(url.as_ptr()), MF_RESOLUTION_MEDIASOURCE.0 as u32, None, &mut otype, &mut obj)?;
        let source: IMFMediaSource = obj.and_then(|o| o.cast().ok()).ok_or(windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL))?;
        let pd = source.CreatePresentationDescriptor()?;
        let dur = pd.GetUINT64(&MF_PD_DURATION).unwrap_or(0) as f64 / 1e7;

        let topo = MFCreateTopology()?;
        let count = pd.GetStreamDescriptorCount()?;
        for i in 0..count {
            let mut sel = windows::core::BOOL(0);
            let mut sd = None;
            pd.GetStreamDescriptorByIndex(i, &mut sel, &mut sd)?;
            let Some(sd) = sd else { continue };
            if !sel.as_bool() {
                continue;
            }
            let major = sd.GetMediaTypeHandler()?.GetMajorType()?;
            let activate = if major == MFMediaType_Video {
                MFCreateVideoRendererActivate(child)?
            } else if major == MFMediaType_Audio {
                MFCreateAudioRendererActivate()?
            } else {
                continue;
            };
            let snode = MFCreateTopologyNode(MF_TOPOLOGY_SOURCESTREAM_NODE)?;
            snode.SetUnknown(&MF_TOPONODE_SOURCE, &source)?;
            snode.SetUnknown(&MF_TOPONODE_PRESENTATION_DESCRIPTOR, &pd)?;
            snode.SetUnknown(&MF_TOPONODE_STREAM_DESCRIPTOR, &sd)?;
            topo.AddNode(&snode)?;
            let onode = MFCreateTopologyNode(MF_TOPOLOGY_OUTPUT_NODE)?;
            onode.SetObject(&activate)?;
            topo.AddNode(&onode)?;
            snode.ConnectOutput(0, &onode, 0)?;
        }
        session.SetTopology(0, &topo)?;

        // On attend que la topologie soit prête avant de demander les services.
        loop {
            let ev = session.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))?;
            let t = ev.GetType()?;
            if t == MESessionClosed.0 as u32 {
                return Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL));
            }
            if t == MESessionTopologyStatus.0 as u32 && ev.GetUINT32(&MF_EVENT_TOPOLOGY_STATUS).unwrap_or(0) == MF_TOPOSTATUS_READY.0 as u32 {
                break;
            }
        }
        let display: IMFVideoDisplayControl = service(&session, &MR_VIDEO_RENDER_SERVICE)?;
        let _ = display.SetAspectRatioMode(MFVideoARMode_PreservePicture.0 as u32);
        let volume: Option<IMFSimpleAudioVolume> = service(&session, &MR_POLICY_VOLUME_SERVICE).ok();
        let clock: IMFPresentationClock = session.GetClock()?.cast()?;
        Ok(Pipe { session, source, display, volume, clock, dur })
    }
}

fn run(child: HWND, url: HSTRING, shared: Arc<Mutex<Shared>>, rx: Receiver<Cmd>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);
        match build(child, &url) {
            Ok(pipe) => {
                let empty = PROPVARIANT::default();
                let null = GUID::zeroed();
                let _ = pipe.session.Start(&null, &empty);
                let mut playing = true;
                {
                    let mut s = shared.lock().unwrap();
                    s.dur = pipe.dur;
                    s.ready = true;
                    s.playing = true;
                }
                'outer: loop {
                    while let Ok(cmd) = rx.try_recv() {
                        match cmd {
                            Cmd::Quit => break 'outer,
                            Cmd::Toggle => {
                                if playing {
                                    let _ = pipe.session.Pause();
                                } else {
                                    let _ = pipe.session.Start(&null, &empty);
                                }
                                playing = !playing;
                                shared.lock().unwrap().playing = playing;
                            }
                            Cmd::Seek(s) => {
                                let pos = PROPVARIANT::from((s * 1e7) as i64);
                                let _ = pipe.session.Start(&null, &pos);
                                playing = true;
                                let mut g = shared.lock().unwrap();
                                g.playing = true;
                                g.ended = false;
                                g.pos = s;
                            }
                            Cmd::Volume(v) => {
                                if let Some(vol) = &pipe.volume {
                                    let _ = vol.SetMasterVolume(v);
                                }
                            }
                            Cmd::Resize(rc) => {
                                let _ = pipe.display.SetVideoPosition(std::ptr::null(), &rc);
                            }
                        }
                    }
                    while let Ok(ev) = pipe.session.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                        if let Ok(t) = ev.GetType() {
                            if t == MEEndOfPresentation.0 as u32 || t == MESessionEnded.0 as u32 {
                                playing = false;
                                let mut g = shared.lock().unwrap();
                                g.ended = true;
                                g.playing = false;
                            }
                        }
                    }
                    if let Ok(t) = pipe.clock.GetTime() {
                        shared.lock().unwrap().pos = t as f64 / 1e7;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(16));
                }
                let _ = pipe.session.Stop();
                let _ = pipe.session.Close();
                // On laisse la session se fermer avant d'éteindre la source.
                for _ in 0..50 {
                    match pipe.session.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)) {
                        Ok(ev) if ev.GetType().unwrap_or(0) == MESessionClosed.0 as u32 => break,
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
                let _ = pipe.source.Shutdown();
                let _ = pipe.session.Shutdown();
            }
            Err(_) => {
                shared.lock().unwrap().failed = true;
            }
        }
        let _ = MFShutdown();
        CoUninitialize();
    }
}
