//! Lecteur de texte à l'écran. Une touche fige l'écran, le moteur OCR de
//! Windows lit tout le texte, rqrr repère les QR codes. On glisse pour
//! sélectionner, une barre propose copier, rechercher, ouvrir, lire à voix
//! haute. Les liens sont soulignés en bleu et cliquables, un QR ouvre son lien.
//!
//! Tout est local : capture GDI, OCR Windows.Media.Ocr, QR rqrr, voix SAPI.
//! Seule la recherche web ouvre le navigateur.
use crate::capture::Dib;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Foundation::Rect as FRect;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::Speech::{ISpVoice, SpVoice, SPF_ASYNC, SPF_PURGEBEFORESPEAK};
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

type R = (i32, i32, i32, i32); // x0, y0, x1, y1

struct Line {
    r: R,
    text: String,
    link: bool,
    /// Les mots, de gauche à droite : la sélection s'arrête au mot près.
    words: Vec<(R, String)>,
}
struct Qr {
    r: R,
    text: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Copy,
    Google,
    Youtube,
    Open,
    Speak,
}

impl Act {
    fn label(self) -> &'static str {
        match self {
            Act::Copy => "Copier",
            Act::Google => "Google",
            Act::Youtube => "YouTube",
            Act::Open => "Ouvrir",
            Act::Speak => "Lire",
        }
    }
}

unsafe fn menu_font() -> HFONT {
    CreateFontW(18, 0, 0, 0, FW_SEMIBOLD.0 as i32, 0, 0, 0,
        DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS,
        ANTIALIASED_QUALITY, (FF_DONTCARE.0 | VARIABLE_PITCH.0) as u32, w!("Segoe UI"))
}

unsafe fn rounded(hdc: HDC, area: R, radius: i32, color: COLORREF) {
    let brush = CreateSolidBrush(color);
    let old_brush = SelectObject(hdc, brush.into());
    let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
    let _ = RoundRect(hdc, area.0, area.1, area.2 + 1, area.3 + 1, radius, radius);
    SelectObject(hdc, old_pen);
    SelectObject(hdc, old_brush);
    let _ = DeleteObject(brush.into());
}

struct Ov {
    dib: Dib,
    w: i32,
    h: i32,
    lines: Vec<Line>,
    qrs: Vec<Qr>,
    menu: bool,
    drag: bool,
    a: (i32, i32),
    b: (i32, i32),
    text: String,
    acts: Vec<Act>,
    bar: R,
    btns: Vec<R>,
    hover: i32,
    flash: Option<Instant>,
    note: String,
    hint: String,
    voice: Option<ISpVoice>,
}

static BUSY: AtomicBool = AtomicBool::new(false);

/// Lance la lecture d'écran sur un thread à part : l'OCR et la fenêtre ne
/// bloquent pas le gardien.
pub fn run() {
    if BUSY.swap(true, Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(|| {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let _ = inner();
            CoUninitialize();
        }
        BUSY.store(false, Ordering::Relaxed);
    });
}

unsafe fn inner() -> Option<()> {
    let (ox, oy, w, h, dib) = grab()?;
    let res = ocr(dib.pixels(), w, h);
    let ocr_ok = res.is_ok();
    let lines = res.unwrap_or_default();
    let qrs = qr(dib.pixels(), w as usize, h as usize);
    // Les cadres et soulignés sont gravés une fois dans le fond : le rendu
    // pendant la sélection n'est plus qu'une recopie, aucun recalcul.
    decorate(&dib, &lines, &qrs);
    // Toujours afficher l'overlay : si rien n'est trouvé, on dit pourquoi
    // plutôt que de laisser la touche sans effet.
    let hint = if lines.is_empty() && qrs.is_empty() {
        if ocr_ok {
            "Aucun texte détecté à l'écran. Échap pour fermer.".to_string()
        } else {
            "OCR indisponible. Installe un pack de langue dans Windows (Paramètres, Heure et langue, Langue). Échap pour fermer.".to_string()
        }
    } else {
        String::new()
    };

    let inst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
    let class = w!("ZonshotOCR");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(proc),
        hInstance: inst,
        hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
        lpszClassName: class,
        ..Default::default()
    };
    RegisterClassW(&wc);

    let ov = Box::into_raw(Box::new(Ov {
        dib,
        w,
        h,
        lines,
        qrs,
        menu: false,
        drag: false,
        a: (0, 0),
        b: (0, 0),
        text: String::new(),
        acts: Vec::new(),
        bar: (0, 0, 0, 0),
        btns: Vec::new(),
        hover: -1,
        flash: None,
        note: String::new(),
        hint,
        voice: None,
    }));

    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        class,
        w!("Zonshot"),
        WS_POPUP,
        ox,
        oy,
        w,
        h,
        None,
        None,
        Some(inst),
        Some(ov as *const _),
    )
    .ok()?;

    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);

    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    Some(())
}

/// L'écran sous le curseur, figé dans un DIB.
unsafe fn grab() -> Option<(i32, i32, i32, i32, Dib)> {
    let mut p = POINT::default();
    let _ = GetCursorPos(&mut p);
    let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(mon, &mut mi).as_bool() {
        return None;
    }
    let m = mi.rcMonitor;
    let (w, h) = (m.right - m.left, m.bottom - m.top);
    if w <= 0 || h <= 0 {
        return None;
    }
    let dc = GetDC(None);
    let dib = Dib::new(dc, w, h);
    let got = dib
        .as_ref()
        .is_some_and(|d| BitBlt(d.dc, 0, 0, w, h, Some(dc), m.left, m.top, SRCCOPY | CAPTUREBLT).is_ok());
    ReleaseDC(None, dc);
    let dib = dib.filter(|_| got)?;
    Some((m.left, m.top, w, h, dib))
}

/// OCR via le moteur de Windows. Les pixels sont du BGRA de haut en bas.
unsafe fn ocr(px: &[u32], w: i32, h: i32) -> windows::core::Result<Vec<Line>> {
    let mut bytes = Vec::with_capacity(px.len() * 4);
    for &v in px {
        bytes.push((v & 0xFF) as u8);
        bytes.push(((v >> 8) & 0xFF) as u8);
        bytes.push(((v >> 16) & 0xFF) as u8);
        bytes.push(0xFF);
    }
    let dw = DataWriter::new()?;
    dw.WriteBytes(&bytes)?;
    let buf = dw.DetachBuffer()?;
    let bmp = SoftwareBitmap::CreateCopyFromBuffer(&buf, BitmapPixelFormat::Bgra8, w, h)?;
    let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
    let op = engine.RecognizeAsync(&bmp)?;
    // Attente bloquante : on est sur un thread MTA dédié.
    loop {
        match op.Status()?.0 {
            1 => break,                                                     // Completed
            0 => std::thread::sleep(std::time::Duration::from_millis(5)),   // Started
            _ => return Ok(Vec::new()),                                     // Canceled ou Error
        }
    }
    let res = op.GetResults()?;
    let mut out = Vec::new();
    for line in &res.Lines()? {
        let text = line.Text()?.to_string();
        if text.trim().is_empty() {
            continue;
        }
        let mut words = Vec::new();
        for word in &line.Words()? {
            let b: FRect = word.BoundingRect()?;
            words.push(((b.X as i32, b.Y as i32, (b.X + b.Width) as i32, (b.Y + b.Height) as i32), word.Text()?.to_string()));
        }
        if let Some(r) = words.iter().map(|w| w.0).reduce(join) {
            let link = is_url(&text) || is_mail(&text);
            out.push(Line { r, text, link, words });
        }
    }
    reading_order(&mut out);
    Ok(out)
}

/// QR codes via rqrr, en niveaux de gris.
fn qr(px: &[u32], w: usize, h: usize) -> Vec<Qr> {
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let mut gray = vec![0u8; w * h];
    for (i, &v) in px.iter().enumerate() {
        let r = ((v >> 16) & 0xFF) as u32;
        let g = ((v >> 8) & 0xFF) as u32;
        let b = (v & 0xFF) as u32;
        gray[i] = ((r * 54 + g * 183 + b * 19) >> 8) as u8;
    }
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| gray[y * w + x]);
    let mut out = Vec::new();
    for grid in img.detect_grids() {
        if let Ok((_, content)) = grid.decode() {
            let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
            for p in grid.bounds {
                x0 = x0.min(p.x);
                y0 = y0.min(p.y);
                x1 = x1.max(p.x);
                y1 = y1.max(p.y);
            }
            out.push(Qr { r: (x0, y0, x1, y1), text: content });
        }
    }
    out
}

// --- logique pure, testée ---

fn is_url(s: &str) -> bool {
    let s = s.trim();
    let l = s.to_ascii_lowercase();
    (l.starts_with("http://") || l.starts_with("https://") || l.starts_with("www."))
        && !s.contains(' ')
        && s.contains('.')
}

fn is_mail(s: &str) -> bool {
    let s = s.trim();
    if s.contains(' ') {
        return false;
    }
    match s.split_once('@') {
        Some((a, b)) => !a.is_empty() && b.contains('.') && !b.ends_with('.'),
        None => false,
    }
}

/// Pourcent-encodage pour une requête web.
fn enc(s: &str) -> String {
    let mut o = String::new();
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => o.push(b as char),
            _ => o.push_str(&format!("%{b:02X}")),
        }
    }
    o
}

fn inside(r: R, x: i32, y: i32) -> bool {
    x >= r.0 && x < r.2 && y >= r.1 && y < r.3
}

fn join(a: R, b: R) -> R {
    (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))
}

/// Windows ne rend pas toujours les lignes dans l'ordre. On les range de haut
/// en bas, puis de gauche à droite pour celles qui sont à la même hauteur.
fn reading_order(v: &mut Vec<Line>) {
    let mid = |l: &Line| (l.r.1 + l.r.3) / 2;
    v.sort_by_key(mid);
    let mut i = 0;
    while i < v.len() {
        let (y, half) = (mid(&v[i]), (v[i].r.3 - v[i].r.1) / 2);
        let n = v[i..].iter().take_while(|l| mid(l) - y <= half).count().max(1);
        v[i..i + n].sort_by_key(|l| l.r.0);
        i += n;
    }
}

/// Le rectangle le plus proche d'un point. La hauteur compte plus que la largeur :
/// lâcher loin à droite d'une ligne prend cette ligne, pas un texte plus bas.
fn nearest<'a>(rs: impl Iterator<Item = &'a R>, x: i32, y: i32) -> Option<usize> {
    let d = |r: &R| {
        let dx = (r.0 - x).max(x - r.2).max(0) as i64;
        let dy = (r.1 - y).max(y - r.3).max(0) as i64;
        dx + dy * 8
    };
    rs.enumerate().min_by_key(|(_, r)| d(r)).map(|(i, _)| i)
}

/// Un clic doit viser un mot proche. Sur le fond vide, on ne sélectionne rien.
fn word_at(lines: &[Line], x: i32, y: i32) -> Option<(usize, usize)> {
    let l = nearest(lines.iter().map(|l| &l.r), x, y)?;
    let w = nearest(lines[l].words.iter().map(|w| &w.0), x, y)?;
    let r = lines[l].words[w].0;
    let dx = (r.0 - x).max(x - r.2).max(0);
    let dy = (r.1 - y).max(y - r.3).max(0);
    (dx <= 8 && dy <= 8).then_some((l, w))
}

/// Ce que prend la sélection entre `a` et `b`, comme dans un texte : du mot
/// sous le premier point au mot sous le deuxième, ligne par ligne. Les lignes
/// d'une autre colonne (un menu à côté, par exemple) ne sont pas prises.
fn selection(lines: &[Line], a: (i32, i32), b: (i32, i32)) -> Vec<(R, String)> {
    let at = |p: (i32, i32)| {
        let l = nearest(lines.iter().map(|l| &l.r), p.0, p.1)?;
        Some((l, nearest(lines[l].words.iter().map(|w| &w.0), p.0, p.1)?))
    };
    let (Some(p), Some(q)) = (at(a), at(b)) else { return Vec::new() };
    let (s, e) = (p.min(q), p.max(q));
    let span = join(lines[s.0].r, lines[e.0].r);
    (s.0..=e.0)
        .filter(|&i| i == s.0 || i == e.0 || lines[i].r.0 < span.2 && span.0 < lines[i].r.2)
        .filter_map(|i| {
            let w = &lines[i].words;
            let from = if i == s.0 { s.1 } else { 0 };
            let to = if i == e.0 { e.1 } else { w.len() - 1 };
            let w = &w[from..=to];
            let text = w.iter().map(|w| w.1.as_str()).collect::<Vec<_>>().join(" ");
            Some((w.iter().map(|w| w.0).reduce(join)?, text))
        })
        .collect()
}

/// La cible web d'une action sur un texte.
fn target(act: Act, text: &str) -> String {
    match act {
        Act::Google => format!("https://www.google.com/search?q={}", enc(text)),
        Act::Youtube => format!("https://www.youtube.com/results?search_query={}", enc(text)),
        Act::Open => {
            let t = text.trim();
            if is_mail(t) && !is_url(t) {
                format!("mailto:{t}")
            } else if t.to_ascii_lowercase().starts_with("www.") {
                format!("https://{t}")
            } else {
                t.to_string()
            }
        }
        _ => String::new(),
    }
}

// --- fenêtre ---

fn ovptr(h: HWND) -> *mut Ov {
    unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) as *mut Ov }
}

fn lo(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32)
}

impl Ov {
    /// Prépare la barre d'actions sous la sélection (ou au-dessus si pas de place).
    unsafe fn build_menu(&mut self, hwnd: HWND) {
        let took = selection(&self.lines, self.a, self.b);
        self.text = took.iter().map(|t| t.1.as_str()).collect::<Vec<_>>().join("\n");
        let sel = took.iter().map(|t| t.0).reduce(join).unwrap_or_default();
        if self.text.trim().is_empty() {
            self.menu = false;
            let _ = InvalidateRect(Some(hwnd), None, true);
            return;
        }
        let one = self.text.lines().count() == 1;
        self.acts = vec![Act::Copy, Act::Google, Act::Youtube, Act::Speak];
        if one && (is_url(&self.text) || is_mail(&self.text)) {
            self.acts.insert(1, Act::Open);
        }

        let dc = GetDC(Some(hwnd));
        let face = menu_font();
        let old = SelectObject(dc, face.into());
        let (pad, gap, bh) = (18, 7, 46);
        let mut widths = Vec::new();
        let mut total = gap;
        for a in &self.acts {
            let wide: Vec<u16> = a.label().encode_utf16().collect();
            let mut sz = SIZE::default();
            let _ = GetTextExtentPoint32W(dc, &wide, &mut sz);
            let bw = sz.cx + pad * 2;
            widths.push(bw);
            total += bw + gap;
        }
        SelectObject(dc, old);
        let _ = DeleteObject(face.into());
        ReleaseDC(Some(hwnd), dc);

        let cx = ((sel.0 + sel.2) / 2).clamp(total / 2 + 4, self.w - total / 2 - 4);
        let mut bx = cx - total / 2;
        let by = if sel.1 - bh - 10 >= 0 {
            sel.1 - bh - 10
        } else {
            (sel.3 + 10).min(self.h - bh - 4)
        };
        self.bar = (bx, by, bx + total, by + bh);
        self.btns.clear();
        bx += gap;
        for bw in widths {
            self.btns.push((bx, by + 5, bx + bw, by + bh - 5));
            bx += bw + gap;
        }
        self.menu = true;
        self.hover = -1;
        let _ = InvalidateRect(Some(hwnd), None, true);
    }

    unsafe fn do_act(&mut self, i: usize, hwnd: HWND) {
        let Some(&act) = self.acts.get(i) else { return };
        match act {
            Act::Copy => {
                crate::clipboard::set_text(hwnd, &self.text);
                self.note = "Copié".into();
                self.flash = Some(Instant::now());
                let _ = SetTimer(Some(hwnd), 1, 450, None);
                self.menu = false;
                let _ = InvalidateRect(Some(hwnd), None, true);
            }
            Act::Speak => {
                self.speak(&self.text.clone());
                self.note = "Lecture".into();
                self.flash = Some(Instant::now());
                self.menu = false;
                let _ = InvalidateRect(Some(hwnd), None, true);
            }
            Act::Google | Act::Youtube | Act::Open => {
                open_url(hwnd, &target(act, &self.text));
                let _ = DestroyWindow(hwnd);
            }
        }
    }

    unsafe fn speak(&mut self, text: &str) {
        if self.voice.is_none() {
            self.voice = CoCreateInstance(&SpVoice, None, CLSCTX_ALL).ok();
        }
        if let Some(v) = &self.voice {
            let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
            let _ = v.Speak(PCWSTR(wide.as_ptr()), (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0) as u32, None);
        }
    }

    /// Un clic sur un QR l'ouvre. Un texte ordinaire est sélectionné au relâchement.
    unsafe fn click(&mut self, x: i32, y: i32, hwnd: HWND) -> bool {
        for q in &self.qrs {
            if inside(q.r, x, y) {
                let t = q.text.clone();
                if is_url(&t) {
                    open_url(hwnd, &t);
                } else {
                    crate::clipboard::set_text(hwnd, &t);
                }
                let _ = DestroyWindow(hwnd);
                return true;
            }
        }
        false
    }

    unsafe fn paint(&self, hwnd: HWND) {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        // Fond déjà décoré (cadres, liens, QR) : simple recopie.
        let _ = BitBlt(hdc, 0, 0, self.w, self.h, Some(self.dib.dc), 0, 0, SRCCOPY);

        // Surlignage de la sélection : chaque ligne prise, de l'ancre au point
        // courant, en bleu translucide. Comme quand on sélectionne du texte.
        if self.drag || self.menu {
            let took = selection(&self.lines, self.a, self.b);
            if !took.is_empty() {
                let src = CreateCompatibleDC(Some(hdc));
                let bmp = CreateCompatibleBitmap(hdc, 1, 1);
                let old = SelectObject(src, bmp.into());
                SetPixel(src, 0, 0, COLORREF(0x00E0_8A3A)); // bleu sélection (BGR)
                let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 104, AlphaFormat: 0 };
                for (r, _) in &took {
                    let _ = AlphaBlend(hdc, r.0 - 2, r.1 - 1, (r.2 - r.0) + 4, (r.3 - r.1) + 2, src, 0, 0, 1, 1, bf);
                }
                SelectObject(src, old);
                let _ = DeleteObject(bmp.into());
                let _ = DeleteDC(src);
            }
        }

        // Barre d'actions.
        if self.menu {
            rounded(hdc, self.bar, 22, COLORREF(0x0029_1A10));
            let face = menu_font();
            let font = SelectObject(hdc, face.into());
            SetBkMode(hdc, TRANSPARENT);
            for (i, b) in self.btns.iter().enumerate() {
                if self.acts[i] == Act::Copy || i as i32 == self.hover {
                    rounded(hdc, *b, 16, if self.acts[i] == Act::Copy { COLORREF(0x00C9_B719) } else { COLORREF(0x0043_3021) });
                }
                SetTextColor(hdc, if self.acts[i] == Act::Copy { COLORREF(0x0020_150A) } else { COLORREF(0x00F8_F3E8) });
                let wide: Vec<u16> = self.acts[i].label().encode_utf16().collect();
                let mut sz = SIZE::default();
                let _ = GetTextExtentPoint32W(hdc, &wide, &mut sz);
                let tx = b.0 + (b.2 - b.0 - sz.cx) / 2;
                let ty = b.1 + (b.3 - b.1 - sz.cy) / 2;
                let _ = TextOutW(hdc, tx, ty, &wide);
            }
            SelectObject(hdc, font);
            let _ = DeleteObject(face.into());
        }

        // Message central quand il n'y a rien à lire.
        if !self.hint.is_empty() {
            let font = SelectObject(hdc, GetStockObject(DEFAULT_GUI_FONT));
            SetBkMode(hdc, TRANSPARENT);
            let wide: Vec<u16> = self.hint.encode_utf16().collect();
            let mut sz = SIZE::default();
            let _ = GetTextExtentPoint32W(hdc, &wide, &mut sz);
            let tx = (self.w - sz.cx) / 2;
            let ty = self.h / 2;
            let bg = CreateSolidBrush(COLORREF(0x0022_2222));
            let rc = RECT { left: tx - 16, top: ty - 12, right: tx + sz.cx + 16, bottom: ty + sz.cy + 12 };
            FillRect(hdc, &rc, bg);
            let _ = DeleteObject(bg.into());
            SetTextColor(hdc, COLORREF(0x00FF_FFFF));
            let _ = TextOutW(hdc, tx, ty, &wide);
            SelectObject(hdc, font);
        }

        // Confirmation brève.
        if self.flash.is_some() {
            let font = SelectObject(hdc, GetStockObject(DEFAULT_GUI_FONT));
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COLORREF(0x0000_C800));
            let wide: Vec<u16> = self.note.encode_utf16().collect();
            let _ = TextOutW(hdc, 20, 20, &wide);
            SelectObject(hdc, font);
        }

        let _ = EndPaint(hwnd, &ps);
    }
}

/// Grave une fois pour toutes les cadres des lignes, les soulignés bleus des
/// liens et les cadres verts des QR dans l'image de fond.
unsafe fn decorate(d: &Dib, lines: &[Line], qrs: &[Qr]) {
    // Pas de cadre autour de chaque ligne : on sélectionne comme du texte. On
    // souligne seulement les liens en bleu et on encadre les QR en vert.
    let blue = CreatePen(PS_SOLID, 2, COLORREF(0x00E0_7A14));
    let green = CreatePen(PS_SOLID, 3, COLORREF(0x0000_C800));
    let oldb = SelectObject(d.dc, GetStockObject(NULL_BRUSH));
    let oldp = SelectObject(d.dc, blue.into());
    for l in lines {
        if l.link {
            let _ = MoveToEx(d.dc, l.r.0, l.r.3, None);
            let _ = LineTo(d.dc, l.r.2, l.r.3);
        }
    }
    SelectObject(d.dc, green.into());
    for q in qrs {
        let _ = Rectangle(d.dc, q.r.0, q.r.1, q.r.2, q.r.3);
    }
    SelectObject(d.dc, oldp);
    SelectObject(d.dc, oldb);
    let _ = DeleteObject(blue.into());
    let _ = DeleteObject(green.into());
}

unsafe fn open_url(hwnd: HWND, url: &str) {
    if url.is_empty() {
        return;
    }
    let u: Vec<u16> = url.encode_utf16().chain([0]).collect();
    let verb: Vec<u16> = "open".encode_utf16().chain([0]).collect();
    ShellExecuteW(
        Some(hwnd),
        PCWSTR(verb.as_ptr()),
        PCWSTR(u.as_ptr()),
        PCWSTR::null(),
        PCWSTR::null(),
        SW_SHOWNORMAL,
    );
}

extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_CREATE => {
                let cs = lp.0 as *const CREATESTRUCTW;
                SetWindowLongPtrW(h, GWLP_USERDATA, (*cs).lpCreateParams as isize);
                LRESULT(0)
            }
            WM_PAINT => {
                if let Some(o) = ovptr(h).as_ref() {
                    o.paint(h);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                if let Some(o) = ovptr(h).as_mut() {
                    let (x, y) = lo(lp);
                    if o.menu {
                        if let Some(i) = o.btns.iter().position(|b| inside(*b, x, y)) {
                            o.do_act(i, h);
                        } else if !inside(o.bar, x, y) {
                            o.menu = false;
                            let _ = InvalidateRect(Some(h), None, true);
                        }
                        return LRESULT(0);
                    }
                    if o.click(x, y, h) {
                        return LRESULT(0);
                    }
                    o.drag = true;
                    o.a = (x, y);
                    o.b = (x, y);
                    SetCapture(h);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                if let Some(o) = ovptr(h).as_mut() {
                    let (x, y) = lo(lp);
                    if o.drag {
                        o.b = (x, y);
                        let _ = InvalidateRect(Some(h), None, false);
                    } else if o.menu {
                        let hov = o.btns.iter().position(|b| inside(*b, x, y)).map(|i| i as i32).unwrap_or(-1);
                        if hov != o.hover {
                            o.hover = hov;
                            let _ = InvalidateRect(Some(h), None, false);
                        }
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if let Some(o) = ovptr(h).as_mut() {
                    if o.drag {
                        o.drag = false;
                        let _ = ReleaseCapture();
                        o.b = lo(lp);
                        // Un vrai glissement, pas un simple clic.
                        if (o.b.0 - o.a.0).abs() > 4 || (o.b.1 - o.a.1).abs() > 4 {
                            o.build_menu(h);
                        } else if let Some((l, w)) = word_at(&o.lines, o.b.0, o.b.1) {
                            let r = o.lines[l].words[w].0;
                            let mid = (r.1 + r.3) / 2;
                            o.a = (r.0 + 1, mid);
                            o.b = (r.2 - 1, mid);
                            o.build_menu(h);
                        }
                    }
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let _ = DestroyWindow(h);
                LRESULT(0)
            }
            // Ctrl + C copie la sélection, Ctrl + A prend tout le texte.
            WM_KEYDOWN if GetKeyState(0x11) < 0 && matches!(wp.0, 0x41 | 0x43) => {
                if let Some(o) = ovptr(h).as_mut() {
                    if wp.0 == 0x41 {
                        (o.a, o.b) = ((0, 0), (o.w, o.h));
                        o.build_menu(h);
                    } else if o.menu {
                        o.do_act(0, h);
                    }
                }
                LRESULT(0)
            }
            WM_KEYDOWN if wp.0 as u32 == 0x1B => {
                if let Some(o) = ovptr(h).as_mut() {
                    if o.menu {
                        o.menu = false;
                        let _ = InvalidateRect(Some(h), None, true);
                        return LRESULT(0);
                    }
                }
                let _ = DestroyWindow(h);
                LRESULT(0)
            }
            WM_TIMER => {
                let _ = KillTimer(Some(h), 1);
                let _ = DestroyWindow(h);
                LRESULT(0)
            }
            WM_DESTROY => {
                let p = ovptr(h);
                if !p.is_null() {
                    drop(Box::from_raw(p));
                    SetWindowLongPtrW(h, GWLP_USERDATA, 0);
                }
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Une ligne dont les mots se partagent la largeur.
    fn line(r: R, t: &str) -> Line {
        let n = t.split(' ').count() as i32;
        let w = (r.2 - r.0) / n;
        let words = t.split(' ').enumerate().map(|(i, m)| ((r.0 + i as i32 * w, r.1, r.0 + (i as i32 + 1) * w - 4, r.3), m.to_string())).collect();
        Line { r, text: t.into(), link: is_url(t) || is_mail(t), words }
    }

    fn pick(l: &[Line], a: (i32, i32), b: (i32, i32)) -> String {
        selection(l, a, b).into_iter().map(|t| t.1).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn clic_sur_un_mot_sans_selection_lointaine() {
        let l = page();
        let (row, word) = word_at(&l, 320, 20).unwrap();
        assert_eq!(l[row].words[word].1, "deux");
        assert_eq!(word_at(&l, 600, 400), None);
    }

    // Deux lignes de texte et un menu à gauche, données dans le désordre.
    fn page() -> Vec<Line> {
        let mut v = vec![
            line((200, 70, 500, 90), "la fin ici"),
            line((200, 10, 500, 30), "un deux trois"),
            line((10, 41, 90, 61), "Menu"),
            line((200, 40, 500, 60), "quatre cinq six"),
        ];
        reading_order(&mut v);
        v
    }

    #[test]
    fn selection_au_mot_pres() {
        let l = page();
        // Un seul mot, puis deux, puis d'un bout à l'autre sur trois lignes.
        assert_eq!(pick(&l, (320, 20), (340, 20)), "deux");
        assert_eq!(pick(&l, (320, 20), (480, 20)), "deux trois");
        assert_eq!(pick(&l, (320, 20), (220, 80)), "deux trois\nquatre cinq six\nla");
        // À l'envers : pareil.
        assert_eq!(pick(&l, (220, 80), (320, 20)), "deux trois\nquatre cinq six\nla");
    }

    #[test]
    fn ordre_de_lecture() {
        let v: Vec<_> = page().into_iter().map(|l| l.text).collect();
        assert_eq!(v, ["un deux trois", "Menu", "quatre cinq six", "la fin ici"]);
        assert!(selection(&[], (0, 0), (9, 9)).is_empty());
    }

    #[test]
    fn surlignage_partiel() {
        // La première ligne commence au mot choisi, pas au bord.
        let s = selection(&page(), (320, 20), (220, 80));
        assert_eq!(s[0].0 .0, 300);
        assert_eq!(s[1].0 .0, 200);
    }

    #[test]
    fn liens_et_mails() {
        assert!(is_url("https://example.com"));
        assert!(is_url("www.site.fr"));
        assert!(!is_url("juste du texte"));
        assert!(!is_url("https://a b.com"));
        assert!(is_mail("salut@mail.com"));
        assert!(!is_mail("salut@mail"));
        assert!(!is_mail("deux mots@x.com"));
    }

    #[test]
    fn encodage() {
        assert_eq!(enc("a b&c"), "a%20b%26c");
        assert_eq!(enc("deja-ok_."), "deja-ok_.");
    }

    #[test]
    fn cibles() {
        assert_eq!(target(Act::Google, "chat noir"), "https://www.google.com/search?q=chat%20noir");
        assert_eq!(target(Act::Youtube, "lofi"), "https://www.youtube.com/results?search_query=lofi");
        assert_eq!(target(Act::Open, "www.rust-lang.org"), "https://www.rust-lang.org");
        assert_eq!(target(Act::Open, "bob@x.com"), "mailto:bob@x.com");
    }

    #[test]
    fn encodage_accents() {
        // Le texte français doit être encodé octet par octet en UTF-8.
        assert_eq!(enc("café"), "caf%C3%A9");
        assert_eq!(enc("l'été"), "l%27%C3%A9t%C3%A9");
        assert_eq!(target(Act::Google, "où ça"), "https://www.google.com/search?q=o%C3%B9%20%C3%A7a");
    }

    #[test]
    fn mails_bords() {
        assert!(is_mail("a@b.co"));
        assert!(!is_mail("a@b.")); // finit par un point
        assert!(!is_mail("@b.com")); // pas de partie locale
        assert!(!is_mail("a@bcom")); // pas de point dans le domaine
    }

    #[test]
    fn lacher_loin_a_droite_reste_sur_la_ligne() {
        let r = [(40, 200, 540, 235), (40, 250, 420, 285), (690, 610, 880, 640)];
        assert_eq!(nearest(r.iter(), 990, 275), Some(1));
        assert_eq!(nearest(r.iter(), 990, 215), Some(0));
        assert_eq!(nearest(r.iter(), 700, 600), Some(2));
    }

    #[test]
    fn clic_dans_cadre() {
        let r = (10, 10, 50, 30);
        assert!(inside(r, 10, 10));
        assert!(inside(r, 49, 29));
        assert!(!inside(r, 50, 30)); // bords exclusifs en bas-droite
        assert!(!inside(r, 9, 20));
    }

    #[test]
    fn ouvrir_garde_https() {
        // Un lien déjà complet n'est pas modifié.
        assert_eq!(target(Act::Open, "https://rust-lang.org/fr"), "https://rust-lang.org/fr");
    }
}
