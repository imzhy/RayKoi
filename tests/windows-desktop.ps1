#requires -Version 5.1
# Inspect only the process started here. SW_HIDE windows do not appear in MainWindowHandle.
param(
    [Parameter(Mandatory)][string]$Client,
    [ValidateSet('auto','11','10')][string]$ExpectedWindows = 'auto',
    [ValidateSet('auto','hardware','software','fallback')][string]$Renderer = 'auto',
    [ValidateSet('auto','mica','gradient')][string]$ExpectedBackdrop = 'auto',
    [switch]$Traffic,
    [switch]$Updates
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
    [StructLayout(LayoutKind.Sequential)] struct Point { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out Rect rect);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref Point point);
    [DllImport("user32.dll")] static extern uint GetDpiForWindow(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out Rect rect);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int height, uint flags);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, uint attr, out int value, uint size);
    public static int Backdrop(IntPtr h) {
        int value;
        Marshal.ThrowExceptionForHR(DwmGetWindowAttribute(h, 38, out value, 4)); // DWMWA_SYSTEMBACKDROP_TYPE
        return value;
    }
    public static bool Dark(IntPtr h) {
        int value;
        Marshal.ThrowExceptionForHR(DwmGetWindowAttribute(h, 20, out value, 4)); // DWMWA_USE_IMMERSIVE_DARK_MODE
        return value != 0;
    }
    static IntPtr Send(IntPtr h, uint msg, int key, IntPtr point) {
        IntPtr result;
        if (SendMessageTimeout(h, msg, (IntPtr)key, point, 2, 2000, out result) == IntPtr.Zero)
            throw new Exception("Window message failed: " + msg);
        return result;
    }
    public static void Move(IntPtr h) {
        // Exercise the move loop without taking over the desktop pointer.
        Rect start, end;
        if (!GetWindowRect(h, out start)) throw new Exception("Missing window rectangle");
        Send(h, 0x231, 0, IntPtr.Zero); // WM_ENTERSIZEMOVE
        try {
            if (!SetWindowPos(h, IntPtr.Zero, start.Left + 28, start.Top + 12, 0, 0, 0x15) ||
                !GetWindowRect(h, out end) || (end.Left == start.Left && end.Top == start.Top))
                throw new Exception("RayKoi window did not move");
        } finally {
            Send(h, 0x232, 0, IntPtr.Zero); // WM_EXITSIZEMOVE
        }
    }
    static IntPtr Packed(Point p) {
        return (IntPtr)((p.Y << 16) | (p.X & 0xffff));
    }
    static Point ClientPoint(IntPtr window, int x, int y) {
        Rect rect;
        if (!GetClientRect(window, out rect)) throw new Exception("Missing client rectangle");
        double scale = GetDpiForWindow(window) / 96.0;
        return new Point { X = (x < 0 ? rect.Right : 0) + (int)(x * scale),
                           Y = (y < 0 ? rect.Bottom : 0) + (int)(y * scale) };
    }
    public static void Click(IntPtr window, int x, int y) {
        IntPtr point = Packed(ClientPoint(window, x, y));
        Send(window, 0x200, 0, point);
        Send(window, 0x201, 1, point);
        Send(window, 0x202, 0, point);
    }
    public static int HitTest(IntPtr window, int x, int y) {
        // GPUI resolves WM_NCHITTEST against the last mouse move. Send both
        // to this test window only, without moving the desktop pointer.
        Point p = ClientPoint(window, x, y);
        Send(window, 0x200, 0, Packed(p));
        if (!ClientToScreen(window, ref p)) throw new Exception("Missing screen position");
        return Send(window, 0x84, 0, Packed(p)).ToInt32();
    }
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
function Get-RayKoiBackdrop([IntPtr]$Handle) {
    if ($os.Build -lt 22621) { return 'gradient' }
    $value = [RayKoiTrayWindowTest]::Backdrop($Handle)
    if ($value -eq 2) { return 'mica' } # DWMSBT_MAINWINDOW
    if ($value -in 0,1) { return 'gradient' } # AUTO or NONE
    throw "Unexpected DWM backdrop type $value"
}

function Assert-RayKoiTheme([string]$Theme) {
    $saved = [IO.File]::ReadAllText($settingsFile) | ConvertFrom-Json
    if ($saved.theme -cne $Theme) { throw "Expected theme $Theme, saved '$($saved.theme)'" }
    if ((Get-RayKoiBackdrop $window) -ne $backdrop) { throw "Backdrop changed with theme $Theme" }
    # High contrast and disabled transparency use the gradient, where
    # the DWM dark-mode flag does not determine the app's colors.
    if ($backdrop -eq 'mica') {
        $dark = $Theme -eq 'dark'
        if ($Theme -eq 'system') {
            $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'
            $light = Get-ItemPropertyValue -LiteralPath $key -Name AppsUseLightTheme -ErrorAction SilentlyContinue
            $dark = $light -eq 0
        }
        if ([RayKoiTrayWindowTest]::Dark($window) -ne $dark) {
            throw "Wrong DWM theme for $Theme (expected dark=$dark)"
        }
    }
}

function Wait-RayKoiWindow([bool]$Open) {
    $wait = [Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Milliseconds 100
        $app.Refresh()
        if ($app.HasExited) { throw 'Client exited during tray test' }
        $handle = [RayKoiTrayWindowTest]::Find($app, $false)
        if (($handle -ne 0) -eq $Open) { return $handle }
    } while ($wait.Elapsed.TotalSeconds -lt 8)
    throw "Tray did not change window state (expected open=$Open)"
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
    if ($Traffic) {
        # Start an isolated direct proxy on ephemeral ports, without changing WinINet.
        $config = New-Item -ItemType Directory -Path (Join-Path $scratch.FullName 'RayKoi')
        Set-Content -LiteralPath (Join-Path $config.FullName 'settings.json') -Encoding Ascii -Value '{"theme":"system","rules":{"mode":"Direct"}}'
        $loopback = [Net.IPAddress]::Loopback
        $http = [Net.Sockets.TcpListener]::new($loopback, 0)
        $socks = [Net.Sockets.TcpListener]::new($loopback, 0)
        try {
            $http.Start()
            $socks.Start()
            $httpPort = $http.LocalEndpoint.Port
            $info.Arguments = "--http-port $httpPort --socks-port $($socks.LocalEndpoint.Port)"
        } finally {
            $http.Stop()
            $socks.Stop()
        }
    }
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
    # HTCAPTION on the brand, badge area and empty center, HTCLIENT on the connection
    # header and GitHub link, then HTMINBUTTON, HTMAXBUTTON (Snap Layouts), and HTCLOSE.
    foreach ($point in @(@(66,24,2), @(125,24,2), @(400,24,2), @(-90,81,1), @(-161,17,1),
                         @(-115,17,8), @(-69,17,9), @(-23,17,20))) {
        $area = [RayKoiTrayWindowTest]::HitTest($window, $point[0], $point[1])
        if ($area -ne $point[2]) {
            throw "Unexpected hit at ($($point[0]), $($point[1])): got $area, expected $($point[2])"
        }
    }
    Write-Output 'PASS custom title bar drag area, connection header, GitHub link and three caption buttons'
    $backdrop = Get-RayKoiBackdrop $window
    if ($ExpectedBackdrop -ne 'auto' -and $ExpectedBackdrop -ne $backdrop) {
        throw "Expected $ExpectedBackdrop backdrop, found $backdrop"
    }
    [RayKoiTrayWindowTest]::Move($window)
    if ((Get-RayKoiBackdrop $window) -ne $backdrop) { throw 'Backdrop changed after moving' }
    Write-Output "PASS window move with $backdrop backdrop"

    if ($Traffic) {
        $origin = [Net.Sockets.TcpListener]::new($loopback, 0)
        $clientSocket = [Net.Sockets.TcpClient]::new()
        $serverSocket = $null
        try {
            $origin.Start()
            $pending = $origin.AcceptTcpClientAsync()
            $clientSocket.Connect($loopback, $httpPort)
            $stream = $clientSocket.GetStream()
            $address = "127.0.0.1:$($origin.LocalEndpoint.Port)"
            $request = [Text.Encoding]::ASCII.GetBytes("GET http://$address/traffic-test HTTP/1.1`r`nHost: $address`r`nConnection: close`r`n`r`n")
            $stream.Write($request, 0, $request.Length)
            if (-not $pending.Wait(5000)) { throw 'Local proxy did not reach the HTTP origin' }
            $serverSocket = $pending.Result
            $server = $serverSocket.GetStream()
            $server.ReadTimeout = 4000
            $buffer = [byte[]]::new(4096)
            if ($server.Read($buffer, 0, $buffer.Length) -le 0) { throw 'No HTTP request' }
            Start-Sleep -Milliseconds 300
            $response = [Text.Encoding]::ASCII.GetBytes("HTTP/1.1 200 OK`r`nContent-Length: 2`r`nConnection: close`r`n`r`nOK")
            $server.Write($response, 0, $response.Length)
            $stream.ReadTimeout = 4000
            if ($stream.Read($buffer, 0, $buffer.Length) -le 0) { throw 'No HTTP response' }
        } finally {
            $clientSocket.Dispose()
            if ($serverSocket) { $serverSocket.Dispose() }
            $origin.Stop()
        }
    }

    $settingsFile = Join-Path $scratch.FullName 'RayKoi/settings.json'
    Assert-RayKoiTheme 'system'
    if ($Updates) {
        [RayKoiTrayWindowTest]::Click($window, 76, -60) # Preferences
        Start-Sleep -Milliseconds 300
        [RayKoiTrayWindowTest]::Click($window, 255, 273) # Software updates
        Start-Sleep -Milliseconds 350
        foreach ($enabled in @($false, $true)) {
            [RayKoiTrayWindowTest]::Click($window, -61, 233)
            Start-Sleep -Milliseconds 350
            $saved = [IO.File]::ReadAllText($settingsFile) | ConvertFrom-Json
            if ($saved.auto_check_updates -isnot [bool] -or $saved.auto_check_updates -ne $enabled) {
                throw "Expected automatic update checks to be $enabled"
            }
            if ($saved.update_channel -cne 'stable') { throw 'Expected the saved default channel to be stable' }
        }
        Write-Output 'PASS software update navigation and saved automatic check preference'
    }
    if ($ExpectedBackdrop -ne 'auto') {
        [RayKoiTrayWindowTest]::Click($window, 76, -60) # Preferences
        foreach ($choice in @(@('dark', 229), @('light', 199), @('system', 168))) {
            Start-Sleep -Milliseconds 300
            [RayKoiTrayWindowTest]::Click($window, -98, 127) # Theme dropdown
            Start-Sleep -Milliseconds 250
            [RayKoiTrayWindowTest]::Click($window, -98, $choice[1])
            # Deliver WM_THEMECHANGED only to the test instance. Never change
            # the host preference or broadcast to other applications.
            if (-not [RayKoiTrayWindowTest]::PostMessage($tray, 0x031A, 0, 0)) {
                throw 'Unable to notify the test client about a theme change'
            }
            Start-Sleep -Milliseconds 250
            Assert-RayKoiTheme $choice[0]
        }
        [RayKoiTrayWindowTest]::Click($window, -26, -16) # Hide to tray
        [void](Wait-RayKoiWindow $false)
        if (-not [RayKoiTrayWindowTest]::OpenFromTray($tray)) { throw 'Tray reopen failed' }
        $window = Wait-RayKoiWindow $true
        Start-Sleep -Milliseconds 300
        Assert-RayKoiTheme 'system'
        Write-Output "PASS dark/light/system dropdown, theme notification and tray reopen with $backdrop backdrop"
    }
    if ($app.HasExited -or [RayKoiTrayWindowTest]::Find($app, $false) -ne $window -or
        [RayKoiTrayWindowTest]::Find($app, $true) -ne $tray -or
        -not [RayKoiTrayWindowTest]::PostMessage($window, 0x10, 0, 0) -or
        -not $app.WaitForExit(4500) -or $app.ExitCode -ne 0) {
        throw 'Failed to close the RayKoi window'
    }
    Write-Output 'PASS isolated RayKoi desktop, tray open callback and normal close'
    if ($Traffic) {
        if (Test-Path -Path (Join-Path $config.FullName 'traffic.v3/*.json')) {
            throw 'Direct HTTP traffic was recorded in proxy history'
        }
        Write-Output 'PASS direct loopback HTTP request excluded from node usage'
    }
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
