//! Télécharger une vidéo ou un short de YouTube : avec le son, sans le son, ou le son seul.
//!
//! Le travail est fait par yt-dlp, logiciel libre et gratuit, avec QuickJS pour lire les pages de YouTube
//! et ffmpeg pour recoller image et son. Zonshot les télécharge au premier usage et vérifie leur empreinte.
//! yt-dlp suit YouTube de près : Zonshot le met à jour tout seul.
use crate::app::{App, Cmd, PAD};
use crate::clips::Do;
use crate::gfx::*;
use crate::ui::*;
use crate::update::{fetch, hex, sha256};
use crate::worker::{self, Msg};
use crate::{ffmpeg, sys};
use std::io::{BufRead, Read};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::*;

const NO_WINDOW: u32 = 0x0800_0000;
const YTDLP: &str = "/yt-dlp/yt-dlp/releases/latest/download/";
const QJS: &str = "/quickjs-ng/quickjs/releases/download/v0.15.1/qjs-windows-x86_64.exe";
const QJS_SHA: &str = "5ea527b0405f0f3d11904c8722a4f1df9b631a4beed2bf988d0a831eb9f8e913";
/// Au-delà, on demande s'il existe un yt-dlp plus récent.
const WEEK: Duration = Duration::from_secs(7 * 86_400);

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Kind {
    #[default]
    Both,
    Video,
    Audio,
}
const KINDS: [(Kind, &str); 3] = [(Kind::Both, "Vidéo et son"), (Kind::Video, "Vidéo sans son"), (Kind::Audio, "Audio MP3")];
/// 0 : la meilleure image proposée par YouTube.
const SIZES: [(u32, &str); 3] = [(720, "720p"), (1080, "1080p"), (0, "La meilleure")];

pub fn dir() -> PathBuf {
    sys::default_videos_dir().join("YouTube")
}
fn tools() -> PathBuf {
    if cfg!(test) {return std::env::temp_dir().join("zonshot-test-youtube");}
    sys::local_dir().join("youtube")
}

/// L'identifiant de la vidéo, tiré d'un lien de vidéo, de short, de direct ou de partage.
/// Seul cet identifiant sert ensuite : rien d'autre du texte collé n'arrive à yt-dlp.
pub fn video_id(text: &str) -> Option<String> {
    let t = text.trim();
    let t = t.strip_prefix("https://").or(t.strip_prefix("http://")).unwrap_or(t);
    let (host, rest) = t.split_once('/')?;
    let host = host.to_ascii_lowercase();
    let host = ["www.", "m.", "music."].iter().find_map(|p| host.strip_prefix(p)).unwrap_or(&host);
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let raw = match host {
        "youtu.be" => path,
        "youtube.com" | "youtube-nocookie.com" => match path.split_once('/') {
            Some(("shorts" | "live" | "embed" | "v", id)) => id,
            _ if path.trim_end_matches('/') == "watch" => query.split(['&', '#']).find_map(|p| p.strip_prefix("v="))?,
            _ => return None,
        },
        _ => return None,
    };
    let id = raw.split(['/', '#', '&', '?']).next()?;
    (id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then(|| id.to_string())
}

/// Les arguments de yt-dlp. `tmp` reçoit les morceaux, `to` seulement le fichier fini.
fn args(id: &str, kind: Kind, size: u32, to: &Path, tmp: &Path) -> Vec<String> {
    let mut a: Vec<String> = [
        // Ni réglages ni modules d'un autre yt-dlp installé sur ce PC.
        "--ignore-config", "--no-plugin-dirs", "--no-js-runtimes", "--encoding", "utf-8", "--no-playlist", "--no-mtime", "--windows-filenames",
        "--no-warnings", "--newline", "--progress", "--no-simulate", "--match-filter", "!is_live", "--socket-timeout", "20",
        "--progress-template", "download:ZP %(progress.downloaded_bytes)s %(progress.total_bytes)s %(progress.speed)s %(progress.eta)s", "--progress-template", "postprocess:ZQ",
        "--print", "before_dl:ZT %(title)s", "--print", "after_move:ZF %(filepath)s",
    ].iter().map(|s| s.to_string()).collect();
    let mut add = |v: &[&str]| a.extend(v.iter().map(|s| s.to_string()));
    add(&["--js-runtimes", &format!("quickjs:{}", tools().join("qjs.exe").display())]);
    add(&["--ffmpeg-location", &ffmpeg::path().display().to_string()]);
    add(&["-P", &format!("home:{}", to.display()), "-P", &format!("temp:{}", tmp.display())]);
    // La taille se mesure sur le petit côté : un short en 1080p fait bien 1080 × 1920.
    // H.264 et AAC d'abord : ils s'ouvrent partout, et dans le monteur.
    let sort = if size == 0 { "res,fps,vcodec:h264,acodec:m4a".to_string() } else { format!("res:{size},vcodec:h264,acodec:m4a") };
    match kind {
        Kind::Both => add(&["-f", "bv*+ba/b", "-S", &sort, "--merge-output-format", "mp4", "-o", "%(title).120B.%(ext)s"]),
        Kind::Video => add(&["-f", "bv/bv*", "-S", &sort, "--remux-video", "mp4", "-o", "%(title).120B sans son.%(ext)s"]),
        Kind::Audio => add(&["-f", "ba/b", "-x", "--audio-format", "mp3", "--audio-quality", "0", "-o", "%(title).120B.%(ext)s"]),
    }
    let url = if id.starts_with("https://") { id.to_owned() } else { format!("https://www.youtube.com/watch?v={id}") };
    add(&["--", &url]);
    a
}

/// Ce qui s'est passé, en clair.
fn explain(err: &str) -> String {
    let has = |t: &str| err.contains(t);
    let l = if has("not a bot") || has("429") {
        "La plateforme demande une pause. Réessaie dans quelques minutes."
    } else if has("Private video") {
        "Cette vidéo est privée."
    } else if has("confirm your age") || has("age-restricted") {
        "Cette vidéo est réservée aux adultes, YouTube demande un compte."
    } else if has("members-only") || has("Join this channel") {
        "Cette vidéo est réservée aux membres de la chaîne."
    } else if has("not available in your country") || has("blocked it in your country") {
        "Cette vidéo est bloquée dans ton pays."
    } else if has("unavailable") || has("has been removed") || has("not available") {
        "Cette vidéo n'existe pas ou n'est plus en ligne."
    } else if has("No space left") {
        "Le disque est plein."
    } else if has("getaddrinfo") || has("timed out") || has("Unable to connect") || has("Failed to resolve") {
        "Connexion impossible. Vérifie Internet."
    } else {
        let last = err.lines().rev().find_map(|l| l.trim().strip_prefix("ERROR: ")).unwrap_or("yt-dlp s'est arrêté.");
        return format!("Échec : {}", last.chars().take(160).collect::<String>());
    };
    l.into()
}

// ------------------------------------------------------------------ outils

fn put(name: &str, data: &[u8]) -> Result<(), String> {
    let (d, to) = (tools(), tools().join(name));
    let tmp = to.with_extension("part");
    std::fs::create_dir_all(&d).and_then(|_| std::fs::write(&tmp, data)).and_then(|_| std::fs::rename(&tmp, &to)).map_err(|e| sys::why(&e))
}

/// Prend le dernier yt-dlp s'il est différent du nôtre. `true` : il a changé.
fn renew() -> Result<bool, String> {
    const NET: &str = "Le téléchargement de yt-dlp a échoué. Vérifie ta connexion.";
    let exe = tools().join("yt-dlp.exe");
    let list = fetch(&format!("{YTDLP}SHA2-256SUMS"), 1 << 16).ok_or(NET)?;
    let want: [u8; 32] = wanted(&String::from_utf8_lossy(&list)).ok_or(NET)?;
    if std::fs::read(&exe).ok().and_then(|b| sha256(&b)) == Some(want) {
        if let Ok(f) = std::fs::File::options().append(true).open(&exe) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
        return Ok(false);
    }
    let body = fetch(&format!("{YTDLP}yt-dlp.exe"), 80 << 20).ok_or(NET)?;
    if sha256(&body) != Some(want) {
        return Err("Le yt-dlp reçu n'est pas celui attendu. Réessaie.".into());
    }
    put("yt-dlp.exe", &body).map(|_| true)
}

fn wanted(list: &str) -> Option<[u8; 32]> {
    list.lines().find_map(|l| hex(l.strip_suffix("yt-dlp.exe")?.trim_end_matches([' ', '*'])))
}

fn prepare() -> Result<(), String> {
    let say = |t: &str| worker::post(Msg::Tube(News::Phase(t.into())));
    let exe = tools().join("yt-dlp.exe");
    let age = std::fs::metadata(&exe).and_then(|m| m.modified()).ok().map(|t| t.elapsed().unwrap_or_default());
    if age.is_none_or(|a| a > WEEK) {
        say(if age.is_none() { "Premier usage : téléchargement de yt-dlp, 24 Mo" } else { "Recherche d'un yt-dlp plus récent" });
        let r = renew();
        // Un yt-dlp un peu vieux vaut mieux que rien.
        if age.is_none() {
            r?;
        }
    }
    let qjs = tools().join("qjs.exe");
    if std::fs::read(&qjs).ok().and_then(|b| sha256(&b)) != hex(QJS_SHA) {
        say("Premier usage : téléchargement de QuickJS, 2 Mo");
        let b = fetch(QJS, 8 << 20).filter(|b| sha256(b) == hex(QJS_SHA)).ok_or("Le téléchargement de QuickJS a échoué. Vérifie ta connexion.")?;
        put("qjs.exe", &b)?;
    }
    if !ffmpeg::ready() {
        say("Premier usage : téléchargement de ffmpeg, 90 Mo");
        ffmpeg::install()?;
    }
    Ok(())
}

// ------------------------------------------------------------------ travail

/// yt-dlp lance d'autres programmes. Ce groupe les arrête tous ensemble, même si Zonshot disparaît.
pub struct Group(HANDLE);
unsafe impl Send for Group {}
unsafe impl Sync for Group {}
impl Group {
    fn new() -> Option<Group> {
        unsafe {
            let g = Group(CreateJobObjectW(None, None).ok()?);
            let mut i = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            i.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(g.0, JobObjectExtendedLimitInformation, &i as *const _ as *const _, std::mem::size_of_val(&i) as u32).ok()?;
            Some(g)
        }
    }
    fn stop(&self) {
        unsafe {
            let _ = TerminateJobObject(self.0, 1);
        }
    }
}
impl Drop for Group {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Nouvelles du téléchargement, pour la page.
fn tiktok(text: &str) -> Option<String> {
    let link = text.trim().strip_prefix("https://")?.split(['?', '#']).next()?;
    let (host, rest) = link.split_once('/')?;
    let path = rest.trim_end_matches('/');
    let valid = match host {
        "vm.tiktok.com" | "vt.tiktok.com" => !path.is_empty() && path.bytes().all(|c| c.is_ascii_alphanumeric()),
        "www.tiktok.com" | "tiktok.com" | "m.tiktok.com" => {
            if let Some(short) = path.strip_prefix("t/") {
                !short.is_empty() && short.bytes().all(|c| c.is_ascii_alphanumeric())
            } else {
                let (user,id) = path.strip_prefix('@')?.split_once("/video/")?;
                !user.is_empty() && user.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c,b'.'|b'_'))
                    && !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit())
            }
        }
        _ => false,
    };
    valid.then(|| format!("https://{host}/{path}"))
}

fn progress(line: &str) -> Option<News> {
    let mut parts = line.split_whitespace();
    let bytes = parts.next()?.parse::<u64>().ok()?;
    let total = parts.next()?.parse::<u64>().ok().filter(|n| *n > 0);
    let speed = parts.next()?.parse::<f64>().ok().filter(|s| s.is_finite() && *s > 0.0);
    let eta = parts.next()?.parse::<u64>().ok();
    let size = total.map(|n| sys::pretty_size(n)).unwrap_or_else(|| "?".into());
    let rate = speed.map(|s| format!("{:.1} Mo/s", s/1e6)).unwrap_or_else(|| "—".into());
    let time = eta.map(|t| format!("{t} s")).unwrap_or_else(|| "—".into());
    Some(News::Progress(total.map(|n| (bytes as f32 / n as f32).min(0.999)),
        format!("{} / {size} · {rate} · {time}", sys::pretty_size(bytes))))
}

pub enum News {
    Progress(Option<f32>, String),
    Phase(String),
    Title(String),

    End(Result<PathBuf, String>),
}

fn run(a: &[String], group: &Group) -> Result<PathBuf, String> {
    let mut p = Command::new(tools().join("yt-dlp.exe"))
        .args(a)
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| sys::why(&e))?;
    unsafe {
        if AssignProcessToJobObject(group.0, HANDLE(p.as_raw_handle())).is_err() {
            let _=p.kill();
            return Err("Windows a refusé la gestion du téléchargement.".into());
        }
    }
    let mut e = p.stderr.take().ok_or("")?;
    let err = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = e.read_to_end(&mut v);
        String::from_utf8_lossy(&v).into_owned()
    });
    let mut file = None;
    let mut out = std::io::BufReader::new(p.stdout.take().ok_or("")?);
    let mut line = Vec::new();
    let mut last = std::time::Instant::now() - Duration::from_secs(1);
    while out.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
        let l = String::from_utf8_lossy(&line).trim().to_string();
        line.clear();
        let news = match l.split_once(' ').unwrap_or((&l, "")) {
            ("ZT", t) => News::Title(t.into()),
            ("ZF", f) => {
                file = Some(PathBuf::from(f));
                continue;
            }
            ("ZQ", _) => News::Phase("Finalisation du fichier".into()),
            ("ZP", v) => {
                if last.elapsed() < Duration::from_millis(100) {continue}
                last = std::time::Instant::now();
                let Some(event) = progress(v) else { continue };
                event
            }

            _ => continue,
        };
        worker::post(Msg::Tube(news));
    }
    let ok = p.wait().is_ok_and(|s| s.success());
    let err = err.join().unwrap_or_default();
    match file.filter(|f| ok && f.is_file()) {
        Some(f) => Ok(f),
        // Terminé sans fichier : le filtre a écarté un direct.
        None if ok => Err("C'est un direct en cours. Attends la fin pour le télécharger.".into()),
        None => Err(err),
    }
}

fn download(id: &str, kind: Kind, size: u32, to: &Path, group: &Group) -> Result<PathBuf, String> {
    prepare()?;
    std::fs::create_dir_all(to).map_err(|e| sys::why(&e))?;
    let tmp = tools().join("en-cours");
    let a = args(id, kind, size, to, &tmp);
    let say = |t: &str| worker::post(Msg::Tube(News::Phase(t.into())));
    say("Lecture de la page et des métadonnées");
    let mut r = run(&a, group);
    // YouTube change souvent : un échec inattendu mérite un yt-dlp neuf et un deuxième essai.
    if r.as_ref().is_err_and(|e| explain(e).starts_with("Échec")) && renew() == Ok(true) {
        say("yt-dlp mis à jour, deuxième essai");
        r = run(&a, group);
    }
    if r.is_ok() {let _ = std::fs::remove_dir_all(&tmp);}
    r.map_err(|e| if e.contains("ERROR") || e.is_empty() { explain(&e) } else { e })
}

// ------------------------------------------------------------------ page

struct Live {
    title: String,
    phase: String,
    done: f32,
    group: Arc<Group>,
    stopped: bool,
}

pub struct Tube {
    platform: usize,
    link: Input,
    kind: usize,
    /// 1080p au départ.
    size: Option<usize>,
    live: Option<Live>,
    fail: String,
    /// Fichiers reçus depuis l'ouverture, le dernier d'abord.
    got: Vec<PathBuf>,
}

fn recent_file() -> PathBuf {sys::data_dir().join("telechargements.tsv")}

impl Default for Tube {
    fn default() -> Self {
        let got = if cfg!(test) {String::new()} else {std::fs::read_to_string(recent_file()).unwrap_or_default()}
            .lines().take(20).map(PathBuf::from).filter(|p|p.is_absolute() && p.is_file()).collect();
        Self {platform:0, link:Input::default(), kind:0, size:None, live:None, fail:String::new(),got}
    }
}

impl Tube {
    pub fn busy(&self) -> bool {
        self.live.is_some()
    }

    /// Rend le fichier quand il vient d'arriver.
    pub fn hear(&mut self, n: News) -> Option<PathBuf> {
        let l = self.live.as_mut()?;
        match n {
            News::Phase(t) => (l.phase, l.done) = (t, 0.0),
            News::Title(t) => (l.title, l.phase) = (t, "Téléchargement".into()),

            News::Progress(v, text) => { l.done = v.unwrap_or(-1.0); l.phase = text; }
            News::End(r) => {
                let stopped = l.stopped;
                self.live = None;
                match r {
                    Ok(f) => {
                        self.got.retain(|g| *g != f);
                        self.got.insert(0, f.clone());
                        self.got.truncate(20);
                        let text=self.got.iter().map(|p|p.to_string_lossy()).collect::<Vec<_>>().join("\n");
                        if !cfg!(test) {let _=std::fs::write(recent_file(),text);}
                        self.link = Input::default();
                        return Some(f);
                    }
                    Err(_) if stopped => self.fail = "Téléchargement annulé.".into(),
                    Err(e) => self.fail = e,
                }
            }
        }
        None
    }

    fn start(&mut self, id: String, destination: PathBuf) {
        let Some(group) = Group::new().map(Arc::new) else {
            self.fail = "Windows a refusé de lancer le téléchargement.".into();
            return;
        };
        let (kind, size, g) = (KINDS[self.kind].0, SIZES[self.size.unwrap_or(1)].0, group.clone());
        self.fail.clear();
        self.live = Some(Live { title: String::new(), phase: "Préparation".into(), done: 0.0, group, stopped: false });
        worker::spawn(move || {
            let r = download(&id, kind, size, &destination, &g);
            worker::post(Msg::Tube(News::End(r)));
        });
    }
}

impl App {
    pub(crate) fn tube_page(&mut self, ui: &mut Ui, p: &mut P, a: R, oy: f32) {
        let x = a.x + PAD;
        let w = (a.w - 2.0 * PAD).min(820.0);
        let mut t = std::mem::take(&mut self.tube);
        if let Some(i) = ui.segment(p,id("platform"),r(x,54.0,224.0,40.0),&["YouTube","TikTok"],t.platform) {
            if !t.busy() { t.platform = i; t.fail.clear(); }
        }
        let destination = self.cfg.tube_dir.clone().unwrap_or_else(dir);
        if ui.button(p,id("yt-change"),r(x+w-294.0,56.0,166.0,38.0),None,"Choisir le dossier",Btn::Plain) && !t.busy() {
            if let Some(path) = sys::pick_folder(self.hwnd,"Destination des vidéos et de l’audio",&destination) {
                self.cfg.tube_dir = Some(path);
                self.cmds.push(Cmd::Save);
            }
        }
        if ui.button(p, id("yt-dir"), r(x + w - 118.0, 56.0, 118.0, 38.0), Some(Ic::Folder), "Dossier", Btn::Plain) {
            let _ = std::fs::create_dir_all(&destination);
            self.cmds.push(Cmd::Reveal(destination.clone()));
        }
        let view = r(a.x, 112.0, a.w, a.h - 112.0);
        let audio = KINDS[t.kind].0 == Kind::Audio;
        let head = 232.0;
        let mid = if t.busy() { 112.0 } else { 0.0 };
        let content = head + mid + 60.0 + t.got.len() as f32 * 62.0 + 30.0;
        let free = !self.overlay_open();
        ui.set_clip(Some(view));
        p.clip(view, |p| {
            let y = view.y - self.scroller(ui, p, 11, view, content, free) + oy;
            let b = r(x, y + 2.0, w, head - 14.0);
            p.fill(b, 14.0, card());
            p.stroke(b, 14.0, 1.0, hair());
            // Le lien.
            let f = r(b.x + 18.0, b.y + 18.0, b.w - 36.0 - 108.0, 42.0);
            t.link.long = true;
            if ui.field(p, id("yt-link"), f, &mut t.link, "Lien de la vidéo ou du short", Some(Ic::Link), self.hwnd) {
                t.fail.clear();
            }
            if ui.button(p, id("yt-paste"), r(f.right() + 10.0, f.y, 98.0, 42.0), Some(Ic::Copy), "Coller", Btn::Plain) {
                if let Some(s) = crate::clipboard::get_text(self.hwnd) {
                    t.link = Input { long: true, ..Input::default() };
                    t.link.insert(s.trim());
                    t.fail.clear();
                }
            }
            let vid = if t.platform == 0 { video_id(&t.link.text) } else { tiktok(&t.link.text) };
            let (say, c) = match (&vid, t.link.text.trim().is_empty()) {
                _ if !t.fail.is_empty() => (t.fail.as_str(), warn()),
                (_, true) => ("Colle le lien public de la vidéo.", soft()),
                (Some(_), _) => ("Lien reconnu.", accent()),
                _ => ("Lien incompatible avec la plateforme sélectionnée.", warn()),
            };
            p.text(say, r(f.x + 2.0, f.bottom() + 6.0, b.w - 40.0, 22.0), 12.5, 400, Al::L, c);
            // Quoi, et en quelle taille.
            let y2 = f.bottom() + 40.0;
            if let Some(i) = ui.segment(p, id("yt-kind"), r(f.x, y2, 372.0f32.min(b.w - 36.0), 38.0), &KINDS.map(|k| k.1), t.kind) {
                t.kind = i;
            }
            let y3 = y2 + 48.0;
            if audio {
                p.text("Meilleure piste audio disponible.", r(f.x + 2.0, y3, 300.0, 38.0), 13.0, 400, Al::L, soft());
            } else if let Some(i) = ui.segment(p, id("yt-size"), r(f.x, y3, 300.0, 38.0), &SIZES.map(|k| k.1), t.size.unwrap_or(1)) {
                t.size = Some(i);
            }
            let go = r(b.right() - 18.0 - 178.0, y3 - 3.0, 178.0, 44.0);
            let ready = vid.is_some() && !t.busy();
            let hit = p.with(if ready { 1.0 } else { 0.45 }, |p| ui.button(p, id("yt-go"), go, Some(Ic::Down), if t.fail.is_empty() {"Télécharger"} else {"Réessayer"}, Btn::Main));
            let enter = ui.focus == id("yt-link") && ui.key(0x0D, 0);
            if let Some(v) = vid.filter(|_| ready && (hit || enter)) {
                t.start(v, destination.clone());
            }

            let mut y = b.bottom() + 14.0;
            if let Some(l) = &mut t.live {
                let c = r(x, y, w, 98.0);
                p.fill(c, 14.0, card());
                p.stroke(c, 14.0, 1.0, hair());
                let title = if l.title.is_empty() { "Préparation" } else { &l.title };
                p.text(title, r(c.x + 20.0, c.y + 12.0, c.w - 160.0, 24.0), 14.5, 600, Al::L, fg());
                p.text(&l.phase, r(c.x + 20.0, c.y + 36.0, c.w - 220.0, 20.0), 12.5, 400, Al::L, soft());
                let done = ui.anim(id("yt-bar"), l.done.max(0.0), 260.0);
                if l.done >= 0.0 {
                    p.text(&format!("{} %", (l.done * 100.0) as u32), r(c.right() - 190.0, c.y + 36.0, 60.0, 20.0), 12.5, 600, Al::Rt, soft());
                }
                let bar = r(c.x + 20.0, c.y + 70.0, c.w - 40.0, 8.0);
                p.fill(bar, 4.0, track());
                if done > 0.0 { p.fill_brand(r(bar.x, bar.y, bar.w * done, 8.0), 4.0); } else if l.done < 0.0 {p.fill_brand(r(bar.x,bar.y,bar.w,8.0),4.0);}
                if ui.button(p, id("yt-stop"), r(c.right() - 118.0, c.y + 16.0, 100.0, 36.0), None, "Annuler", Btn::Plain) {
                    l.stopped = true;
                    l.group.stop();
                }
                y = c.bottom() + 14.0;
            }
            p.text(&format!("Destination · {}",destination.display()), r(x + 2.0, y, w, 22.0), 12.5, 400, Al::L, soft());
            y += 34.0;
            for (i, g) in t.got.iter().enumerate() {
                let c = r(x, y, w, 54.0);
                p.fill(c, 11.0, card());
                p.stroke(c, 11.0, 1.0, hair());
                let sound = g.extension().is_some_and(|e| e == "mp3");
                p.icon(if sound { Ic::Sound } else { Ic::Film }, (c.x + 26.0, c.mid().1), 18.0, accent());
                let name = g.file_name().unwrap_or_default().to_string_lossy();
                let me = sub(id("yt-got"), i as u64);
                let mut rx = c.right() - 12.0;
                let mut act = |ui: &mut Ui, p: &mut P, n: u64, label: &str, bw: f32| {
                    let b = r(rx - bw, c.y + 9.0, bw, 36.0);
                    rx -= bw + 8.0;
                    ui.button(p, sub(me, n), b, None, label, Btn::Plain)
                };
                if act(ui, p, 1, "Dossier", 84.0) {
                    self.cmds.push(Cmd::Reveal(g.clone()));
                }
                if !sound && act(ui, p, 2, "Monter", 82.0) {
                    self.cmds.push(Cmd::Montage(g.clone()));
                }
                if act(ui, p, 3, "Lire", 66.0) {
                    self.cmds.push(if sound { Cmd::OpenWith(g.clone()) } else { Cmd::Video(Do::Play(g.clone())) });
                }
                p.text(&format!("100 % · {name}"), r(c.x + 50.0, c.y, (rx - c.x - 58.0).max(40.0), c.h), 13.5, 600, Al::L, fg());
                y += 62.0;
            }
        });
        ui.set_clip(None);
        self.tube = t;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn liens_reconnus() {
        assert!(tiktok("https://www.tiktok.com/@demo/video/1234?foo=1").is_some());
        assert!(tiktok("https://vm.tiktok.com/AbCd/").is_some());
        assert!(tiktok("https://tiktok.com.invalid/@demo/video/1234").is_none());
        assert!(matches!(progress("1000 NA 100 8"), Some(News::Progress(None,_))));
        assert!(matches!(progress("1000 2000 100 10"), Some(News::Progress(Some(0.5),_))));
        for l in [
            "https://www.youtube.com/watch?v=jNQXAC9IVRw",
            "https://youtube.com/watch?app=desktop&v=jNQXAC9IVRw&list=PL123&index=4",
            "http://m.youtube.com/watch?v=jNQXAC9IVRw#t=10",
            "https://youtu.be/jNQXAC9IVRw?si=abcdef",
            "youtu.be/jNQXAC9IVRw",
            "  https://www.youtube.com/shorts/jNQXAC9IVRw?feature=share ",
            "https://youtube.com/live/jNQXAC9IVRw",
            "https://www.youtube.com/embed/jNQXAC9IVRw",
            "https://music.youtube.com/watch?v=jNQXAC9IVRw",
        ] {
            assert_eq!(video_id(l).as_deref(), Some("jNQXAC9IVRw"), "{l}");
        }
    }

    #[test]
    fn liens_refuses() {
        for l in [
            "", "bonjour", "https://www.youtube.com/", "https://www.youtube.com/@chaine", "https://www.youtube.com/watch?v=court", "https://vimeo.com/12345678901",
            "https://youtube.com.pirate.fr/watch?v=jNQXAC9IVRw", "https://www.youtube.com/watch?v=--exec=calc", "https://youtu.be/jNQXAC9IVR%", "https://www.youtube.com/playlist?list=PL12345678901",
            "https://www.youtube.com/watch?v=jNQXAC9IVRw\" --exec calc", "file:///C:/x", "https://youtu.be/éééééé",
        ] {
            assert_eq!(video_id(l), None, "{l}");
        }
    }

    #[test]
    fn arguments() {
        let a = |k, s| args("jNQXAC9IVRw", k, s, Path::new(r"C:\V"), Path::new(r"C:\T")).join(" ");
        let v = a(Kind::Both, 1080);
        assert!(v.contains("-f bv*+ba/b") && v.contains("res:1080,vcodec:h264") && v.contains("--ignore-config"));
        assert!(v.ends_with("-- https://www.youtube.com/watch?v=jNQXAC9IVRw"));
        assert!(a(Kind::Video, 720).contains("-f bv/bv*") && a(Kind::Video, 720).contains("res:720"));
        assert!(a(Kind::Audio, 720).contains("--audio-format mp3") && !a(Kind::Audio, 720).contains("res:"));
        assert!(a(Kind::Both, 0).contains("-S res,fps"));
    }

    #[test]
    fn erreurs_en_clair() {
        assert!(explain("ERROR: [youtube] x: Sign in to confirm you’re not a bot. Use --cookies").contains("pause"));
        assert!(explain("ERROR: [youtube] x: Private video. Sign in").contains("privée"));
        assert!(explain("ERROR: [youtube] x: This video is unavailable").contains("n'existe pas"));
        assert_eq!(explain("WARNING: a\nERROR: truc bizarre"), "Échec : truc bizarre");
    }

    #[test]
    fn empreinte_dans_la_liste() {
        let h = "4e".repeat(32);
        assert_eq!(wanted(&format!("{}  yt-dlp\n{h}  yt-dlp.exe\n{}  yt-dlp_x86.exe\n", "00".repeat(32), "11".repeat(32))), hex(&h));
        assert_eq!(wanted("rien"), None);
    }

    #[test]
    fn suivi() {
        let mut t = Tube { got: Vec::new(), live: Some(Live { title: String::new(), phase: String::new(), done: 0.0, group: Arc::new(Group::new().unwrap()), stopped: false }), ..Default::default() };
        t.hear(News::Title("Été".into()));
        t.hear(News::Progress(Some(0.5),String::new()));
        assert_eq!((t.live.as_ref().unwrap().title.as_str(), t.live.as_ref().unwrap().done), ("Été", 0.5));
        assert_eq!(t.hear(News::End(Ok("a.mp4".into()))), Some("a.mp4".into()));
        assert!(!t.busy() && t.got.len() == 1);
        // Des nouvelles en retard ne font rien.
        assert_eq!(t.hear(News::Progress(Some(0.9),String::new())), None);
    }

    /// Un vrai téléchargement, seulement sur le Windows de la CI. YouTube bloque parfois ces serveurs :
    /// dans ce cas seulement, l'essai s'arrête là, et il le dit.
    #[test]
    fn telecharger_pour_de_vrai() {
        if std::env::var("ZONSHOT_LOCAL_VIDEO_TEST").is_err() && std::env::var("GITHUB_ACTIONS").is_err() {
            return;
        }
        let to = std::env::temp_dir().join("zyt été");
        let _ = std::fs::remove_dir_all(&to);
        let g = Group::new().unwrap();
        if std::env::var("ZONSHOT_LOCAL_VIDEO_TEST").is_ok() {prepare().unwrap();}
        for (kind, size) in [(Kind::Both, 1080), (Kind::Video, 720), (Kind::Audio, 0)] {
            if std::env::var("ZONSHOT_LOCAL_VIDEO_TEST").is_ok() {break;}
            match download("jNQXAC9IVRw", kind, size, &to, &g) {
                Ok(f) => {
                    let i = Command::new(ffmpeg::path()).arg("-i").arg(&f).output().unwrap();
                    let i = String::from_utf8_lossy(&i.stderr);
                    println!("YOUTUBE {kind:?} : {}", f.display());
                    assert_eq!((i.contains("Video: h264"), i.contains("Audio:")), (kind != Kind::Audio, kind != Kind::Video), "{i}");
                }
                Err(e) if e.contains("pause") => println!("YOUTUBE {kind:?} : non vérifié, YouTube bloque ce serveur"),
                Err(e) => panic!("{kind:?} : {e}"),
            }
        }
        // Les mêmes programmes et les mêmes réglages, sur une vidéo servie par ce PC : vrai même quand YouTube bloque.
        let film = std::env::temp_dir().join("zyt-source.mp4");
        assert!(Command::new(ffmpeg::path())
            .args(["-y", "-v", "error", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=4", "-f", "lavfi", "-i", "sine=440:d=4", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"])
            .arg(&film).status().unwrap().success());
        let data = std::fs::read(&film).unwrap();
        let web = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/essai.mp4", web.local_addr().unwrap());
        std::thread::spawn(move || {
            use std::io::Write;
            for mut c in web.incoming().flatten() {
                let mut b = [0u8; 4096];
                let n = c.read(&mut b).unwrap_or(0);
                let head = format!("HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len());
                let _ = c.write_all(head.as_bytes());
                if !b[..n].starts_with(b"HEAD") {
                    let _ = c.write_all(&data);
                }
            }
        });
        for (kind, end) in [(Kind::Both, "mp4"), (Kind::Audio, "mp3")] {
            let mut a = args("jNQXAC9IVRw", kind, 720, &to, &tools().join("en-cours"));
            *a.last_mut().unwrap() = url.clone();
            let f = run(&a, &g).unwrap_or_else(|e| panic!("{kind:?} : {e}"));
            println!("YOUTUBE chaîne complète {kind:?} : {}, {} octets", f.display(), std::fs::metadata(&f).unwrap().len());
            assert_eq!(f.extension().unwrap(), end);
        }
        let _ = std::fs::remove_dir_all(tools().join("en-cours"));
        assert!(tools().join("yt-dlp.exe").is_file() && tools().join("qjs.exe").is_file() && !tools().join("en-cours").exists());
        let _ = std::fs::remove_dir_all(&to);
    }
}
