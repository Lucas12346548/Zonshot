//! Historique du presse-papiers : textes et images copiés, retrouvés, recopiés.
//!
//! Le gardien est prévenu par Windows à chaque copie (`WM_CLIPBOARDUPDATE`) : rien n'est surveillé en boucle.
//! Tout reste sur ce PC, chiffré avec la session Windows (DPAPI). Aucun contenu ne passe par Internet.
use crate::app::{App, Cmd, PAD};
use crate::cloud::dpapi;
use crate::clipboard::{self, Back, Grab};
use crate::sys::Hotkey;
use crate::gfx::*;
use crate::panels::Dialog;
use crate::ui::*;
use crate::worker::{self, Msg};
use crate::{imaging, sys};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

pub const MAXES: [u32; 4] = [50, 100, 250, 500];
/// En jours. 0 : jamais.
pub const DAYS: [u32; 4] = [0, 1, 7, 30];
pub const WIN_V: Hotkey = Hotkey { mods: 8, vk: 0x56 };
/// Ouvre l'historique tant que Windows garde Win + V.
pub const SPARE: Hotkey = Hotkey { mods: 9, vk: 0x56 };
/// Place totale des images : au-delà, les plus anciennes partent.
const ROOM: u64 = 500 << 20;
/// Un texte plus long a son propre fichier. Le début reste dans la liste, pour l'aperçu et la recherche.
const INLINE: usize = 4000;
const MAX_TEXT: usize = 2_000_000;
const MAX_PNG: usize = 60 << 20;
pub const EXT: &str = "zpp";
const HEAD: &str = "zonshot-presse 1";

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Item {
    pub id: u64,
    pub time: i64,
    pub image: bool,
    pub pin: bool,
    hash: u64,
    pub w: u32,
    pub h: u32,
    /// Taille de l'image, ou nombre de caractères du texte.
    pub size: u64,
    /// Le texte entier est dans son fichier.
    long: bool,
    pub app: String,
    pub text: String,
}

pub struct Store {
    dir: PathBuf,
}

/// Le gardien ajoute pendant que l'interface épingle ou efface : un seul à la fois.
struct Lock(HANDLE);
impl Lock {
    fn take() -> Option<Lock> {
        unsafe {
            let h = CreateMutexW(None, false, w!("Local\\ZonshotPresse")).ok()?;
            // 0 : pris. 0x80 : l'autre programme s'est arrêté en route, le fichier est quand même entier.
            if matches!(WaitForSingleObject(h, 8000).0, 0 | 0x80) {
                return Some(Lock(h));
            }
            let _ = CloseHandle(h);
            None
        }
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

fn hash(b: &[u8]) -> u64 {
    u64::from_le_bytes(crate::update::sha256(b).unwrap_or_default()[..8].try_into().unwrap())
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "\\r").replace('\t', "\\t")
}
fn unesc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => match it.next() {
                Some('n') => o.push('\n'),
                Some('r') => o.push('\r'),
                Some('t') => o.push('\t'),
                Some(c) => o.push(c),
                None => {}
            },
            c => o.push(c),
        }
    }
    o
}

fn write_list(v: &[Item]) -> String {
    let mut s = String::from(HEAD);
    for i in v {
        s += &format!(
            "\n{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            i.id, i.time, i.image as u8, i.pin as u8, i.hash, i.w, i.h, i.size, i.long as u8, esc(&i.app), esc(&i.text)
        );
    }
    s
}

fn read_list(s: &str) -> Option<Vec<Item>> {
    let mut l = s.split('\n');
    (l.next()? == HEAD).then_some(())?;
    let one = |l: &str| -> Option<Item> {
        let f: Vec<&str> = l.split('\t').collect();
        let [id, time, image, pin, hash, w, h, size, long, app, text] = f[..] else { return None };
        Some(Item {
            id: id.parse().ok()?,
            time: time.parse().ok()?,
            image: image == "1",
            pin: pin == "1",
            hash: hash.parse().ok()?,
            w: w.parse().ok()?,
            h: h.parse().ok()?,
            size: size.parse().ok()?,
            long: long == "1",
            app: unesc(app),
            text: unesc(text),
        })
    };
    Some(l.filter_map(one).collect())
}

/// Garde les plus récents. Un élément épinglé ne part jamais tout seul.
fn trim(v: &mut Vec<Item>, max: usize, days: u32, now: i64, room: u64) -> Vec<Item> {
    v.sort_by(|a, b| b.id.cmp(&a.id));
    let free = max.saturating_sub(v.iter().filter(|i| i.pin).count());
    let (mut n, mut bytes, mut out) = (0, 0u64, Vec::new());
    v.retain(|i| {
        if i.pin {
            return true;
        }
        n += 1;
        bytes += if i.image { i.size } else { 0 };
        let old = days > 0 && now - i.time > days as i64 * 86_400;
        let keep = n <= free && !old && !(i.image && bytes > room);
        if !keep {
            out.push(i.clone());
        }
        keep
    });
    out
}

impl Store {
    pub fn mine() -> Store {
        Store { dir: sys::local_dir().join("Presse-papiers") }
    }

    fn index(&self) -> PathBuf {
        self.dir.join("liste.dat")
    }

    pub fn file(&self, id: u64) -> PathBuf {
        self.dir.join(format!("{id}.{EXT}"))
    }

    /// `None` : la liste est là mais ne se lit pas en ce moment. On ne la remplace surtout pas.
    fn read(&self) -> Option<Vec<Item>> {
        let raw = match std::fs::read(self.index()) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
            Err(_) => return None,
        };
        let list = dpapi(&raw, false).and_then(|b| String::from_utf8(b).ok()).and_then(|s| read_list(&s));
        if list.is_none() {
            // Abîmée, ou copiée d'un autre PC : mise de côté, jamais effacée.
            std::fs::rename(self.index(), self.dir.join("liste.illisible")).ok()?;
        }
        Some(list.unwrap_or_default())
    }

    fn write(&self, v: &[Item]) -> Option<()> {
        let new = self.dir.join("liste.new");
        std::fs::write(&new, dpapi(write_list(v).as_bytes(), true)?).ok()?;
        std::fs::rename(&new, self.index()).ok()
    }

    pub fn load(&self) -> Option<Vec<Item>> {
        let _l = Lock::take()?;
        self.read()
    }

    /// Change la liste, et efface les fichiers de ce qui en est sorti.
    fn change(&self, f: impl FnOnce(&mut Vec<Item>)) -> Option<Vec<Item>> {
        let _l = Lock::take()?;
        std::fs::create_dir_all(&self.dir).ok()?;
        let old = self.read()?;
        let mut v = old.clone();
        f(&mut v);
        if v != old {
            self.write(&v)?;
            for i in old.iter().filter(|i| (i.image || i.long) && !v.iter().any(|j| j.id == i.id)) {
                let _ = std::fs::remove_file(self.file(i.id));
            }
        }
        Some(v)
    }

    fn add(&self, mut it: Item, data: Option<&[u8]>, max: u32, days: u32) -> Option<Vec<Item>> {
        let _ = std::fs::create_dir_all(&self.dir);
        let now = it.time;
        it.id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_micros() as u64;
        // Le même que le dernier : seule la date change.
        let same = |v: &[Item], it: &Item| v.iter().max_by_key(|i| i.id).is_some_and(|l| (l.hash, l.image, l.size) == (it.hash, it.image, it.size));
        if let Some(d) = data.filter(|_| self.load().is_some_and(|v| !same(&v, &it))) {
            std::fs::write(self.file(it.id), dpapi(d, true)?).ok()?;
        }
        let id = it.id;
        let r = self.change(|v| {
            if same(v, &it) {
                v.iter_mut().max_by_key(|i| i.id).unwrap().time = now;
            } else if data.is_none() || self.file(id).exists() {
                v.push(it);
            }
            trim(v, max as usize, days, now, ROOM);
        });
        // Pas entré dans la liste : pas de fichier qui traîne.
        if !r.as_ref().is_some_and(|v| v.iter().any(|i| i.id == id)) {
            let _ = std::fs::remove_file(self.file(id));
        }
        r
    }

    pub fn add_text(&self, t: &str, app: &str, max: u32, days: u32) -> Option<Vec<Item>> {
        let n = t.chars().count();
        let long = n > INLINE;
        let it = Item { time: sys::now_unix(), hash: hash(t.as_bytes()), size: n as u64, long, app: app.into(), text: t.chars().take(INLINE).collect(), ..Default::default() };
        self.add(it, long.then_some(t.as_bytes()), max, days)
    }

    pub fn add_image(&self, png: &[u8], app: &str, max: u32, days: u32) -> Option<Vec<Item>> {
        let (w, h) = png_size(png)?;
        let it = Item { time: sys::now_unix(), image: true, hash: hash(png), w, h, size: png.len() as u64, app: app.into(), ..Default::default() };
        self.add(it, Some(png), max, days)
    }

    pub fn pin(&self, id: u64) -> Option<Vec<Item>> {
        self.change(|v| v.iter_mut().filter(|i| i.id == id).for_each(|i| i.pin ^= true))
    }

    pub fn remove(&self, id: u64) -> Option<Vec<Item>> {
        self.change(|v| v.retain(|i| i.id != id))
    }

    /// Les épinglés restent. Quand il n'y a qu'eux, ils partent aussi.
    pub fn clear(&self) -> Option<Vec<Item>> {
        self.change(|v| {
            let all = v.iter().all(|i| i.pin);
            v.retain(|i| i.pin && !all);
        })
    }

    pub fn open(&self, i: &Item) -> Option<Back> {
        let data = || dpapi(&std::fs::read(self.file(i.id)).ok()?, false);
        Some(if i.image {
            let png = data()?;
            Back::Image(imaging::decode_mem(&png, None).ok()?, png)
        } else if i.long {
            Back::Text(String::from_utf8(data()?).ok()?)
        } else {
            Back::Text(i.text.clone())
        })
    }

    /// Trop vieux ou en trop, et fichiers restés sans leur ligne.
    pub fn tidy(&self, max: u32, days: u32) {
        if !self.index().exists() {
            return;
        }
        let Some(v) = self.change(|v| {
            trim(v, max as usize, days, sys::now_unix(), ROOM);
        }) else {
            return;
        };
        let _l = Lock::take();
        for f in std::fs::read_dir(&self.dir).into_iter().flatten().flatten().map(|e| e.path()) {
            let id = f.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse::<u64>().ok());
            let fresh = std::fs::metadata(&f).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() < 60));
            if f.extension().is_some_and(|e| e == EXT) && !fresh && id.is_some_and(|id| !v.iter().any(|i| i.id == id)) {
                let _ = std::fs::remove_file(f);
            }
        }
    }
}

/// L'image d'un fichier de l'historique, pour la miniature.
pub fn thumb(path: &Path, max: Option<(u32, u32)>) -> Option<imaging::Pixels> {
    imaging::decode_mem(&dpapi(&std::fs::read(path).ok()?, false)?, max).ok()
}

fn png_size(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() < 33 || !b.starts_with(b"\x89PNG\r\n\x1a\n") || &b[12..16] != b"IHDR" {
        return None;
    }
    let n = |i: usize| u32::from_be_bytes(b[i..i + 4].try_into().unwrap());
    let (w, h) = (n(16), n(20));
    (w > 0 && h > 0 && w as u64 * h as u64 <= crate::format::MAX_PIXELS).then_some((w, h))
}

// ------------------------------------------------------------------ confidentialité

/// Gestionnaires de mots de passe et fenêtres d'identification de Windows.
const SECRET_APPS: [&str; 20] = [
    "keepass", "keepassxc", "1password", "bitwarden", "lastpass", "dashlane", "keeper", "keeperpasswordmanager", "enpass", "nordpass", "protonpass", "proton pass",
    "roboform", "stickypassword", "passwordsafe", "pwsafe", "authy desktop", "credentialuibroker", "consent", "buttercup",
];

fn secret_app(name: &str) -> bool {
    let n = name.to_lowercase();
    SECRET_APPS.contains(&n.as_str())
}

/// Ressemble à un mot de passe, une clé, une carte bancaire ou un IBAN. C'est une estimation.
pub fn secret(text: &str) -> bool {
    let t = text.trim();
    if t.contains("-----BEGIN") && t.contains("PRIVATE KEY") {
        return true;
    }
    if t.len() > 256 && !t.starts_with("eyJ") {
        return false;
    }
    let tight: String = t.chars().filter(|c| !matches!(c, ' ' | '-')).collect();
    if (14..=19).contains(&tight.len()) && tight.bytes().all(|c| c.is_ascii_digit()) && (b'2'..=b'6').contains(&tight.as_bytes()[0]) {
        let sum: u32 = tight.bytes().rev().enumerate().map(|(i, c)| { let d = (c - b'0') as u32 * (1 + i as u32 % 2); d / 10 + d % 10 }).sum();
        return sum % 10 == 0;
    }
    let b = tight.as_bytes();
    if (15..=34).contains(&b.len()) && b.iter().all(|c| c.is_ascii_alphanumeric()) && b[..2].iter().all(|c| c.is_ascii_uppercase()) && b[2..4].iter().all(|c| c.is_ascii_digit()) {
        let rest = b[4..].iter().chain(&b[..4]).fold(0u32, |r, c| match c {
            b'0'..=b'9' => (r * 10 + (c - b'0') as u32) % 97,
            c => (r * 100 + (c.to_ascii_uppercase() - b'A') as u32 + 10) % 97,
        });
        if rest == 1 {
            return true;
        }
    }
    if t.chars().any(char::is_whitespace) || !t.is_ascii() || t.len() < 8 {
        return false;
    }
    if t.len() >= 20 && ["ghp_", "gho_", "ghs_", "github_pat_", "glpat-", "sk-", "sk_live_", "rk_live_", "AKIA", "AIza", "xoxb-", "xoxp-", "re_", "hf_", "npm_"].iter().any(|p| t.starts_with(p)) {
        return true;
    }
    if t.starts_with("eyJ") && t.matches('.').count() == 2 {
        return true;
    }
    // Une adresse, un courriel ou un chemin a le droit d'être compliqué.
    let mail = t.split_once('@').is_some_and(|(a, d)| !a.is_empty() && d.contains('.') && d.bytes().all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c)));
    let file = t.rsplit_once('.').is_some_and(|(_, e)| (2..=5).contains(&e.len()) && e.bytes().all(|c| c.is_ascii_alphanumeric()) && e.bytes().any(|c| c.is_ascii_alphabetic()));
    if t.contains("://") || t.starts_with("www.") || t.contains('\\') || t.contains('/') || mail || file || t.len() > 72 {
        return false;
    }
    let kind = |c: u8| if c.is_ascii_lowercase() { 0 } else if c.is_ascii_uppercase() { 1 } else if c.is_ascii_digit() { 2 } else { 3 };
    let has = |k: i32| t.bytes().any(|c| kind(c) == k);
    let turns = t.as_bytes().windows(2).filter(|p| kind(p[0]) != kind(p[1])).count();
    let strong = t.bytes().any(|c| b"!@#$%^&*?+=~".contains(&c)) && !t.bytes().any(|c| b"(){}[]<>;\"',".contains(&c));
    has(2) && (has(0) || has(1)) && strong || has(0) && has(1) && has(2) && t.len() >= 10 && turns >= 6
}

/// Nom du programme de cette fenêtre, sans « .exe ».
fn app_of(h: HWND) -> Option<String> {
    use windows::Win32::System::Threading::*;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut b, mut n) = ([0u16; 1024], 1024u32);
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, windows::core::PWSTR(b.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(p);
        let s = String::from_utf16_lossy(&b[..n as usize]);
        ok.then(|| Path::new(&s).file_stem().unwrap_or_default().to_string_lossy().into_owned())
    }
}

/// Dernière copie lue, pour ne pas la lire deux fois.
static SEEN: Mutex<u32> = Mutex::new(0);

/// Lit ce qui vient d'être copié. Tourne dans son propre fil, à basse priorité, puis s'arrête. `true` : la liste a changé.
pub fn take(store: &Store, max: u32, days: u32, skip_secret: bool) -> bool {
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    use windows::Win32::System::DataExchange::{GetClipboardOwner, GetClipboardSequenceNumber};
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let no = GetClipboardSequenceNumber();
        if no != 0 && no == *seen {
            return false;
        }
        *seen = no;
        let owner = GetClipboardOwner().ok().and_then(|h| app_of(h));
        let front = app_of(GetForegroundWindow());
        if [&owner, &front].into_iter().flatten().any(|a| secret_app(a)) {
            return false;
        }
        let app = owner.or(front).unwrap_or_default();
        match clipboard::grab() {
            Grab::Text(t) if t.trim().is_empty() || t.len() > MAX_TEXT || skip_secret && secret(&t) => false,
            Grab::Text(t) => store.add_text(&t, &app, max, days).is_some(),
            Grab::Png(b) if b.len() <= MAX_PNG && png_size(&b).is_some() => store.add_image(&b, &app, max, days).is_some(),
            Grab::Bitmap(b) => {
                let png = imaging::decode_mem(&b, None).ok().and_then(|p| imaging::encode_png(&p).ok());
                drop(b);
                png.is_some_and(|b| b.len() <= MAX_PNG && store.add_image(&b, &app, max, days).is_some())
            }
            _ => false,
        }
    }
}

// ------------------------------------------------------------------ Win + V

const ADVANCED: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced");
const OURS: windows::core::PCWSTR = w!("Software\\Zonshot");

fn with_letter(s: &str, on: bool) -> String {
    let mut t: String = s.chars().filter(|c| !c.eq_ignore_ascii_case(&'V')).collect();
    if on {
        t.push('V');
    }
    t
}

/// Windows laisse Win + V libre à la prochaine ouverture de session.
pub fn win_v_free() -> bool {
    sys::reg_text(ADVANCED, w!("DisabledHotkeys")).is_some_and(|s| s.to_ascii_uppercase().contains('V'))
}

/// Demande à Windows de lâcher Win + V, ou de le reprendre. Les autres lettres de ce réglage ne bougent pas.
/// La marque « WinV » dit au désinstalleur que c'est nous qui l'avons fait.
pub fn free_win_v(on: bool) -> bool {
    let name = w!("DisabledHotkeys");
    let s = with_letter(&sys::reg_text(ADVANCED, name).unwrap_or_default(), on);
    let ok = sys::set_reg_text(ADVANCED, name, (!s.is_empty()).then_some(&s));
    ok && sys::set_reg_text(OURS, w!("WinV"), on.then_some("1"))
}

// ------------------------------------------------------------------ interface

#[derive(Default)]
pub struct Presse {
    pub items: Vec<Item>,
    /// Numéro de la dernière liste reçue : une réponse en retard est ignorée.
    seq: u64,
    pub search: Input,
    /// Onglet des réglages.
    pub opts: bool,
    /// Ouvert par le raccourci : la fenêtre se range dès qu'un élément est recopié.
    pub quick: bool,
    copied: Option<(u64, Instant)>,
    shown: (String, u64, Vec<usize>),
    win_v: Option<bool>,
}

static SEQ: AtomicU64 = AtomicU64::new(1);

/// Fait le travail à côté, puis rend la liste à jour à l'interface.
pub fn work(f: impl FnOnce(&Store) -> Option<Vec<Item>> + std::marker::Send + 'static) {
    static ONE: Mutex<()> = Mutex::new(());
    worker::heavy(move || {
        let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = f(&Store::mine()) {
            worker::post(Msg::Presse(SEQ.fetch_add(1, Ordering::Relaxed), v));
        }
    });
}

pub fn reload() {
    work(|s| s.load());
}

impl Presse {
    pub fn hear(&mut self, seq: u64, mut v: Vec<Item>) {
        if seq > self.seq {
            v.sort_by(|a, b| (b.pin, b.id).cmp(&(a.pin, a.id)));
            self.items = v;
            self.seq = seq;
        }
    }

    pub fn told(&mut self, id: u64) {
        self.copied = Some((id, Instant::now()));
    }

    pub fn open(&mut self) {
        self.opts = false;
        self.search = Input::default();
        self.win_v = None;
    }

    /// Lignes qui correspondent à la recherche, tous les mots devant y être.
    fn refresh(&mut self) {
        if self.shown.0 == self.search.text && self.shown.1 == self.seq {
            return;
        }
        let q = self.search.text.to_lowercase();
        let words: Vec<&str> = q.split_whitespace().collect();
        let ok = |i: &Item| {
            let kind = if i.image { "image" } else { "texte" };
            let hay = format!("{} {} {kind} {}", i.text, i.app, sys::pretty_date(i.time)).to_lowercase();
            words.iter().all(|w| hay.contains(w))
        };
        let v = (0..self.items.len()).filter(|&n| words.is_empty() || ok(&self.items[n])).collect();
        self.shown = (self.search.text.clone(), self.seq, v);
    }
}

/// Aperçu sur deux lignes, sans les retours à la ligne ni les espaces en trop.
fn glance(s: &str, max: usize) -> String {
    let mut o = String::new();
    let mut n = 0;
    for w in s.split_whitespace() {
        for c in (!o.is_empty()).then_some(' ').into_iter().chain(w.chars()) {
            if n >= max {
                return o + "…";
            }
            o.push(c);
            n += 1;
        }
    }
    o
}

fn count(n: u64) -> String {
    if n > 1 { format!("{n} caractères") } else { "1 caractère".into() }
}

impl App {
    fn hist_paused(&self) -> bool {
        self.cfg.hist_pause > sys::now_unix()
    }

    pub(crate) fn presse_page(&mut self, ui: &mut Ui, p: &mut P, a: R, oy: f32) {
        let x = a.x + PAD;
        let w = (a.w - 2.0 * PAD).min(980.0);
        p.text("Presse-papiers", r(x, 54.0, 300.0, 40.0), 28.0, 700, Al::L, fg());
        if let Some(i) = ui.segment(p, id("pp-tab"), r(x + w - 230.0, 56.0, 230.0, 38.0), &["Historique", "Réglages"], self.presse.opts as usize) {
            self.presse.opts = i == 1;
            self.presse.win_v = None;
            self.scroll[12] = Default::default();
            self.page_t0 = Instant::now();
        }
        if self.presse.opts {
            self.presse_options(ui, p, a, x, w, oy);
        } else {
            self.presse_list(ui, p, a, x, w, oy);
        }
    }

    fn presse_list(&mut self, ui: &mut Ui, p: &mut P, a: R, x: f32, w: f32, oy: f32) {
        const ROW: f32 = 84.0;
        let mut t = std::mem::take(&mut self.presse);
        let top = 112.0 + oy;
        let (paused, on) = (self.hist_paused(), self.cfg.hist);
        let bar = r(x, top, w - 234.0, 42.0);
        if ui.field(p, id("pp-search"), bar, &mut t.search, "Rechercher dans ce que tu as copié", Some(Ic::Search), self.hwnd) {
            self.scroll[12] = Default::default();
        }
        if ui.button(p, id("pp-pause"), r(bar.right() + 10.0, top, 122.0, 42.0), Some(if paused || !on { Ic::Play } else { Ic::Pause }), if paused || !on { "Reprendre" } else { "Pause 1 h" }, Btn::Plain) {
            self.cfg.hist_pause = if paused || !on { 0 } else { sys::now_unix() + 3600 };
            self.cfg.hist = true;
            self.cmds.push(Cmd::Save);
        }
        if ui.button(p, id("pp-clear"), r(x + w - 92.0, top, 92.0, 42.0), Some(Ic::Trash), "Vider", Btn::Plain) && !t.items.is_empty() {
            self.ask(ui, Dialog::ClearPresse);
        }
        let (say, c) = if !on {
            ("L'historique est coupé : ce que tu copies n'est pas gardé.".to_string(), warn())
        } else if paused {
            (format!("En pause encore {} min : ce que tu copies n'est pas gardé.", (self.cfg.hist_pause - sys::now_unix() + 59) / 60), warn())
        } else {
            let n = t.items.len();
            (format!("{} sur {}. Tout reste sur ce PC, chiffré.", if n > 1 { format!("{n} éléments") } else { format!("{n} élément") }, self.cfg.hist_max), soft())
        };
        p.text(&say, r(x + 2.0, top + 48.0, w, 22.0), 12.5, 400, Al::L, c);

        t.refresh();
        let view = r(a.x, 190.0, a.w, a.h - 190.0);
        let free = !self.overlay_open();
        if t.shown.2.is_empty() {
            let m = view.mid();
            let (big, small) = if t.items.is_empty() {
                ("Rien pour l'instant", "Copie un texte ou une image avec Ctrl + C, n'importe où. Il arrive ici.")
            } else {
                ("Aucun résultat", "Essaie un autre mot.")
            };
            p.icon(Ic::Board, (m.0, m.1 - 58.0), 34.0, soft());
            p.text(big, r(view.x, m.1 - 26.0, view.w, 30.0), 19.0, 600, Al::M, fg());
            p.text(small, r(view.x, m.1 + 6.0, view.w, 24.0), 14.0, 400, Al::M, soft());
            self.presse = t;
            return;
        }
        // Entrée dans la recherche recopie le premier résultat.
        if free && ui.focus == id("pp-search") && ui.key(0x0D, 0) {
            self.cmds.push(Cmd::PresseBack(t.items[t.shown.2[0]].id));
        }
        ui.set_clip(Some(view));
        p.clip(view, |p| {
            let mut y = view.y - self.scroller(ui, p, 12, view, t.shown.2.len() as f32 * ROW + 24.0, free) + oy + 2.0;
            for &n in &t.shown.2 {
                let i = &t.items[n];
                let b = r(x, y, w, ROW - 8.0);
                y += ROW;
                if b.bottom() < view.y || b.y > view.bottom() {
                    continue;
                }
                let me = sub(id("pp"), i.id);
                self.row_box(ui, p, b, me);
                if i.pin {
                    p.stroke(b, 12.0, 1.2, fade(accent(), 0.55));
                }
                let pic = r(b.x + 9.0, b.y + 9.0, 92.0, b.h - 18.0);
                if i.image {
                    self.any_thumb(ui, p, Store::mine().file(i.id), pic);
                } else {
                    p.fill(pic, 8.0, well());
                    p.icon(Ic::Text, pic.mid(), 20.0, accent());
                }
                let tx = pic.right() + 16.0;
                let room = b.right() - tx - 212.0;
                if i.image {
                    p.text(&format!("Image {} x {}", i.w, i.h), r(tx, b.y + 14.0, room, 22.0), 14.0, 600, Al::L, fg());
                } else {
                    let s = glance(&i.text, (room * 2.0 / 7.6) as usize);
                    p.clip(r(tx, b.y + 7.0, room, 42.0), |p| p.para(&s, tx, b.y + 8.0, room, 13.5, fg()));
                }
                let what = if i.image { sys::pretty_size(i.size) } else { count(i.size) };
                let from = if i.app.is_empty() { String::new() } else { format!(", depuis {}", i.app) };
                p.text(&format!("{}, {what}{from}", sys::pretty_date(i.time)), r(tx, b.y + 50.0, room, 18.0), 12.0, 400, Al::L, soft());

                let yb = b.mid().1 - 18.0;
                let done = t.copied.is_some_and(|(k, at)| k == i.id && at.elapsed().as_millis() < 1600);
                if done {
                    ui.moving = true;
                }
                if ui.button(p, sub(me, 2), r(b.right() - 198.0, yb, 108.0, 36.0), Some(if done { Ic::Check } else { Ic::Copy }), if done { "Copié" } else { "Copier" }, Btn::Plain) {
                    self.cmds.push(Cmd::PresseBack(i.id));
                }
                if ui.icon_button(p, sub(me, 3), r(b.right() - 82.0, yb, 34.0, 36.0), Ic::Pin, if i.pin { accent() } else { soft() }, i.pin) {
                    self.cmds.push(Cmd::PressePin(i.id));
                }
                if ui.icon_button(p, sub(me, 4), r(b.right() - 44.0, yb, 34.0, 36.0), Ic::Trash, soft(), false) {
                    self.cmds.push(Cmd::PresseDrop(i.id));
                }
            }
        });
        ui.set_clip(None);
        self.presse = t;
    }

    fn presse_options(&mut self, ui: &mut Ui, p: &mut P, a: R, x: f32, w: f32, oy: f32) {
        const RH: f32 = 66.0;
        let view = r(a.x, 112.0, a.w, a.h - 112.0);
        let free = !self.overlay_open();
        let rows = 7;
        let win_v = *self.presse.win_v.get_or_insert_with(win_v_free);
        ui.set_clip(Some(view));
        p.clip(view, |p| {
            let y = view.y - self.scroller(ui, p, 12, view, rows as f32 * RH + 96.0, free) + oy + 2.0;
            let b = r(x, y, w, rows as f32 * RH);
            p.fill(b, 14.0, card());
            p.stroke(b, 14.0, 1.0, hair());
            for k in 1..rows {
                p.fill(r(x + 20.0, b.y + k as f32 * RH, w - 40.0, 1.0), 0.0, hair());
            }
            let rx = b.right() - 20.0;
            let at = |k: usize| b.y + k as f32 * RH;
            let row = |p: &mut P, k: usize, t: &str, d: &str, room: f32, c: C| {
                p.text(t, r(x + 20.0, at(k) + 11.0, w - room - 50.0, 22.0), 14.0, 600, Al::L, fg());
                p.text(d, r(x + 20.0, at(k) + 33.0, w - room - 50.0, 20.0), 12.5, 400, Al::L, c);
            };
            row(p, 0, "Garder ce que tu copies", "Textes et images, même quand Zonshot est réduit. Coupe-le quand tu veux.", 44.0, soft());
            if ui.toggle(p, id("pp-on"), rx - 44.0, at(0) + 21.0, self.cfg.hist) {
                self.cfg.hist ^= true;
                self.cfg.hist_pause = 0;
                self.cmds.push(Cmd::Save);
            }

            let rec = self.recording && self.rec_key == 5;
            let key = self.cfg.hist_key;
            let label = if rec { "Appuie sur une touche".into() } else { key.label() };
            let bw = (p.width(&label, 14.0, 600) + 40.0).max(110.0);
            let wait = format!("Windows garde Win + V jusqu'à ta prochaine session. En attendant : {}.", SPARE.label());
            let (d, c) = match (rec, self.key_ok[5]) {
                (true, _) => ("Échap pour garder le raccourci actuel.", soft()),
                (_, false) if key == WIN_V => (wait.as_str(), warn()),
                (_, false) => ("Déjà pris par une autre application. Choisis une autre touche.", warn()),
                _ => ("Ouvre l'historique depuis n'importe où. Clique pour changer.", soft()),
            };
            row(p, 1, "Raccourci clavier", d, bw, c);
            if ui.button(p, id("pp-key"), r(rx - bw, at(1) + 14.0, bw, 38.0), None, &label, if rec { Btn::Main } else { Btn::Plain }) && !self.recording {
                self.recording = true;
                self.rec_key = 5;
                ui.focus = id("pp-key");
                ui.keys.clear();
            }

            let ours = win_v || key == WIN_V;
            let d = if ours { "Windows a lâché Win + V. Tu peux le lui rendre." } else { "Remplace l'historique de Windows. Rien ne change sans ton accord, et ça se défait ici." };
            row(p, 2, "Win + V", d, 130.0, soft());
            if ui.button(p, id("pp-winv"), r(rx - 122.0, at(2) + 14.0, 122.0, 38.0), None, if ours { "Rendre" } else { "Utiliser" }, Btn::Plain) {
                if ours {
                    self.cmds.push(Cmd::WinV(false));
                } else {
                    self.ask(ui, Dialog::TakeWinV);
                }
                self.presse.win_v = None;
            }

            row(p, 3, "Nombre d'éléments", "Au-delà, le plus ancien part. Les épinglés restent.", 280.0, soft());
            let cur = MAXES.iter().position(|n| *n == self.cfg.hist_max).unwrap_or(3);
            if let Some(i) = ui.segment(p, id("pp-max"), r(rx - 270.0, at(3) + 14.0, 270.0, 38.0), &["50", "100", "250", "500"], cur) {
                self.cfg.hist_max = MAXES[i];
                self.cmds.extend([Cmd::Save, Cmd::PresseTidy]);
            }
            row(p, 4, "Effacer les anciens", "Supprime tout seul ce qui est plus vieux. Les épinglés restent.", 340.0, soft());
            let cur = DAYS.iter().position(|n| *n == self.cfg.hist_days).unwrap_or(0);
            if let Some(i) = ui.segment(p, id("pp-days"), r(rx - 330.0, at(4) + 14.0, 330.0, 38.0), &["Jamais", "1 jour", "7 jours", "30 jours"], cur) {
                self.cfg.hist_days = DAYS[i];
                self.cmds.extend([Cmd::Save, Cmd::PresseTidy]);
            }
            row(p, 5, "Ignorer les mots de passe", "Aussi les cartes bancaires, IBAN et clés d'accès, quand Zonshot les reconnaît.", 44.0, soft());
            if ui.toggle(p, id("pp-secret"), rx - 44.0, at(5) + 21.0, self.cfg.hist_secret) {
                self.cfg.hist_secret ^= true;
                self.cmds.push(Cmd::Save);
            }
            row(p, 6, "Vider l'historique", "Efface les textes et les images gardés sur ce PC.", 130.0, soft());
            if ui.button(p, id("pp-clear2"), r(rx - 110.0, at(6) + 14.0, 110.0, 38.0), None, "Vider", Btn::Danger) && !self.presse.items.is_empty() {
                self.ask(ui, Dialog::ClearPresse);
            }
            p.para(
                "Les copies venant d'un gestionnaire de mots de passe, ou marquées privées par leur application, ne sont jamais gardées. Le reste est chiffré avec ta session Windows, sur ce PC, et ne part pas sur Internet.",
                x + 2.0, b.bottom() + 12.0, w - 4.0, 12.5, soft(),
            );
        });
        ui.set_clip(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(n: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("zpresse-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Store { dir }
    }
    fn png(w: u32, h: u32, c: u8) -> Vec<u8> {
        imaging::encode_png(&imaging::Pixels { w, h, px: [c, 40, 200, 255].repeat((w * h) as usize) }).unwrap()
    }

    #[test]
    fn textes_gardes_et_relus() {
        let s = store("texte");
        let a = "Été\tà la plage\r\n\\n fin 🎉";
        s.add_text(a, "chrome", 500, 0).unwrap();
        let v = s.add_text("deux", "", 500, 0).unwrap();
        assert_eq!(v.len(), 2);
        // Comme après un redémarrage : tout est relu du disque.
        let v = Store { dir: s.dir.clone() }.load().unwrap();
        let i = v.iter().find(|i| i.app == "chrome").unwrap();
        assert!(matches!(s.open(i), Some(Back::Text(t)) if t == a));
        // Rien de lisible sur le disque.
        let raw = std::fs::read(s.index()).unwrap();
        assert!(!raw.windows(5).any(|w| w == b"plage") && !raw.windows(4).any(|w| w == b"deux"));
        std::fs::remove_dir_all(s.dir).unwrap();
    }

    #[test]
    fn texte_long_entier() {
        let s = store("long");
        let t = "ligne é\n".repeat(5000);
        let v = s.add_text(&t, "", 500, 0).unwrap();
        assert!(v[0].long && v[0].text.chars().count() == INLINE && v[0].size == 40_000);
        assert!(matches!(s.open(&v[0]), Some(Back::Text(u)) if u == t));
        let id = v[0].id;
        assert!(s.file(id).exists());
        s.change(|v| v.clear()).unwrap();
        assert!(!s.file(id).exists(), "le fichier doit partir avec l'élément");
        std::fs::remove_dir_all(s.dir).unwrap();
    }

    #[test]
    fn images_gardees_et_doublons() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let s = store("image");
        let a = png(30, 20, 9);
        s.add_image(&a, "", 500, 0).unwrap();
        s.add_image(&a, "", 500, 0).unwrap();
        let v = s.add_image(&png(31, 20, 9), "", 500, 0).unwrap();
        assert_eq!(v.len(), 2, "deux fois la même à la suite : une seule ligne");
        assert_eq!(std::fs::read_dir(&s.dir).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == EXT)).count(), 2);
        // Revenue plus tard, elle a de nouveau sa ligne.
        assert_eq!(s.add_image(&a, "", 500, 0).unwrap().len(), 3);
        let i = v.iter().find(|i| i.w == 30).unwrap();
        let Some(Back::Image(px, raw)) = s.open(i) else { panic!() };
        assert!((px.w, px.h) == (30, 20) && raw == a && px.px[..4] == [9, 40, 200, 255]);
        assert_eq!(thumb(&s.file(i.id), Some((10, 10))).unwrap().h, 10);
        assert!(s.add_image(b"pas une image", "", 500, 0).is_none());
        std::fs::remove_dir_all(s.dir).unwrap();
    }

    #[test]
    fn limites_et_epingles() {
        let it = |id: u64, pin| Item { id, time: 1000 + id as i64, pin, ..Default::default() };
        let mut v: Vec<Item> = (0..600).map(|n| it(n, n == 3)).collect();
        let out = trim(&mut v, 500, 0, 2000, ROOM);
        assert!(v.len() == 500 && out.len() == 100 && v.iter().any(|i| i.id == 3) && v[0].id == 599);
        // Trop vieux : seuls les épinglés restent.
        trim(&mut v, 500, 1, 1000 + 90_000 + 600, ROOM);
        assert!(v.len() == 1 && v[0].pin);
        // Trop lourd : les images les plus anciennes partent, les textes restent.
        let mut v: Vec<Item> = (0..6).map(|n| Item { image: n != 1, size: 40, ..it(n, false) }).collect();
        trim(&mut v, 500, 0, 0, 100);
        assert_eq!(v.iter().map(|i| i.id).collect::<Vec<_>>(), [5, 4, 1]);
    }

    #[test]
    fn liste_abimee_mise_de_cote() {
        let s = store("abime");
        s.add_text("un", "", 500, 0).unwrap();
        std::fs::write(s.index(), b"n'importe quoi").unwrap();
        assert_eq!(s.add_text("deux", "", 500, 0).unwrap().len(), 1);
        assert!(s.dir.join("liste.illisible").exists());
        std::fs::remove_dir_all(s.dir).unwrap();
    }

    #[test]
    fn deux_programmes_a_la_fois() {
        let s = store("deux");
        std::thread::scope(|t| {
            for k in 0..4 {
                let s = &s;
                t.spawn(move || (0..15).for_each(|n| { s.add_text(&format!("{k} {n}"), "", 500, 0).unwrap(); }));
            }
        });
        assert_eq!(s.load().unwrap().len(), 60);
        std::fs::remove_dir_all(s.dir).unwrap();
    }

    #[test]
    fn secrets_reconnus() {
        for t in [
            "Tr0ub4dor&3", "xK9mQ2vLp8Zt", "4539 1488 0343 6467", "FR14 2004 1010 0505 0001 3M02 606", "ghp_16C7e42F292c6912E7710c838347Ae178B4a", "AKIAIOSFODNN7EXAMPLE",
            "-----BEGIN RSA PRIVATE KEY-----\nabc", "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.dozjgNryP4J3jVmNHl0w5N", "Soleil2026!",
        ] {
            assert!(secret(t), "{t}");
        }
        for t in [
            "bonjour", "Bonjour tout le monde !", "https://www.youtube.com/watch?v=jNQXAC9IVRw", "lucas@exemple.fr", "C:\\Users\\Lucas\\IMG_2026.png", "IMG_20261230_Plage2.jpg",
            "06 12 34 56 78", "2026-12-31", "getElementById", "SublyCount", "v1.28.0", "1234567890123456", "let x = foo(2);", "#FF3B4E", "Windows11", "",
        ] {
            assert!(!secret(t), "{t}");
        }
        assert!(secret_app("KeePassXC") && secret_app("Bitwarden") && !secret_app("chrome"));
    }

    #[test]
    fn lettre_win_v() {
        assert_eq!(with_letter("", true), "V");
        assert_eq!(with_letter("SV", true), "SV");
        assert_eq!(with_letter("SvE", false), "SE");
        assert_eq!(with_letter("V", false), "");
    }

    #[test]
    fn recherche() {
        let mut t = Presse::default();
        let it = |id, text: &str, pin| Item { id, text: text.into(), pin, ..Default::default() };
        t.hear(1, vec![it(1, "Recette de gâteau", true), it(2, "adresse du salon", false), it(3, "Gâteau du SALON", false)]);
        t.refresh();
        assert_eq!(t.items.iter().map(|i| i.id).collect::<Vec<_>>(), [1, 3, 2], "les épinglés d'abord, puis les plus récents");
        t.search.text = "salon gâteau".into();
        t.refresh();
        assert_eq!(t.shown.2, [1]);
        // Une réponse en retard n'efface pas la bonne liste.
        t.hear(1, vec![]);
        assert_eq!(t.items.len(), 3);
        assert_eq!(glance("  a\n\n b   c ", 99), "a b c");
        assert_eq!(glance("abcdef", 3), "abc…");
    }
}
