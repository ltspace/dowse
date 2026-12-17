<#
.SYNOPSIS
  Build a Microsoft Store-ready (or local self-signed) MSIX package for Dowse.

.DESCRIPTION
  Packages `dowse-app.exe` (Tauri 2 desktop overlay) and `dowse.exe` (CLI + read-only MCP server,
  exposed via `uap3:AppExecutionAlias`) into a validated Windows x64 `.msix` archive using the
  Windows 10/11 SDK (`makepri.exe` + `makeappx.exe`).

  For Microsoft Partner Center uploads:
    Pass the exact values shown under Partner Center -> Product management -> Product identity:
      .\scripts\build-msix.ps1 `
        -IdentityName "12345Publisher.Dowse" `
        -Publisher "CN=XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX" `
        -PublisherDisplayName "Your Publisher Display Name" `
        -DisplayName "Dowse"
    (Microsoft Store re-signs uploaded `.msix` packages with Microsoft's Store certificate,
    so `-SelfSign` is NOT required for Partner Center uploads.)

  For local sideload testing on your own PC:
      .\scripts\build-msix.ps1 -SelfSign
#>
[CmdletBinding()]
param(
    [string]$IdentityName = $(if ($env:MSIX_IDENTITY_NAME) { $env:MSIX_IDENTITY_NAME } else { "ltspace.dowse" }),
    [string]$Publisher = $(if ($env:MSIX_PUBLISHER) { $env:MSIX_PUBLISHER } else { "CN=ltspace" }),
    [string]$PublisherDisplayName = $(if ($env:MSIX_PUBLISHER_DISPLAY_NAME) { $env:MSIX_PUBLISHER_DISPLAY_NAME } else { "ltspace" }),
    [string]$DisplayName = $(if ($env:MSIX_DISPLAY_NAME) { $env:MSIX_DISPLAY_NAME } else { "Dowse" }),
    [string]$Version = "",
    [ValidateSet("x64", "arm64")]
    [string]$Arch = "x64",
    [switch]$SkipBuild,
    [switch]$KeepStaging,
    [switch]$SelfSign,
    [string]$CertThumbprint = ""
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$TauriDir = Join-Path $RepoRoot "crates\dowse-app\src-tauri"
$AppDir = Join-Path $RepoRoot "crates\dowse-app"
$TauriConfPath = Join-Path $TauriDir "tauri.conf.json"
$TemplatePath = Join-Path $TauriDir "windows\msix\AppxManifest.xml.template"
$SourceIconPath = Join-Path $TauriDir "icons\icon.png"

if (-not (Test-Path $TauriConfPath)) {
    throw "Cannot find tauri.conf.json at $TauriConfPath"
}
if (-not (Test-Path $TemplatePath)) {
    throw "Cannot find AppxManifest template at $TemplatePath"
}
if (-not (Test-Path $SourceIconPath)) {
    throw "Cannot find 512x512 source icon at $SourceIconPath"
}

function Find-WindowsSdkTool {
    param([Parameter(Mandatory = $true)][string]$ToolName)

    $onPath = Get-Command $ToolName -ErrorAction SilentlyContinue
    if ($onPath) {
        return $onPath.Source
    }

    $kitsRoot = "${env:ProgramFiles(x86)}\Windows Kits\10\bin"
    if (Test-Path $kitsRoot) {
        $hostArch = if ([Environment]::Is64BitOperatingSystem) { "x64" } else { "x86" }
        $candidates = @(Get-ChildItem -Path $kitsRoot -Directory |
            Where-Object { $_.Name -match '^\d+\.\d+\.\d+\.\d+$' } |
            Sort-Object { [Version]$_.Name } -Descending)
        foreach ($verDir in $candidates) {
            $candidate = Join-Path $verDir.FullName "$hostArch\$ToolName"
            if (Test-Path $candidate) {
                return $candidate
            }
        }
    }

    $ackCandidate = Join-Path "${env:ProgramFiles(x86)}\Windows Kits\10\App Certification Kit" $ToolName
    if (Test-Path $ackCandidate) {
        return $ackCandidate
    }

    throw "Required Windows SDK tool '$ToolName' was not found. Install the Windows 10/11 SDK."
}

function ConvertTo-FourPartVersion {
    param([Parameter(Mandatory = $true)][string]$SemVer)
    $clean = ($SemVer.Trim() -replace '^v', '' -split '-')[0]
    $parts = @($clean -split '\.')
    if ($parts.Count -eq 3) {
        # Microsoft Store requires the 4th segment (Revision) of Desktop Bridge MSIX packages to be 0.
        return "$($parts[0]).$($parts[1]).$($parts[2]).0"
    }
    if ($parts.Count -eq 4) {
        return $clean
    }
    throw "Unsupported version format '$SemVer' (expected X.Y.Z or X.Y.Z.0)."
}

function ConvertTo-XmlEscaped {
    param([Parameter(Mandatory = $true)][string]$Text)
    return [System.Security.SecurityElement]::Escape($Text)
}

Add-Type -AssemblyName System.Drawing

function Write-ScaledPng {
    param(
        [Parameter(Mandatory = $true)][System.Drawing.Image]$SourceImage,
        [Parameter(Mandatory = $true)][string]$DestinationPath,
        [Parameter(Mandatory = $true)][int]$CanvasWidth,
        [Parameter(Mandatory = $true)][int]$CanvasHeight,
        [double]$IconFillRatio = 1.0
    )

    $parent = Split-Path -Parent $DestinationPath
    if (-not (Test-Path $parent)) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
    }

    $bmp = New-Object System.Drawing.Bitmap($CanvasWidth, $CanvasHeight, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    try {
        $bmp.SetResolution(96.0, 96.0)
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        try {
            $g.Clear([System.Drawing.Color]::Transparent)
            $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
            $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
            $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
            $g.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality

            $side = [Math]::Max(1, [int][Math]::Round([Math]::Min($CanvasWidth, $CanvasHeight) * $IconFillRatio))
            $offsetX = [int][Math]::Floor(($CanvasWidth - $side) / 2.0)
            $offsetY = [int][Math]::Floor(($CanvasHeight - $side) / 2.0)
            $g.DrawImage($SourceImage, $offsetX, $offsetY, $side, $side)
        } finally {
            $g.Dispose()
        }
        $bmp.Save($DestinationPath, [System.Drawing.Imaging.ImageFormat]::Png)
    } finally {
        $bmp.Dispose()
    }
}

$tauriConf = Get-Content -Raw -Encoding UTF8 $TauriConfPath | ConvertFrom-Json
$rawVersion = if ($Version) { $Version } else { [string]$tauriConf.version }
$version4Part = ConvertTo-FourPartVersion -SemVer $rawVersion

$makePriExe = Find-WindowsSdkTool -ToolName "makepri.exe"
$makeAppxExe = Find-WindowsSdkTool -ToolName "makeappx.exe"
Write-Host "Using makepri : $makePriExe"
Write-Host "Using makeappx: $makeAppxExe"

$releaseDir = Join-Path $RepoRoot "target\release"
$cliExe = Join-Path $releaseDir "dowse.exe"
$guiExe = Join-Path $releaseDir "dowse-app.exe"

if (-not $SkipBuild) {
    Push-Location $RepoRoot
    try {
        Write-Host "==> Building release CLI sidecar (dowse.exe)..."
        & cargo build --release -p dowse
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release -p dowse failed ($LASTEXITCODE)" }

        $sidecarDir = Join-Path $TauriDir "binaries"
        New-Item -ItemType Directory -Force -Path $sidecarDir | Out-Null
        $triple = if ($Arch -eq "arm64") { "aarch64-pc-windows-msvc" } else { "x86_64-pc-windows-msvc" }
        Copy-Item -Force $cliExe (Join-Path $sidecarDir "dowse-$triple.exe")

        Write-Host "==> Building Svelte frontend..."
        Push-Location $AppDir
        try {
            & npm run build
            if ($LASTEXITCODE -ne 0) { throw "npm run build failed ($LASTEXITCODE)" }
        } finally {
            Pop-Location
        }

        Write-Host "==> Building release desktop app (dowse-app.exe)..."
        & cargo build --release -p dowse-app
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release -p dowse-app failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
}

if (-not (Test-Path $cliExe)) {
    throw "Missing CLI binary at $cliExe (run without -SkipBuild first)."
}
if (-not (Test-Path $guiExe)) {
    throw "Missing desktop binary at $guiExe (run without -SkipBuild first)."
}

$msixRoot = Join-Path $releaseDir "bundle\msix"
$stageDir = Join-Path $msixRoot "staging"
$assetsDir = Join-Path $stageDir "Assets"

if (Test-Path $stageDir) {
    Remove-Item -Recurse -Force $stageDir
}
New-Item -ItemType Directory -Force -Path $assetsDir | Out-Null

Copy-Item -Force $guiExe (Join-Path $stageDir "dowse-app.exe")
Copy-Item -Force $cliExe (Join-Path $stageDir "dowse.exe")

Write-Host "==> Generating multi-DPI MSIX Store & unplated taskbar assets..."
$srcImg = [System.Drawing.Image]::FromFile($SourceIconPath)
try {
    # Base + scale-100 / scale-200 / scale-400 tile & Store logos
    $tileSpecs = @(
        @{ Base = "StoreLogo";        W = 50;  H = 50;  Fill = 1.00; Scales = @(100, 200, 400) },
        @{ Base = "Square44x44Logo";  W = 44;  H = 44;  Fill = 1.00; Scales = @(100, 200, 400) },
        @{ Base = "Square71x71Logo";  W = 71;  H = 71;  Fill = 1.00; Scales = @(100, 200) },
        @{ Base = "Square150x150Logo";W = 150; H = 150; Fill = 0.72; Scales = @(100, 200) },
        @{ Base = "Wide310x150Logo";  W = 310; H = 150; Fill = 0.72; Scales = @(100, 200) },
        @{ Base = "Square310x310Logo";W = 310; H = 310; Fill = 0.68; Scales = @(100, 200) }
    )
    foreach ($spec in $tileSpecs) {
        Write-ScaledPng -SourceImage $srcImg -DestinationPath (Join-Path $assetsDir "$($spec.Base).png") -CanvasWidth $spec.W -CanvasHeight $spec.H -IconFillRatio $spec.Fill
        foreach ($sc in $spec.Scales) {
            $sw = [int][Math]::Round($spec.W * ($sc / 100.0))
            $sh = [int][Math]::Round($spec.H * ($sc / 100.0))
            Write-ScaledPng -SourceImage $srcImg -DestinationPath (Join-Path $assetsDir "$($spec.Base).scale-$sc.png") -CanvasWidth $sw -CanvasHeight $sh -IconFillRatio $spec.Fill
        }
    }

    # Taskbar / Start Menu / Alt+Tab crisp targetsize + unplated variants
    foreach ($ts in @(16, 24, 32, 48, 256)) {
        Write-ScaledPng -SourceImage $srcImg -DestinationPath (Join-Path $assetsDir "Square44x44Logo.targetsize-$ts.png") -CanvasWidth $ts -CanvasHeight $ts -IconFillRatio 1.0
        Write-ScaledPng -SourceImage $srcImg -DestinationPath (Join-Path $assetsDir "Square44x44Logo.targetsize-${ts}_altform-unplated.png") -CanvasWidth $ts -CanvasHeight $ts -IconFillRatio 1.0
        Write-ScaledPng -SourceImage $srcImg -DestinationPath (Join-Path $assetsDir "Square44x44Logo.targetsize-${ts}_altform-lightunplated.png") -CanvasWidth $ts -CanvasHeight $ts -IconFillRatio 1.0
    }
} finally {
    $srcImg.Dispose()
}

Write-Host "==> Rendering AppxManifest.xml (Identity='$IdentityName', Version='$version4Part', Arch='$Arch')..."
$manifestXml = Get-Content -Raw -Encoding UTF8 $TemplatePath
$manifestXml = $manifestXml.Replace("{{IDENTITY_NAME}}", (ConvertTo-XmlEscaped $IdentityName))
$manifestXml = $manifestXml.Replace("{{PUBLISHER}}", (ConvertTo-XmlEscaped $Publisher))
$manifestXml = $manifestXml.Replace("{{PUBLISHER_DISPLAY_NAME}}", (ConvertTo-XmlEscaped $PublisherDisplayName))
$manifestXml = $manifestXml.Replace("{{DISPLAY_NAME}}", (ConvertTo-XmlEscaped $DisplayName))
$manifestXml = $manifestXml.Replace("{{VERSION_4PART}}", (ConvertTo-XmlEscaped $version4Part))
$manifestXml = $manifestXml.Replace("{{ARCH}}", (ConvertTo-XmlEscaped $Arch))

$manifestOutPath = Join-Path $stageDir "AppxManifest.xml"
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($manifestOutPath, $manifestXml, $utf8NoBom)

Write-Host "==> Compiling PRI resource index (resources.pri)..."
$priConfigPath = Join-Path $msixRoot "priconfig.xml"
if (Test-Path $priConfigPath) { Remove-Item -Force $priConfigPath }
& $makePriExe createconfig /cf $priConfigPath /dq "en-US" /o | Out-Host
if ($LASTEXITCODE -ne 0) { throw "makepri createconfig failed ($LASTEXITCODE)" }

# Remove <packaging> auto-split rules from priconfig.xml so standalone .msix uploads
# to Microsoft Partner Center contain a single unified resources.pri (without split
# resources.scale-*.pri files that Partner Center rejects outside .msixbundle).
[xml]$priXml = Get-Content -Raw -Encoding UTF8 $priConfigPath
foreach ($pkgNode in @($priXml.SelectNodes("//packaging"))) {
    if ($null -ne $pkgNode -and $null -ne $pkgNode.ParentNode) {
        [void]$pkgNode.ParentNode.RemoveChild($pkgNode)
    }
}
$priXml.Save($priConfigPath)

& $makePriExe new /pr $stageDir /cf $priConfigPath /mn $manifestOutPath /of (Join-Path $stageDir "resources.pri") /o | Out-Host
if ($LASTEXITCODE -ne 0) { throw "makepri new failed ($LASTEXITCODE)" }
Remove-Item -Force $priConfigPath -ErrorAction SilentlyContinue

$outMsixName = "dowse_${rawVersion}_${Arch}.msix"
$outMsixPath = Join-Path $msixRoot $outMsixName
if (Test-Path $outMsixPath) { Remove-Item -Force $outMsixPath }

Write-Host "==> Packing and schema-validating MSIX ($outMsixPath)..."
& $makeAppxExe pack /o /d $stageDir /p $outMsixPath | Out-Host
if ($LASTEXITCODE -ne 0) { throw "makeappx pack failed ($LASTEXITCODE)" }

if (-not $KeepStaging -and (Test-Path $stageDir)) {
    Remove-Item -Recurse -Force $stageDir
}

if ($SelfSign -or $CertThumbprint) {
    $signToolExe = Find-WindowsSdkTool -ToolName "signtool.exe"
    $thumb = $CertThumbprint
    if (-not $thumb) {
        $existing = Get-ChildItem Cert:\CurrentUser\My |
            Where-Object { $_.Subject -eq $Publisher -and $_.NotAfter -gt (Get-Date).AddDays(7) -and $_.HasPrivateKey } |
            Sort-Object NotAfter -Descending |
            Select-Object -First 1
        if ($existing) {
            $thumb = $existing.Thumbprint
            Write-Host "Reusing CurrentUser certificate thumbprint: $thumb"
        } else {
            Write-Host "Creating local self-signed CodeSigning certificate for '$Publisher'..."
            $cert = New-SelfSignedCertificate `
                -Type Custom `
                -Subject $Publisher `
                -KeyUsage DigitalSignature `
                -FriendlyName "Dowse Local MSIX Dev Cert" `
                -CertStoreLocation "Cert:\CurrentUser\My" `
                -TextExtension @("2.5.29.37={text}1.3.6.1.5.5.7.3.3", "2.5.29.19={text}")
            $thumb = $cert.Thumbprint
        }
    }
    Write-Host "==> Signing MSIX with certificate $thumb..."
    & $signToolExe sign /fd SHA256 /sha1 $thumb $outMsixPath | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "signtool sign failed ($LASTEXITCODE)" }
}

$sizeBytes = (Get-Item $outMsixPath).Length
$sizeMiB = [Math]::Round($sizeBytes / 1MB, 2)
$sha256 = (Get-FileHash -Algorithm SHA256 -Path $outMsixPath).Hash.ToLowerInvariant()
$shaFile = "$outMsixPath.sha256"
[System.IO.File]::WriteAllText($shaFile, "$sha256  $outMsixName`n", $utf8NoBom)

Write-Host ""
Write-Host "MSIX package ready:"
Write-Host "  Path   : $outMsixPath"
Write-Host "  Size   : $sizeBytes bytes ($sizeMiB MiB)"
Write-Host "  SHA256 : $sha256"
