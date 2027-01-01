# Essai du monteur sur un vrai Windows : vraie fenêtre, vrais clics, vrai export.
param([switch]$Images, [string]$Mesures)
$ErrorActionPreference = 'Stop'
Add-Type -Namespace W -Name M -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
[DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, UIntPtr e);
[DllImport("user32.dll")] public static extern void keybd_event(byte k, byte s, uint f, UIntPtr e);
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowExW(IntPtr p, IntPtr a, string c, string t);
[DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int z, bool r);
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr a, IntPtr b);
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
public struct RECT { public int L, T, R, B; }
'@
[void][W.M]::SetProcessDPIAware()
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
pip install -q pillow imageio-ffmpeg 2>&1 | Out-Null
$ff = (python -c "import imageio_ffmpeg; print(imageio_ffmpeg.get_ffmpeg_exe())").Trim()
$exe = (Resolve-Path 'sortie/zonshot.exe').Path
$ini = "$env:APPDATA\Zonshot\config.ini"
$videos = Join-Path ([Environment]::GetFolderPath('MyVideos')) 'Zonshot'
Remove-Item "$videos\*" -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force (Split-Path $ini), $videos | Out-Null
function Photo($nom) {
    if (-not $Images) { return }
    $m = New-Object System.Drawing.Bitmap 1020, 720
    [System.Drawing.Graphics]::FromImage($m).CopyFromScreen(0, 0, 0, 0, $m.Size)
    $o = Join-Path $PWD "$nom.jpg"; $m.Save($o, [System.Drawing.Imaging.ImageFormat]::Jpeg); $m.Dispose()
    "IMG $nom " + [Convert]::ToBase64String([IO.File]::ReadAllBytes($o))
}
function Souris($x, $y) { [void][W.M]::SetCursorPos($x, $y); Start-Sleep -Milliseconds 200 }
function Clic($x, $y) {
    Souris $x $y
    [W.M]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 80; [W.M]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 500
}
function Touche([byte]$k) { [W.M]::keybd_event($k, 0, 0, [UIntPtr]::Zero); [W.M]::keybd_event($k, 0, 2, [UIntPtr]::Zero); Start-Sleep -Milliseconds 400 }
function Attendre($quoi, $secs, [scriptblock]$si) {
    $fin = (Get-Date).AddSeconds($secs)
    while (-not (& $si)) { if ((Get-Date) -gt $fin) { Photo "rate-$quoi"; if ($env:ZONSHOT_STUDIO_TRACE -and (Test-Path -LiteralPath $env:ZONSHOT_STUDIO_TRACE)) { Get-Content -LiteralPath $env:ZONSHOT_STUDIO_TRACE | Select-Object -Last 40 | Write-Output }; throw "$quoi : rien après $secs s" }; Start-Sleep -Milliseconds 300 }
}
function Info($f) {
    $t = (& $ff -hide_banner -i $f 2>&1 | Out-String)
    if ($t -notmatch 'Duration: (\d+):(\d+):([\d.]+)') { throw "$f illisible : $t" }
    $s = [int]$Matches[1] * 3600 + [int]$Matches[2] * 60 + [double]$Matches[3]
    [pscustomobject]@{ Secs = $s; Taille = ([regex]'Video: .*? (\d{3,}x\d{3,})').Match($t).Groups[1].Value; Pistes = ([regex]'Audio: aac').Matches($t).Count }
}
function Lecteur { $h = [W.M]::FindWindowExW($ui, [IntPtr]::Zero, 'ZonshotVideo', [NullString]::Value); if ($h -eq [IntPtr]::Zero) { return $null }; $r = New-Object W.M+RECT; [void][W.M]::GetWindowRect($h, [ref]$r); $r }

$src = Join-Path $videos 'Zonshot_clip_2026-12-30_20-00-00.mp4'
& $ff -v error -y -f lavfi -i 'testsrc=d=10:s=1280x720:r=30' -f lavfi -i 'sine=440:d=10' -f lavfi -i 'sine=1500:d=10' -filter_complex '[1][2]amix=normalize=0[m]' -map 0 -map '[m]' -map 1 -map 2 -c:v libx264 -pix_fmt yuv420p -g 300 -c:a aac $src
"# Zonshot`nhotkey=0,119`ndir=$env:USERPROFILE\Pictures\Zonshot`nautostart=0`nstart_min=0`nwelcomed=1`nvideo_on=1" | Set-Content $ini
function Mesurer([string]$Phase) {
    if (!$Mesures) { return }
    $process = Get-CimInstance Win32_Process -Filter "Name='zonshot.exe'" | Where-Object CommandLine -Match '\s--ui' | Select-Object -First 1
    if (!$process) { throw 'Processus UI de mesure absent' }
    $p = Get-Process -Id $process.ProcessId
    $samples = @(1..5 | ForEach-Object {
        $p.Refresh()
        $cpu = $p.TotalProcessorTime
        $watch = [Diagnostics.Stopwatch]::StartNew()
        Start-Sleep -Milliseconds 500
        $p.Refresh()
        [pscustomobject]@{
            phase=$Phase
            working_set=$p.WorkingSet64
            private_bytes=$p.PrivateMemorySize64
            cpu_pct=[math]::Round(($p.TotalProcessorTime-$cpu).TotalSeconds*100/($watch.Elapsed.TotalSeconds*[Environment]::ProcessorCount),3)
            handles=$p.HandleCount
            threads=$p.Threads.Count
            startup_ms=$startup
        }
    })
    $samples | Export-Csv -NoTypeInformation -Append -LiteralPath $Mesures
}
$timer=[Diagnostics.Stopwatch]::StartNew()
$env:ZONSHOT_STUDIO_TRACE = Join-Path $PWD 'studio-trace.txt'
Remove-Item -LiteralPath $env:ZONSHOT_STUDIO_TRACE -ErrorAction SilentlyContinue
Start-Process $exe
if ($Mesures) {
    Attendre 'fenêtre' 45 { [W.M]::FindWindowW('ZonshotUi',[NullString]::Value) -ne [IntPtr]::Zero }
}
$startup=$timer.ElapsedMilliseconds
Start-Sleep 5
Mesurer 'repos' 
$ui = [W.M]::FindWindowW('ZonshotUi', [NullString]::Value)
[void][W.M]::MoveWindow($ui, 0, 0, 1020, 720, $true); [void][W.M]::SetForegroundWindow($ui); Start-Sleep 1
Clic 80 316; Start-Sleep 3; Photo 'm1-videos'
if (-not (Get-ChildItem "$env:LOCALAPPDATA\Zonshot\Moteur video\*\pret.txt" -ErrorAction SilentlyContinue)) {
    Clic 420 457
    Attendre 'moteur' 120 { Get-ChildItem "$env:LOCALAPPDATA\Zonshot\Moteur video\*\pret.txt" -ErrorAction SilentlyContinue }
    Start-Sleep 3
}
Photo 'm2-liste'

# Première carte, icône du clap au survol.
$cote = 232; $marge = 28; $w = 1020 - $cote - 2 * $marge; $cw = ($w - 16) / 2
$cx = $cote + $marge; $cy = 112 + 168 + 36
if ($Mesures) {
    Clic ($cx + 100) ($cy + 60)
    Attendre 'lecture vidéo' 60 { $null -ne (Lecteur) }
    Start-Sleep 1
    Mesurer 'lecture'
    Touche 0x1B
    Attendre 'fermeture du lecteur' 15 { $null -eq (Lecteur) }
}
Souris ($cx + 100) ($cy + 60); Start-Sleep 1; Photo 'm3-survol' 
# Le clap ouvre directement le multipiste avec cette vidéo sur la piste 1.
Clic ([int]($cx + $cw - 14 - 160 + 16)) ($cy + 30)
Attendre 'vidéo dans le multipiste' 30 {
    $files = Get-ChildItem "$env:LOCALAPPDATA\Zonshot\Montages\*.json" -ErrorAction SilentlyContinue
    foreach ($f in $files) {
        $project = Get-Content -LiteralPath $f.FullName -Raw | ConvertFrom-Json
        if ($project.items | Where-Object { $_.path -eq $src -and $_.kind -eq 'Video' -and $_.track -eq 0 }) { return $true }
    }
    return $false
}
Photo 'm3-multipiste'; Clic 950 73; Start-Sleep 2
# Les essais historiques du monteur classique restent accessibles par le menu.
Souris ($cx + 100) ($cy + 60)
[W.M]::mouse_event(8, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 80
[W.M]::mouse_event(16, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep 1
Touche 0x28; Touche 0x28; Touche 0x28; Touche 0x0D
Attendre 'lecteur' 120 { $null -ne (Lecteur) }
Start-Sleep 4; Photo 'm4-ouvert'
Mesurer 'montage'
if ($Mesures) { Get-Process zonshot -ErrorAction SilentlyContinue | Stop-Process -Force; exit 0 }
$bas = 720 - 8 - 236; $l0 = 28; $lw = 964
# La règle déplace la tête, la frise en dessous choisit et tire les morceaux. 10 s sur toute la largeur.
function X($s) { [int]($l0 + $lw * $s / 10) }
function Tete($s) { Clic (X $s) ($bas + 134) }
function Choisir($s) { Clic (X $s) ($bas + 168) }
function Glisser($a, $b, $nom) {
    Souris $a ($bas + 168); [W.M]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 150
    1..15 | ForEach-Object { [void][W.M]::SetCursorPos($a + ($b - $a) * $_ / 15, $bas + 168); Start-Sleep -Milliseconds 40 }
    Start-Sleep -Milliseconds 300; Photo $nom; [W.M]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 700
}
function Ilot($i) { Clic ([int]((1020 - 270) / 2 + $i * 56 + 23)) ($bas + 37) }
function Format($i) { Clic ([int]((1020 - 454) / 2 + $i * 92 + 43)) ($bas + 95) }

'=== formats : l''aperçu change de forme'
foreach ($c in @(1, 1.778, '16-9'), @(2, 1, '1-1'), @(3, 0.8, '4-5'), @(4, 0.5625, '9-16')) {
    Format $c[0]; $r = Lecteur; $a = ($r.R - $r.L) / ($r.B - $r.T)
    "MES format $($c[2]) : aperçu $([math]::Round($a, 3))"; Photo "m5-$($c[2])"
    if ([math]::Abs($a - $c[1]) -gt 0.03) { throw "format $($c[2]) : aperçu de forme $a" }
}
'=== couper et retirer le milieu'
Tete 3; Ilot 1; Photo 'm6-coupe'; Tete 6; Ilot 1; Choisir 4.5; Ilot 3; Start-Sleep 1; Photo 'm7-retire'
'=== la lecture saute le morceau retiré'
Tete 2; Touche 0x20; Start-Sleep 2; Photo 'm8-lecture'; Touche 0x20
'=== glisser le deuxième morceau devant, puis raccourcir la fin d''une seconde'
Glisser (X 5) (X 0.5) 'm8b-glisse'; Photo 'm8c-pose'
Glisser ((X 7) - 4) ((X 6) - 4) 'm8d-bord'; Photo 'm8e-pose'
'=== exporter en 9:16'
Clic (1020 - 132 - 82) 30; Start-Sleep 2; Photo 'm9-export'
Attendre 'export' 240 { $f = Get-Item "$videos\* montage short.mp4" -ErrorAction SilentlyContinue; $f -and -not (Get-Process ffmpeg -ErrorAction SilentlyContinue) }
Start-Sleep 2; Photo 'm10-pret'
$i = Info (Get-Item "$videos\* montage short.mp4").FullName; $i | Format-List | Out-String
if ($i.Taille -ne '1080x1920' -or [math]::Abs($i.Secs - 6) -gt 0.3 -or $i.Pistes -ne 1) { throw 'mauvais montage' }
# Les images du fichier viennent du bon endroit : 6 à 10 s d'abord, puis 0 à 2 s.
@'
import subprocess, sys
from PIL import Image, ImageChops, ImageStat
ff, src, out = sys.argv[1:]
def img(f, t, vf):
    subprocess.run([ff, '-v', 'error', '-y', '-ss', str(t), '-i', f, '-frames:v', '1', '-vf', vf, 'i.png'], check=True)
    return Image.open('i.png').convert('RGB')
ref = {t: img(src, t, 'crop=404:720,scale=202:360') for t in range(10)}
def quand(t):
    a = img(out, t, 'scale=202:360')
    return min(ref, key=lambda k: sum(ImageStat.Stat(ImageChops.difference(a, ref[k])).mean))
v = [quand(1), quand(3), quand(5)]
print('MES images à 1, 3 et 5 s du montage : prises à', v, 's de la vidéo')
sys.exit(v != [7, 9, 1])
'@ | Set-Content ou.py
python ou.py $ff $src (Get-Item "$videos\* montage short.mp4").FullName
if ($LASTEXITCODE) { throw 'les morceaux ne sont pas dans le bon ordre' }
'=== séparer le son : une piste pour le bureau, une pour le micro'
Attendre 'fin export dans le monteur' 60 { (Get-Content -LiteralPath $env:ZONSHOT_STUDIO_TRACE -Raw -ErrorAction SilentlyContinue) -match 'studio job completed' }
Clic (1020 - 132 - 152 - 88) 30; Start-Sleep 4; Photo 'm10b-pistes'
Attendre 'pistes audio' 40 { (Get-Content -LiteralPath $env:ZONSHOT_STUDIO_TRACE -Raw -ErrorAction SilentlyContinue) -match 'split ready sounds=3' }
Start-Sleep -Seconds 1
$bas2 = $bas - 92; $gx = $l0 + 164; $gw = $lw - 164
# Le micro, muet dans le premier morceau.
Clic ([int]($gx + $gw * 0.1)) ($bas2 + 263); Clic ([int]((1020 - 270) / 2 + 3 * 56 + 23)) ($bas2 + 37); Start-Sleep 1; Photo 'm10c-muet'
if (Test-Path -LiteralPath $env:ZONSHOT_STUDIO_TRACE) { Get-Content -LiteralPath $env:ZONSHOT_STUDIO_TRACE | Select-Object -Last 35 | Write-Output }
Clic (1020 - 132 - 82) 30; Start-Sleep 2
Attendre 'export des pistes' 240 { $f = Get-Item "$videos\* montage short (2).mp4" -ErrorAction SilentlyContinue; $f -and -not (Get-Process ffmpeg -ErrorAction SilentlyContinue) }
Start-Sleep 2; & $ff -v error -y -i (Get-Item "$videos\* montage short (2).mp4").FullName -ac 1 -c:a pcm_s16le son.wav
@'
import wave, struct, math, sys
w = wave.open('son.wav'); r = w.getframerate(); v = struct.unpack('<%dh' % w.getnframes(), w.readframes(w.getnframes()))
def force(hz, a, b):
    x = v[int(a * r):int(b * r)]; c = 2 * math.pi * hz / r
    return round(2 * math.hypot(sum(s * math.cos(c * i) for i, s in enumerate(x)), sum(s * math.sin(c * i) for i, s in enumerate(x))) / len(x))
l = [force(440, 1, 3), force(1500, 1, 3), force(440, 4.5, 5.5), force(1500, 4.5, 5.5)]
print('MES bureau puis micro, morceau 1 :', l[:2], 'morceau 2 :', l[2:])
sys.exit(not (l[0] > 500 and l[1] < 60 and l[2] > 500 and l[3] > 500))
'@ | Set-Content son.py
python son.py; if ($LASTEXITCODE) { throw 'les pistes son ne sont pas bien mélangées' }
'=== les pistes en fichiers'
Clic (1020 - 132 - 152 - 88 - 163) 30
Attendre 'fichiers' 30 { Test-Path "$videos\* audio micro.m4a" }; Start-Sleep 2; Photo 'm10d-fichiers'
if ((Info (Get-Item "$videos\* sans son.mp4").FullName).Pistes -ne 0) { throw 'il reste du son' }
# Ranger les pistes : la frise reprend sa taille.
Clic (1020 - 132 - 152 - 88) 30; Start-Sleep 1
'=== annuler deux fois, puis fermer avec la flèche'
Ilot 0; Ilot 0; Photo 'm11-annule'
Clic 31 30; Attendre 'fermeture' 5 { $null -eq (Lecteur) }
Start-Sleep 2; Photo 'm12-galerie'
if (-not (Get-Process zonshot -ErrorAction SilentlyContinue)) { throw 'Zonshot s''est fermé' }
Get-Process zonshot | Stop-Process -Force
'Le monteur marche.'
exit 0
