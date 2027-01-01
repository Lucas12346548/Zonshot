[CmdletBinding()]
param(
    [string]$Output = (Join-Path $PSScriptRoot '../../dist'),
    [string]$IdentityName = $env:ZONSHOT_MSIX_NAME,
    [string]$Publisher = $env:ZONSHOT_MSIX_PUBLISHER,
    [string]$PublisherDisplayName = $env:ZONSHOT_MSIX_DISPLAY_NAME,
    [string]$SigningThumbprint = $env:ZONSHOT_MSIX_SIGNING_THUMBPRINT,
    [uint16]$TestRevision = 0,
    [switch]$UseExistingBuild
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = (Resolve-Path "$PSScriptRoot/../..").Path
$target = 'x86_64-pc-windows-msvc'
$sdk = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin" -Directory |
    Where-Object { Test-Path "$($_.FullName)/x64/makeappx.exe" } |
    Sort-Object Name -Descending | Select-Object -First 1
if (!$sdk) { throw 'Windows SDK x64 introuvable.' }
$make = Join-Path $sdk.FullName 'x64/makeappx.exe'
function Invoke-Checked([string]$Tool, [string[]]$Arguments) {
    & $Tool @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Tool a échoué ($LASTEXITCODE)." }
}
$work = Join-Path ([IO.Path]::GetTempPath()) "zonshot-msix-$([guid]::NewGuid())"
$stage = Join-Path $work 'stage'
$verify = Join-Path $work 'verify'
Push-Location $root
try {
    New-Item -ItemType Directory -Force $Output, "$stage/Assets" | Out-Null
    $Output = (Resolve-Path $Output).Path
    if (!$UseExistingBuild) {
        Invoke-Checked cargo @('build','--release','--locked','--target',$target,'-p','zonshot')
        Invoke-Checked cargo @('build','--release','--locked','--target',$target,'-p','zonshot-installateur')
    }
    $release = Join-Path $root "target/$target/release"
    $exe = Join-Path $release 'zonshot.exe'
    Copy-Item $exe "$stage/Zonshot.exe"
    Copy-Item "$release/zonshot-installateur.exe" "$Output/ZonShot-Setup.exe"
    Copy-Item 'LICENSE' "$stage/LICENSE.txt"
    Compress-Archive -LiteralPath "$stage/Zonshot.exe","$stage/LICENSE.txt" -DestinationPath "$Output/ZonShot-Portable.zip" -Force
    [xml]$xml = Get-Content "$PSScriptRoot/AppxManifest.xml" -Raw
    $identity = $xml.Package.Identity
    $version = [regex]::Match((Get-Content Cargo.toml -Raw),'(?m)^version = "(\d+\.\d+\.\d+)"').Groups[1].Value
    if (!$version) { throw 'Version Cargo introuvable.' }
    $identity.Version = "$version.0"
    $values = @(@($IdentityName,$Publisher,$PublisherDisplayName) | Where-Object { ![string]::IsNullOrWhiteSpace($_) })
    if ($values.Count -eq 3) {
        $identity.Name = $IdentityName
        $identity.Publisher = $Publisher
        $xml.Package.Properties.PublisherDisplayName = $PublisherDisplayName
    } elseif ($values.Count -gt 0) { throw 'Les trois valeurs Partner Center sont requises.' }
    if ($identity.Name -eq 'Zonshot.LocalTest') { Write-Warning 'Identité locale de test. Ce package est réservé aux essais.' }
    if ($TestRevision) {
        if ($identity.Name -ne 'Zonshot.LocalTest') { throw 'Révision locale réservée aux builds de test.' }
        $identity.Version = "$version.$TestRevision"
    }
    $xml.Save("$stage/AppxManifest.xml")
    Add-Type -AssemblyName System.Drawing
    $logo = [Drawing.Image]::FromFile("$root/assets/logo.png")
    try {
        foreach ($size in 44,50,150) {
            $name = if ($size -eq 50) { 'StoreLogo' } else { "Square${size}x${size}Logo" }
            $image = [Drawing.Bitmap]::new($size,$size)
            $graphics = [Drawing.Graphics]::FromImage($image)
            try {
                $graphics.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
                $graphics.DrawImage($logo,0,0,$size,$size)
                $image.Save("$stage/Assets/$name.png",[Drawing.Imaging.ImageFormat]::Png)
            } finally { $graphics.Dispose(); $image.Dispose() }
        }
    } finally { $logo.Dispose() }
    $package = "$Output/ZonShot.msix"
    Invoke-Checked $make @('pack','/d',$stage,'/p',$package,'/o')
    Invoke-Checked $make @('unpack','/p',$package,'/d',$verify,'/o')
    [xml]$unpacked = Get-Content "$verify/AppxManifest.xml" -Raw
    if ($unpacked.Package.Identity.Name -ne $identity.Name -or $unpacked.Package.Identity.Publisher -ne $identity.Publisher -or
        $unpacked.Package.Identity.Version -ne $identity.Version -or $unpacked.Package.Applications.Application.Executable -ne 'Zonshot.exe') {
        throw 'Identité, version ou exécutable incohérent.'
    }
    if (!(Test-Path "$verify/AppxBlockMap.xml")) { throw 'Carte des blocs absente.' }
    foreach ($file in Get-ChildItem $stage -File -Recurse) {
        $relative = $file.FullName.Substring($stage.Length + 1)
        if ((Get-FileHash $file.FullName).Hash -ne (Get-FileHash "$verify/$relative").Hash) {
            throw "Contenu différent après extraction : $relative"
        }
    }
    Expand-Archive -LiteralPath "$Output/ZonShot-Portable.zip" -DestinationPath "$work/portable"
    if ((Get-FileHash $exe).Hash -ne (Get-FileHash "$work/portable/Zonshot.exe").Hash) { throw 'ZIP invalide.' }
    # Le package Store reste un artifact distinct quand Partner Center est configuré.
    $testIdentity = $identity.Name -eq 'Zonshot.LocalTest'
    if ($testIdentity -or $SigningThumbprint) {
        $signTool = Join-Path $sdk.FullName 'x64/signtool.exe'
        $temporary = $false
        if ($SigningThumbprint) {
            if ($SigningThumbprint -notmatch '^[0-9a-fA-F]{40}$') { throw 'Empreinte de certificat invalide.' }
            $cert = Get-Item "Cert:/CurrentUser/My/$SigningThumbprint"
        } else {
            $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject $identity.Publisher -KeyExportPolicy NonExportable -HashAlgorithm SHA256 -CertStoreLocation Cert:/CurrentUser/My -NotAfter (Get-Date).AddMonths(6)
            $temporary = $true
        }
        try {
            if ($cert.Subject -ne $identity.Publisher -or !$cert.HasPrivateKey) { throw 'Certificat incompatible avec cette identité MSIX.' }
            Invoke-Checked $signTool @('sign','/fd','SHA256','/sha1',$cert.Thumbprint,$package)
            $signature = Get-AuthenticodeSignature -LiteralPath $package
            if ($signature.SignerCertificate.Thumbprint -ne $cert.Thumbprint) { throw 'Le signataire du MSIX ne correspond pas au certificat choisi.' }
            if ($testIdentity) {
                Export-Certificate -Cert $cert -FilePath "$Output/ZonShot-Test.cer" | Out-Null
            } else {
                Invoke-Checked $signTool @('verify','/pa',$package)
            }
        } finally {
            if ($temporary) { Remove-Item -LiteralPath "Cert:/CurrentUser/My/$($cert.Thumbprint)" -DeleteKey }
        }
    }
    Get-FileHash "$Output/ZonShot-Setup.exe","$Output/ZonShot-Portable.zip",$package
} finally {
    Pop-Location
    if (Test-Path $work) { Remove-Item -LiteralPath $work -Recurse -Force }
}
