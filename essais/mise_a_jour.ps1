# Essai de la mise à jour sur un vrai Windows : serveur local, clé jetable, vrai installateur.
$ErrorActionPreference = 'Stop'
$openssl = 'C:\Program Files\Git\usr\bin\openssl.exe'
$essai = (Resolve-Path 'essai/Zonshot-essai.exe').Path
$programme = (Resolve-Path 'sortie/Zonshot.exe').Path
$setup = (Resolve-Path 'sortie/Zonshot-Installateur.exe').Path

& $openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out essai/cle.pem
$env:UPDATE_SIGNING_KEY = Get-Content -Raw 'essai/cle.pem'
$site = Join-Path $PWD 'site'
$releases = Join-Path $site 'Lucas12346548/Zonshot/releases'
New-Item -ItemType Directory -Force "$releases/latest/download", "$releases/download/v9.0.0" | Out-Null
$publie = "$releases/download/v9.0.0/Zonshot-Installateur.exe"
$fiche = "$releases/latest/download/zonshot-update.txt"
Copy-Item $setup $publie
$env:ZONSHOT_UPDATE_KEY = (python installateur/fiche.py $publie 9.0.0 $fiche --essai).Trim()
$env:ZONSHOT_UPDATE_PORT = '8765'
$serveur = Start-Process python -ArgumentList '-m', 'http.server', '8765', '--bind', '127.0.0.1', '--directory', $site -PassThru -WindowStyle Hidden
Start-Sleep 3

# Une installation existante, dont le programme est remplacé par la version d'essai.
$dossier = Join-Path $env:ProgramFiles 'Zonshot'
$p = Start-Process $setup -ArgumentList '--do-install', "`"$dossier`"" -PassThru -Wait
if ($p.ExitCode -ne 0) { throw "installation de départ : code $($p.ExitCode)" }
$exe = Join-Path $dossier 'Zonshot.exe'
Copy-Item $essai $exe -Force

# Start-Process -Wait attendrait aussi le Zonshot relancé : on n'attend que le processus demandé.
function Lancer($quoi, $argument, $code) {
    $p = Start-Process $exe -ArgumentList $argument -PassThru
    $null = $p.Handle
    if (-not $p.WaitForExit(60000)) { throw "$quoi : pas de réponse" }
    if ($p.ExitCode -ne $code) { throw "$quoi : code $($p.ExitCode) au lieu de $code" }
}
try {
    $trouve = (& $exe --maj-verifier | Out-String).Trim()
    if ($trouve -ne '9.0.0') { throw "version trouvée : '$trouve'" }
    # Zonshot ouvert, fenêtre affichée : le cas le plus courant au moment d'une mise à jour.
    Start-Process $exe
    Start-Sleep 8
    $avant = @(Get-Process Zonshot)
    if ($avant.Count -lt 2) { throw "la fenêtre de Zonshot ne s'est pas ouverte" }
    Lancer 'mise à jour' '--maj-installer' 0
    $attendu = (Get-FileHash $programme).Hash
    $fin = (Get-Date).AddSeconds(60)
    while ((Get-FileHash $exe).Hash -ne $attendu -or -not (Get-Process Zonshot -ErrorAction SilentlyContinue)) {
        if ((Get-Date) -gt $fin) { throw "l'installateur n'a pas remplacé puis relancé Zonshot" }
        Start-Sleep 2
    }
    Start-Sleep 5
    $restes = @($avant | Where-Object { -not $_.HasExited })
    if ($restes.Count) { throw "l'ancien Zonshot tourne encore ($($restes.Count) processus)" }
    if (Get-Process Zonshot-Installateur -ErrorAction SilentlyContinue) { throw "l'installateur est resté ouvert" }
    Get-Process Zonshot -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep 2
    Copy-Item $essai $exe -Force

    # Installateur modifié après la signature : refusé
    Add-Content -Path $publie -Value 'x' -NoNewline
    Lancer 'installateur modifié' '--maj-installer' 2
    # Fiche modifiée : refusée
    (Get-Content -Raw $fiche).Replace('9.0.0', '9.9.0') | Set-Content -NoNewline $fiche
    Lancer 'fiche modifiée' '--maj-verifier' 1
    Write-Host 'Mise à jour : tous les essais sont bons.'
} finally { Stop-Process -Id $serveur.Id -Force }
exit 0
