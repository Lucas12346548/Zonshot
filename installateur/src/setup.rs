//! Installation et désinstallation : fichiers, raccourcis, registre.
//!
//! La partie qui écrit dans « Program Files » tourne dans un second processus, lancé avec l'accord
//! de l'utilisateur (la fenêtre bleue de Windows). Le reste garde les droits normaux.
use crate::sys;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};
use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT, MOVEFILE_REPLACE_EXISTING};
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Zonshot.exe, rangé dans les ressources de l'installateur.
fn payload() -> &'static [u8] {
    use windows::Win32::System::LibraryLoader::*;
    unsafe {
        // 10 : données brutes (RT_RCDATA).
        let r = FindResourceW(None, PCWSTR(100 as _), PCWSTR(10 as _));
        let Ok(d) = LoadResource(None, r) else { return &[] };
        let (p, n) = (LockResource(d) as *const u8, SizeofResource(None, r) as usize);
        if p.is_null() { &[] } else { std::slice::from_raw_parts(p, n) }
    }
}
const EXE: &str = "Zonshot.exe";
const REMOVER: &str = "Desinstaller.exe";
const KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Zonshot");
const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

#[derive(Clone, Debug, PartialEq)]
pub enum Fail {
    /// Zonshot est ouvert et ne se ferme pas tout seul.
    Running,
    /// L'utilisateur a refusé l'autorisation de Windows.
    Refused,
    Text(String),
}

impl Fail {
    pub fn text(&self) -> String {
        match self {
            Fail::Running => "Zonshot est encore ouvert. Quitte-le depuis son icône près de l'horloge, puis réessaie.".into(),
            Fail::Refused => "Windows a besoin de ton accord pour écrire dans ce dossier. Réessaie et accepte, ou choisis un autre dossier.".into(),
            Fail::Text(t) => t.clone(),
        }
    }
}

type Res<T> = Result<T, Fail>;

fn known(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

// ------------------------------------------------------------------ registre

fn read_str(root: HKEY, key: PCWSTR, name: PCWSTR) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut n = (buf.len() * 2) as u32;
    unsafe {
        let r = RegGetValueW(root, key, name, RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut n));
        (r == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&buf[..(n as usize / 2).saturating_sub(1)]))
    }
}

fn open_key(root: HKEY, key: PCWSTR) -> Option<HKEY> {
    let mut k = HKEY::default();
    unsafe {
        (RegCreateKeyExW(root, key, None, None, REG_OPTION_NON_VOLATILE, KEY_WRITE | KEY_WOW64_64KEY, None, &mut k, None) == ERROR_SUCCESS)
            .then_some(k)
    }
}

fn set_str(k: HKEY, name: PCWSTR, v: &str) -> bool {
    let v = sys::wide(v);
    unsafe { RegSetValueExW(k, name, None, REG_SZ, Some(std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2))) == ERROR_SUCCESS }
}

fn set_num(k: HKEY, name: PCWSTR, v: u32) {
    unsafe {
        let _ = RegSetValueExW(k, name, None, REG_DWORD, Some(&v.to_le_bytes()));
    }
}

/// Dossier d'une installation existante.
pub fn installed() -> Option<PathBuf> {
    [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER]
        .into_iter()
        .filter_map(|r| read_str(r, KEY, w!("InstallLocation")))
        .map(PathBuf::from)
        .find(|d| d.join(EXE).is_file())
}

pub fn default_dir() -> PathBuf {
    installed().unwrap_or_else(|| {
        known(&FOLDERID_ProgramFiles).unwrap_or_else(|| "C:\\Program Files".into()).join("Zonshot")
    })
}

fn register(dir: &Path) -> bool {
    // Pour tout l'ordinateur si on en a le droit, sinon pour ce compte.
    [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER].into_iter().any(|root| {
        let Some(k) = open_key(root, KEY) else { return false };
        let d = dir.display();
        let ok = set_str(k, w!("DisplayName"), "Zonshot")
            && set_str(k, w!("DisplayVersion"), VERSION)
            && set_str(k, w!("Publisher"), "Zonshot")
            && set_str(k, w!("DisplayIcon"), &format!("{d}\\{EXE}"))
            && set_str(k, w!("InstallLocation"), &d.to_string())
            && set_str(k, w!("UninstallString"), &format!("\"{d}\\{REMOVER}\" --uninstall"));
        set_num(k, w!("NoModify"), 1);
        set_num(k, w!("NoRepair"), 1);
        set_num(k, w!("EstimatedSize"), (payload().len() * 3 / 1024) as u32);
        unsafe {
            let _ = RegCloseKey(k);
        }
        ok
    })
}

// ------------------------------------------------------------------ vérifications

/// Vérifie le dossier écrit par l'utilisateur.
pub fn check_dir(s: &str) -> Result<PathBuf, &'static str> {
    let s = s.trim().trim_matches('"').trim_end_matches(['\\', '/']);
    let p = PathBuf::from(s);
    let b = s.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || !matches!(b[2], b'\\' | b'/') {
        return Err("Écris un chemin complet, par exemple C:\\Program Files\\Zonshot.");
    }
    if s[2..].contains([':', '*', '?', '"', '<', '>', '|']) || s.chars().any(|c| c.is_control()) {
        return Err("Ce chemin contient un caractère interdit.");
    }
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("Écris le chemin sans « .. ».");
    }
    if p.components().filter(|c| matches!(c, Component::Normal(_))).count() == 0 {
        return Err("Choisis un dossier, pas la racine du disque.");
    }
    if !Path::new(&s[..3]).exists() {
        return Err("Ce disque n'existe pas.");
    }
    Ok(p)
}

/// Un dossier choisi avec Parcourir reçoit son propre sous-dossier, pour ne rien mélanger.
pub fn own_folder(p: PathBuf) -> PathBuf {
    if p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("zonshot")) {
        p
    } else {
        p.join("Zonshot")
    }
}

fn writable(dir: &Path) -> bool {
    #[cfg(feature = "e2e")]
    if std::env::var("ZI_ELEVATE").is_ok() {
        return false;
    }
    let Some(d) = dir.ancestors().find(|d| d.is_dir()) else { return false };
    let t = d.join(format!(".zonshot-{}", std::process::id()));
    let ok = std::fs::write(&t, b"").is_ok();
    let _ = std::fs::remove_file(&t);
    ok
}

fn wait_gone(class: PCWSTR, secs: f32) -> bool {
    let t = Instant::now();
    loop {
        if unsafe { FindWindowW(class, None) }.is_err() {
            return true;
        }
        if t.elapsed().as_secs_f32() > secs {
            return false;
        }
        std::thread::sleep(Duration::from_millis(80));
    }
}

/// Ferme Zonshot proprement. S'il reste une image en cours de modification, il pose lui-même la question.
fn close_running() -> Res<()> {
    let (core, ui) = (w!("ZonshotMain"), w!("ZonshotUi"));
    unsafe {
        if let Ok(h) = FindWindowW(core, None) {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let mut r = 0usize;
            SendMessageTimeoutW(h, WM_APP + 25, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 2000, Some(&mut r));
            let polite = r == 77;
            if !polite {
                // Version 1.2. Les plus anciennes ignorent ce message.
                let _ = PostMessageW(Some(h), WM_APP + 24, WPARAM(0), LPARAM(0));
                if let Ok(u) = FindWindowW(ui, None) {
                    let _ = PostMessageW(Some(u), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            if !wait_gone(core, if polite { 30.0 } else { 4.0 }) {
                return Err(Fail::Running);
            }
        }
    }
    wait_gone(ui, 5.0);
    // Un enregistrement en cours finit d'écrire son fichier.
    wait_gone(w!("ZonshotVideo"), 10.0);
    // Laisse Windows libérer le fichier .exe.
    std::thread::sleep(Duration::from_millis(250));
    Ok(())
}

// ------------------------------------------------------------------ fichiers

fn put(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("nouveau");
    let go = || {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        // Relecture : un disque plein ou défaillant ne doit pas laisser un programme abîmé.
        if std::fs::read(&tmp)? != data {
            return Err(std::io::Error::other("Le fichier copié est différent de l'original."));
        }
        let mut last = None;
        for _ in 0..12 {
            match std::fs::rename(&tmp, path) {
                Ok(()) => return Ok(()),
                Err(e) => last = Some(e),
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Err(last.unwrap())
    };
    let r = go();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

fn start_menu(common: bool) -> Option<PathBuf> {
    known(if common { &FOLDERID_CommonPrograms } else { &FOLDERID_Programs }).map(|d| d.join("Zonshot.lnk"))
}

fn desktop() -> Option<PathBuf> {
    known(&FOLDERID_Desktop).map(|d| d.join("Zonshot.lnk"))
}

fn shortcut(at: &Path, exe: &Path) -> bool {
    unsafe {
        let go = || -> windows::core::Result<()> {
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            l.SetPath(&HSTRING::from(exe.as_os_str()))?;
            l.SetDescription(w!("Capture d'écran"))?;
            l.SetIconLocation(&HSTRING::from(exe.as_os_str()), 0)?;
            if let Some(d) = exe.parent() {
                l.SetWorkingDirectory(&HSTRING::from(d.as_os_str()))?;
            }
            l.cast::<IPersistFile>()?.Save(&HSTRING::from(at.as_os_str()), true)
        };
        go().is_ok() && at.is_file()
    }
}

/// Copie Zonshot, son désinstallateur, et l'inscrit dans la liste des applications.
pub fn put_files(dir: &Path) -> std::io::Result<()> {
    let fresh = !dir.exists();
    let old = dir.join(EXE).is_file();
    let go = || {
        std::fs::create_dir_all(dir)?;
        put(&dir.join(EXE), payload())?;
        let me = std::env::current_exe()?;
        if me != dir.join(REMOVER) {
            put(&dir.join(REMOVER), &std::fs::read(me)?)?;
        }
        if !register(dir) {
            return Err(std::io::Error::other("Windows a refusé l'inscription du programme."));
        }
        let exe = dir.join(EXE);
        let _ = start_menu(true).is_some_and(|l| shortcut(&l, &exe)) || start_menu(false).is_some_and(|l| shortcut(&l, &exe));
        Ok(())
    };
    let r = go();
    if r.is_err() && !old {
        // Rien ne reste d'une installation ratée.
        let _ = std::fs::remove_file(dir.join(EXE));
        let _ = std::fs::remove_file(dir.join(REMOVER));
        if fresh {
            let _ = std::fs::remove_dir(dir);
        }
    }
    r
}

/// Retire uniquement ce que l'installateur a posé. Un dossier qui contient autre chose est gardé.
pub fn take_files(dir: &Path) -> std::io::Result<()> {
    let exe = dir.join(EXE);
    for i in 0.. {
        match std::fs::remove_file(&exe) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                if i > 12 {
                    return Err(e);
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            _ => break,
        }
    }
    for l in [start_menu(true), start_menu(false)].into_iter().flatten() {
        let _ = std::fs::remove_file(l);
    }
    unsafe {
        for r in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            let _ = RegDeleteKeyExW(r, KEY, KEY_WOW64_64KEY.0, None);
        }
        // Un programme en cours ne peut pas s'effacer : il sort du dossier, et Windows l'efface au redémarrage.
        let me = dir.join(REMOVER);
        if me.is_file() && std::fs::remove_file(&me).is_err() {
            let to = std::env::temp_dir().join(format!("zonshot-retire-{}.exe", std::process::id()));
            let (a, b) = (HSTRING::from(me.as_os_str()), HSTRING::from(to.as_os_str()));
            if MoveFileExW(&a, &b, MOVEFILE_REPLACE_EXISTING).is_ok() {
                let _ = MoveFileExW(&b, None, MOVEFILE_DELAY_UNTIL_REBOOT);
            } else {
                // Autre disque : il change de nom sur place, pour ne pas viser une réinstallation faite avant le redémarrage.
                let old = HSTRING::from(dir.join(format!("zonshot-retire-{}.exe", std::process::id())).as_os_str());
                let gone = if MoveFileExW(&a, &old, MOVEFILE_REPLACE_EXISTING).is_ok() { &old } else { &a };
                let _ = MoveFileExW(gone, None, MOVEFILE_DELAY_UNTIL_REBOOT);
                let _ = MoveFileExW(&HSTRING::from(dir.as_os_str()), None, MOVEFILE_DELAY_UNTIL_REBOOT);
            }
        }
    }
    let _ = std::fs::remove_dir(dir);
    Ok(())
}

// ------------------------------------------------------------------ droits administrateur

/// Codes de sortie du second processus.
pub fn code_of(r: &std::io::Result<()>) -> i32 {
    use std::io::ErrorKind::*;
    match r {
        Ok(()) => 0,
        Err(e) => match e.kind() {
            PermissionDenied => 3,
            StorageFull => 4,
            NotFound => 5,
            _ if matches!(e.raw_os_error(), Some(32 | 33)) => 2,
            _ => 6,
        },
    }
}

fn of_code(c: u32) -> Res<()> {
    Err(Fail::Text(
        match c {
            0 => return Ok(()),
            2 => return Err(Fail::Running),
            3 => "Windows refuse l'accès à ce dossier. Choisis un autre dossier.",
            4 => "Le disque est plein.",
            5 => "Le dossier est introuvable.",
            _ => "L'opération a échoué. Réessaie, ou choisis un autre dossier.",
        }
        .into(),
    ))
}

fn elevated(verb: &str, dir: &Path) -> Res<()> {
    let me = std::env::current_exe().map_err(|e| Fail::Text(sys::why(&e)))?;
    let (file, args) = (HSTRING::from(me.as_os_str()), HSTRING::from(format!("{verb} \"{}\"", dir.display())));
    let mut i = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut i) {
            return Err(if e.code() == ERROR_CANCELLED.to_hresult() { Fail::Refused } else { Fail::Text(e.message()) });
        }
        if i.hProcess.is_invalid() {
            return Err(Fail::Refused);
        }
        WaitForSingleObject(i.hProcess, INFINITE);
        let mut c = 6u32;
        let _ = GetExitCodeProcess(i.hProcess, &mut c);
        let _ = CloseHandle(i.hProcess);
        of_code(c)
    }
}

fn with_rights(verb: &str, dir: &Path, f: fn(&Path) -> std::io::Result<()>) -> Res<()> {
    if writable(dir) {
        return of_code(code_of(&f(dir)) as u32);
    }
    elevated(verb, dir)
}

// ------------------------------------------------------------------ étapes

pub fn install(dir: &Path, icon: bool, step: impl Fn(f32, &'static str)) -> Res<()> {
    step(0.08, "Fermeture de Zonshot");
    close_running()?;
    step(0.3, "Copie des fichiers");
    with_rights("--do-install", dir, put_files)?;
    let exe = dir.join(EXE);
    if !exe.is_file() {
        return Err(Fail::Text("Le fichier installé a disparu. Vérifie ton antivirus, puis réessaie.".into()));
    }
    step(0.8, "Raccourcis");
    if icon && !desktop().is_some_and(|l| shortcut(&l, &exe)) {
        return Err(Fail::Text("Zonshot est installé, mais le raccourci du Bureau n'a pas pu être créé.".into()));
    }
    // Un démarrage automatique déjà réglé doit suivre le nouveau dossier.
    if read_str(HKEY_CURRENT_USER, RUN, w!("Zonshot")).is_some() {
        if let Some(k) = open_key(HKEY_CURRENT_USER, RUN) {
            set_str(k, w!("Zonshot"), &format!("\"{}\" --autostart", exe.display()));
            unsafe {
                let _ = RegCloseKey(k);
            }
        }
    }
    step(0.95, "Presque fini");
    step(1.0, "Terminé");
    Ok(())
}

pub fn start(exe: &Path) {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    let _ = std::process::Command::new(exe).current_dir(std::env::temp_dir()).spawn();
}

/// Fichiers de réglages de Zonshot. La liste est fermée : aucun autre fichier n'est touché.
fn drop_settings() {
    let d = sys::data_dir();
    for n in ["config", "bibliotheque", "liens"] {
        for e in ["ini", "tsv", "bak"] {
            let _ = std::fs::remove_file(d.join(format!("{n}.{e}")));
        }
    }
    // Miniatures des images mises en ligne : seulement les fichiers que Zonshot fabrique.
    let m = d.join("miniatures");
    for e in std::fs::read_dir(&m).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with("Zonshot_") && n.ends_with(".jpg") {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let _ = std::fs::remove_dir(m);
    let _ = std::fs::remove_dir(d);
}

/// Rend Win + V à Windows, seulement si c'est Zonshot qui l'a pris.
fn give_win_v_back() {
    let ours = w!("Software\\Zonshot");
    let keys = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced");
    if read_str(HKEY_CURRENT_USER, ours, w!("WinV")).is_none() {
        return;
    }
    let left: String = read_str(HKEY_CURRENT_USER, keys, w!("DisabledHotkeys")).unwrap_or_default().chars().filter(|c| !c.eq_ignore_ascii_case(&'V')).collect();
    unsafe {
        if let Some(k) = open_key(HKEY_CURRENT_USER, keys) {
            if left.is_empty() {
                let _ = RegDeleteValueW(k, w!("DisabledHotkeys"));
            } else {
                set_str(k, w!("DisabledHotkeys"), &left);
            }
            let _ = RegCloseKey(k);
        }
        let _ = RegDeleteKeyExW(HKEY_CURRENT_USER, ours, KEY_WOW64_64KEY.0, None);
    }
}

/// Historique du presse-papiers : seulement les fichiers que Zonshot fabrique.
fn drop_history() {
    let Some(d) = known(&FOLDERID_LocalAppData).map(|d| d.join("Zonshot").join("Presse-papiers")) else { return };
    for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.ends_with(".zpp") || n.starts_with("liste.") {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let _ = std::fs::remove_dir(&d);
    let _ = std::fs::remove_dir(d.parent().unwrap());
}

pub fn uninstall(dir: &Path, settings: bool, step: impl Fn(f32, &'static str)) -> Res<()> {
    step(0.1, "Fermeture de Zonshot");
    close_running()?;
    step(0.4, "Suppression du programme");
    with_rights("--do-uninstall", dir, take_files)?;
    step(0.8, "Suppression des raccourcis");
    if let Some(l) = desktop() {
        let _ = std::fs::remove_file(l);
    }
    unsafe {
        if let Some(k) = open_key(HKEY_CURRENT_USER, RUN) {
            let _ = RegDeleteValueW(k, w!("Zonshot"));
            let _ = RegCloseKey(k);
        }
    }
    give_win_v_back();
    // Le moteur vidéo est retiré dans tous les cas : 53 Mo qui ne servent à rien sans Zonshot.
    if let Some(d) = known(&FOLDERID_LocalAppData) {
        let _ = std::fs::remove_dir_all(d.join("Zonshot").join("Moteur video"));
        let _ = std::fs::remove_dir(d.join("Zonshot"));
    }
    if settings {
        drop_settings();
        drop_history();
    }
    step(1.0, "Terminé");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders() {
        assert!(check_dir("C:\\Program Files\\Zonshot").is_ok());
        assert_eq!(check_dir(" \"C:\\A b\\\" ").unwrap(), PathBuf::from("C:\\A b"));
        for bad in ["", "Zonshot", "C:", "C:\\", "\\\\srv\\x", "C:\\a?b", "C:\\a\\..\\b", "C:\\a:b", "1:\\x", "C:\\a\nb"] {
            assert!(check_dir(bad).is_err(), "{bad}");
        }
        assert_eq!(own_folder("D:\\Jeux".into()), PathBuf::from("D:\\Jeux\\Zonshot"));
        assert_eq!(own_folder("D:\\zonshot".into()), PathBuf::from("D:\\zonshot"));
    }

    #[test]
    fn removal_keeps_other_files() {
        let d = std::env::temp_dir().join(format!("zinst{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(EXE), b"x").unwrap();
        std::fs::write(d.join("photo.png"), b"a garder").unwrap();
        take_files(&d).unwrap();
        assert!(!d.join(EXE).exists() && d.join("photo.png").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn copy_is_checked_and_leaves_no_trace() {
        let d = std::env::temp_dir().join(format!("zput{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        put(&d.join("a.exe"), payload()).unwrap();
        assert_eq!(std::fs::read(d.join("a.exe")).unwrap(), payload());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        assert!(put(&d.join("absent\\a.exe"), b"x").is_err());
        std::fs::remove_dir_all(d).unwrap();
    }
}
