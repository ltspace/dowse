param(
    [switch]$SkipReleaseBuild,
    [switch]$SkipDesktopSmoke,
    [switch]$NoRequireOcr,
    [string]$ReportDir = ""
)

$ErrorActionPreference = "Stop"
$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$appDir = Join-Path $repoRoot "crates\dowse-app"

if ([string]::IsNullOrWhiteSpace($ReportDir)) {
    $ReportDir = Join-Path ([System.IO.Path]::GetTempPath()) ("dowse-prerelease-" + (Get-Date -Format "yyyyMMdd-HHmmss"))
}
New-Item -ItemType Directory -Force -Path $ReportDir | Out-Null

$results = New-Object System.Collections.Generic.List[object]

function Run-Gate([string]$Name, [scriptblock]$Action) {
    Write-Host ""
    Write-Host "=== [$Name] ===" -ForegroundColor Cyan
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    try {
        & $Action
        $sw.Stop()
        $sec = [Math]::Round($sw.Elapsed.TotalSeconds, 1)
        $results.Add([PSCustomObject]@{ Gate = $Name; Status = "PASS"; Seconds = $sec })
        Write-Host "PASS [$Name] (${sec}s)" -ForegroundColor Green
    } catch {
        $sw.Stop()
        $sec = [Math]::Round($sw.Elapsed.TotalSeconds, 1)
        $results.Add([PSCustomObject]@{ Gate = $Name; Status = "FAIL"; Seconds = $sec })
        Write-Host "FAIL [$Name] (${sec}s): $_" -ForegroundColor Red
        Write-Host ""
        Write-Host "=== PRE-RELEASE SUMMARY ===" -ForegroundColor Yellow
        $results | Format-Table -AutoSize
        Write-Host "Report directory: $ReportDir"
        exit 1
    }
}

function Invoke-Checked([string]$FilePath, [string[]]$Arguments) {
    & $FilePath @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "Command failed (exit $LASTEXITCODE): $FilePath $($Arguments -join ' ')"
    }
}

# Gate 1: Rust format, clippy, workspace tests
Run-Gate "1. Rust quality & workspace tests" {
    Push-Location $repoRoot
    try {
        Invoke-Checked "cargo" @("fmt", "--check")
        Invoke-Checked "cargo" @("clippy", "--workspace", "--all-targets", "--", "-D", "warnings")
        Invoke-Checked "cargo" @("test", "--workspace")
    } finally {
        Pop-Location
    }
}

# Gate 2: Frontend alignment, unit tests, type check, build, full-button E2E matrix
Run-Gate "2. Frontend & full-button E2E" {
    Push-Location $appDir
    try {
        Invoke-Checked "npm" @("run", "check:tauri")
        Invoke-Checked "npm" @("run", "test:unit")
        Invoke-Checked "npm" @("run", "check")
        Invoke-Checked "npm" @("run", "build")
        Invoke-Checked "npm" @("run", "test:e2e")
    } finally {
        Pop-Location
    }
}

# Gate 3: Production release binaries (matching release.yml)
if (-not $SkipReleaseBuild) {
    Run-Gate "3. Production release build" {
        Push-Location $repoRoot
        try {
            Invoke-Checked "cargo" @("build", "--release", "-p", "dowse")
            $binDir = Join-Path $appDir "src-tauri\binaries"
            New-Item -ItemType Directory -Force -Path $binDir | Out-Null
            Copy-Item -Force (Join-Path $repoRoot "target\release\dowse.exe") (Join-Path $binDir "dowse-x86_64-pc-windows-msvc.exe")
        } finally {
            Pop-Location
        }
        Push-Location $appDir
        try {
            Invoke-Checked "npm" @("run", "tauri", "build", "--", "--no-bundle")
        } finally {
            Pop-Location
        }
    }
} else {
    $results.Add([PSCustomObject]@{ Gate = "3. Production release build"; Status = "SKIP"; Seconds = 0 })
}

# Gate 4: Real release CLI, guard, OCR, watch, and MCP stdio smoke
Run-Gate "4. Release CLI/Guard/OCR/Watch/MCP smoke" {
    $dowseBin = Join-Path $repoRoot "target\release\dowse.exe"
    if (-not (Test-Path -LiteralPath $dowseBin)) {
        throw "Missing release CLI binary: $dowseBin (run without -SkipReleaseBuild)"
    }
    $nodeArgs = @((Join-Path $repoRoot "scripts\smoke\cli-mcp-smoke.mjs"), "--bin", $dowseBin)
    if (-not $NoRequireOcr) {
        $nodeArgs += "--require-ocr"
    }
    Invoke-Checked "node" $nodeArgs
}

# Gate 5: Real native desktop GUI smoke (single-instance, Escape, zoom, restart persistence, SHA256 config restore)
if (-not $SkipDesktopSmoke) {
    Run-Gate "5. Native desktop GUI smoke" {
        $appBin = Join-Path $repoRoot "target\release\dowse-app.exe"
        if (-not (Test-Path -LiteralPath $appBin)) {
            throw "Missing release app binary: $appBin (run without -SkipReleaseBuild)"
        }
        $guiDir = Join-Path $ReportDir "gui-smoke"
        Invoke-Checked "powershell.exe" @(
            "-NoProfile",
            "-ExecutionPolicy", "Bypass",
            "-File", (Join-Path $repoRoot "scripts\smoke\desktop-gui-smoke.ps1"),
            "-AppPath", $appBin,
            "-OutDir", $guiDir
        )
    }
} else {
    $results.Add([PSCustomObject]@{ Gate = "5. Native desktop GUI smoke"; Status = "SKIP"; Seconds = 0 })
}

Write-Host ""
Write-Host "=== PRE-RELEASE SUMMARY ===" -ForegroundColor Green
$results | Format-Table -AutoSize
Write-Host "Report directory: $ReportDir"
