//! Petits services Windows : chemins, démarrage automatique, raccourcis, dates, registre.
use std::path::{Path, PathBuf};
use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let p: PWSTR = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

pub fn data_dir() -> PathBuf {
    let d = known_folder(&FOLDERID_RoamingAppData)
        .unwrap_or_else(std::env::temp_dir)
        .join("Zonshot");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Fichiers lourds, propres à ce PC.
pub fn local_dir() -> PathBuf {
    known_folder(&FOLDERID_LocalAppData).unwrap_or_else(std::env::temp_dir).join("Zonshot")
}

pub fn default_clips_dir() -> PathBuf {
    known_folder(&FOLDERID_Videos).unwrap_or_else(data_dir).join("Zonshot")
}

/// Dossier des vidéos de l'utilisateur, montré par l'onglet Vidéos.
pub fn default_videos_dir() -> PathBuf {
    known_folder(&FOLDERID_Videos).unwrap_or_else(data_dir)
}

pub fn default_shots_dir() -> PathBuf {
    known_folder(&FOLDERID_Pictures)
        .unwrap_or_else(data_dir)
        .join("Zonshot")
}

/// Première ligne des fichiers de Zonshot : elle distingue un fichier vide d'un fichier abîmé.
pub const HEAD: &str = "# Zonshot\n";

/// Écrit d'un seul coup, en gardant la version précédente à côté.
/// Une coupure de courant ne laisse jamais un fichier à moitié écrit.
pub fn write_kept(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(HEAD.as_bytes())?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    drop(f);
    if path.exists() {
        let _ = std::fs::copy(path, path.with_extension("bak"));
    }
    std::fs::rename(&tmp, path)
}

/// Lit un fichier de Zonshot. S'il est abîmé, reprend la copie précédente.
pub fn read_kept(path: &Path, valid: impl Fn(&str) -> bool) -> Option<String> {
    let get = |p: &Path| std::fs::read_to_string(p).ok().filter(|t| valid(t));
    if let Some(t) = get(path) {
        return Some(t);
    }
    let old = path.with_extension("bak");
    let t = get(&old)?;
    // Le fichier abîmé ne doit pas remplacer la bonne copie à la prochaine écriture.
    let _ = std::fs::copy(&old, path);
    Some(t)
}

/// Raison d'un échec d'écriture, en clair.
pub fn why(e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        NotFound => "Le dossier est introuvable.".into(),
        PermissionDenied => "Windows refuse l'accès au dossier.".into(),
        StorageFull => "Le disque est plein.".into(),
        ReadOnlyFilesystem => "Le disque est en lecture seule.".into(),
        _ => match e.raw_os_error() {
            Some(15 | 21 | 53 | 67) => "Le disque n'est pas disponible.".into(),
            Some(32 | 33) => "Le fichier est utilisé par une autre application.".into(),
            _ => e.to_string(),
        },
    }
}

// ---------------------------------------------------------------- démarrage

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

pub fn set_autostart(on: bool) -> bool {
    unsafe {
        let mut key = HKEY::default();
        if RegCreateKeyW(HKEY_CURRENT_USER, RUN_KEY, &mut key) != ERROR_SUCCESS {
            return false;
        }
        let ok = if on {
            let exe = std::env::current_exe().unwrap_or_default();
            let v = wide(&format!("\"{}\" --autostart", exe.display()));
            let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2);
            RegSetValueExW(key, w!("Zonshot"), None, REG_SZ, Some(bytes)) == ERROR_SUCCESS
        } else {
            let r = RegDeleteValueW(key, w!("Zonshot"));
            r == ERROR_SUCCESS || r == ERROR_FILE_NOT_FOUND
        };
        let _ = RegCloseKey(key);
        ok
    }
}

/// Un texte du registre de l'utilisateur.
pub fn reg_text(key: PCWSTR, name: PCWSTR) -> Option<String> {
    unsafe {
        let (mut b, mut n) = ([0u16; 512], 1024u32);
        (RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as *mut _), Some(&mut n)) == ERROR_SUCCESS)
            .then(|| String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1)]))
    }
}

/// Écrit ce texte, ou l'enlève.
pub fn set_reg_text(key: PCWSTR, name: PCWSTR, v: Option<&str>) -> bool {
    unsafe {
        let mut k = HKEY::default();
        if RegCreateKeyW(HKEY_CURRENT_USER, key, &mut k) != ERROR_SUCCESS {
            return false;
        }
        let r = match v {
            Some(v) => {
                let v = wide(v);
                RegSetValueExW(k, name, None, REG_SZ, Some(std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2)))
            }
            None => RegDeleteValueW(k, name),
        };
        let _ = RegCloseKey(k);
        r == ERROR_SUCCESS || v.is_none() && r == ERROR_FILE_NOT_FOUND
    }
}

/// Le fil courant laisse passer les autres programmes.
pub fn background_thread() {
    use windows::Win32::System::Threading::*;
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

/// Un jeu occupe tout l'écran.
pub fn gaming() -> bool {
    use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
}

/// Un programme occupe tout un écran : un jeu, même en fenêtre sans bordure, ou une vidéo.
pub fn full_screen() -> bool {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    if gaming() {
        return true;
    }
    unsafe {
        let h = GetForegroundWindow();
        if h.is_invalid() || IsIconic(h).as_bool() || !IsWindowVisible(h).as_bool() {
            return false;
        }
        let mut name = [0u16; 64];
        let n = GetClassNameW(h, &mut name).max(0) as usize;
        // Le bureau et l'écran des tâches couvrent aussi tout l'écran.
        let class = String::from_utf16_lossy(&name[..n]);
        if ["Progman", "WorkerW", "XamlExplorerHostIslandWindow", "MultitaskingViewFrame", "Windows.UI.Core.CoreWindow"].contains(&class.as_str()) || class.starts_with("Zonshot") {
            return false;
        }
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mut r = RECT::default();
        if !GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() || GetWindowRect(h, &mut r).is_err() {
            return false;
        }
        let m = mi.rcMonitor;
        // Une fenêtre agrandie garde sa barre de titre : elle n'est pas en plein écran.
        let framed = GetWindowLongW(h, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
        !framed && r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

pub fn animations_enabled() -> bool {
    unsafe {
        let mut on = windows::core::BOOL(1);
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut on as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        on.as_bool()
    }
}

// ---------------------------------------------------------------- shell

pub fn reveal(path: &Path) {
    unsafe {
        let args = HSTRING::from(format!("/select,\"{}\"", path.display()));
        ShellExecuteW(None, w!("open"), w!("explorer.exe"), &args, None, SW_SHOWNORMAL);
    }
}

pub fn shell_open(target: &str) -> bool {
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(target), None, None, SW_SHOWNORMAL).0 as isize > 32 }
}

/// Fonction d'une bibliothèque de Windows, chargée au moment où elle sert.
pub fn system_fn(dll: PCWSTR, name: windows::core::PCSTR) -> windows::core::Result<unsafe extern "system" fn() -> isize> {
    use windows::Win32::System::LibraryLoader::*;
    unsafe {
        let m = LoadLibraryExW(dll, None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
        GetProcAddress(m, name).ok_or_else(windows::core::Error::from_thread)
    }
}

/// Met un fichier dans la corbeille de Windows. Si ce disque n'en a pas, Windows demande avant d'effacer.
pub fn recycle(hwnd: HWND, p: &Path) -> bool {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    unsafe {
        let run = || -> windows::core::Result<bool> {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            op.SetOwnerWindow(hwnd)?;
            op.SetOperationFlags(FOFX_RECYCLEONDELETE | FOFX_ADDUNDORECORD | FOF_ALLOWUNDO | FOF_WANTNUKEWARNING | FOF_NOCONFIRMATION | FOF_SILENT)?;
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(p.as_os_str()), None)?;
            op.DeleteItem(&item, None)?;
            op.PerformOperations()?;
            Ok(!op.GetAnyOperationsAborted()?.as_bool())
        };
        run().unwrap_or(false) && !p.exists()
    }
}

pub fn hide_file(p: &Path) {
    use windows::Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN};
    unsafe {
        let _ = SetFileAttributesW(&HSTRING::from(p.as_os_str()), FILE_ATTRIBUTE_HIDDEN);
    }
}

fn io(e: windows::core::Error) -> std::io::Error {
    std::io::Error::from_raw_os_error(e.code().0 & 0xFFFF)
}

/// Déplace un fichier. Échoue si la destination existe, au lieu de l'écraser.
pub fn move_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_COPY_ALLOWED};
    unsafe {
        MoveFileExW(&HSTRING::from(from.as_os_str()), &HSTRING::from(to.as_os_str()), MOVEFILE_COPY_ALLOWED).map_err(io)
    }
}

/// Remplace le contenu d'un fichier d'un seul coup, en gardant sa date de création.
pub fn replace_file(target: &Path, new: &Path) -> std::io::Result<()> {
    use windows::Win32::Storage::FileSystem::{ReplaceFileW, REPLACE_FILE_FLAGS};
    unsafe {
        ReplaceFileW(&HSTRING::from(target.as_os_str()), &HSTRING::from(new.as_os_str()), None, REPLACE_FILE_FLAGS(0), None, None)
            .map_err(io)
    }
}

/// Sélecteur de couleur de Windows. Couleur au format 0xRRGGBB.
pub fn pick_color(hwnd: HWND, cur: u32) -> Option<u32> {
    use windows::Win32::UI::Controls::Dialogs::*;
    let swap = |c: u32| (c & 0xFF) << 16 | c & 0xFF00 | c >> 16 & 0xFF;
    let mut custom = [COLORREF(0x00FFFFFF); 16];
    let mut c = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: hwnd,
        rgbResult: COLORREF(swap(cur)),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN | CC_ANYCOLOR,
        ..Default::default()
    };
    unsafe {
        type F = unsafe extern "system" fn(*mut CHOOSECOLORW) -> windows::core::BOOL;
        let f: F = std::mem::transmute(system_fn(w!("comdlg32.dll"), windows::core::s!("ChooseColorW")).ok()?);
        f(&mut c).as_bool().then(|| swap(c.rgbResult.0))
    }
}

pub fn pick_folder(hwnd: HWND, title: &str, start: &Path) -> Option<PathBuf> {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        dlg.SetOptions(dlg.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST).ok()?;
        let _ = dlg.SetTitle(&HSTRING::from(title));
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start.as_os_str()), None) {
            let _ = dlg.SetFolder(&item);
        }
        dlg.Show(Some(hwnd)).ok()?;
        let p = dlg.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

// ---------------------------------------------------------------- dates

pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn local(unix: i64) -> SYSTEMTIME {
    unsafe {
        let t = ((unix + 11_644_473_600) * 10_000_000) as u64;
        let ft = FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 };
        let (mut utc, mut loc) = (SYSTEMTIME::default(), SYSTEMTIME::default());
        let _ = FileTimeToSystemTime(&ft, &mut utc);
        if SystemTimeToTzSpecificLocalTime(None, &utc, &mut loc).is_err() {
            return utc;
        }
        loc
    }
}

pub fn file_stamp() -> String {
    let t = unsafe { GetLocalTime() };
    format!(
        "Zonshot_{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

/// Jour local, compté depuis 1970. Sert aux filtres « Aujourd'hui », « Cette semaine » et « Ce mois-ci ».
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Day {
    pub n: i64,
    pub month: (u16, u16),
    pub dow: u16, // 0 = lundi
    pub hour: u16,
}

pub fn day_number(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

pub fn day(unix: i64) -> Day {
    let t = local(unix);
    Day {
        n: day_number(t.wYear as i64, t.wMonth as i64, t.wDay as i64),
        month: (t.wYear, t.wMonth),
        dow: (t.wDayOfWeek + 6) % 7,
        hour: t.wHour,
    }
}

/// Année, mois et jour d'un numéro de jour. L'inverse de `day_number`.
pub fn civil(n: i64) -> (i64, i64, i64) {
    let z = n + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    (yoe + era * 400 + (m <= 2) as i64, m, d)
}

/// Toutes les façons courantes d'écrire une date, pour la recherche.
pub fn search_date(unix: i64) -> String {
    const M: [&str; 12] = [
        "janvier", "fevrier", "mars", "avril", "mai", "juin", "juillet", "aout", "septembre", "octobre", "novembre", "decembre",
    ];
    const D: [&str; 7] = ["dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi"];
    let t = local(unix);
    let (y, m, d) = (t.wYear, t.wMonth.clamp(1, 12), t.wDay);
    let near = match day(now_unix()).n - day(unix).n {
        0 => "aujourd'hui",
        1 => "hier",
        _ => "",
    };
    format!(
        "{} {d} {} {y} {d:02}/{m:02}/{y} {d}/{m}/{y} {y}-{m:02}-{d:02} {near}",
        D[(t.wDayOfWeek % 7) as usize],
        M[(m - 1) as usize]
    )
}

pub fn pretty_date(unix: i64) -> String {
    const M: [&str; 12] = [
        "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc.",
    ];
    let t = local(unix);
    let n = local(now_unix());
    let y = local(now_unix() - 86_400);
    let same = |a: &SYSTEMTIME, b: &SYSTEMTIME| a.wYear == b.wYear && a.wMonth == b.wMonth && a.wDay == b.wDay;
    let hm = format!("{:02}:{:02}", t.wHour, t.wMinute);
    if same(&t, &n) {
        format!("Aujourd'hui, {hm}")
    } else if same(&t, &y) {
        format!("Hier, {hm}")
    } else {
        format!("{} {} {}, {hm}", t.wDay, M[(t.wMonth.clamp(1, 12) - 1) as usize], t.wYear)
    }
}

pub fn pretty_size(b: u64) -> String {
    if b < 1024 * 1024 {
        format!("{} Ko", (b / 1024).max(1))
    } else {
        format!("{:.1} Mo", b as f64 / 1048576.0).replace('.', ",")
    }
}

// ---------------------------------------------------------------- raccourci clavier

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hotkey {
    pub mods: u32, // MOD_ALT 1, MOD_CONTROL 2, MOD_SHIFT 4, MOD_WIN 8
    pub vk: u32,
}

impl Hotkey {
    pub const F8: Hotkey = Hotkey { mods: 0, vk: 0x77 };

    pub fn is_modifier(vk: u32) -> bool {
        matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5 | 0x14 | 0x90)
    }

    /// Une lettre seule bloquerait la frappe normale : elle doit être accompagnée de Ctrl, Alt ou Win.
    pub fn usable(&self) -> bool {
        let alone = matches!(self.vk, 0x70..=0x87 | 0x2C | 0x13 | 0x91);
        // F12 seul est réservé par Windows au débogueur.
        !(self.vk == 0x7B && self.mods == 0) && (alone || self.mods & 0b1011 != 0)
    }

    pub fn parts(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for (bit, n) in [(2, "Ctrl"), (1, "Alt"), (4, "Maj"), (8, "Win")] {
            if self.mods & bit != 0 {
                v.push(n.into());
            }
        }
        v.push(key_name(self.vk));
        v
    }

    pub fn label(&self) -> String {
        self.parts().join(" + ")
    }
}

fn key_name(vk: u32) -> String {
    match vk {
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x30..=0x39 | 0x41..=0x5A => ((vk as u8) as char).to_string(),
        0x2C => "Impr écran".into(),
        0x13 => "Pause".into(),
        0x91 => "Arrêt défil".into(),
        0x20 => "Espace".into(),
        0x21 => "Page préc.".into(),
        0x22 => "Page suiv.".into(),
        0x23 => "Fin".into(),
        0x24 => "Début".into(),
        0x25 => "Gauche".into(),
        0x26 => "Haut".into(),
        0x27 => "Droite".into(),
        0x28 => "Bas".into(),
        0x2D => "Inser".into(),
        0x2E => "Suppr".into(),
        0x60..=0x69 => format!("Num {}", vk - 0x60),
        _ => unsafe {
            let sc = MapVirtualKeyW(vk, MAPVK_VK_TO_VSC);
            let mut buf = [0u16; 32];
            let n = GetKeyNameTextW((sc << 16) as i32, &mut buf);
            if n > 0 {
                String::from_utf16_lossy(&buf[..n as usize])
            } else {
                format!("Touche {vk}")
            }
        },
    }
}

pub fn key_down(vk: i32) -> bool {
    unsafe { GetKeyState(vk) < 0 }
}

pub fn current_mods() -> u32 {
    (key_down(0x12) as u32)
        | (key_down(0x11) as u32) << 1
        | (key_down(0x10) as u32) << 2
        | ((key_down(0x5B) || key_down(0x5C)) as u32) << 3
}

/// Rend à Windows les pages mémoire dont Zonshot n'a pas besoin en arrière-plan.
/// RAM privée d'un processus, comme dans le Gestionnaire des tâches, et son maximum réservé depuis le lancement.
pub fn memory(pid: u32) -> Option<(u64, u64)> {
    use windows::Win32::System::ProcessStatus::*;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut m = PROCESS_MEMORY_COUNTERS_EX2::default();
        let p = &mut m as *mut _ as *mut PROCESS_MEMORY_COUNTERS;
        let full = GetProcessMemoryInfo(h, p, std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32).is_ok();
        // Windows plus ancien : seule la mémoire réservée est connue, un peu plus grande.
        let ok = full || GetProcessMemoryInfo(h, p, std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32).is_ok();
        let _ = windows::Win32::Foundation::CloseHandle(h);
        let now = if full && m.PrivateWorkingSetSize > 0 { m.PrivateWorkingSetSize } else { m.PagefileUsage };
        ok.then_some((now as u64, m.PeakPagefileUsage as u64))
    }
}

/// Rend à Windows la mémoire gardée en réserve, puis les pages qui ne servent pas.
/// Elles reviennent toutes seules si on en a besoin.
pub fn trim_memory() {
    use windows::Win32::System::Memory::{GetProcessHeap, HeapCompact, HeapOptimizeResources, HeapSetInformation, HEAP_FLAGS};
    use windows::Win32::System::SystemServices::HEAP_OPTIMIZE_RESOURCES_INFORMATION;
    use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    unsafe {
        let i = HEAP_OPTIMIZE_RESOURCES_INFORMATION { Version: 1, Flags: 0 };
        let _ = HeapSetInformation(None, HeapOptimizeResources, Some(&i as *const _ as *const _), std::mem::size_of_val(&i));
        if let Ok(h) = GetProcessHeap() {
            HeapCompact(h, HEAP_FLAGS(0));
        }
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn damaged_file_uses_the_kept_copy() {
        let p = std::env::temp_dir().join(format!("zkeep{}.tsv", std::process::id()));
        let ok = |t: &str| t.starts_with(HEAD);
        assert_eq!(read_kept(&p, ok), None);
        write_kept(&p, "un").unwrap();
        write_kept(&p, "deux").unwrap();
        assert_eq!(read_kept(&p, ok).unwrap(), format!("{HEAD}deux"));
        for bad in [&b""[..], b"\xFF\xFE\0\0", b"n'importe quoi"] {
            std::fs::write(&p, bad).unwrap();
            assert_eq!(read_kept(&p, ok).unwrap(), format!("{HEAD}un"));
            assert_eq!(std::fs::read_to_string(&p).unwrap(), format!("{HEAD}un"));
        }
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(p.with_extension("bak"));
    }
    #[test]
    fn days() {
        assert_eq!(day_number(1970, 1, 1), 0);
        assert_eq!(day_number(2000, 3, 1), 11_017);
        assert_eq!(day_number(2026, 12, 23), 20_810);
        let d = day(1_798_027_200); // mercredi 23 décembre 2026, 12 h UTC
        assert_eq!((d.month, d.dow), ((2026, 12), 2));
        assert!(search_date(1_798_027_200).starts_with("mercredi 23 decembre 2026 23/12/2026"));
    }
}
