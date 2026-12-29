#requires -Version 5.1
# Inspect only the process started here. SW_HIDE windows do not appear in MainWindowHandle.
param(
    [Parameter(Mandatory)][string]$Client,
    [ValidateSet('auto','11','10')][string]$ExpectedWindows = 'auto',
    [ValidateSet('auto','hardware','software','fallback')][string]$Renderer = 'auto'
)

$ErrorActionPreference = 'Stop'
$system = Get-CimInstance Win32_OperatingSystem -Property Version, ProductType
$os = [version]$system.Version
if ($system.ProductType -ne 1 -or $os.Major -ne 10 -or $os.Build -lt 10240) {
    throw "Windows 10 or 11 desktop required, found $os (product type $($system.ProductType))"
}
if (-not [Environment]::Is64BitProcess -or -not [Environment]::UserInteractive) {
    throw 'Use a 64-bit PowerShell session on an interactive desktop.'
}
$platform = if ($os.Build -ge 22000) { '11' } else { '10' }
if ($ExpectedWindows -ne 'auto' -and $platform -ne $ExpectedWindows) {
    throw "Expected Windows $ExpectedWindows desktop, found build $os"
}
Write-Output "Windows $platform desktop, build $os"
if (-not ("RayKoiTrayWindowTest" -as [type])) {
Add-Type @'
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
public class RayKoiTrayWindowTest {
    delegate bool EnumProc(IntPtr window, IntPtr param);
    [DllImport("user32.dll")] static extern bool EnumThreadWindows(uint thread, EnumProc callback, IntPtr data);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr window, StringBuilder name, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr window, StringBuilder name, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessageTimeout(IntPtr window, uint msg, IntPtr wp, IntPtr lp, uint flags, uint timeout, out IntPtr result);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern bool PostMessage(IntPtr handle, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr handle);
    [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr handle, int show);
    public static bool OpenFromTray(IntPtr window) {
        // Match src/tray/windows.rs: CALLBACK, uID 1, WM_LBUTTONUP. Do not
        // send clicks to Explorer or touch the desktop mouse/clipboard.
        IntPtr result;
        return SendMessageTimeout(window, 0x8000 + 44, (IntPtr)1, (IntPtr)0x202,
            0x2, 2500, out result) != IntPtr.Zero && result == IntPtr.Zero;
    }
    public static IntPtr Find(Process process, bool tray) {
        IntPtr found = IntPtr.Zero;
        EnumProc test = (h,l) => {
            var title = new StringBuilder(128);
            GetWindowText(h, title, title.Capacity);
            var cls = new StringBuilder(128);
            GetClassName(h, cls, cls.Capacity);
            if (tray ? cls.ToString() == "RayKoiTrayWindow" && title.ToString() == "RayKoi Tray"
                     : title.ToString() == "RayKoi") found = h;
            return true;
        };
        foreach(ProcessThread t in process.Threads) EnumThreadWindows((uint)t.Id, test, IntPtr.Zero);
        return found;
    }
}
'@
}
$bin = (Get-Item -LiteralPath $Client).FullName
$tempRoot = (Get-Item -LiteralPath ([IO.Path]::GetTempPath())).FullName
$testPath = Join-Path $tempRoot ("raykoi-test-" + [Guid]::NewGuid().ToString('N'))
$scratch = New-Item -ItemType Directory -Path $testPath
$app = $null
try {
    $info = [Diagnostics.ProcessStartInfo]::new($bin)
    $info.UseShellExecute = $false
    $info.WindowStyle = [Diagnostics.ProcessWindowStyle]::Hidden
    $info.RedirectStandardError = $true
    $info.Environment['LOCALAPPDATA'] = $scratch.FullName
    [void]$info.Environment.Remove('RAYKOI_RENDERER')
    [void]$info.Environment.Remove('RAYKOI_TEST_FAIL_HARDWARE')
    if ($Renderer -eq 'software') { $info.Environment['RAYKOI_RENDERER'] = 'software' }
    if ($Renderer -eq 'fallback') { $info.Environment['RAYKOI_TEST_FAIL_HARDWARE'] = '1' }
    $app = [Diagnostics.Process]::Start($info)
    $readLine = $app.StandardError.ReadLineAsync()
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Milliseconds 200
        $app.Refresh()
        if ($app.HasExited) { throw "GUI exited with code $($app.ExitCode)" }
        $window = [RayKoiTrayWindowTest]::Find($app, $false)
        $tray = [RayKoiTrayWindowTest]::Find($app, $true)
    } while (($window -eq 0 -or $tray -eq 0) -and $timer.Elapsed.TotalSeconds -lt 12)
    if ($window -eq 0) { throw 'No native RayKoi window' }
    if ($tray -eq 0) { throw 'No RayKoi tray window, check the interactive Explorer session' }
    if (-not (Test-Path -LiteralPath (Join-Path $scratch.FullName 'RayKoi/instance.lock'))) {
        throw 'Missing application lock in isolated profile'
    }
    if (-not [RayKoiTrayWindowTest]::OpenFromTray($tray)) { throw 'Unresponsive tray callback' }
    # When .NET honors STARTF_USESHOWWINDOW even with ShellExecute disabled,
    # the hidden HWND may never draw. Show just this test window without
    # activating it, as needed to verify a real frame.
    if (-not [RayKoiTrayWindowTest]::IsWindowVisible($window)) {
        Write-Output 'Showing hidden renderer test window without activation'
        [void][RayKoiTrayWindowTest]::ShowWindowAsync($window, 4)
    }
    # Window creation alone can succeed even if nothing is ever drawn.
    # Wait for a successful non-placeholder Present on the selected backend.
    $selected = $null
    $fallback = $null
    $presented = $false
    $timer.Restart()
    while ($timer.Elapsed.TotalSeconds -lt 15 -and -not $app.HasExited) {
        if (-not $readLine.Wait(200)) { continue }
        $line = $readLine.Result
        if ($null -eq $line) { break }
        if ($line -match '^RAYKOI_RENDERER_FALLBACK=(device|renderer|device-lost)$') {
            $fallback = $Matches[1]
            $selected = $null
        } elseif ($line -match '^RAYKOI_RENDERER=(hardware|software)$') {
            $selected = $Matches[1]
        } elseif ($line -eq 'RAYKOI_RENDERER_PRESENTED=1') {
            $presented = $true
            break
        }
        $readLine = $app.StandardError.ReadLineAsync()
    }
    if (-not $presented -or -not $selected) {
        throw "No successful RayKoi frame for $Renderer (backend=$selected, fallback=$fallback)"
    }
    if (($Renderer -eq 'hardware' -and $selected -ne 'hardware') -or
        ($Renderer -eq 'software' -and ($selected -ne 'software' -or $fallback)) -or
        ($Renderer -eq 'fallback' -and ($selected -ne 'software' -or $fallback -ne 'device')) -or
        ($Renderer -eq 'auto' -and $selected -eq 'software' -and -not $fallback)) {
        throw "Unexpected renderer for $Renderer (backend=$selected, fallback=$fallback)"
    }
    Write-Output "PASS D3D11 Present (test=$Renderer, backend=$selected, fallback=$fallback)"
    # Drain any shutdown diagnostics without blocking on a child process.
    $drain = $app.StandardError.ReadToEndAsync()
    # The tray callback posts work to the main thread asynchronously.
    Start-Sleep -Milliseconds 500
    $app.Refresh()
    if ($app.HasExited -or [RayKoiTrayWindowTest]::Find($app, $false) -ne $window -or
        [RayKoiTrayWindowTest]::Find($app, $true) -ne $tray -or
        -not [RayKoiTrayWindowTest]::PostMessage($window, 0x10, 0, 0) -or
        -not $app.WaitForExit(4500) -or $app.ExitCode -ne 0) {
        throw 'Failed to close the RayKoi window'
    }
    Write-Output 'PASS isolated RayKoi desktop, tray open callback and normal close'
} finally {
    if ($null -ne $app) {
        if (-not $app.HasExited) { $app.Kill(); [void]$app.WaitForExit(5000) }
        $app.Dispose()
    }
    $resolved = (Resolve-Path -LiteralPath $testPath).ProviderPath
    if ($resolved -eq $testPath -and (Split-Path -Parent $resolved) -eq $tempRoot.TrimEnd('\') -and
        -not (Get-Item -LiteralPath $resolved).LinkType) {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
