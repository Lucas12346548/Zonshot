//! Écrans et micros branchés, nommés comme OBS les attend.
use windows::core::{BOOL, PCWSTR};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    /// Identifiant stable d'OBS : il suit l'écran, même débranché puis rebranché.
    pub id: String,
    pub name: String,
    pub size: (u32, u32),
    pub at: (i32, i32),
    pub main: bool,
}

fn text(w: &[u16]) -> String {
    String::from_utf16_lossy(&w[..w.iter().position(|c| *c == 0).unwrap_or(w.len())])
}

/// Nom commercial de l'écran, par exemple « ROG PG279Q ».
unsafe fn friendly(device: &str) -> Option<String> {
    let (mut np, mut nm) = (0, 0);
    if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm).is_err() {
        return None;
    }
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
    if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None).is_err() {
        return None;
    }
    for p in &paths[..np as usize] {
        let mut s = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
        s.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        s.header.size = std::mem::size_of_val(&s) as u32;
        s.header.adapterId = p.sourceInfo.adapterId;
        s.header.id = p.sourceInfo.id;
        if DisplayConfigGetDeviceInfo(&mut s.header) != 0 || text(&s.viewGdiDeviceName) != device {
            continue;
        }
        let mut t = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
        t.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        t.header.size = std::mem::size_of_val(&t) as u32;
        t.header.adapterId = p.sourceInfo.adapterId;
        t.header.id = p.targetInfo.id;
        if DisplayConfigGetDeviceInfo(&mut t.header) == 0 {
            return Some(text(&t.monitorFriendlyDeviceName)).filter(|n| !n.trim().is_empty());
        }
    }
    None
}

unsafe extern "system" fn each(h: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
    let out = &mut *(out.0 as *mut Vec<Screen>);
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(h, &mut mi.monitorInfo).as_bool() {
        let device = text(&mi.szDevice);
        let mut d = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        const INTERFACE_NAME: u32 = 1;
        let ok = EnumDisplayDevicesW(PCWSTR(mi.szDevice.as_ptr()), 0, &mut d, INTERFACE_NAME).as_bool();
        let id = if ok { text(&d.DeviceID) } else { String::new() };
        let r = mi.monitorInfo.rcMonitor;
        out.push(Screen {
            // OBS accepte aussi le nom court de l'écran.
            id: if id.is_empty() { device.clone() } else { id },
            name: friendly(&device).unwrap_or_default(),
            size: ((r.right - r.left) as u32, (r.bottom - r.top) as u32),
            at: (r.left, r.top),
            main: mi.monitorInfo.dwFlags & 1 != 0,
        });
    }
    true.into()
}

/// L'écran principal d'abord, puis de gauche à droite.
pub fn screens() -> Vec<Screen> {
    let mut v: Vec<Screen> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut v as *mut _ as isize));
    }
    v.sort_by_key(|s| (!s.main, s.at));
    for (i, s) in v.iter_mut().enumerate() {
        if s.name.is_empty() {
            s.name = format!("Écran {}", i + 1);
        }
    }
    v
}

/// L'écran choisi. Débranché, c'est l'écran principal.
pub fn pick(id: &str) -> Option<Screen> {
    let v = screens();
    v.iter().find(|s| !id.is_empty() && s.id == id).or(v.first()).cloned()
}

/// Identifiant et nom de chaque micro actif. COM doit être démarré dans ce fil.
pub fn mics() -> Vec<(String, String)> {
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};
    use windows::Win32::Foundation::PROPERTYKEY;
    // PKEY_Device_FriendlyName
    const NAME: PROPERTYKEY = PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };
    let mut out = Vec::new();
    unsafe {
        let Ok(all) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return out };
        let Ok(list) = all.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) else { return out };
        for i in 0..list.GetCount().unwrap_or(0) {
            let Ok(d) = list.Item(i) else { continue };
            let Ok(p) = d.GetId() else { continue };
            let id = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            let name = d.OpenPropertyStore(STGM_READ).and_then(|s| s.GetValue(&NAME)).and_then(|v| PropVariantToStringAlloc(&v)).map(|p| {
                let s = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as *const _));
                s
            });
            if !id.is_empty() {
                out.push((id, name.ok().filter(|n| !n.is_empty()).unwrap_or_else(|| "Micro".into())));
            }
        }
    }
    out
}

/// Fabricant d'une des cartes graphiques.
pub fn has_gpu(vendor: &str) -> bool {
    let mut i = 0;
    loop {
        let mut d = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        if !unsafe { EnumDisplayDevicesW(None, i, &mut d, 0) }.as_bool() {
            return false;
        }
        if text(&d.DeviceID).to_uppercase().contains(vendor) {
            return true;
        }
        i += 1;
    }
}
pub fn meter(id: &str) -> Option<windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation> {
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = all.GetDevice(&windows::core::HSTRING::from(id)).ok()?;
        device.Activate(CLSCTX_ALL,None).ok()
    }
}
