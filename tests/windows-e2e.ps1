#requires -Version 5.1
using namespace System.Diagnostics
using namespace System.Net
using namespace System.Net.Sockets
using namespace System.Security.Cryptography
using namespace System.Security.Cryptography.X509Certificates

param([Parameter(Mandatory)][string]$Client)

$ErrorActionPreference = 'Stop'
$Client = (Get-Item -LiteralPath $Client).FullName
$xray = (Get-Item -LiteralPath (Join-Path (Split-Path -Parent $Client) 'xray.exe')).FullName
$curl = (Get-Item -LiteralPath (Join-Path ([Environment]::SystemDirectory) 'curl.exe')).FullName
$loopback = [IPAddress]::Loopback
$sni = 'gateway.test.invalid'
$wsHost = 'ws.test.invalid'
$userId = [Guid]::NewGuid().ToString()
$utf8 = [Text.UTF8Encoding]::new($false)

function ConvertTo-TestPem([string]$Type, [byte[]]$Bytes) {
    $data = [Convert]::ToBase64String($Bytes, [Base64FormattingOptions]::InsertLineBreaks)
    "-----BEGIN $Type-----`n$data`n-----END $Type-----"
}

function Start-TestChild([string]$File, [string[]]$Arguments) {
    $info = [ProcessStartInfo]::new($File)
    $info.CreateNoWindow = $true
    $info.UseShellExecute = $false
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    if ($PSVersionTable.PSEdition -eq 'Desktop') {
        # .NET Framework has no ArgumentList. These test arguments contain
        # no embedded quotes or trailing slashes. Preserve --noproxy "".
        $quoted = foreach ($item in $Arguments) {
            if ($item.Contains('"') -or $item.EndsWith('\')) { throw 'Unexpected test argument' }
            '"' + $item + '"'
        }
        $info.Arguments = $quoted -join ' '
    } else {
        foreach ($item in $Arguments) { $info.ArgumentList.Add($item) }
    }
    foreach ($name in 'XRAY_PATH', 'XRAY_LOCATION_CONFDIR', 'xray.location.confdir') {
        [void]$info.Environment.Remove($name)
    }
    $child = [Process]::Start($info)
    # Never echo child logs or command input, including on a failure.
    [void]$child.StandardError.BaseStream.CopyToAsync([IO.Stream]::Null)
    return $child
}

function Stop-TestChild($Child) {
    if ($null -eq $Child) { return }
    try {
        if (-not $Child.HasExited) {
            $Child.Kill()
            [void]$Child.WaitForExit(3000)
        }
    } finally {
        $Child.Dispose()
    }
}

function Test-LocalListener([int]$Port) {
    $tcp = [TcpClient]::new()
    try {
        return $tcp.ConnectAsync($loopback, $Port).Wait(250) -and $tcp.Connected
    } catch {
        return $false
    } finally {
        $tcp.Dispose()
    }
}

function Test-ProxiedRequest([string]$Mode, [int]$Port) {
    $body = [Guid]::NewGuid().ToString('N')
    $request = Start-TestChild $curl @(
        '--disable', '--silent', '--fail', '--noproxy', '',
        '--proxy', "${Mode}://127.0.0.1:$Port", '--max-time', '8',
        "http://127.0.0.1:$targetPort/test"
    )
    try {
        $response = $request.StandardOutput.ReadToEndAsync()
        $timer = [Stopwatch]::StartNew()
        while (-not $target.Pending()) {
            if ($request.HasExited -or $timer.Elapsed.TotalSeconds -gt 9) {
                throw "$Mode did not reach the loopback origin"
            }
            Start-Sleep -Milliseconds 25
        }
        $peer = $target.AcceptTcpClient()
        try {
            $stream = $peer.GetStream()
            $stream.WriteTimeout = 1500
            $reader = [IO.StreamReader]::new($stream, [Text.Encoding]::ASCII)
            do {
                $line = $reader.ReadLineAsync()
                if (-not $line.Wait(1500) -or $timer.Elapsed.TotalSeconds -gt 10) {
                    throw 'HTTP request headers timed out'
                }
            } while ($line.Result)
            $reply = "HTTP/1.1 200 OK`r`nConnection: close`r`nContent-Length: $($body.Length)`r`n`r`n$body"
            $bytes = [Text.Encoding]::ASCII.GetBytes($reply)
            $stream.Write($bytes, 0, $bytes.Length)
        } finally {
            $peer.Dispose()
        }
        if (-not $request.WaitForExit(3000) -or $request.ExitCode -ne 0 -or
            -not $response.Wait(1000) -or $response.Result -cne $body) {
            throw "$Mode returned an incorrect HTTP response"
        }
        Write-Output "PASS VLESS + WS + TLS via $Mode"
    } finally {
        Stop-TestChild $request
    }
}

$caFile = [IO.Path]::GetTempFileName()
$rootKey = $leafKey = $ca = $leaf = $server = $app = $null
$listeners = @()
try {
    # Keys and the endpoint certificate stay in memory. The sole file is the
    # public root certificate consumed by this client's --ca-file option.
    $rootKey = [RSACng]::new(2048)
    $leafKey = [RSACng]::new(2048)
    $from = [DateTimeOffset]::UtcNow.AddMinutes(-5)
    $until = $from.AddHours(1)
    $rootReq = [CertificateRequest]::new('CN=RayKoi temporary CA', $rootKey,
        [HashAlgorithmName]::SHA256, [RSASignaturePadding]::Pkcs1)
    [void]$rootReq.CertificateExtensions.Add([X509BasicConstraintsExtension]::new($true, $false, 0, $true))
    [void]$rootReq.CertificateExtensions.Add([X509KeyUsageExtension]::new([X509KeyUsageFlags]::KeyCertSign, $true))
    $ca = $rootReq.CreateSelfSigned($from, $until)
    [IO.File]::WriteAllText($caFile, (ConvertTo-TestPem CERTIFICATE $ca.RawData), $utf8)
    $leafReq = [CertificateRequest]::new("CN=$sni", $leafKey,
        [HashAlgorithmName]::SHA256, [RSASignaturePadding]::Pkcs1)
    $san = [SubjectAlternativeNameBuilder]::new()
    $san.AddDnsName($sni)
    [void]$leafReq.CertificateExtensions.Add($san.Build())
    [void]$leafReq.CertificateExtensions.Add([X509BasicConstraintsExtension]::new($false, $false, 0, $true))
    $usages = [OidCollection]::new()
    [void]$usages.Add([Oid]::new('1.3.6.1.5.5.7.3.1'))
    [void]$leafReq.CertificateExtensions.Add([X509EnhancedKeyUsageExtension]::new($usages, $false))
    $leaf = $leafReq.Create($ca, $from.AddSeconds(1), $until.AddSeconds(-1), [Guid]::NewGuid().ToByteArray())
    $certPem = ConvertTo-TestPem CERTIFICATE $leaf.RawData
    $keyPem = ConvertTo-TestPem 'PRIVATE KEY' $leafKey.Key.Export([CngKeyBlobFormat]::Pkcs8PrivateBlob)

    foreach ($i in 1..2) {
        $listener = [TcpListener]::new($loopback, 0)
        $listeners += $listener
        $listener.Start()
    }
    $target = $listeners[0]
    $targetPort, $serverPort = $listeners.LocalEndpoint.Port
    $config = @{
        log = @{ loglevel = 'none' }
        inbounds = @(@{
            listen = '127.0.0.1'; port = $serverPort; protocol = 'vless'
            settings = @{ users = @(@{ id = $userId }); decryption = 'none' }
            streamSettings = @{
                network = 'ws'; security = 'tls'
                wsSettings = @{ path = '/raykoi/test'; host = $wsHost }
                tlsSettings = @{
                    alpn = @('http/1.1')
                    certificates = @(@{
                        certificate = $certPem -split '\r?\n'
                        key = $keyPem -split '\r?\n'
                    })
                }
            }
        })
        outbounds = @(@{
            protocol = 'freedom'
            settings = @{ firewall = @(
                @{ action = 'allow'; network = 'tcp'; ip = @('127.0.0.1/32'); port = "$targetPort" },
                @{ action = 'block' }
            ) }
        })
    }
    $listeners[1].Stop()
    $server = Start-TestChild $xray @('run', '-format', 'json', '-c', 'stdin:')
    [void]$server.StandardOutput.BaseStream.CopyToAsync([IO.Stream]::Null)
    $payload = $utf8.GetBytes(($config | ConvertTo-Json -Depth 15 -Compress))
    $server.StandardInput.BaseStream.Write($payload, 0, $payload.Length)
    $server.StandardInput.Close()
    $timer = [Stopwatch]::StartNew()
    while (-not (Test-LocalListener $serverPort)) {
        if ($server.HasExited -or $timer.Elapsed.TotalSeconds -gt 8) {
            throw 'Xray test server did not start'
        }
        Start-Sleep -Milliseconds 50
    }
    # On .NET Framework the server process can inherit open sockets.
    # Reserve the two client ports only after the server is running.
    foreach ($i in 1..2) {
        $listener = [TcpListener]::new($loopback, 0)
        $listeners += $listener
        $listener.Start()
    }
    $socksPort, $httpPort = $listeners[2,3].LocalEndpoint.Port
    $listeners[2].Stop()
    $listeners[3].Stop()
    $app = Start-TestChild $Client @('--stdio', '--ca-file', $caFile,
        '--socks-port', "$socksPort", '--http-port', "$httpPort")
    $uri = "vless://$userId@127.0.0.1:${serverPort}?type=ws&security=tls&encryption=none&host=$wsHost&sni=$sni&path=%2Fraykoi%2Ftest#Loopback"
    $line = $utf8.GetBytes($uri + "`n")
    $app.StandardInput.BaseStream.Write($line, 0, $line.Length)
    $app.StandardInput.BaseStream.Flush()
    $ready = $app.StandardOutput.ReadLineAsync()
    if (-not $ready.Wait(12000) -or $ready.Result -notlike 'READY*' -or $ready.Result.Contains($userId)) {
        throw 'Missing or invalid client readiness message'
    }
    Test-ProxiedRequest socks5h $socksPort
    Test-ProxiedRequest http $httpPort
    $app.StandardInput.Close()
    if (-not $app.WaitForExit(5000) -or $app.ExitCode -ne 0) {
        throw 'Client did not shut down cleanly on EOF'
    }
    if ((Test-LocalListener $socksPort) -or (Test-LocalListener $httpPort)) {
        throw 'Local proxy continued listening after shutdown'
    }
    Write-Output 'PASS EOF shutdown and proxy listener cleanup'
} finally {
    Stop-TestChild $app
    Stop-TestChild $server
    foreach ($listener in $listeners) { $listener.Stop() }
    foreach ($item in $leaf, $ca, $leafKey, $rootKey) {
        if ($null -ne $item) { $item.Dispose() }
    }
    [IO.File]::Delete($caFile)
}
