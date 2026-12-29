# Local Windows smoke tests, no system proxy changes or external connections.
param([Parameter(Mandatory=$true)][string]$Client)
$ErrorActionPreference = 'Stop'
$exe = (Resolve-Path -LiteralPath $Client).Path
if (-not (Test-Path -LiteralPath (Join-Path (Split-Path $exe) 'xray.exe'))) {
    throw 'Place xray.exe next to the client before running this test.'
}

function New-TestListener {
    $socket = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
    $socket.Start()
    return $socket
}

function Invoke-RayKoiSmoke([bool]$Abrupt) {
    $socks = New-TestListener
    $http = New-TestListener
    $socksPort = $socks.LocalEndpoint.Port
    $httpPort = $http.LocalEndpoint.Port
    $socks.Stop()
    $http.Stop()
    $opts = [Diagnostics.ProcessStartInfo]::new($exe,"--stdio --socks-port $socksPort --http-port $httpPort")
    $opts.UseShellExecute = $false
    $opts.CreateNoWindow = $true
    $opts.RedirectStandardInput = $true
    $opts.RedirectStandardOutput = $true
    $opts.RedirectStandardError = $true
    $opts.EnvironmentVariables.Remove('XRAY_PATH')
    $app = [Diagnostics.Process]::Start($opts)
    try {
        $app.StandardInput.WriteLine("vless://$([guid]::NewGuid())@127.0.0.1:1?type=ws&security=tls&path=%2Fws&sni=test.invalid")
        $app.StandardInput.Flush()
        $read = $app.StandardOutput.ReadLineAsync()
        if (-not $read.Wait(12000) -or $read.Result -notmatch '^READY .*pid=(\d+)$') {
            if ($app.HasExited) { throw "Startup failed $($app.ExitCode) $($app.StandardError.ReadToEnd())" }
            throw 'No READY message from client.'
        }
        $core = [Diagnostics.Process]::GetProcessById([int]$Matches[1])
        foreach ($port in $socksPort, $httpPort) {
            $socket = [Net.Sockets.TcpClient]::new()
            try { $socket.Connect('127.0.0.1', $port) } finally { $socket.Dispose() }
        }
        if ($Abrupt) { $app.Kill() } else { $app.StandardInput.Close() }
        if (-not $app.WaitForExit(5000)) { throw 'Client did not exit.' }
        if (-not $Abrupt -and $app.ExitCode -ne 0) { throw "Unexpected status $($app.ExitCode)" }
        if (-not $core.WaitForExit(5000)) { throw 'Xray process survived the client.' }
        foreach ($port in $socksPort, $httpPort) {
            $check = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, $port)
            try { $check.Start() } finally { $check.Stop() }
        }
        Write-Output "PASS Windows listeners and Xray cleanup (forced exit = $Abrupt)"
    } finally {
        if (-not $app.HasExited) { $app.Kill(); $app.WaitForExit(5000) | Out-Null }
        $app.Dispose()
    }
}
Invoke-RayKoiSmoke $false
Invoke-RayKoiSmoke $true
