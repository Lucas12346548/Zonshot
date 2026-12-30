# Essai de toutes les fonctions sur un vrai Windows, à la souris et au clavier. Chaque essai est indépendant :
# un échec est noté, la suite continue, et tout est redit à la fin.
param([switch]$Images)
$ErrorActionPreference = 'Stop'
Add-Type -Namespace W -Name T -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
[DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, UIntPtr e);
[DllImport("user32.dll")] public static extern void keybd_event(byte k, byte s, uint f, UIntPtr e);
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
[DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int z, bool r);
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr a, IntPtr b);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr h);
[DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
'@
[void][W.T]::SetProcessDPIAware()
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
pip install -q pillow qrcode imageio-ffmpeg 2>&1 | Out-Null
$ff = (python -c "import imageio_ffmpeg; print(imageio_ffmpeg.get_ffmpeg_exe())").Trim()
$exe = (Resolve-Path 'sortie/zonshot.exe').Path
$ini = "$env:APPDATA\Zonshot\config.ini"
$dir = Join-Path ([Environment]::GetFolderPath('MyPictures')) 'ZonshotTout'
Get-Process zonshot* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
Remove-Item $dir, "$env:APPDATA\Zonshot" -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force (Split-Path $ini), $dir | Out-Null
# ffmpeg à sa place : sinon le convertisseur demande l'accord dans une fenêtre.
$place = Join-Path "$env:LOCALAPPDATA\Zonshot\ffmpeg" (Select-String -Path src/ffmpeg.rs -Pattern 'VERSION: &str = "([^"]+)"').Matches[0].Groups[1].Value
New-Item -ItemType Directory -Force $place | Out-Null; Copy-Item $ff "$place\ffmpeg.exe"
$rates = New-Object System.Collections.Generic.List[string]
$bons = 0

function Photo($nom) {
    if (-not $Images) { return }
    $m = New-Object System.Drawing.Bitmap 1024, 768
    [System.Drawing.Graphics]::FromImage($m).CopyFromScreen(0, 0, 0, 0, $m.Size)
    $s = New-Object System.Drawing.Bitmap $m, 820, 615
    $o = Join-Path $PWD "$nom.jpg"; $s.Save($o, [System.Drawing.Imaging.ImageFormat]::Jpeg); $m.Dispose(); $s.Dispose()
    "IMG $nom " + [Convert]::ToBase64String([IO.File]::ReadAllBytes($o)) | Out-Host
}
function Souris($x, $y) { [void][W.T]::SetCursorPos($x, $y); Start-Sleep -Milliseconds 120 }
function Bouton($bas, $haut) { [W.T]::mouse_event($bas, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 70; [W.T]::mouse_event($haut, 0, 0, 0, [UIntPtr]::Zero) }
function Clic($x, $y) { Souris $x $y; Bouton 2 4; Start-Sleep -Milliseconds 500 }
function Droit($x, $y) { Souris $x $y; Bouton 8 16; Start-Sleep -Milliseconds 600 }
function Glisser($x, $y, $a, $b) {
    Souris $x $y; [W.T]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 100
    1..10 | ForEach-Object { [void][W.T]::SetCursorPos($x + ($a - $x) * $_ / 10, $y + ($b - $y) * $_ / 10); Start-Sleep -Milliseconds 30 }
    [W.T]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 500
}
function Touche([byte]$k, [switch]$Ctrl) {
    if ($Ctrl) { [W.T]::keybd_event(0x11, 0, 0, [UIntPtr]::Zero) }
    [W.T]::keybd_event($k, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 40; [W.T]::keybd_event($k, 0, 2, [UIntPtr]::Zero)
    if ($Ctrl) { [W.T]::keybd_event(0x11, 0, 2, [UIntPtr]::Zero) }
    Start-Sleep -Milliseconds 500
}
function Fenetre { [W.T]::FindWindowW('ZonshotUi', [NullString]::Value) }
function Ouvrir {
    if ((Fenetre) -eq [IntPtr]::Zero -or -not [W.T]::IsWindowVisible((Fenetre))) { Start-Process $exe; Start-Sleep 4 }
    $h = Fenetre; [void][W.T]::MoveWindow($h, 0, 0, 1020, 720, $true); [void][W.T]::SetForegroundWindow($h); Start-Sleep -Milliseconds 600
}
function Attendre($secs, [scriptblock]$si) {
    $fin = (Get-Date).AddSeconds($secs)
    while (-not (& $si)) { if ((Get-Date) -gt $fin) { throw "rien après $secs s : $si" }; Start-Sleep -Milliseconds 250 }
}
function Vrai($ok, $quoi) { if (-not $ok) { throw $quoi } }
function Fichiers($f = '*') { @(Get-ChildItem $dir -File -Filter $f | Sort-Object LastWriteTime) }
function Vivant { Vrai ((Get-Process zonshot -ErrorAction SilentlyContinue).Count -ge 1) 'Zonshot est fermé' }
function Essai($nom, [scriptblock]$quoi) {
    try { & $quoi; Vivant; $script:bons++; "BON  $nom" }
    catch { $script:rates.Add("$nom : $_"); "RATE $nom : $_"; Photo "rate-$($nom -replace '[^a-zA-Z0-9]', '-')"; Touche 0x1B; Touche 0x1B }
}
function Regle($cle) { (Get-Content $ini | Where-Object { $_ -like "$cle=*" }) -replace "^$cle=", '' }

@"
from PIL import Image, ImageDraw
import sys, os, time, qrcode
d = sys.argv[1]
for i in range(6):
    im = Image.new('RGB', (1280, 720), (30 * i + 40, 90, 200 - 25 * i)); ImageDraw.Draw(im).ellipse((300, 100, 900, 600), fill=(240, 200, 60))
    im.save(os.path.join(d, f'Photo {i}.png')); time.sleep(.05)
qrcode.make('bonjour qr').get_image().convert('RGB').resize((260, 260)).save('qr.png')
"@ | Set-Content fab.py
python fab.py $dir
"# Zonshot`nhotkey=0,119`nread_key=0,120`ngif_key=2,119`ndir=$dir`nautostart=0`nstart_min=0`nwelcomed=1`nnotify=0`nanims=1" | Set-Content $ini
Start-Process $exe; Start-Sleep 6; Ouvrir

'=== pages'
$pages = [ordered]@{ accueil = 146; galerie = 180; favoris = 214; epinglees = 248; liens = 282; videos = 316; statistiques = 350; youtube = 540; corbeille = 574; apparence = 608; parametres = 642 }
foreach ($p in $pages.GetEnumerator()) { Essai "page $($p.Key)" { Ouvrir; Clic 90 $p.Value; Start-Sleep 1; Photo "p-$($p.Key)" } }
Essai 'page guide' { Clic 75 676; Start-Sleep 1; Photo 'p-guide' }
Essai 'page a propos' { Clic 175 676; Start-Sleep 1; Photo 'p-apropos' }

'=== capture'
Essai 'capture F8' {
    $n = (Fichiers '*.png').Count; [System.Windows.Forms.Clipboard]::Clear()
    Touche 0x77; Start-Sleep 1; Photo 'c-selection'; Glisser 300 200 700 500
    Attendre 10 { (Fichiers '*.png').Count -eq $n + 1 }; Start-Sleep 1
    $i = [System.Drawing.Image]::FromFile((Fichiers '*.png')[-1].FullName); $t = "$($i.Width)x$($i.Height)"; $i.Dispose()
    Vrai ($t -match '^(399|400|401)x(299|300|301)$') "taille $t"
    Vrai ([System.Windows.Forms.Clipboard]::ContainsImage()) 'pas copiée'
}
Essai 'capture annulee' { $n = (Fichiers).Count; Touche 0x77; Start-Sleep 1; Touche 0x1B; Start-Sleep 2; Vrai ((Fichiers).Count -eq $n) 'un fichier est apparu' }
@'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$f = New-Object System.Windows.Forms.Form -Property @{ StartPosition = 'Manual'; Left = 0; Top = 0; Width = 1000; Height = 560; BackColor = 'White'; TopMost = $true }
$l = New-Object System.Windows.Forms.Label -Property @{ Text = "Window capture works great`nSecond line of the text"; Font = (New-Object System.Drawing.Font 'Segoe UI', 28); AutoSize = $true; Left = 40; Top = 160; ForeColor = 'Black' }
$q = New-Object System.Windows.Forms.PictureBox -Property @{ Image = [System.Drawing.Image]::FromFile("$PWD\qr.png"); SizeMode = 'AutoSize'; Left = 680; Top = 120 }
$b = New-Object System.Windows.Forms.Panel -Property @{ BackColor = 'Red'; Width = 60; Height = 60; Left = 0; Top = 340 }
$t = New-Object System.Windows.Forms.Timer -Property @{ Interval = 40 }; $t.Add_Tick({ $b.Left = ($b.Left + 12) % 900 }); $t.Start()
$f.Controls.AddRange(@($l, $q, $b)); [void]$f.ShowDialog()
'@ | Set-Content texte.ps1
$fen = Start-Process pwsh -ArgumentList '-File', 'texte.ps1' -PassThru; Start-Sleep 5
Photo 't-fenetre'
Essai 'gif' {
    Touche 0x77 -Ctrl; Start-Sleep 1; Glisser 100 330 700 480; Start-Sleep 3; Photo 'c-gif'; Touche 0x77 -Ctrl
    Attendre 20 { (Fichiers '*.gif').Count -eq 1 }; Start-Sleep 1
    $i = [System.Drawing.Image]::FromFile((Fichiers '*.gif')[0].FullName); $n = $i.GetFrameCount([System.Drawing.Imaging.FrameDimension]::Time); $i.Dispose()
    "MES gif : $n images"; Vrai ($n -ge 15) "GIF de $n image"
}

'=== texte à l''écran'
Essai 'lire le texte' {
    [System.Windows.Forms.Clipboard]::Clear(); Touche 0x78; Start-Sleep 5; Photo 'o-lu'
    Glisser 45 235 990 285; Photo 'o-choisi'
    Touche 0x43 -Ctrl; Start-Sleep 1; $t = [System.Windows.Forms.Clipboard]::GetText(); "MES texte lu : $t"
    Vrai (($t -replace '\r', '').Trim() -eq "Window capture works great`nSecond line of the text") "copié : $t"
}
Essai 'fermer la lecture' { Touche 0x1B; Touche 0x1B; Start-Sleep 1; Photo 'o-ferme' }
Essai 'qr code' {
    [System.Windows.Forms.Clipboard]::Clear(); Touche 0x78; Start-Sleep 5; Clic 818 280; Start-Sleep 1
    $t = [System.Windows.Forms.Clipboard]::GetText(); "MES qr : $t"; Vrai ($t -eq 'bonjour qr') "lu : $t"
}
$fen | Stop-Process -Force -ErrorAction SilentlyContinue; Start-Sleep 1

'=== galerie'
Essai 'ouvrir une image' { Ouvrir; Clic 90 180; Start-Sleep 1; Touche 0x27; Touche 0x0D; Start-Sleep 1; Photo 'g-visionneuse'; Touche 0x27; Touche 0x1B }
Essai 'favori' { Clic 90 180; Touche 0x27; Touche 0x44 -Ctrl; Clic 90 214; Start-Sleep 1; Photo 'g-favori' }
Essai 'recherche' { Clic 90 180; Touche 0x46 -Ctrl; [System.Windows.Forms.SendKeys]::SendWait('Photo 3'); Start-Sleep 1; Photo 'g-recherche'; Touche 0x1B; Touche 0x1B }
Essai 'menu clic droit' { Clic 90 180; Start-Sleep 1; Droit 370 330; Photo 'g-menu'; Touche 0x1B }
Essai 'copier' { [System.Windows.Forms.Clipboard]::Clear(); Clic 90 180; Touche 0x27; Touche 0x43 -Ctrl; Start-Sleep 1; Vrai ([System.Windows.Forms.Clipboard]::ContainsImage()) 'rien de copié' }
Essai 'corbeille' {
    Clic 90 180; $n = (Fichiers).Count; Touche 0x27; Touche 0x2E; Start-Sleep 1; Photo 'g-supprime'
    Attendre 5 { (Fichiers).Count -eq $n - 1 }
    Clic 90 574; Start-Sleep 1; Photo 'g-corbeille'
}

'=== éditeur'
Essai 'editeur' {
    Ouvrir; Clic 90 180; Touche 0x46 -Ctrl; [System.Windows.Forms.SendKeys]::SendWait('Photo 4'); Start-Sleep 1
    Clic 370 330; Start-Sleep 1; Photo 'e-visionneuse'; Touche 0x45 -Ctrl; Start-Sleep 2; Photo 'e-ouvert'; $n = (Fichiers).Count
    $y = 235
    foreach ($k in 0x46, 0x52, 0x45, 0x44, 0x53, 0x42, 0x4E) { Touche $k; Glisser 300 $y 560 ($y + 28); $y += 38 }
    Photo 'e-dessins'; Touche 0x54; Clic 340 480; [System.Windows.Forms.SendKeys]::SendWait('Salut'); Start-Sleep -Milliseconds 400
    Photo 'e-texte'; Touche 0x1B; Touche 0x5A -Ctrl; Touche 0x59 -Ctrl; Photo 'e-retabli'
    Touche 0x53 -Ctrl; Start-Sleep 1; Photo 'e-menu'; Touche 0x28; Touche 0x0D; Start-Sleep 3; Photo 'e-enregistre'
    Vrai ((Regle notes_seen) -ne '') 'réglages perdus'
    Vrai ((Fichiers).Count -eq $n + 1) "$n fichiers avant, $((Fichiers).Count) après"
}
Essai 'recadrer et quitter sans enregistrer' {
    Ouvrir; Touche 0x1B; Touche 0x1B; Clic 90 180; Start-Sleep 1; Clic 370 330; Start-Sleep 1; Touche 0x45 -Ctrl; Start-Sleep 2
    Touche 0x43; Glisser 300 260 520 460; Photo 'e-recadre'; Touche 0x0D; Photo 'e-recadre2'; Touche 0x1B; Start-Sleep 1; Photo 'e-quitter'; Touche 0x0D; Touche 0x1B
}

'=== réglages'
Essai 'theme' { Ouvrir; $a = Regle theme; Clic 90 608; Start-Sleep 1; Clic 650 230; Start-Sleep 1; Photo 'r-theme'; "MES thème : $a puis $(Regle theme)"; Vrai ((Regle theme) -ne $a) 'le thème ne change pas'; Clic 420 230 }
Essai 'reglages de la video' { Ouvrir; Clic 90 642; Start-Sleep 1; Clic 940 40; Start-Sleep 1; Photo 'r-video' }
Essai 'reduire' { Ouvrir; Clic 901 23; Start-Sleep 1; [void][W.T]::ShowWindow((Fenetre), 9); Start-Sleep 1; Ouvrir }
Essai 'fenetre agrandie' { Clic 941 23; Start-Sleep 1; Photo 'r-agrandie'; Vrai ([W.T]::IsZoomed((Fenetre))) 'pas agrandie'; Clic 90 180; [void][W.T]::ShowWindow((Fenetre), 9); Start-Sleep 1; Ouvrir }

'=== menu près de l''horloge'
Essai 'menu horloge' {
    $c = [W.T]::FindWindowW('ZonshotMain', [NullString]::Value); Vrai ($c -ne [IntPtr]::Zero) 'pas de gardien'
    Souris 700 400; [void][W.T]::PostMessageW($c, 0x8002, [IntPtr]::Zero, [IntPtr]0x205); Start-Sleep 2; Photo 'h-menu'; Touche 0x1B
}

'=== historique du presse-papiers'
$pp = "$env:LOCALAPPDATA\Zonshot\Presse-papiers"
$cb = [System.Windows.Forms.Clipboard]
function Combi([byte[]]$k) {
    foreach ($x in $k) { [W.T]::keybd_event($x, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 40 }
    [array]::Reverse($k); foreach ($x in $k) { [W.T]::keybd_event($x, 0, 2, [UIntPtr]::Zero) }; Start-Sleep -Milliseconds 300
}
function Liste { if (Test-Path "$pp\liste.dat") { (Get-Item "$pp\liste.dat").LastWriteTimeUtc.Ticks } else { 0 } }
function Images { @(Get-ChildItem $pp -Filter *.zpp -ErrorAction SilentlyContinue).Count }
function Copie([scriptblock]$quoi) { $a = Liste; & $quoi; Attendre 8 { (Liste) -ne $a }; Start-Sleep -Milliseconds 300 }
function Dessin($r, $g, $b, $w = 320, $h = 200) { $m = New-Object System.Drawing.Bitmap $w, $h; [System.Drawing.Graphics]::FromImage($m).Clear([System.Drawing.Color]::FromArgb($r, $g, $b)); $m }
function Chercher($mot) { Combi 0x5B, 0x12, 0x56; Start-Sleep 3; [System.Windows.Forms.SendKeys]::SendWait($mot); Start-Sleep 1 }
Essai 'copies gardees, fenetre fermee' {
    Get-Process zonshot* | Stop-Process -Force; Start-Sleep 1; Remove-Item $pp -Recurse -Force -ErrorAction SilentlyContinue
    Start-Process $exe -ArgumentList '--autostart'; Start-Sleep 3
    Copie { $cb::SetText("Bonjour depuis un autre programme`r`navec deux lignes et un accent : été") }
    Copie { $cb::SetImage((Dessin 200 30 40)) }
    Copie { $cb::SetText('https://github.com/Lucas12346548/Zonshot') }
    Vrai ((Images) -eq 1) "images gardées : $(Images)"
    $b = [IO.File]::ReadAllBytes("$pp\liste.dat"); Vrai (-not [Text.Encoding]::UTF8.GetString($b).Contains('Bonjour')) 'lisible sur le disque'
}
Essai 'recopier un texte au clavier' {
    Chercher 'accent deux'; Photo 'pp-cherche'; Touche 0x0D; Start-Sleep 2
    Vrai ($cb::GetText() -eq "Bonjour depuis un autre programme`r`navec deux lignes et un accent : été") "reçu : $($cb::GetText())"
    Photo 'pp-copie'
}
Essai 'recopier une image apres redemarrage' {
    Get-Process zonshot* | Stop-Process -Force; Start-Sleep 1; $cb::Clear(); Start-Process $exe -ArgumentList '--autostart'; Start-Sleep 3
    Ouvrir; Clic 90 506; Start-Sleep 2; Photo 'pp-page'; Clic 841 314; Start-Sleep 2
    Vrai ($cb::ContainsImage()) 'pas d''image'; $i = $cb::GetImage(); $p = $i.GetPixel(10, 10)
    Vrai ($i.Width -eq 320 -and $i.Height -eq 200 -and $p.R -eq 200 -and $p.G -eq 30 -and $p.B -eq 40) "image $($i.Width) x $($i.Height), $p"
}
Essai 'doublon et copies privees' {
    Copie { $cb::SetImage((Dessin 10 200 40)) }; $n = Images
    $cb::SetImage((Dessin 10 200 40)); Start-Sleep 2; Vrai ((Images) -eq $n) 'le doublon a été gardé'
    $a = Liste
    $d = New-Object System.Windows.Forms.DataObject; $d.SetText('ceci est prive'); $d.SetData('ExcludeClipboardContentFromMonitorProcessing', $true); $cb::SetDataObject($d, $true); Start-Sleep 2
    Vrai ((Liste) -eq $a) 'copie privée gardée'
    $d = New-Object System.Windows.Forms.DataObject; $d.SetText('ceci aussi'); $d.SetData('CanIncludeInClipboardHistory', (New-Object IO.MemoryStream (, [byte[]](0, 0, 0, 0)))); $cb::SetDataObject($d, $true); Start-Sleep 2
    Vrai ((Liste) -eq $a) 'copie interdite d''historique gardée'
    $cb::SetText('Tr0ub4dor&3x!'); Start-Sleep 2; Vrai ((Liste) -eq $a) 'mot de passe gardé'
    Copie { $cb::SetText('ceci est normal') }
}
Essai 'pause' {
    Ouvrir; Clic 90 180; Clic 90 506; Clic 822 133; Start-Sleep 1; Photo 'pp-pause'; $a = Liste
    $cb::SetText('pendant la pause'); Start-Sleep 2; Vrai ((Liste) -eq $a) 'gardé pendant la pause'
    Clic 822 133; Start-Sleep 1; Copie { $cb::SetText('apres la pause') }; Start-Sleep 1; Photo 'pp-reprise'
}
Essai 'epingler, supprimer, vider' {
    $n = Images; Ouvrir; Clic 90 180; Clic 90 506; Start-Sleep 1
    Copie { Clic 920 230 }; Photo 'pp-epingle'
    Copie { Clic 958 314 }; Copie { Clic 958 314 }; Start-Sleep 1; Vrai ((Images) -lt $n) 'le fichier de l''image est resté'
    Clic 939 133; Start-Sleep 1; Photo 'pp-vider'; Copie { Touche 0x0D }; Start-Sleep 1; Photo 'pp-vide'; Vrai ((Images) -eq 0) 'il reste des images'
}
Essai 'reglages du presse-papiers' { Clic 928 75; Start-Sleep 1; Photo 'pp-reglages' }
Essai 'leger' {
    $g = Get-Process zonshot | Sort-Object StartTime | Select-Object -First 1; $a = $g.TotalProcessorTime.TotalMilliseconds
    Start-Sleep 10; $g.Refresh(); $repos = $g.TotalProcessorTime.TotalMilliseconds - $a; $a = $g.TotalProcessorTime.TotalMilliseconds
    1..40 | ForEach-Object { $cb::SetText("copie numero $_ " + 'mot ' * 200); Start-Sleep -Milliseconds 250 }
    Start-Sleep 1; $g.Refresh(); $texte = ($g.TotalProcessorTime.TotalMilliseconds - $a) / 40; $a = $g.TotalProcessorTime.TotalMilliseconds
    1..5 | ForEach-Object { $cb::SetImage((Dessin (40 * $_) 90 9 3840 2160)); Start-Sleep 2 }
    $g.Refresh(); $img = ($g.TotalProcessorTime.TotalMilliseconds - $a) / 5
    "MES gardien : au repos $repos ms de processeur en 10 s, $([math]::Round($texte, 1)) ms par texte, $([math]::Round($img)) ms par image 4K, $([math]::Round($g.PrivateMemorySize64 / 1MB, 1)) Mo"
    Vrai ($repos -lt 100) 'il travaille au repos'
}
Essai 'Win + V' {
    Ouvrir; Clic 90 180; Clic 90 506; Clic 928 75; Start-Sleep 1; Clic 904 277; Start-Sleep 1; Photo 'pp-winv'; Touche 0x0D; Start-Sleep 1
    $r = (Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced').DisabledHotkeys
    Vrai ($r -eq 'V' -and (Regle hist_key) -eq '8,86') "registre : $r, réglage : $(Regle hist_key)"; Photo 'pp-winv2'
    Get-Process zonshot*, explorer | Stop-Process -Force; Start-Sleep 6; if (-not (Get-Process explorer -ErrorAction SilentlyContinue)) { Start-Process explorer }; Start-Sleep 6
    Start-Process $exe -ArgumentList '--autostart'; Start-Sleep 3; Combi 0x5B, 0x56; Start-Sleep 4; Photo 'pp-winv3'
    Vrai ((Fenetre) -ne [IntPtr]::Zero -and [W.T]::IsWindowVisible((Fenetre))) 'Win + V n''ouvre pas Zonshot'
    Ouvrir; Clic 928 75; Start-Sleep 1; Clic 924 277; Start-Sleep 1
    $r = (Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced').DisabledHotkeys
    Vrai (-not $r) "pas rendu : $r"
}

'=== YouTube, depuis la page'
$yt = Join-Path ([Environment]::GetFolderPath('MyVideos')) 'YouTube'
Essai 'telecharger de YouTube' {
    Ouvrir; Clic 90 540; [System.Windows.Forms.Clipboard]::SetText('https://www.youtube.com/watch?v=jNQXAC9IVRw&list=PL1'); Start-Sleep 1
    Clic 950 160; Start-Sleep 1; Photo 'y-lien'; Clic 900 290; Start-Sleep 3; Photo 'y-en-cours'
    $fin = (Get-Date).AddSeconds(150)
    while (-not (Get-ChildItem $yt -Filter *.mp4 -ErrorAction SilentlyContinue) -and (Get-Process yt-dlp -ErrorAction SilentlyContinue) -and (Get-Date) -lt $fin) { Start-Sleep 1 }
    Start-Sleep 4; Photo 'y-fini'
    $f = Get-ChildItem $yt -Filter *.mp4 -ErrorAction SilentlyContinue
    "MES YouTube : $(if ($f) { $f.Name + ', ' + $f.Length + ' octets' } else { 'aucun fichier, voir la photo : YouTube bloque souvent ces serveurs' })"
}

'=== convertisseur du clic droit'
$c = New-Item -ItemType Directory -Force (Join-Path $PWD 'conv')
& $ff -v error -y -f lavfi -i 'testsrc=d=2:s=320x240:r=15' -f lavfi -i 'sine=d=2' -pix_fmt yuv420p -c:a aac "$c\v.mp4"
& $ff -v error -y -f lavfi -i 'sine=d=2' "$c\s.mp3"; Copy-Item "$dir\Photo 0.png" "$c\i.png"
foreach ($e in @('i.png', 'jpg', 'webp', 'bmp', 'gif'), @('v.mp4', 'mkv', 'webm', 'gif', 'mp3', 'wav'), @('s.mp3', 'wav', 'ogg', 'flac', 'm4a')) {
    foreach ($x in $e[1..9]) {
        Essai "convertir $($e[0]) en $x" {
            $o = "$c\$([IO.Path]::GetFileNameWithoutExtension($e[0])).$x"; Remove-Item $o -ErrorAction SilentlyContinue
            Start-Process $exe -ArgumentList '--convertir', $x, "`"$c\$($e[0])`"" -Wait
            Vrai (Test-Path $o) 'pas de fichier'; $t = (& $ff -hide_banner -i $o 2>&1 | Out-String); Vrai ($t -match 'Stream #0') "illisible : $t"
        }
    }
}

Essai 'relancer Zonshot' { Start-Process $exe; Start-Sleep 3; Vrai ([W.T]::IsWindowVisible((Fenetre))) 'la fenêtre ne revient pas' }
Essai 'fermer la fenetre' { Ouvrir; Clic 981 23; Start-Sleep 14; Vrai ((Fenetre) -eq [IntPtr]::Zero -or -not [W.T]::IsWindowVisible((Fenetre))) 'toujours là' }
Essai 'capture fenetre fermee' { $n = (Fichiers '*.png').Count; Touche 0x77; Start-Sleep 1; Glisser 100 100 400 300; Attendre 12 { (Fichiers '*.png').Count -eq $n + 1 } }
Get-Process zonshot* | Stop-Process -Force
"=== $bons bons, $($rates.Count) ratés"
$rates
if ($rates.Count) { throw "$($rates.Count) essais ratés" }
exit 0
