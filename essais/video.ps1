# Essai de la vidéo sur un vrai Windows : vraie fenêtre, vrai moteur d'OBS, vrais fichiers MP4.
param([switch]$Images)
$ErrorActionPreference = 'Stop'
Add-Type -Namespace W -Name U -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
[DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, UIntPtr e);
[DllImport("user32.dll")] public static extern void keybd_event(byte k, byte s, uint f, UIntPtr e);
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
[DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int z, bool r);
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
[DllImport("user32.dll")] public static extern IntPtr SendMessageW(IntPtr h, uint m, IntPtr a, IntPtr b);
[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr a, IntPtr b);
'@
[void][W.U]::SetProcessDPIAware()
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
pip install -q imageio-ffmpeg 2>&1 | Out-Null
$ff = (python -c "import imageio_ffmpeg; print(imageio_ffmpeg.get_ffmpeg_exe())").Trim()
$exe = (Resolve-Path 'sortie/zonshot.exe').Path
$ini = "$env:APPDATA\Zonshot\config.ini"
$videos = Join-Path ([Environment]::GetFolderPath('MyVideos')) 'Zonshot'
$moteur = Join-Path $env:LOCALAPPDATA 'Zonshot\Moteur video'
New-Item -ItemType Directory -Force (Split-Path $ini), $videos | Out-Null
"Sons : " + ((Get-CimInstance Win32_SoundDevice).Name -join ', ')
function Clic($x, $y) {
    [void][W.U]::SetCursorPos($x, $y); Start-Sleep -Milliseconds 120
    [W.U]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); [W.U]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 300
}
function Touche([byte]$k) {
    [W.U]::keybd_event(0x11, 0, 0, [UIntPtr]::Zero); [W.U]::keybd_event($k, 0, 0, [UIntPtr]::Zero)
    [W.U]::keybd_event($k, 0, 2, [UIntPtr]::Zero); [W.U]::keybd_event(0x11, 0, 2, [UIntPtr]::Zero)
}
function Envoyer($f, $nom, $w = 640) {
    $i = [System.Drawing.Image]::FromFile($f); $s = New-Object System.Drawing.Bitmap $i, $w, ([int]($w * $i.Height / $i.Width)); $i.Dispose()
    $o = Join-Path $PWD "$nom.jpg"; $s.Save($o, [System.Drawing.Imaging.ImageFormat]::Jpeg)
    "IMG $nom " + [Convert]::ToBase64String([IO.File]::ReadAllBytes($o))
}
function Photo($nom) {
    if (-not $Images) { return }
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $m = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    [System.Drawing.Graphics]::FromImage($m).CopyFromScreen(0, 0, 0, 0, $m.Size)
    $f = Join-Path $PWD "$nom.png"; $m.Save($f); $m.Dispose(); Envoyer $f $nom 800
}
function Regler($texte) {
    "# Zonshot`nhotkey=0,119`ndir=$env:USERPROFILE\Pictures\Zonshot`nautostart=0`nstart_min=1`nwelcomed=1`n$texte" | Set-Content $ini
}
function Lancer([string[]]$a) {
    if ($a) { Start-Process $exe -ArgumentList $a } else { Start-Process $exe }
    Start-Sleep 5
}
function Quitter {
    $h = [W.U]::FindWindowW('ZonshotMain', [NullString]::Value)
    if ($h -ne [IntPtr]::Zero) { [void][W.U]::PostMessageW($h, 0x8000 + 31, [IntPtr]::Zero, [IntPtr]::Zero) }
    $fin = (Get-Date).AddSeconds(20)
    while ((Get-Process zonshot, Zonshot-video -ErrorAction SilentlyContinue) -and (Get-Date) -lt $fin) { Start-Sleep -Milliseconds 300 }
    $r = Get-Process zonshot, Zonshot-video -ErrorAction SilentlyContinue
    if ($r) { throw "encore ouvert après Quitter : $($r.Name -join ', ')" }
}
function Attendre($quoi, $secs, [scriptblock]$si) {
    $fin = (Get-Date).AddSeconds($secs)
    while (-not (& $si)) { if ((Get-Date) -gt $fin) { Journal; throw "$quoi : rien après $secs s" }; Start-Sleep -Milliseconds 200 }
}
function Journal { '--- journal'; Get-Content (Join-Path $moteur 'journal.txt') -ErrorAction SilentlyContinue | Select-Object -Last 120 }
function Moteur { [bool](Get-Process Zonshot-video -ErrorAction SilentlyContinue) }
function Dernier($filtre) { Get-ChildItem $videos -Filter $filtre -ErrorAction SilentlyContinue | Sort-Object CreationTime | Select-Object -Last 1 }
# Durée, dimensions, pistes et volume d'un MP4, lus par ffmpeg.
function Lire($f) {
    $t = (& $ff -hide_banner -i $f.FullName -map 0:a? -af volumedetect -f null - 2>&1 | Out-String)
    if ($t -notmatch 'Duration: (\d+):(\d+):([\d.]+)') { throw "$($f.Name) illisible : $t" }
    $s = [int]$Matches[1] * 3600 + [int]$Matches[2] * 60 + [double]$Matches[3]
    $v = ([regex]'Video: (\S+).*? (\d{3,}x\d{3,}).*? ([\d.]+) fps').Match($t)
    $son = ([regex]'max_volume: (\S+) dB').Match($t).Groups[1].Value
    [pscustomobject]@{ Nom = $f.Name; Secs = $s; Mo = [math]::Round($f.Length / 1MB, 2); Video = $v.Groups[1].Value; Taille = $v.Groups[2].Value; Ips = $v.Groups[3].Value; Pistes = ([regex]'Audio: aac').Matches($t).Count; Son = $son }
}
function Image($f, $nom, $a = 1) {
    if (-not $Images) { return }
    $o = Join-Path $PWD "$nom.png"; & $ff -v error -y -ss $a -i $f.FullName -frames:v 1 $o; Envoyer $o $nom
}
function Mesure($quoi) {
    foreach ($p in Get-Process zonshot, Zonshot-video -ErrorAction SilentlyContinue) {
        $c0 = $p.TotalProcessorTime; Start-Sleep 4; $p.Refresh()
        $prive = (Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter "IDProcess=$($p.Id)").WorkingSetPrivate
        "MES $quoi, $($p.Name) : $([math]::Round($prive / 1MB, 1)) Mo, $([math]::Round(($p.TotalProcessorTime - $c0).TotalMilliseconds / 40, 1)) % d'un coeur"
    }
}
# La vidéo envoyée en ligne : sommaire au début, mêmes images et même son que l'original.
function Web($f) {
    $e = Join-Path $PWD 'essai/Zonshot-essai.exe'
    if (-not (Test-Path $e)) { return 'pas de programme d''essai' }
    $o = Join-Path $PWD 'web.mp4'; Remove-Item $o -ErrorAction SilentlyContinue
    $p = Start-Process $e -ArgumentList '--web-essai', "`"$($f.FullName)`"", "`"$o`"" -PassThru -Wait
    if ($p.ExitCode -ne 0) { throw "$($f.Name) : pas préparée pour le web (code $($p.ExitCode))" }
    $t = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($o))
    if ($t.IndexOf('moov') -gt 4096) { throw 'le sommaire n''est pas au début' }
    $md5 = $f.FullName, $o | ForEach-Object { (& $ff -v error -i $_ -map 0 -f md5 - 2>&1 | Out-String).Trim() }
    if ($md5[0] -ne $md5[1] -or $md5[0] -notmatch '^MD5=') { throw "contenu différent : $md5" }
    "prête pour le web : $($f.Name)"
}
# Points du bleu des touches allumées, dans le coin bas droit. L'image peut être réduite par rapport à l'écran.
function Bleus($bmp) {
    $n = 0; $w = $bmp.Width; $h = $bmp.Height
    for ($y = [int]($h * 0.6); $y -lt $h; $y++) { for ($x = [int]($w * 0.6); $x -lt $w; $x++) {
        $c = $bmp.GetPixel($x, $y)
        if ([math]::Abs($c.R - 60) -lt 30 -and [math]::Abs($c.G - 120) -lt 30 -and $c.B -gt 215) { $n++ }
    } }
    $n
}
function Ecran {
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $m = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    [System.Drawing.Graphics]::FromImage($m).CopyFromScreen(0, 0, 0, 0, $m.Size); $m
}
function Visualiseur($f, $quoi, $a) {
    # Le départ de l'enregistrement varie : on garde l'image où les touches sont les plus allumées.
    $o = Join-Path $PWD 'touches.png'; $v = 0
    foreach ($t in 0..($a * 2)) {
        $q = Join-Path $PWD 'essai-touches.png'; Remove-Item $q -ErrorAction SilentlyContinue
        & $ff -v error -y -ss ($t / 2) -i $f.FullName -frames:v 1 $q
        if (-not (Test-Path $q)) { continue }
        $i = [System.Drawing.Bitmap]::FromFile($q); $n = Bleus $i; $i.Dispose()
        if ($n -ge $v) { $v = $n; Copy-Item $q $o -Force }
    }
    "MES $quoi : $v points bleus dans la vidéo, $script:vu à l'écran"
    if ($Images) { Envoyer $o "touches-$quoi" 900 }
    if ($v -lt 100) { Journal; throw "$quoi : le visualiseur n'est pas dans la vidéo" }
    if ($script:vu -gt $v / 4) { throw "$quoi : le visualiseur se voit à l'écran" }
}
# Un son continu, pour vérifier que le son du PC est enregistré.
$hz = 44100; $n = $hz * 2; $ms = New-Object IO.MemoryStream; $bw = New-Object IO.BinaryWriter $ms
$bw.Write([Text.Encoding]::ASCII.GetBytes('RIFF')); $bw.Write([int](36 + $n * 2)); $bw.Write([Text.Encoding]::ASCII.GetBytes('WAVEfmt ')); $bw.Write([int]16); $bw.Write([int16]1); $bw.Write([int16]1); $bw.Write([int]$hz); $bw.Write([int]($hz * 2)); $bw.Write([int16]2); $bw.Write([int16]16); $bw.Write([Text.Encoding]::ASCII.GetBytes('data')); $bw.Write([int]($n * 2))
for ($i = 0; $i -lt $n; $i++) { $bw.Write([int16](9000 * [math]::Sin(2 * [math]::PI * 440 * $i / $hz))) }
$ms.Position = 0; $bip = New-Object System.Media.SoundPlayer $ms
try { $bip.PlayLooping(); 'Son de test : joué' } catch { "Son de test : $($_.Exception.Message)" }

'=== 1. Installer le moteur depuis la fenêtre'
Regler "keyviz=2`nkeyviz_corner=3`nkeyviz_mouse=1"
Lancer
$h = [W.U]::FindWindowW('ZonshotUi', [NullString]::Value); [void][W.U]::MoveWindow($h, 0, 0, 1020, 720, $true); [void][W.U]::SetForegroundWindow($h); Start-Sleep 1
Clic 80 316; Start-Sleep 2; Photo '1-installer'
Clic 420 457
Attendre 'installation' 120 { (Test-Path "$moteur\*\pret.txt") }
Start-Sleep 3; Photo '2-pret'

'=== 2. Enregistrer avec le raccourci'
Touche 0x78; Attendre 'départ' 25 { Moteur }
Start-Sleep 3
# Touches W et Maj tenues : elles s'allument dans la vidéo, et rien ne paraît à l'écran.
[W.U]::keybd_event(0x57, 0x11, 0, [UIntPtr]::Zero); [W.U]::keybd_event(0x10, 0x2A, 0, [UIntPtr]::Zero); Start-Sleep 2
$m = Ecran; $vu = Bleus $m; $m.Dispose(); Photo '3-film'
Start-Sleep 4; [W.U]::keybd_event(0x57, 0x11, 2, [UIntPtr]::Zero); [W.U]::keybd_event(0x10, 0x2A, 2, [UIntPtr]::Zero)
Mesure 'enregistrement Léger'
Touche 0x78; Attendre 'fermeture du moteur' 15 { -not (Moteur) }
Start-Sleep 2; Photo '4-fini'
$f = Dernier 'Zonshot_2*.mp4'; if (-not $f) { Journal; throw 'aucune vidéo' }
Lire $f | Format-List | Out-String; Visualiseur $f 'film' 8; Web $f
Journal
Quitter

'=== 3. Replay permanent, micro et pistes séparées'
Regler "video_on=1`nvideo_preset=2`nvideo_replay=1`nvideo_games=0`nvideo_secs=15`nvideo_mic=1`nvideo_denoise=1`nvideo_tracks=1"
Lancer '--autostart'
Attendre 'replay' 25 { Moteur }
Start-Sleep 22; Mesure 'replay 15 s Qualité'
Touche 0x79; Attendre 'clip' 15 { Dernier 'Zonshot_clip_*.mp4' }
Start-Sleep 5; Photo '6-clip'
$c = Dernier 'Zonshot_clip_*.mp4'; $l = Lire $c; $l | Format-List | Out-String; Image $c '7-image-clip' 5
if ($l.Secs -lt 13 -or $l.Secs -gt 21) { throw "clip de $($l.Secs) s au lieu de 15" }
if ($l.Pistes -ne 3) { throw "$($l.Pistes) pistes au lieu de 3" }
Web $c
# Enregistrement pendant le replay : les deux partagent le même encodeur.
Touche 0x78; Start-Sleep 6; Mesure 'replay et enregistrement'; Touche 0x79; Start-Sleep 3; Touche 0x78; Start-Sleep 4
$f = Dernier 'Zonshot_2*.mp4'; Lire $f | Format-List | Out-String
if ((Get-ChildItem $videos -Filter 'Zonshot_clip_*').Count -lt 2) { throw 'pas de clip pendant un enregistrement' }
if (-not (Moteur)) { throw 'le replay devait continuer' }
Start-Sleep 30; Mesure 'replay après 1 min'

# Un réglage changé en cours de route relance le moteur tout seul.
$avant = (Get-Process Zonshot-video).Id
(Get-Content $ini) -replace 'video_secs=15', 'video_secs=30' -replace 'video_preset=2', 'video_preset=0' | Set-Content $ini
[void][W.U]::PostMessageW([W.U]::FindWindowW('ZonshotMain', [NullString]::Value), 0x8000 + 22, [IntPtr]::Zero, [IntPtr]::Zero)
Attendre 'nouveau départ' 25 { $p = Get-Process Zonshot-video -ErrorAction SilentlyContinue; $p -and $p.Id -ne $avant }
'réglage changé, moteur relancé'; Start-Sleep 4

'=== 4. Zonshot tué pendant un enregistrement : le fichier reste lisible'
Touche 0x78; Start-Sleep 5
Get-Process zonshot | Stop-Process -Force
Attendre 'arrêt du moteur' 15 { -not (Moteur) }
Lire (Dernier 'Zonshot_2*.mp4') | Format-List | Out-String
Journal

'=== 5. Replay seulement en plein écran'
Regler "video_on=1`nvideo_replay=1`nvideo_games=1"
Lancer '--autostart'; Start-Sleep 4
if (Moteur) { throw 'le moteur tourne sans programme en plein écran' }
$w = Start-Process powershell -PassThru -ArgumentList '-NoProfile', '-Command', "Add-Type -AssemblyName System.Windows.Forms; `$f = New-Object System.Windows.Forms.Form; `$f.FormBorderStyle = 'None'; `$f.WindowState = 'Maximized'; `$f.TopMost = `$true; `$f.BackColor = 'DarkGreen'; [void]`$f.ShowDialog()"
Attendre 'replay en plein écran' 25 { Moteur }; 'plein écran vu, moteur lancé'
Stop-Process $w -Force
Attendre 'arrêt après le plein écran' 75 { -not (Moteur) }; 'plein écran fermé, moteur fermé'
Mesure 'repos, vidéo activée'
Quitter

'=== 5b. La carte en haut à gauche, devant un programme en plein écran, notifications coupées'
# Sans cette variable, la carte est invisible pour toute capture : c'est voulu.
$env:ZONSHOT_PHOTO = '1'
Regler "video_on=1`nvideo_replay=1`nvideo_games=0`nnotify=2`nvideo_preset=4"
Lancer '--autostart'; Attendre 'replay' 25 { Moteur }; Start-Sleep 5
$w = Start-Process powershell -PassThru -ArgumentList '-NoProfile', '-Command', "Add-Type -AssemblyName System.Windows.Forms; `$f = New-Object System.Windows.Forms.Form; `$f.FormBorderStyle = 'None'; `$f.WindowState = 'Maximized'; `$f.TopMost = `$true; `$f.BackColor = 'DarkGreen'; [void]`$f.ShowDialog()"
Start-Sleep 5
function Carte($quoi) {
    # Points qui ne sont plus le vert du faux jeu, dans le coin haut gauche.
    $m = Ecran; $n = 0
    for ($y = 25; $y -lt 105; $y += 2) { for ($x = 25; $x -lt 390; $x += 2) { $c = $m.GetPixel($x, $y); if ([math]::Abs($c.G - 100) -gt 12 -or $c.R -gt 12) { $n++ } } }
    $m.Dispose(); Photo "carte-$quoi"; "MES carte $quoi : $n points sur 7300"
    if ($n -lt 6500) { Journal; throw "la carte $quoi ne se voit pas" }
}
function Sans($quoi) { Start-Sleep 9; $m = Ecran; $c = $m.GetPixel(200, 60); $m.Dispose(); if ([math]::Abs($c.G - 100) -gt 12) { throw "la carte $quoi ne part pas" } }
Touche 0x79; Start-Sleep 4; Carte 'clip'; Sans 'clip'
Touche 0x78; Start-Sleep 2; Carte 'debut'; Sans 'debut'; Touche 0x78; Start-Sleep 5; Carte 'video'
Stop-Process $w -Force
$l = Lire (Dernier 'Zonshot_2*.mp4'); $l | Format-List | Out-String
if ($l.Taille -notmatch 'x1440$') { throw "1440p demandé, $($l.Taille) obtenu" }
Quitter; $env:ZONSHOT_PHOTO = $null
Regler "video_on=1`nvideo_preset=5"; Lancer; Touche 0x78; Attendre 'départ 4K' 25 { Moteur }; Start-Sleep 8; Touche 0x78; Attendre 'fin 4K' 30 { -not (Moteur) }; Start-Sleep 2
$l = Lire (Dernier 'Zonshot_2*.mp4'); $l | Format-List | Out-String
if ($l.Taille -notmatch 'x2160$') { throw "4K demandée, $($l.Taille) obtenu" }
Quitter

'=== 6. Moteur coupé pour être supprimé'
Regler "video_on=1`nvideo_replay=1`nvideo_games=0"
Lancer '--autostart'; Attendre 'replay' 25 { Moteur }; Start-Sleep 3
$h = [W.U]::FindWindowW('ZonshotMain', [NullString]::Value)
Attendre 'moteur coupé' 12 { [W.U]::SendMessageW($h, 0x8000 + 41, [IntPtr]2, [IntPtr]::Zero) -eq [IntPtr]1 }
Start-Sleep 5; if (Moteur) { throw 'le moteur est revenu' }
Remove-Item $moteur -Recurse -Force; 'moteur supprimé'
[void][W.U]::SendMessageW($h, 0x8000 + 41, [IntPtr]3, [IntPtr]::Zero)
Quitter
'Tout est bon.'
