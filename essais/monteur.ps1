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
$ffdir = Join-Path $env:LOCALAPPDATA 'Zonshot\ffmpeg\7.1'
New-Item -ItemType Directory -Force $ffdir | Out-Null
Copy-Item -LiteralPath $ff -Destination (Join-Path $ffdir 'ffmpeg.exe') -Force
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

# Le logo clap sur la carte ouvre directement le monteur simple.
$cx = 232 + 28
$cy = 112 + 168 + 36
$cw = ((1020 - 232 - 56) - 16) / 2
Souris ($cx + 100) ($cy + 60)
Clic ([int]($cx + $cw - 14 - 160 + 16)) ($cy + 30)
Attendre 'monteur simple' 60 { $null -ne (Lecteur) }
Start-Sleep 2
Mesurer 'montage'
if ($Mesures) { Get-Process zonshot -ErrorAction SilentlyContinue | Stop-Process -Force; exit 0 }
$bas = 720 - 8 - 196
$l0 = 28; $lw = 964
function X($s) { [int]($l0 + $lw * $s / 10) }
function Tete($s) { Clic (X $s) ($bas + 134) }
function Ilot($i) { Clic ([int]((1020 - 270) / 2 + $i * 56 + 23)) ($bas + 37) }
Tete 3; Ilot 1
Tete 6; Ilot 1
Clic (X 4.5) ($bas + 168); Ilot 3
Ilot 0; Ilot 4
# Enregistrer le montage simple, au format original.
Clic (1020 - 132 - 12 - 70) 30
Attendre 'montage enregistré' 180 {
    $f = Get-Item "$videos/* montage.mp4" -ErrorAction SilentlyContinue
    $f -and -not (Get-Process ffmpeg -ErrorAction SilentlyContinue)
}
$i = Info (Get-Item "$videos/* montage.mp4").FullName
if ([math]::Abs($i.Secs - 7) -gt 0.4 -or $i.Pistes -ne 1) { throw "Montage incorrect : $($i | Out-String)" }
Attendre 'enregistrement terminé' 30 { (Get-Content -LiteralPath $env:ZONSHOT_STUDIO_TRACE -Raw -ErrorAction SilentlyContinue) -match 'studio job completed' }
Clic (1020 - 132 - 12 - 308 + 80) 30
Attendre 'pistes audio' 45 { (Get-Content -LiteralPath $env:ZONSHOT_STUDIO_TRACE -Raw -ErrorAction SilentlyContinue) -match 'split ready sounds=3' }
Clic (1020 - 132 - 12 - 308 - 75) 30
Attendre 'fichiers audio séparés' 180 {
    (Get-Item "$videos/* sans son.mp4" -ErrorAction SilentlyContinue) -and
    (Get-Item "$videos/* audio micro.*" -ErrorAction SilentlyContinue) -and
    -not (Get-Process ffmpeg -ErrorAction SilentlyContinue)
}
if ((Info (Get-Item "$videos/* sans son.mp4").FullName).Pistes -ne 0) { throw 'La vidéo contient encore du son' }
Clic 31 30
Attendre 'fermeture' 15 { $null -eq (Lecteur) }
Write-Output 'Monteur simple et séparation audio vérifiés.'
exit 0
