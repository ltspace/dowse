param(
    [string]$AppPath = "",
    [string]$OutDir = "",
    [switch]$SkipRestoreOriginal
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
if ([string]::IsNullOrWhiteSpace($AppPath)) {
    $AppPath = Join-Path $repoRoot "target\release\dowse-app.exe"
}
$AppPath = (Resolve-Path -LiteralPath $AppPath).Path

if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path ([System.IO.Path]::GetTempPath()) ("dowse-gui-smoke-" + (Get-Date -Format "yyyyMMdd-HHmmss"))
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

Add-Type @"
using System;
using System.Runtime.InteropServices;

public static class DowseGuiSmokeWin32 {
    public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

    [DllImport("user32.dll")]
    public static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);

    [DllImport("user32.dll")]
    public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);

    [DllImport("user32.dll")]
    public static extern bool IsWindowVisible(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);

    [DllImport("user32.dll")]
    public static extern bool SetForegroundWindow(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool BringWindowToTop(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern uint SendInput(uint nInputs, INPUT[] pInputs, int cbSize);

    [DllImport("user32.dll")]
    public static extern bool SetProcessDPIAware();

    [StructLayout(LayoutKind.Sequential)]
    public struct RECT {
        public int Left;
        public int Top;
        public int Right;
        public int Bottom;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct INPUT {
        public uint type;
        public InputUnion u;
    }

    [StructLayout(LayoutKind.Explicit)]
    public struct InputUnion {
        [FieldOffset(0)] public MOUSEINPUT mi;
        [FieldOffset(0)] public KEYBDINPUT ki;
        [FieldOffset(0)] public HARDWAREINPUT hi;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct MOUSEINPUT {
        public int dx;
        public int dy;
        public uint mouseData;
        public uint dwFlags;
        public uint time;
        public IntPtr dwExtraInfo;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct KEYBDINPUT {
        public ushort wVk;
        public ushort wScan;
        public uint dwFlags;
        public uint time;
        public IntPtr dwExtraInfo;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct HARDWAREINPUT {
        public uint uMsg;
        public ushort wParamL;
        public ushort wParamH;
    }

    public const uint INPUT_KEYBOARD = 1;
    public const uint KEYEVENTF_KEYUP = 0x0002;
    public const uint KEYEVENTF_UNICODE = 0x0004;

    public const ushort VK_CONTROL = 0x11;
    public const ushort VK_ESCAPE = 0x1B;
    public const ushort VK_OEM_PLUS = 0xBB;
    public const ushort VK_OEM_COMMA = 0xBC;
    public const ushort VK_0 = 0x30;

    public static IntPtr FindVisibleWindowForPid(uint targetPid, out RECT outRect) {
        IntPtr found = IntPtr.Zero;
        RECT bestRect = new RECT();
        long bestArea = 0;
        EnumWindows((hWnd, lParam) => {
            uint pid;
            GetWindowThreadProcessId(hWnd, out pid);
            if (pid == targetPid && IsWindowVisible(hWnd)) {
                RECT r;
                if (GetWindowRect(hWnd, out r)) {
                    long w = r.Right - r.Left;
                    long h = r.Bottom - r.Top;
                    long area = w * h;
                    if (w > 100 && h > 100 && area > bestArea) {
                        found = hWnd;
                        bestRect = r;
                        bestArea = area;
                    }
                }
            }
            return true;
        }, IntPtr.Zero);
        outRect = bestRect;
        return found;
    }

    public static void SendKey(ushort vk) {
        INPUT[] inputs = new INPUT[2];
        inputs[0].type = INPUT_KEYBOARD;
        inputs[0].u.ki.wVk = vk;
        inputs[1].type = INPUT_KEYBOARD;
        inputs[1].u.ki.wVk = vk;
        inputs[1].u.ki.dwFlags = KEYEVENTF_KEYUP;
        SendInput(2, inputs, Marshal.SizeOf(typeof(INPUT)));
    }

    public static void SendCtrlKey(ushort vk) {
        INPUT[] inputs = new INPUT[4];
        inputs[0].type = INPUT_KEYBOARD;
        inputs[0].u.ki.wVk = VK_CONTROL;
        inputs[1].type = INPUT_KEYBOARD;
        inputs[1].u.ki.wVk = vk;
        inputs[2].type = INPUT_KEYBOARD;
        inputs[2].u.ki.wVk = vk;
        inputs[2].u.ki.dwFlags = KEYEVENTF_KEYUP;
        inputs[3].type = INPUT_KEYBOARD;
        inputs[3].u.ki.wVk = VK_CONTROL;
        inputs[3].u.ki.dwFlags = KEYEVENTF_KEYUP;
        SendInput(4, inputs, Marshal.SizeOf(typeof(INPUT)));
    }

    public static void SendText(string text) {
        foreach (char c in text) {
            INPUT[] inputs = new INPUT[2];
            inputs[0].type = INPUT_KEYBOARD;
            inputs[0].u.ki.wScan = (ushort)c;
            inputs[0].u.ki.dwFlags = KEYEVENTF_UNICODE;
            inputs[1].type = INPUT_KEYBOARD;
            inputs[1].u.ki.wScan = (ushort)c;
            inputs[1].u.ki.dwFlags = KEYEVENTF_UNICODE | KEYEVENTF_KEYUP;
            SendInput(2, inputs, Marshal.SizeOf(typeof(INPUT)));
            System.Threading.Thread.Sleep(25);
        }
    }
}
"@

[DowseGuiSmokeWin32]::SetProcessDPIAware() | Out-Null

$dataDir = Join-Path $env:LOCALAPPDATA "dowse\data"
$cfgPath = Join-Path $dataDir "config.json"
$bakPath = Join-Path $OutDir "config.json.bak"
$logPath = Join-Path $dataDir "logs\dowse.log"

$origMcpPids = @(Get-Process -Name dowse -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id)
$origAppProcs = @(Get-Process -Name dowse-app -ErrorAction SilentlyContinue)
$origAppPath = $null
foreach ($p in $origAppProcs) {
    if ($p.Path -and (Test-Path -LiteralPath $p.Path)) {
        $origAppPath = $p.Path
        break
    }
}
Write-Output "BASELINE app=$AppPath"
Write-Output "BASELINE origAppPath=$origAppPath"
Write-Output "BASELINE mcpPids=$($origMcpPids -join ',')"

$hadConfig = Test-Path -LiteralPath $cfgPath
$origHash = $null
if ($hadConfig) {
    Copy-Item -LiteralPath $cfgPath -Destination $bakPath -Force
    $origHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $bakPath).Hash
    Write-Output "BACKUP config.json SHA256=$origHash"
} else {
    Write-Output "BACKUP config.json not present before run"
}

$logOffset = 0
if (Test-Path -LiteralPath $logPath) {
    $logOffset = (Get-Item -LiteralPath $logPath).Length
}

function Read-ConfigJson {
    if (-not (Test-Path -LiteralPath $cfgPath)) { return $null }
    return Get-Content -LiteralPath $cfgPath -Raw -Encoding UTF8 | ConvertFrom-Json
}

function Wait-WindowState($pidToFind, [bool]$expectedVisible) {
    $rect = New-Object DowseGuiSmokeWin32+RECT
    for ($i = 0; $i -lt 30; $i++) {
        $hwnd = [DowseGuiSmokeWin32]::FindVisibleWindowForPid([uint32]$pidToFind, [ref]$rect)
        $isVis = ($hwnd -ne [IntPtr]::Zero)
        if ($isVis -eq $expectedVisible) {
            return @{ Hwnd = $hwnd; Rect = $rect }
        }
        Start-Sleep -Milliseconds 150
    }
    throw "Timed out waiting for window visibility=$expectedVisible for PID $pidToFind"
}

function Focus-Window($pidToFind) {
    $info = Wait-WindowState $pidToFind $true
    [DowseGuiSmokeWin32]::BringWindowToTop($info.Hwnd) | Out-Null
    [DowseGuiSmokeWin32]::SetForegroundWindow($info.Hwnd) | Out-Null
    Start-Sleep -Milliseconds 300
    $rect = New-Object DowseGuiSmokeWin32+RECT
    [DowseGuiSmokeWin32]::GetWindowRect($info.Hwnd, [ref]$rect) | Out-Null
    return @{ Hwnd = $info.Hwnd; Rect = $rect }
}

function Capture-Rect($rect, $fileName) {
    $outFile = Join-Path $OutDir $fileName
    $w = [Math]::Max(1, $rect.Right - $rect.Left)
    $h = [Math]::Max(1, $rect.Bottom - $rect.Top)
    $bmp = New-Object System.Drawing.Bitmap($w, $h)
    $gfx = [System.Drawing.Graphics]::FromImage($bmp)
    $gfx.CopyFromScreen($rect.Left, $rect.Top, 0, 0, $bmp.Size)
    $bmp.Save($outFile, [System.Drawing.Imaging.ImageFormat]::Png)
    $gfx.Dispose()
    $bmp.Dispose()
    Write-Output "CAPTURED $outFile (${w}x${h})"
}

function Assert-Scale($expected, $label) {
    $cfg = Read-ConfigJson
    $actual = if ($null -ne $cfg) { $cfg.ui_scale } else { $null }
    if ($null -eq $actual) { $actual = -1 }
    if ([Math]::Abs([double]$actual - [double]$expected) -gt 1e-6) {
        throw "ASSERT FAILED [$label]: expected ui_scale=$expected, got $actual"
    }
    Write-Output "PASS [$label]: ui_scale=$actual"
}

$failed = $false
try {
    # Stop existing dowse-app only; never touch dowse MCP processes.
    Get-Process -Name dowse-app -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Milliseconds 800

    # Launch candidate and verify single-instance reopen shows the window.
    $proc = Start-Process -FilePath $AppPath -PassThru
    Write-Output "LAUNCHED PID=$($proc.Id)"
    Start-Sleep -Milliseconds 2500
    Start-Process -FilePath $AppPath | Out-Null

    $winInfo = Focus-Window $proc.Id
    Write-Output "PASS [single-instance show]: hwnd=$($winInfo.Hwnd)"

    # Verify Escape hides and second launch reopens.
    [DowseGuiSmokeWin32]::SendKey([DowseGuiSmokeWin32]::VK_ESCAPE)
    Wait-WindowState $proc.Id $false | Out-Null
    Write-Output "PASS [Escape hides window]"
    Start-Process -FilePath $AppPath | Out-Null
    $winInfo = Focus-Window $proc.Id
    Write-Output "PASS [single-instance reopen after Escape]"

    # Type query and capture 100% screenshot.
    [DowseGuiSmokeWin32]::SendText("dowse")
    Start-Sleep -Milliseconds 900
    Capture-Rect $winInfo.Rect "smoke-100pct.png"

    # Ctrl+= x2 -> 1.2
    [DowseGuiSmokeWin32]::SendCtrlKey([DowseGuiSmokeWin32]::VK_OEM_PLUS)
    Start-Sleep -Milliseconds 250
    [DowseGuiSmokeWin32]::SendCtrlKey([DowseGuiSmokeWin32]::VK_OEM_PLUS)
    Start-Sleep -Milliseconds 700
    Assert-Scale 1.2 "Ctrl+= x2"
    Capture-Rect $winInfo.Rect "smoke-120pct.png"

    # Ctrl+= x3 -> clamped at 1.5
    [DowseGuiSmokeWin32]::SendCtrlKey([DowseGuiSmokeWin32]::VK_OEM_PLUS)
    Start-Sleep -Milliseconds 250
    [DowseGuiSmokeWin32]::SendCtrlKey([DowseGuiSmokeWin32]::VK_OEM_PLUS)
    Start-Sleep -Milliseconds 250
    [DowseGuiSmokeWin32]::SendCtrlKey([DowseGuiSmokeWin32]::VK_OEM_PLUS)
    Start-Sleep -Milliseconds 700
    Assert-Scale 1.5 "Ctrl+= x3 (clamped 1.5)"
    Capture-Rect $winInfo.Rect "smoke-150pct.png"

    # Open Settings at 150% (toast must clear automatically)
    [DowseGuiSmokeWin32]::SendCtrlKey([DowseGuiSmokeWin32]::VK_OEM_COMMA)
    Start-Sleep -Milliseconds 700
    Capture-Rect $winInfo.Rect "smoke-settings-150pct.png"

    # Close Settings (Esc), reset zoom (Ctrl+0)
    [DowseGuiSmokeWin32]::SendKey([DowseGuiSmokeWin32]::VK_ESCAPE)
    Start-Sleep -Milliseconds 500
    [DowseGuiSmokeWin32]::SendCtrlKey([DowseGuiSmokeWin32]::VK_0)
    Start-Sleep -Milliseconds 700
    Assert-Scale 1.0 "Ctrl+0 reset"

    # Set zoom to 1.2 and restart to verify persistence across launches.
    [DowseGuiSmokeWin32]::SendCtrlKey([DowseGuiSmokeWin32]::VK_OEM_PLUS)
    Start-Sleep -Milliseconds 250
    [DowseGuiSmokeWin32]::SendCtrlKey([DowseGuiSmokeWin32]::VK_OEM_PLUS)
    Start-Sleep -Milliseconds 700
    Assert-Scale 1.2 "pre-restart 1.2"

    Stop-Process -Id $proc.Id -Force
    Start-Sleep -Milliseconds 900
    $proc2 = Start-Process -FilePath $AppPath -PassThru
    Start-Sleep -Milliseconds 2500
    Start-Process -FilePath $AppPath | Out-Null
    $winInfo2 = Focus-Window $proc2.Id
    [DowseGuiSmokeWin32]::SendText("dowse")
    Start-Sleep -Milliseconds 900
    Assert-Scale 1.2 "post-restart persisted 1.2"
    Capture-Rect $winInfo2.Rect "smoke-restart-120pct.png"

    # Scan newly appended dowse.log lines for panics or zoom failures.
    if (Test-Path -LiteralPath $logPath) {
        $fs = [System.IO.File]::Open($logPath, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::ReadWrite)
        try {
            if ($fs.Length -gt $logOffset) {
                $fs.Seek($logOffset, [System.IO.SeekOrigin]::Begin) | Out-Null
                $sr = New-Object System.IO.StreamReader($fs, [System.Text.Encoding]::UTF8)
                $newLog = $sr.ReadToEnd()
                $zoomFailPattern = "\u8bbe\u7f6e\u754c\u9762\u7f29\u653e.*\u5931\u8d25"
                if ($newLog -match "panic|$zoomFailPattern") {
                    throw "Found panic or zoom failure warning in dowse.log:`n$newLog"
                }
                Write-Output "PASS [dowse.log clean]: zero panics or zoom warnings"
            }
        } finally {
            $fs.Dispose()
        }
    }

    Write-Output "ALL DESKTOP GUI SMOKE CHECKS PASSED (screenshots: $OutDir)"
} catch {
    $failed = $true
    Write-Error "DESKTOP GUI SMOKE FAILED: $_"
} finally {
    Get-Process -Name dowse-app -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Milliseconds 700
    if ($hadConfig) {
        Copy-Item -LiteralPath $bakPath -Destination $cfgPath -Force
        $restoredHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $cfgPath).Hash
        Write-Output "RESTORED config.json SHA256=$restoredHash match=$($restoredHash -eq $origHash)"
        if ($restoredHash -ne $origHash) {
            Write-Error "CRITICAL: restored config.json SHA256 mismatch!"
            $failed = $true
        }
    } elseif (Test-Path -LiteralPath $cfgPath) {
        Remove-Item -LiteralPath $cfgPath -Force
        Write-Output "REMOVED temporary config.json created during smoke"
    }

    if (-not $SkipRestoreOriginal -and $origAppPath -and (Test-Path -LiteralPath $origAppPath)) {
        $origProc = Start-Process -FilePath $origAppPath -PassThru
        Start-Sleep -Milliseconds 1200
        $alive = Get-Process -Id $origProc.Id -ErrorAction SilentlyContinue
        Write-Output "RESTORED original dowse-app PID=$($origProc.Id) alive=$($null -ne $alive)"
    }
    foreach ($mp in $origMcpPids) {
        $mpAlive = Get-Process -Id $mp -ErrorAction SilentlyContinue
        Write-Output "CHECK original dowse MCP PID=$mp alive=$($null -ne $mpAlive)"
        if ($null -eq $mpAlive) {
            Write-Error "Original dowse MCP PID=$mp is no longer running!"
            $failed = $true
        }
    }
}

if ($failed) { exit 1 }
