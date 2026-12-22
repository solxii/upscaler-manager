# Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
# Runs the Windows updater against made-up install folders and packages, with GitHub,
# the download and the relaunch faked. The first case uses the script shipped with
# v0.37.0, which performs the next update for people on that release, so the tag must be
# in the clone (git fetch origin tag v0.37.0).
#   pwsh scripts/tests/test-update.ps1        (or: powershell -File ... on Windows)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$work = Join-Path ([IO.Path]::GetTempPath()) ("um-update-test-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $work | Out-Null
$onWindows = [Environment]::OSVersion.Platform -eq 'Win32NT'
$script:failures = 0

function Check([bool]$Ok, [string]$What) {
    if ($Ok) { Write-Host "  ok    $What" }
    else { Write-Host "  FAIL  $What"; $script:failures++ }
}

function Join-Parts([string]$Base, [string]$Rest) {
    foreach ($part in $Rest.Split('/')) { $Base = Join-Path $Base $part }
    return $Base
}

function Set-Files([string]$Folder, [hashtable]$Files) {
    foreach ($name in $Files.Keys) {
        $path = Join-Parts $Folder $name
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $path) | Out-Null
        Set-Content -Path $path -Value $Files[$name]
    }
}

function Get-Text([string]$Folder, [string]$Name) {
    $path = Join-Parts $Folder $Name
    if (-not (Test-Path $path)) { return $null }
    return (Get-Content $path -Raw).Trim()
}

function New-Install([string]$Name, [hashtable]$Files) {
    $dir = Join-Path $work $Name
    New-Item -ItemType Directory -Path $dir | Out-Null
    Set-Files $dir $Files
    return $dir
}

function New-Package([string]$Name, [hashtable]$Files) {
    $src = Join-Path $work "$Name-src"
    New-Item -ItemType Directory -Path $src | Out-Null
    Set-Files $src $Files
    $zip = Join-Path $work "$Name.zip"
    Compress-Archive -Path (Join-Path $src '*') -DestinationPath $zip
    return $zip
}

# The fakes. Functions win over cmdlets of the same name in the scripts run below.
function Invoke-RestMethod { param($Uri, $Headers) return $global:FakeRelease }
function Invoke-WebRequest { param($Uri, $OutFile, $Headers) Copy-Item $global:FakeZip $OutFile }
function Get-Process { param($Name, $ErrorAction) }
function Start-Process { param($FilePath, $WorkingDirectory) $global:Launched += @($FilePath) }

# The way the app's "Update now" runs the script.
function Invoke-Updater([string]$Script, [string]$Dir, [string]$Zip, $Size = $null, $Digest = $null) {
    if ($null -eq $Size) { $Size = (Get-Item $Zip).Length }
    if ($null -eq $Digest) { $Digest = 'sha256:' + (Get-FileHash $Zip -Algorithm SHA256).Hash.ToLower() }
    $asset = [pscustomobject]@{
        name = 'UpscalerManager-9.9.9-win-x64.zip'; browser_download_url = 'https://example.invalid/pkg.zip'
        size = $Size; digest = $Digest
    }
    $global:FakeRelease = [pscustomobject]@{ tag_name = 'v9.9.9'; assets = @($asset) }
    $global:FakeZip = $Zip
    $global:Launched = @()
    & $Script -Dir $Dir -WaitPid 999999 -Relaunch -Force 6>$null | Out-Null
}

$newScript = Join-Path (Join-Path $repo 'scripts') 'update.ps1'
$oldFiles = @{ 'UpscalerManager.exe' = 'old app'; 'upscaler-mcp.exe' = 'old mcp'; 'VERSION' = '0.37.0'; 'LICENSE' = 'l' }
$movedFiles = @{ 'UpscalerManager.exe' = 'old app'; 'mcp/upscaler-mcp.exe' = 'old mcp'; 'VERSION' = '0.38.0' }
$package = New-Package 'new' @{ 'UpscalerManager.exe' = 'new app'; 'mcp/upscaler-mcp.exe' = 'new mcp'; 'VERSION' = '9.9.9' }

function Test-Updated([string]$Dir) {
    Check ((Get-Text $Dir 'UpscalerManager.exe') -eq 'new app') 'the app is replaced'
    Check ((Get-Text $Dir 'VERSION') -eq '9.9.9') 'VERSION is replaced'
    Check ((Get-Text $Dir 'mcp/upscaler-mcp.exe') -eq 'new mcp') 'the MCP server is in mcp'
    Check (($global:Launched.Count -eq 1) -and ((Split-Path -Leaf $global:Launched[0]) -eq 'UpscalerManager.exe')) `
        "the app is relaunched (started: $($global:Launched -join ', '))"
}

Write-Host "The updater from v0.37.0, on a 0.37.0 folder:"
$original = Join-Path $work 'update-0.37.0.ps1'
git -C $repo show v0.37.0:scripts/update.ps1 | Set-Content -Path $original
if ($LASTEXITCODE -ne 0) { throw 'v0.37.0 is not in this clone: git fetch origin tag v0.37.0' }
$dir = New-Install 'original' $oldFiles
Invoke-Updater $original $dir $package
Test-Updated $dir
Write-Host "        old upscaler-mcp.exe beside the app afterwards: $(Test-Path (Join-Path $dir 'upscaler-mcp.exe'))"

Write-Host "This updater, on a 0.37.0 folder:"
$dir = New-Install 'from-old' $oldFiles
Invoke-Updater $newScript $dir $package
Test-Updated $dir
Check (-not (Test-Path (Join-Path $dir 'upscaler-mcp.exe'))) 'the old MCP server is gone'

Write-Host "This updater, on a folder with the mcp subfolder:"
$dir = New-Install 'from-new' $movedFiles
Invoke-Updater $newScript $dir $package
Test-Updated $dir
Check (@(Get-ChildItem $dir -Recurse -Filter '*.old').Count -eq 0) 'nothing is left set aside'

Write-Host "This updater, with downloads that do not match:"
foreach ($case in @('size', 'digest')) {
    $dir = New-Install "bad-$case" $oldFiles
    if ($case -eq 'size') { Invoke-Updater $newScript $dir $package -Size 1 }
    else { Invoke-Updater $newScript $dir $package -Digest ('sha256:' + ('0' * 64)) }
    Check ((Get-Text $dir 'UpscalerManager.exe') -eq 'old app') "wrong ${case}: the app is untouched"
    Check ((Get-Text $dir 'upscaler-mcp.exe') -eq 'old mcp') "wrong ${case}: the MCP server is untouched"
}

# File locks only mean something on Windows.
if ($onWindows) {
    Write-Host "This updater, with the MCP server held open:"
    foreach ($share in @('None', 'Read, Delete')) {
        $dir = New-Install "locked-$($share.Length)" $movedFiles
        $held = [IO.File]::Open((Join-Parts $dir 'mcp/upscaler-mcp.exe'), 'Open', 'Read', [IO.FileShare]$share)
        try { Invoke-Updater $newScript $dir $package } finally { $held.Close() }
        if ($share -eq 'None') {
            Check ((Get-Text $dir 'UpscalerManager.exe') -eq 'old app') 'cannot be moved: nothing is changed'
        } else {
            Check ((Get-Text $dir 'mcp/upscaler-mcp.exe') -eq 'new mcp') 'in use but movable: it is replaced'
        }
    }
}

Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
if ($script:failures) { Write-Host "$script:failures failed"; exit 1 }
Write-Host 'All passed'
