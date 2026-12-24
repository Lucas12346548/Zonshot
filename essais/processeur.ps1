# Processeur utilisé par la fenêtre : menus, GIF, repos. Une boucle de dessin sans fin fait échouer l'essai.
# Avec -Versions avant,apres : compare s/avant.exe et s/apres.exe.
param([string[]]$Versions = @('essai/Zonshot-essai'))
$ErrorActionPreference = 'Stop'
Add-Type -Namespace W -Name U -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
[DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, UIntPtr e);
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
[DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int z, bool r);
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
[DllImport("user32.dll")] public static extern bool SystemParametersInfoW(uint a, uint b, IntPtr v, uint f);
'@
# Windows Server coupe les animations : un PC normal les a.
[void][W.U]::SystemParametersInfoW(0x1043, 0, [IntPtr]1, 2)
[void][W.U]::SetProcessDPIAware()
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
pip install -q pillow 2>&1 | Out-Null
$img = Join-Path ([Environment]::GetFolderPath('MyPictures')) 'Zonshot'
New-Item -ItemType Directory -Force $img, "$env:APPDATA\Zonshot" | Out-Null
@"
from PIL import Image, ImageDraw
import sys, os, time
d = sys.argv[1]
for i in range(12):
    im = Image.effect_mandelbrot((1920, 1080), (-2 + i * .1, -1.2, 1, 1.2), 40).convert('RGB')
    im.save(os.path.join(d, f'Photo {i}.png')); time.sleep(.05)
f = []
# Comme un jeu filmé : toute l'image change à chaque fois.
fond = Image.effect_mandelbrot((1000, 1000), (-1.5, -1, .5, 1), 60).convert('RGB')
for i in range(30):
    im = fond.crop((5 * i, 4 * i, 5 * i + 794, 4 * i + 800)); q = ImageDraw.Draw(im)
    q.rectangle((20 * i, 200, 20 * i + 60, 260), fill=(255, 200, 0)); f.append(im)
time.sleep(1.5)
f[0].save(os.path.join(d, 'Film.gif'), save_all=True, append_images=f[1:], duration=66, loop=0)
"@ | Set-Content fab.py
python fab.py $img
function Clic($x, $y, $n = 1) {
    [void][W.U]::SetCursorPos($x, $y); Start-Sleep -Milliseconds 60
    1..$n | ForEach-Object { [W.U]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); [W.U]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 70 }
}
function Photo($nom) {
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $m = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    $g = [System.Drawing.Graphics]::FromImage($m); $g.CopyFromScreen(0, 0, 0, 0, $m.Size)
    $s = New-Object System.Drawing.Bitmap $m, 640, ([int](640 * $b.Height / $b.Width))
    $f = Join-Path $PWD "$nom.jpg"; $s.Save($f, [System.Drawing.Imaging.ImageFormat]::Jpeg)
    "IMG $nom " + [Convert]::ToBase64String([IO.File]::ReadAllBytes($f))
}
foreach ($chemin in $Versions) {
    $v = Split-Path $chemin -Leaf
    "# Zonshot`nhotkey=0,119`ndir=$img`nautostart=0`nwelcomed=1`nanims=1" | Set-Content "$env:APPDATA\Zonshot\config.ini"
    $env:ZONSHOT_IMAGES = Join-Path $PWD "$v.txt"; Set-Content $env:ZONSHOT_IMAGES ''
    $exe = (Resolve-Path "$chemin.exe").Path
    Start-Process $exe; Start-Sleep 8
    $h = [W.U]::FindWindowW('ZonshotUi', [NullString]::Value); [void][W.U]::MoveWindow($h, 0, 0, 1020, 700, $true); [void][W.U]::SetForegroundWindow($h); Start-Sleep 7
    [uint32]$id = 0; [void][W.U]::GetWindowThreadProcessId($h, [ref]$id); $p = Get-Process -Id $id
    function Bilan($quoi, $secs, $c0, $max = 0) {
        $p.Refresh(); $c = ($p.TotalProcessorTime - $c0).TotalMilliseconds
        $part = [math]::Round($c / $secs / 10, 1)
        if ($max -and $part -gt $max) { throw "$quoi : $part % d'un coeur, $max au maximum" }
        "RES $v $quoi : $part % d'un coeur, Gestionnaire des tâches $([math]::Round((Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter "IDProcess=$($p.Id)").WorkingSetPrivate / 1MB, 1)) Mo, réservée $([math]::Round($p.PrivateMemorySize64 / 1MB, 1)) Mo"
        Get-Content $env:ZONSHOT_IMAGES | Where-Object { $_ } | ForEach-Object { "    $_" }; Set-Content $env:ZONSHOT_IMAGES ''
    }
    Set-Content $env:ZONSHOT_IMAGES ''; $p.Refresh(); $c0 = $p.TotalProcessorTime
    Start-Sleep 5; Bilan 'repos' 5 $c0 4
    $p.Refresh(); $c0 = $p.TotalProcessorTime; $t = Get-Date
    foreach ($tour in 1..4) { foreach ($y in 147, 186, 303, 342) { Clic 80 $y; Start-Sleep -Milliseconds 700 } }
    Bilan 'menus' ((Get-Date) - $t).TotalSeconds $c0
    Clic 80 186; Start-Sleep 2; Set-Content $env:ZONSHOT_IMAGES ''; $p.Refresh(); $c0 = $p.TotalProcessorTime; $t = Get-Date
    # La souris passe sur les cartes de la galerie, comme quand on cherche une image.
    foreach ($tour in 1..3) { foreach ($y in 230, 260, 450, 480) { foreach ($x in 0..60) { [void][W.U]::SetCursorPos(260 + 12 * $x, $y + $x % 9); Start-Sleep -Milliseconds 8 } } }
    Bilan 'souris' ((Get-Date) - $t).TotalSeconds $c0 45
    Start-Sleep 1; if ($Versions.Count -gt 1) { Photo "$v-galerie" }
    Clic 370 260 2; Start-Sleep 3; if ($Versions.Count -gt 1) { Photo "$v-gif" }; Set-Content $env:ZONSHOT_IMAGES ''
    $p.Refresh(); $c0 = $p.TotalProcessorTime; Start-Sleep 8; Bilan 'GIF' 8 $c0 45
    [System.Windows.Forms.SendKeys]::SendWait('{ESC}'); Start-Sleep 9; $p.Refresh(); $c0 = $p.TotalProcessorTime; Start-Sleep 2; Bilan 'repos après' 2 $c0 4
    Get-Process $v -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 2
}
# 90 notifications de suite : la mémoire ne doit pas monter de l'une à l'autre.
if (Test-Path 'essai/Zonshot-essai.exe') {
    $o = Join-Path $PWD 'notif.txt'
    Start-Process (Resolve-Path 'essai/Zonshot-essai.exe') -ArgumentList '--notif-essai', "`"$o`"" -Wait
    $n = Get-Content $o | ForEach-Object { [int]$_ }
    "RES notifications, mémoire réservée en Ko après 1, 31, 61 et 91 : $($n -join ', ')"
    if ($n[3] - $n[1] -gt 6000) { throw 'la mémoire monte à chaque notification' }
}
