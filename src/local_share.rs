//! Un écouteur par fichier, lié à l'interface privée sélectionnée par Windows.
//! Aucun répertoire n'est servi. Le chemin contient un jeton aléatoire.
use crate::{
    app::Gfx,
    cloud,
    gfx::*,
    sys,
    ui::*,
    worker::{self, Msg},
};
use std::{
    fs::File,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use windows::Win32::Foundation::HWND;

#[derive(Default)]
struct Status {
    bytes: AtomicU64,
    ranges: std::sync::Mutex<Vec<(u64, u64)>>,
    opened: AtomicBool,
    stop: AtomicBool,
    done: AtomicBool,
    error: AtomicBool,
}
impl Status {
    // Réunit les plages réellement écrites. Une reprise ne compte pas deux fois les mêmes octets.
    fn delivered(&self, start: u64, end: u64, size: u64) -> bool {
        let mut spans = self.ranges.lock().unwrap();
        let first = spans.partition_point(|&(_, b)| b < start);
        let last = spans.partition_point(|&(a, _)| a <= end);
        if first == last && spans.len() >= 1024 {
            return false;
        }
        let mut span = (start, end);
        for &(a, b) in &spans[first..last] {
            span.0 = span.0.min(a);
            span.1 = span.1.max(b);
        }
        spans.splice(first..last, [span]);
        let total = spans.iter().map(|(a, b)| b - a).sum();
        self.bytes.store(total, Ordering::Release);
        total == size
    }
}
struct Share {
    name: String,
    url: String,
    size: u64,
    code: qrcode::QrCode,
    status: Arc<Status>,
}
impl Drop for Share {
    fn drop(&mut self) {
        self.status.stop.store(true, Ordering::Release);
    }
}
fn lan() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    // connect sur UDP choisit la route sans transmettre de paquet.
    socket.connect("192.0.2.1:9").ok()?;
    let SocketAddr::V4(addr) = socket.local_addr().ok()? else {
        return None;
    };
    let ip = *addr.ip();
    (ip.is_private() || ip.is_link_local()).then_some(ip)
}
fn mime(name: &str) -> &'static str {
    match name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

fn ascii_filename(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn page(name: &str, size: u64) -> String {
    let escaped = name
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    let preview = if mime(name).starts_with("image/") {
        r#"<img src="./preview" alt="Aperçu">"#
    } else if mime(name).starts_with("video/") {
        r#"<video controls playsinline preload="metadata" src="./preview"></video>"#
    } else {
        "Vidéo"
    };
    include_str!("../assets/share.html")
        .replace("PREVIEW_SLOT", preview)
        .replace("SIZE_SLOT", &sys::pretty_size(size))
        .replace("BYTES_SLOT", &size.to_string())
        .replace("PREVIEW_URL", &format!("./preview/{}", cloud::esc(name)))
        .replace("FILE_URL", &format!("./download/{}", cloud::esc(name)))
        .replace("NAME_SLOT", &escaped)
}

fn range(header: Option<&str>, size: u64) -> Option<(u64, u64)> {
    let Some(value) = header else {
        return Some((0, size));
    };
    if size == 0 {
        return None;
    }
    let (a, b) = value.strip_prefix("bytes=")?.split_once('-')?;
    if a.is_empty() {
        let n = b.parse::<u64>().ok()?.min(size);
        return (n > 0).then_some((size - n, size));
    }
    let start = a.parse::<u64>().ok()?;
    let end = if b.is_empty() {
        size
    } else {
        b.parse::<u64>().ok()?.saturating_add(1).min(size)
    };
    (start < end).then_some((start, end))
}

fn serve(
    mut stream: TcpStream,
    file: &std::sync::Mutex<File>,
    size: u64,
    token: &str,
    name: &str,
    state: &Status,
    expiry: Instant,
) -> std::io::Result<bool> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(12)))?;
    let mut request = [0; 8192];
    let mut used = 0;
    while used < request.len() {
        let n = stream.read(&mut request[used..])?;
        if n == 0 {
            return Ok(false);
        }
        used += n;
        if request[..used].windows(4).any(|s| s == b"\r\n\r\n") {
            break;
        }
    }
    let request = String::from_utf8_lossy(&request[..used]);
    let mut lines = request.lines();
    let mut parts = lines.next().unwrap_or_default().split_whitespace();
    let method = parts.next().unwrap_or_default();
    let path = parts.next().unwrap_or_default();
    let route = path
        .strip_prefix('/')
        .and_then(|s| s.strip_prefix(token))
        .unwrap_or("-");
    let file_route = format!("/download/{}", cloud::esc(name));
    let download = route == file_route || route == "/download";
    let preview = route == format!("/preview/{}", cloud::esc(name));
    if !matches!(method, "GET" | "HEAD")
        || !(preview || download || matches!(route, "" | "/" | "/logo" | "/preview"))
    {
        stream.write_all(
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )?;
        return Ok(false);
    }
    if state.stop.load(Ordering::Acquire) || Instant::now() >= expiry {
        return Ok(false);
    }
    let head = method == "HEAD";
    if route == "" {
        write!(stream,"HTTP/1.1 302 Found\r\nLocation: /{token}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        return Ok(false);
    }
    if route == "/" || route == "/logo" {
        let html = page(name, size);
        let (body, kind): (&[u8], &str) = if route == "/" {
            state.opened.store(true, Ordering::Release);
            worker::post(Msg::ShareUpdate);
            (html.as_bytes(), "text/html; charset=utf-8")
        } else {
            (include_bytes!("../assets/logo.png"), "image/png")
        };
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",body.len())?;
        if !head {
            stream.write_all(body)?;
        }
        return Ok(false);
    }
    let header = lines
        .filter_map(|s| s.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("range"))
        .map(|(_, v)| v.trim());
    let Some((start, end)) = range(header, size) else {
        write!(stream,"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{size}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        return Ok(false);
    };
    let fallback = if route == "/download" {
        format!("; filename=\"{}\"", ascii_filename(name))
    } else {
        String::new()
    };
    let disposition = if download { "attachment" } else { "inline" };
    let kind = mime(name);
    let name = cloud::esc(name);
    if header.is_some() {
        write!(
            stream,
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{size}\r\n",
            end - 1
        )?;
    } else {
        stream.write_all(b"HTTP/1.1 200 OK\r\n")?
    }
    write!(stream,"Content-Type: {kind}\r\nContent-Disposition: {disposition}{fallback}; filename*=UTF-8''{name}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",end-start)?;
    if head {
        return Ok(false);
    }
    use std::io::{Seek, SeekFrom};
    let mut buf = vec![0; 65536];
    let mut sent = start;
    let mut marked = start;
    let mut last = Instant::now();
    if download {
        state.opened.store(true, Ordering::Release);
        worker::post(Msg::ShareUpdate);
    }
    while sent < end {
        if state.stop.load(Ordering::Acquire) {
            return Ok(false);
        }
        let n = (end - sent).min(buf.len() as u64) as usize;
        {
            let mut file = file
                .lock()
                .map_err(|_| std::io::Error::other("Fichier indisponible"))?;
            file.seek(SeekFrom::Start(sent))?;
            file.read_exact(&mut buf[..n])?;
        }
        stream.write_all(&buf[..n])?;
        sent += n as u64;
        if download {
            if last.elapsed() >= Duration::from_millis(100) {
                state.delivered(marked, sent, size);
                marked = sent;
                worker::post(Msg::ShareUpdate);
                last = Instant::now();
            }
        }
    }
    Ok(download && state.delivered(marked, end, size))
}

fn start(path: PathBuf, ip: Ipv4Addr) -> Option<Share> {
    let file = File::open(&path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let size = meta.len();
    let name = path.file_name()?.to_string_lossy().to_string();
    let listener = TcpListener::bind((ip, 0)).ok()?;
    listener.set_nonblocking(true).ok()?;
    let random = cloud::random(24);
    if random.iter().all(|n| *n == 0) {
        return None;
    }
    let token = cloud::b64url(&random);
    let url = format!("http://{}/{token}/", listener.local_addr().ok()?);
    let code = qrcode::QrCode::new(url.as_bytes()).ok()?;
    let status = Arc::new(Status::default());
    let state = status.clone();
    let label = name.clone();
    worker::spawn(move || {
        let handle = std::sync::Mutex::new(file);
        let clients = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            let mut expiry = Instant::now() + Duration::from_secs(300);
            let mut closing = false;
            while !state.stop.load(Ordering::Acquire) && Instant::now() < expiry {
                if state.done.load(Ordering::Acquire) && !closing {
                    closing = true;
                    expiry = expiry.min(Instant::now() + Duration::from_secs(12));
                }
                if clients.load(Ordering::Acquire) < 8 {
                    match listener.accept() {
                        Ok((socket, _)) => {
                            clients.fetch_add(1, Ordering::AcqRel);
                            let (file, clients, state, token, label) =
                                (&handle, &clients, &state, &token, &label);
                            scope.spawn(move || {
                                if serve(socket, file, size, token, label, state, expiry)
                                    .unwrap_or(false)
                                {
                                    state.done.store(true, Ordering::Release);
                                    worker::post(Msg::ShareUpdate);
                                }
                                clients.fetch_sub(1, Ordering::AcqRel);
                            });
                            continue;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => (),
                        Err(_) => break,
                    }
                }
                std::thread::sleep(Duration::from_millis(60));
            }
        });
        if !state.done.load(Ordering::Acquire) {
            state.error.store(true, Ordering::Release);
        }
        worker::post(Msg::ShareUpdate);
    });
    Some(Share {
        name,
        url,
        size,
        code,
        status,
    })
}
#[derive(Default)]
pub struct Panel {
    items: Vec<Share>,
    hidden: bool,
    error: bool,
}
impl Panel {
    pub fn start(&mut self, path: PathBuf) {
        self.error = false;
        self.hidden = false;
        if let Some(item) = lan().and_then(|ip| start(path, ip)) {
            self.items.push(item)
        } else {
            self.error = true
        }
    }
    pub fn draw(&mut self, ui: &mut Ui, p: &mut P, g: &Gfx, w: f32, h: f32, hwnd: HWND) {
        if self.items.is_empty() && !self.error {
            return;
        }
        if self.hidden {
            self.items.retain(|s| {
                !s.status.done.load(Ordering::Acquire) && !s.status.error.load(Ordering::Acquire)
            });
            if !self.items.is_empty()
                && ui.button(
                    p,
                    id("local-open"),
                    r(w - 302.0, 7.0, 90.0, 32.0),
                    Some(Ic::Link),
                    &self.items.len().to_string(),
                    Btn::Plain,
                )
            {
                self.hidden = false;
            }
            return;
        }
        ui.block(r(0.0, 0.0, w, h), id("local-modal"));
        p.fill(r(0.0, 0.0, w, h), 0.0, rgba(0, 0.58));
        let b = r((w - 516.0) / 2.0, (h - 500.0) / 2.0, 516.0, 500.0);
        p.fill(b, 24.0, card());
        p.stroke(b, 24.0, 1.0, hair());
        let x = b.x + 20.0;
        if let Some(logo) = &g.logo {
            let at = r(x, b.y + 16.0, 34.0, 34.0);
            p.image(logo, at, at, 8.0, 1.0);
        }
        p.text(
            "Partager en local",
            r(x + 46.0, b.y + 12.0, 280.0, 42.0),
            22.0,
            700,
            Al::L,
            fg(),
        );
        let mut close = ui.icon_button(
            p,
            id("local-close"),
            r(b.right() - 52.0, b.y + 14.0, 34.0, 34.0),
            Ic::Close,
            soft(),
            false,
        ) || ui.key(0x1b, 0);
        if self.error {
            p.text(
                "Vérifie la connexion au réseau local et le pare-feu.",
                r(x, b.y + 180.0, 476.0, 60.0),
                15.0,
                500,
                Al::M,
                warn(),
            );
            if close {
                self.error = false
            }
            return;
        }
        if close {
            self.hidden = true;
            return;
        }
        if self.items.len() > 1
            && ui.button(
                p,
                id("local-next"),
                r(b.right() - 162.0, b.y + 14.0, 104.0, 34.0),
                None,
                "Suivant",
                Btn::Plain,
            )
        {
            self.items.rotate_right(1);
        }
        let Some(s) = self.items.last() else { return };
        let n = s.code.width();
        let k = (246 / (n + 8)) as f32;
        let width = (n + 8) as f32 * k;
        let qr = r(b.mid().0 - width / 2.0, b.y + 60.0, width, width);
        p.fill(qr, 6.0, white());
        for j in 0..n {
            for i in 0..n {
                if s.code[(i, j)] == qrcode::Color::Dark {
                    p.fill(
                        r(qr.x + (i + 4) as f32 * k, qr.y + (j + 4) as f32 * k, k, k),
                        0.0,
                        rgb(0),
                    );
                }
            }
        }
        let text = |y: f32| r(x, b.y + y, 476.0, 24.0);
        p.text(&s.name, text(310.0), 15.0, 600, Al::M, fg());
        p.text(
            &format!(
                "{} · {}",
                if crate::clips::is_video(PathBuf::from(&s.name).as_path()) {
                    "Vidéo"
                } else {
                    "Image"
                },
                sys::pretty_size(s.size)
            ),
            text(334.0),
            13.0,
            400,
            Al::M,
            soft(),
        );
        p.text(&s.url, text(358.0), 12.0, 400, Al::M, soft());
        let state = &s.status;
        let done = state.done.load(Ordering::Acquire);
        let expired = state.error.load(Ordering::Acquire);
        let msg = if done {
            "Fichier envoyé · vérifiez le téléphone".into()
        } else if expired {
            "Partage expiré".into()
        } else if state.opened.load(Ordering::Acquire) {
            format!(
                "Téléphone connecté · {} %",
                state.bytes.load(Ordering::Acquire) * 100 / s.size.max(1)
            )
        } else {
            "Scannez ce QR Code avec votre téléphone pour télécharger directement votre fichier."
                .into()
        };
        p.text(&msg, text(390.0), 12.0, 500, Al::M, accent());
        if !done
            && !expired
            && ui.button(
                p,
                id("local-copy"),
                r(x, b.y + 438.0, 218.0, 42.0),
                Some(Ic::Copy),
                "Copier le lien",
                Btn::Main,
            )
        {
            crate::clipboard::restore_text(hwnd, &s.url);
        }
        close |= ui.button(
            p,
            id("local-cancel"),
            r(x + 248.0, b.y + 438.0, 228.0, 42.0),
            None,
            if done || expired {
                "Fermer"
            } else {
                "Annuler le partage"
            },
            Btn::Plain,
        );
        if close {
            self.items.pop();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn request(url: &str) -> Vec<u8> {
        let (host, path) = url
            .strip_prefix("http://")
            .unwrap()
            .split_once('/')
            .unwrap();
        let mut stream = TcpStream::connect(host).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        write!(stream, "GET /{path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
        let mut out = Vec::new();
        stream.read_to_end(&mut out).unwrap();
        out
    }
    #[test]
    #[ignore = "Serveur temporaire pour les tests WebKit et Chromium"]
    fn mobile_browser_fixture() {
        let path = PathBuf::from(std::env::var_os("ZONSHOT_TEST_SHARE_FILE").unwrap());
        let share = start(path, Ipv4Addr::LOCALHOST).unwrap();
        println!("SHARE {}", share.url);
        let deadline = Instant::now() + Duration::from_secs(90);
        while Instant::now() < deadline && !share.status.done.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            share.status.done.load(Ordering::Acquire),
            "Aucun téléchargement reçu"
        );
        std::thread::sleep(Duration::from_secs(3));
    }
    #[test]
    fn resumed_ranges_do_not_report_early() {
        let s = Status::default();
        assert!(!s.delivered(9, 10, 10));
        assert!(!s.delivered(0, 4, 10));
        assert!(!s.delivered(2, 5, 10));
        assert_eq!(s.bytes.load(Ordering::Acquire), 6);
        assert!(s.delivered(5, 9, 10));
    }
    #[test]
    fn two_files_and_invalid_token() {
        let dir = std::env::temp_dir().join(format!("zonshot-qr-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let files = [dir.join("été & photo.png"), dir.join("b.mp4")];
        fs::write(&files[0], b"image").unwrap();
        fs::write(&files[1], b"video").unwrap();
        let a = start(files[0].clone(), Ipv4Addr::LOCALHOST).unwrap();
        let b = start(files[1].clone(), Ipv4Addr::LOCALHOST).unwrap();
        assert_ne!(a.url, b.url);
        assert!(request(&format!("{}bad", a.url)).starts_with(b"HTTP/1.1 404"));
        assert!(request(&b.url).windows(7).any(|w| w == b"Zonshot"));
        assert!(request(&format!("{}preview", a.url)).ends_with(b"image"));
        assert!(!a.status.done.load(Ordering::Acquire));
        assert!(request(&format!("{}download", b.url)).ends_with(b"video"));
        for _ in 0..5 {
            let response = request(&format!(
                "{}download/%C3%A9t%C3%A9%20%26%20photo.png",
                a.url
            ));
            let text = String::from_utf8_lossy(&response);
            assert!(text.contains("Content-Disposition: attachment"));
            assert!(text.contains("filename*=UTF-8''%C3%A9t%C3%A9%20%26%20photo.png"));
            assert!(response.ends_with(b"image"));
        }
        assert_eq!(range(Some("bytes=1-3"), 5), Some((1, 4)));
        assert_eq!(range(Some("bytes=-2"), 5), Some((3, 5)));
        assert_eq!(range(Some("bytes=5-"), 5), None);
        assert_eq!(a.status.bytes.load(Ordering::Acquire), 5);
        assert_eq!(b.status.bytes.load(Ordering::Acquire), 5);
        drop(a);
        drop(b);
        let c = start(files[0].clone(), Ipv4Addr::LOCALHOST).unwrap();
        let addr = c.url.split('/').nth(2).unwrap().to_string();
        drop(c);
        std::thread::sleep(Duration::from_millis(220));
        assert!(TcpStream::connect(addr).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
