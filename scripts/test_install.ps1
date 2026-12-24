# Installs, uses, updates and removes the real package. Only for a computer of the continuous integration:
# it trusts a certificate that it makes. `-Old` and `-New` are two versions of the package, and `-Manifest`
# the manifest of one of them, which says who they are.
param([Parameter(Mandatory)][string]$Old, [Parameter(Mandatory)][string]$New, [Parameter(Mandatory)][string]$Manifest)
$ErrorActionPreference = 'Stop'
if (-not $env:GITHUB_ACTIONS) { throw 'only for the continuous integration' }

$identity = ([xml](Get-Content $Manifest -Raw -Encoding UTF8)).Package.Identity
$name = $identity.Name
$scheme = 'hexadian-telemetry'
$port = 42942

function Assert([bool]$condition, [string]$what) {
    if (-not $condition) { throw "failed: $what" }
    Write-Output "ok: $what"
}
function Wait-Until([scriptblock]$condition, [int]$seconds = 30) {
    $end = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $end) { if (& $condition) { return $true }; Start-Sleep -Milliseconds 300 }
    return $false
}
function Get-Bridge { Get-Process hexadian-telemetry-bridge -ErrorAction SilentlyContinue }
function Test-Listening { [bool](Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue) }
function Stop-Bridge {
    Get-Bridge | Stop-Process -Force
    Assert (Wait-Until { -not (Get-Bridge) }) 'the bridge is closed'
}

$signtool = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\10.*\x64\signtool.exe' |
    Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1
$certificate = New-SelfSignedCertificate -Type Custom -Subject $identity.Publisher -KeyUsage DigitalSignature `
    -CertStoreLocation Cert:\CurrentUser\My -TextExtension '2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}'
$file = Join-Path $env:RUNNER_TEMP 'test.cer'
Export-Certificate -Cert $certificate -FilePath $file | Out-Null
Import-Certificate -FilePath $file -CertStoreLocation Cert:\LocalMachine\TrustedPeople | Out-Null
foreach ($package in $Old, $New) {
    & $signtool.FullName sign /fd SHA256 /sha1 $certificate.Thumbprint $package | Out-Null
    Assert ($LASTEXITCODE -eq 0) 'the test signature'
}

Assert (-not (Get-AppxPackage $name)) 'it is not installed'
Add-AppxPackage $Old
$installed = Get-AppxPackage $name
Assert ([bool]$installed) 'it is installed for this user'
Assert ($installed.SignatureKind -eq 'Developer') 'with the signature of the test'
$data = Join-Path $env:LOCALAPPDATA "Packages\$($installed.PackageFamilyName)"
$store = Join-Path $data 'LocalCache\Local\hexadian-telemetry-bridge'

# The link starts it.
Start-Process "${scheme}://start?v=1"
Assert (Wait-Until { Test-Listening }) 'the link starts the bridge'
Assert ((Get-Bridge).Path -like "$($installed.InstallLocation)\*") 'it is the installed program'
Assert (Wait-Until { Test-Path "$store\*" }) 'its data is in the folder of the package'
Assert (-not (Test-Path (Join-Path $env:LOCALAPPDATA 'hexadian-telemetry-bridge'))) 'and nowhere else'
Stop-Bridge

# Links that are not ours, and one that tries to add an argument.
foreach ($link in 'pair?v=1&origin=https%3A%2F%2Fexample.com&s=AA', 'start?v=1" --other "', 'start', 'start?v=2') {
    Start-Process "${scheme}://$link"
    Start-Sleep -Seconds 3
    Assert (-not (Test-Listening) -and -not (Get-Bridge)) 'a bad link does not start it'
}

# It cannot start: the player is told, instead of nothing.
$other = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, $port)
$other.Start()
Start-Process "${scheme}://start?v=1"
Assert (Wait-Until { (Get-Bridge).MainWindowTitle -eq 'Hexadian Telemetry Bridge' }) 'it says that it could not start'
Stop-Bridge
$other.Stop()

# Opened by hand it says what it is, and it is not a bridge yet.
Start-Process "shell:AppsFolder\$($installed.PackageFamilyName)!Bridge"
Assert (Wait-Until { (Get-Bridge).MainWindowTitle -eq 'Hexadian Telemetry Bridge' }) 'opened by hand it says what it is'
Assert (-not (Test-Listening)) 'and does not listen'
Stop-Bridge

# An update keeps the data.
$files = Get-ChildItem $store -File -Recurse
$before = $files | Get-FileHash | ForEach-Object Hash
Add-AppxPackage $New
$updated = Get-AppxPackage $name
# Windows does not say it any more once the package is removed.
$program = [string]$updated.InstallLocation
Assert (Test-Path $program) 'its program is where Windows says'
Assert ([version]$updated.Version -gt [version]$installed.Version) 'it is updated'
$after = Get-ChildItem $store -File -Recurse | Get-FileHash | ForEach-Object Hash
Assert ($before.Count -gt 0 -and -not (Compare-Object $before $after)) 'the update keeps the store'
Start-Process "${scheme}://start?v=1"
Assert (Wait-Until { Test-Listening }) 'the link starts the new one'
Stop-Bridge

# Nothing is left.
Get-AppxPackage $name | Remove-AppxPackage
Assert (-not (Get-AppxPackage $name)) 'it is removed'
Assert (Wait-Until { -not (Test-Path $data) }) 'its data is removed'
Assert (Wait-Until { -not (Test-Path $program) }) 'its program is removed'
$classes = Get-ChildItem 'HKCU:\Software\Classes' -ErrorAction SilentlyContinue | Where-Object PSChildName -eq $scheme
Assert (-not $classes) 'the link is not registered'
