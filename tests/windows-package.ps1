#requires -Version 5.1
# Compare an installed client to the verified installer payload, then exercise
# the desktop and loopback proxies. Run from an interactive Windows session.
param(
    [ValidateSet('10','11')][string]$ExpectedWindows = '10',
    [string]$Client = (Join-Path $env:LOCALAPPDATA 'Programs\RayKoi\raykoi.exe'),
    [string]$Manifest = (Join-Path $PSScriptRoot 'Windows-SHA256SUMS'),
    [switch]$RequireHardware
)
$ErrorActionPreference = 'Stop'
$binary = (Get-Item -LiteralPath $Client).FullName
if ([IO.Path]::GetFileName($binary) -ne 'raykoi.exe') { throw 'Expected raykoi.exe' }
$root = Split-Path -Parent $binary
$pending = @('raykoi.exe','xray.exe','sing-box.exe','wintun.dll','geoip.dat','geosite.dat','geoip-cn.json','geosite-cn.json')
foreach ($line in Get-Content -LiteralPath $Manifest) {
    if ($line -notmatch '^([a-f0-9]{64})  ([a-z0-9.-]+)$' -or $pending -notcontains $Matches[2]) {
        throw 'Unexpected filename or duplicate entry in the payload manifest'
    }
    $expected, $name = $Matches[1], $Matches[2]
    $actual = (Get-FileHash -LiteralPath (Join-Path $root $name) -Algorithm SHA256).Hash
    if ($actual -ne $expected) { throw "Installed $name differs from the tested installer" }
    $pending = @($pending | Where-Object { $_ -ne $name })
    Write-Output "$actual  $name"
}
if ($pending.Count) { throw 'Incomplete payload manifest' }
if (-not (Test-Path -LiteralPath (Join-Path $root 'LICENSE-sing-box.txt') -PathType Leaf)) {
    throw 'Missing sing-box license'
}
& (Join-Path $root 'sing-box.exe') version
if ($LASTEXITCODE -ne 0) { throw 'Failed to run sing-box' }
Write-Output "PowerShell $($PSVersionTable.PSVersion)"
$automatic = if ($RequireHardware) { 'hardware' } else { 'auto' }
foreach ($renderer in @($automatic, 'software', 'fallback')) {
    & (Join-Path $PSScriptRoot 'windows-desktop.ps1') -Client $binary -ExpectedWindows $ExpectedWindows -Renderer $renderer
}
& (Join-Path $PSScriptRoot 'windows.ps1') -Client $binary
& (Join-Path $PSScriptRoot 'windows-e2e.ps1') -Client $binary
Write-Output "PASS Windows $ExpectedWindows package checks"
