# Essai Windows du montage : clics réels, import natif, aperçu et export.
$ErrorActionPreference = 'Stop'
Add-Type -Namespace MultiTest -Name Win -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
[DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h,int x,int y,int w,int z,bool r);
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
[DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
[DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h,ref POINT p);
[DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h,out RECT r);
[DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
[DllImport("user32.dll")] public static extern void mouse_event(uint f,uint x,uint y,int d,UIntPtr e);
[DllImport("user32.dll")] public static extern void keybd_event(byte k,byte s,uint f,UIntPtr e);
public struct POINT { public int X,Y; }
public struct RECT { public int L,T,R,B; }
'@
[void][MultiTest.Win]::SetProcessDPIAware()
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$zero = [UIntPtr]::Zero
$dir = Join-Path ([IO.Path]::GetTempPath()) ('zonshot-multi-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force $dir | Out-Null
$root = Join-Path $env:LOCALAPPDATA 'Zonshot\Montages'
$trace = Join-Path $dir 'etat.json'
$src = Join-Path $dir 'source.mp4'
$image = Join-Path $dir 'image.png'
$sound = Join-Path $dir 'son.wav'
$process = $null
function Attendre($nom, $sec, [scriptblock]$condition) {
    $limite = (Get-Date).AddSeconds($sec)
    do {
        try { if (& $condition) { Write-Output "OK $nom"; return } } catch {}
        Start-Sleep -Milliseconds 300
    } while ((Get-Date) -lt $limite)
    if (Test-Path $trace) { Get-Content $trace -Raw | Write-Output }
    throw "Délai dépassé : $nom"
}
function Etat { Get-Content -LiteralPath $trace -Raw | ConvertFrom-Json }
function Clic([double]$x, [double]$y) {
    $pt = New-Object MultiTest.Win+POINT
    $pt.X = [int]($x * $scale); $pt.Y = [int]($y * $scale)
    [void][MultiTest.Win]::ClientToScreen($ui, [ref]$pt)
    [void][MultiTest.Win]::SetCursorPos($pt.X, $pt.Y)
    Start-Sleep -Milliseconds 100
    [MultiTest.Win]::mouse_event(2,0,0,0,$zero)
    Start-Sleep -Milliseconds 80
    [MultiTest.Win]::mouse_event(4,0,0,0,$zero)
    Start-Sleep -Milliseconds 450
}
function Touche([byte]$k) {
    [MultiTest.Win]::keybd_event($k,0,0,$zero)
    [MultiTest.Win]::keybd_event($k,0,2,$zero)
    Start-Sleep -Milliseconds 250
}
function Coller($texte) {
    [System.Windows.Forms.Clipboard]::SetText($texte)
    [MultiTest.Win]::keybd_event(0x11,0,0,$zero)
    Touche 0x56
    [MultiTest.Win]::keybd_event(0x11,0,2,$zero)
}
function Remplacer($texte) {
    [MultiTest.Win]::keybd_event(0x11,0,0,$zero)
    Touche 0x41
    [MultiTest.Win]::keybd_event(0x11,0,2,$zero)
    Coller $texte
}
function Glisser([double]$x, [double]$y, [double]$dx, [double]$dy = 0) {
    $pt = New-Object MultiTest.Win+POINT
    $pt.X = [int]($x * $scale); $pt.Y = [int]($y * $scale)
    [void][MultiTest.Win]::ClientToScreen($ui,[ref]$pt)
    [void][MultiTest.Win]::SetCursorPos($pt.X,$pt.Y)
    Start-Sleep -Milliseconds 150
    [MultiTest.Win]::mouse_event(2,0,0,0,$zero)
    Start-Sleep -Milliseconds 150
    foreach ($n in 1..12) {
        [void][MultiTest.Win]::SetCursorPos(($pt.X + [int]($dx * $scale * $n / 12)),($pt.Y + [int]($dy * $scale * $n / 12)))
        Start-Sleep -Milliseconds 35
    }
    [MultiTest.Win]::mouse_event(4,0,0,0,$zero)
    Start-Sleep -Milliseconds 500
}
function Molette([double]$x, [double]$y, [int]$sens) {
    $pt = New-Object MultiTest.Win+POINT
    $pt.X = [int]($x * $scale); $pt.Y = [int]($y * $scale)
    [void][MultiTest.Win]::ClientToScreen($ui,[ref]$pt)
    [void][MultiTest.Win]::SetCursorPos($pt.X,$pt.Y)
    Start-Sleep -Milliseconds 150
    foreach ($n in 1..3) {
        [MultiTest.Win]::mouse_event(0x800,0,0,(120 * $sens),$zero)
        Start-Sleep -Milliseconds 150
    }
}
try {
    python -m pip install -q pillow imageio-ffmpeg
    if ($LASTEXITCODE) { throw 'Installation des outils de test impossible' }
    $ff = (python -c "import imageio_ffmpeg; print(imageio_ffmpeg.get_ffmpeg_exe())").Trim()
    & $ff -v error -y -f lavfi -i 'testsrc2=s=640x360:r=30:d=6' -f lavfi -i 'sine=440:d=6' -c:v libx264 -pix_fmt yuv420p -c:a aac $src
    if ($LASTEXITCODE) { throw 'Création vidéo impossible' }
    & $ff -v error -y -f lavfi -i 'color=c=blue:s=320x180' -frames:v 1 -threads 1 $image
    if ($LASTEXITCODE) { throw 'Création image impossible' }
    & $ff -v error -y -f lavfi -i 'sine=880:d=5' $sound
    if ($LASTEXITCODE) { throw 'Création audio impossible' }
    $local = Join-Path $env:LOCALAPPDATA 'Zonshot'
    $ffdir = Join-Path $local 'ffmpeg\7.1'
    New-Item -ItemType Directory -Force $ffdir | Out-Null
    Copy-Item -LiteralPath $ff -Destination (Join-Path $ffdir 'ffmpeg.exe') -Force
    Copy-Item -LiteralPath 'moteur/libmpv-2.dll' -Destination (Join-Path $local 'libmpv-2.dll') -Force
    $env:ZONSHOT_MULTITRACK_ESSAI = $src
    $env:ZONSHOT_MULTITRACK_TRACE = $trace
    $process = Start-Process (Resolve-Path 'essai/Zonshot-essai.exe').Path -PassThru
    Attendre 'fenêtre et montage initial' 60 {
        $script:ui = [MultiTest.Win]::FindWindowW('ZonshotUi', [NullString]::Value)
        $ui -ne [IntPtr]::Zero -and (Test-Path $trace) -and (Etat).project.items.Count -eq 1
    }
    Attendre 'miniature vidéo' 45 { (Etat).thumbnails -ge 1 }
    [void][MultiTest.Win]::MoveWindow($ui,0,0,1100,800,$true)
    [void][MultiTest.Win]::SetForegroundWindow($ui)
    Start-Sleep 2
    $rc = New-Object MultiTest.Win+RECT
    [void][MultiTest.Win]::GetClientRect($ui,[ref]$rc)
    $scale = [MultiTest.Win]::GetDpiForWindow($ui) / 96.0
    $w = $rc.R / $scale; $h = $rc.B / $scale
    $side = [Math]::Clamp(($w - 32)*.36,190,520)
    $props = 0
    $bottom = [Math]::Clamp($h * .40,220,270)
    $ty = $h - $bottom - 8
    $bx = ($w - 410)/2
    $by = ($h - 390)/2
    $px = $bx + 18
    $pw = 374
    $origin = 77
    # Import de deux types de fichiers par le dialogue Windows.
    Clic (8 + $side/2) 225
    Attendre 'dialogue import' 20 { [MultiTest.Win]::FindWindowW([NullString]::Value,'Importer des médias') -ne [IntPtr]::Zero }
    Coller ('"' + $image + '" "' + $sound + '"')
    Touche 0x0D
    Attendre 'import image et son' 45 { (Etat).media -ge 3 }
    Attendre 'miniature image importée' 45 { (Etat).thumbnail_paths -contains $image }
    foreach ($f in @($image, $sound)) {
        $i = [array]::IndexOf((Etat).media_paths, $f)
        if ($i -lt 0) { throw "Média absent : $f" }
        Clic ($side - 40) (276 + 64 * $i)
        $kind = if ($f -eq $image) { 'Image' } else { 'Audio' }
        Attendre "ajout $kind" 10 { (Etat).project.items | Where-Object { $_.path -eq $f -and $_.kind -eq $kind } }
        Clic 364 ($ty + 20)
        Attendre "retrait $kind" 10 { (Etat).project.items.Count -eq 1 }
    }
    Clic (8 + 8 + ($side - 16)*.375) 189
    Clic (8 + 8 + ($side - 16)*.125) 189
    Clic (8 + $side/2) 151
    Remplacer 'source'
    [MultiTest.Win]::keybd_event(0x11,0,0,$zero)
    Touche 0x41
    [MultiTest.Win]::keybd_event(0x11,0,2,$zero)
    Touche 0x08
    # Propriétés du projet et retour arrière.
    Clic ($w - 181) 65
    Attendre 'réglages export visibles' 10 { (Etat).export_menu -eq $true }
    Clic ($px + $pw/2) ($by + 123)
    Attendre 'format vertical' 10 { (Etat).project.aspect -eq 1 }
    Clic ($px + $pw*.75) ($by + 181)
    Attendre '60 FPS' 10 { (Etat).project.fps -eq 60 }
    Clic ($px + $pw*.15) ($by + 239)
    Attendre '720p' 10 { (Etat).project.height -eq 720 }
    Clic ($bx + 70) ($by + 364)
    Clic 460 65
    Attendre 'annuler' 10 { (Etat).project.height -eq 1080 }
    Clic 558 65
    Attendre 'rétablir' 10 { (Etat).project.height -eq 720 }
    Clic ($w - 181) 65
    Clic ($px + $pw*.5) ($by + 297)
    Attendre 'codec H.265' 10 { (Etat).project.codec -eq 1 }
    Clic ($px + $pw*.15) ($by + 297)
    Attendre 'codec H.264' 10 { (Etat).project.codec -eq 0 }
    Clic ($bx + 70) ($by + 364)
    # Lecture, pause, pas image et plein écran.
    $midX = $side + 16
    $midW = $w - $side - $props - 32
    $transport = $midX + $midW/2 - 115
    $controls = $ty - 8 - 38 + 2 + 15
    Clic ($transport + 19) $controls
    Attendre 'lecture' 40 { (Etat).playing -eq $true }
    Clic ($transport + 19) $controls
    Attendre 'pause' 10 { (Etat).playing -eq $false }
    $before = (Etat).playhead
    Clic ($transport + 94) $controls
    Attendre 'image suivante' 10 { (Etat).playhead -gt $before }
    Clic ($transport + 58) $controls
    Attendre 'image précédente' 10 { (Etat).playhead -le $before }
    Clic ($transport + 212) $controls
    Attendre 'plein écran' 10 { (Etat).fullscreen -eq $true }
    Clic ($w - 84) 65
    Attendre 'sortie plein écran' 10 { (Etat).fullscreen -eq $false }
    # Sélection, coupe, duplication, suppression et texte.
    Clic ($origin + 30) ($ty + 102)
    Attendre 'sélection' 10 { $null -ne (Etat).selected }
    Clic ($origin + 60) ($ty + 77)
    Clic 148 ($ty + 20)
    Attendre 'coupe' 10 { (Etat).project.items.Count -eq 2 }
    Clic 256 ($ty + 20)
    Attendre 'duplication' 10 { (Etat).project.items.Count -eq 3 }
    Clic 364 ($ty + 20)
    Attendre 'suppression' 10 { (Etat).project.items.Count -eq 2 }
    Glisser ($origin + 80) ($ty + 102) 30
    Attendre 'déplacement' 10 { (Etat).project.items | Where-Object { $_.start -gt 2.5 } }
    Glisser ($origin + 209) ($ty + 102) (-30)
    Attendre 'raccourcissement' 10 { (Etat).project.items | Where-Object { $_.start -gt 2.5 -and $_.length -lt 3.8 } }
    Clic 472 ($ty + 20)
    Attendre 'texte' 10 { (Etat).project.items | Where-Object kind -eq 'Text' }
    Clic ($w - 181) 65
    Molette ($px + $pw/2) ($by + 180) (-1)
    Molette ($px + $pw/2) ($by + 180) (-1)
    Clic ($px + $pw/2) ($by + 116)
    Remplacer 'Titre de test'
    Attendre 'édition du texte' 10 { (Etat).project.items | Where-Object text -eq 'Titre de test' }
    Clic ($bx + 70) ($by + 364)
    Clic 569 ($ty + 20)
    Attendre 'aimant' 10 { (Etat).snap -eq $false }
    Clic ($w - 60) ($ty + 20)
    Attendre 'zoom' 10 { (Etat).zoom -ne 30 }
    Clic 60 ($ty + 39)
    Attendre 'piste vidéo' 10 { (Etat).project.video_tracks -eq 3 }
    Clic 154 ($ty + 39)
    Attendre 'piste audio' 10 { (Etat).project.audio_tracks -eq 3 }
    # Le curseur de volume agit sur le clip sélectionné.
    Clic ($origin + 30) ($ty + 102)
    $selected = (Etat).selected
    Clic ($w - 181) 65
    Molette ($px + $pw/2) ($by + 180) (-1)
    Molette ($px + $pw/2) ($by + 180) (-1)
    Clic ($px + $pw*.25) ($by + 130)
    Attendre 'volume' 10 { ((Etat).project.items | Where-Object id -eq $selected).volume -lt 1 }
    Clic ($px + $pw*.5) ($by + 175)
    Attendre 'vitesse' 10 { ((Etat).project.items | Where-Object id -eq $selected).speed -gt 1 }
    Clic ($px + $pw*.2) ($by + 220)
    Attendre 'fondu entrant' 10 { ((Etat).project.items | Where-Object id -eq $selected).fade_in -gt 0 }
    Clic ($px + $pw*.2) ($by + 265)
    Attendre 'fondu sortant' 10 { ((Etat).project.items | Where-Object id -eq $selected).fade_out -gt 0 }
    # Export réel et vérification du fichier produit.
    Clic ($bx + 330) ($by + 364)
    Clic ($w - 181) 65
    Clic ($bx + 330) ($by + 364)
    Attendre 'dialogue export' 20 { [MultiTest.Win]::FindWindowW([NullString]::Value,'Dossier de destination du montage') -ne [IntPtr]::Zero }
    Touche 0x0D
    Attendre 'export MP4' 180 {
        $files = Get-ChildItem (Join-Path $root 'ZonShot montage *.mp4') -ErrorAction SilentlyContinue | Where-Object Length -gt 1000
        $files -and -not (Etat).export
    }
    $export = Get-ChildItem (Join-Path $root 'ZonShot montage *.mp4') | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    $probe = (& $ff -hide_banner -i $export.FullName 2>&1 | Out-String)
    if ($probe -notmatch 'Video:.*720x1280') { throw "Export inattendu : $probe" }
    # Nouveau et réouverture du projet.
    Clic 262 65
    Attendre 'nouveau' 10 { (Etat).project.items.Count -eq 0 }
    Clic 360 65
    Attendre 'menu projets' 10 { (Etat).menu -eq $true }
    Clic 450 180
    Attendre 'réouverture du projet' 10 { (Etat).project.items.Count -ge 2 }
    Clic 360 65
    Attendre 'menu projets réouvert' 10 { (Etat).menu -eq $true }
    Touche 0x1B
    Attendre 'fermeture menu projets' 10 { (Etat).menu -eq $false }
    # Deux vidéos distinctes sur deux pistes, déplacement et aperçu recomposé.
    Clic 262 65
    Attendre 'nouveau montage multipiste' 10 { (Etat).project.items.Count -eq 0 }
    $other = Join-Path $dir 'seconde.mp4'
    & $ff -v error -y -f lavfi -i 'color=c=blue:s=640x360:r=30:d=6' -c:v libx264 -threads 2 -pix_fmt yuv420p $other
    if ($LASTEXITCODE) { throw 'Création seconde vidéo impossible' }
    Clic (8 + $side/2) 225
    Attendre 'dialogue seconde vidéo' 20 { [MultiTest.Win]::FindWindowW([NullString]::Value,'Importer des médias') -ne [IntPtr]::Zero }
    Coller ('"' + $other + '"'); Touche 0x0D
    Attendre 'seconde vidéo importée' 45 { (Etat).media_paths -contains $other }
    $i = [array]::IndexOf((Etat).media_paths, $src)
    Clic ($side - 40) (276 + 64 * $i)
    Attendre 'première vidéo sur piste' 15 { (Etat).project.items | Where-Object { $_.path -eq $src -and $_.track -eq 0 } }
    Clic (8 + $side/2) 151
    Remplacer 'seconde'
    Start-Sleep -Milliseconds 600
    $fromY = 276
    Glisser (8 + $side/2) $fromY (($origin + 60) - (8 + $side/2)) (($ty + 140) - $fromY)
    Attendre 'seconde vidéo déposée sur piste 2' 20 { (Etat).project.items | Where-Object { $_.path -eq $other -and $_.track -eq 1 } }
    Clic ($origin + 90) ($ty + 77)
    Attendre 'aperçu vidéo multipiste recomposé' 120 { (Etat).preview -eq $true -and $null -ne (Etat).preview_end }
    Clic ($w - 62) 65
    Write-Output 'Essai multipiste terminé.'
} catch {
    $bmp = New-Object System.Drawing.Bitmap 1100,800
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen(0,0,0,0,$bmp.Size)
    $bmp.Save((Join-Path $PWD 'multipiste-failure.png'))
    $g.Dispose(); $bmp.Dispose()
    throw
} finally {
    if ($process -and -not $process.HasExited) { Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue }
    Remove-Item Env:ZONSHOT_MULTITRACK_ESSAI, Env:ZONSHOT_MULTITRACK_TRACE -ErrorAction SilentlyContinue
}
# ffmpeg -i renvoie 1 sans fichier de sortie, même après une lecture réussie des métadonnées.
exit 0
