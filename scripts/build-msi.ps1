param(
    [switch]$SkipCargoBuild
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot

# Read version from Cargo.toml
$cargoToml = Get-Content (Join-Path $repoRoot "Cargo.toml") -Raw
if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
    $version = $Matches[1]
} else {
    throw "Couldn't read the version from Cargo.toml"
}
Write-Host "=== Building the Hitam v$version installer (.msi) ==="

# 1. Ensure libmpv-2.dll exists
$mpvDll = Join-Path $repoRoot "libs\mpv\libmpv-2.dll"
if (-not (Test-Path $mpvDll)) {
    & (Join-Path $PSScriptRoot "fetch-libmpv.ps1")
}

# 2. Build release binary & Windows Explorer thumbnail provider DLL
if (-not $SkipCargoBuild) {
    if (Test-Path "$env:USERPROFILE\.cargo\bin") {
        $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
    }
    Write-Host "Running cargo build --release..."
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }

    Write-Host "Building hitam_thumb.dll (Windows Explorer video thumbnail provider)..."
    cargo build --release --manifest-path (Join-Path $repoRoot "thumb-provider\Cargo.toml") --target-dir (Join-Path $repoRoot "target")
    if ($LASTEXITCODE -ne 0) { throw "cargo build hitam_thumb failed" }
}

$binDir = Join-Path $repoRoot "target\release"
$exePath = Join-Path $binDir "hitam.exe"
$thumbDllPath = Join-Path $binDir "hitam_thumb.dll"
if (-not (Test-Path $exePath)) {
    throw "hitam.exe not found at $exePath"
}
if (-not (Test-Path $thumbDllPath)) {
    throw "hitam_thumb.dll not found at $thumbDllPath"
}
Copy-Item $mpvDll (Join-Path $binDir "libmpv-2.dll") -Force

# 3. Locate or download WiX Toolset v3.14.1 portable binaries
$candle = $null
$light = $null

$wixSearchDirs = @(
    (Join-Path $repoRoot "tools\wix"),
    "${env:ProgramFiles(x86)}\WiX Toolset v3.14\bin",
    "${env:ProgramFiles(x86)}\WiX Toolset v3.11\bin",
    $env:WIX
)
foreach ($d in $wixSearchDirs) {
    if ($d -and (Test-Path (Join-Path $d "candle.exe")) -and (Test-Path (Join-Path $d "light.exe"))) {
        $candle = Join-Path $d "candle.exe"
        $light = Join-Path $d "light.exe"
        break
    }
}
if (-not $candle) {
    $cmdCandle = Get-Command candle.exe -ErrorAction SilentlyContinue
    $cmdLight = Get-Command light.exe -ErrorAction SilentlyContinue
    if ($cmdCandle -and $cmdLight) {
        $candle = $cmdCandle.Source
        $light = $cmdLight.Source
    }
}

if (-not $candle) {
    $wixDir = Join-Path $repoRoot "tools\wix"
    New-Item -ItemType Directory -Force -Path $wixDir | Out-Null
    $wixZip = Join-Path $wixDir "wix314-binaries.zip"
    $wixUrl = "https://github.com/wixtoolset/wix3/releases/download/wix3141rtm/wix314-binaries.zip"
    Write-Host "Downloading the portable WiX Toolset v3.14.1..."
    curl.exe -L --fail --silent --show-error -o $wixZip $wixUrl
    if ($LASTEXITCODE -ne 0) { throw "Failed to download the WiX binaries" }
    Expand-Archive -Path $wixZip -DestinationPath $wixDir -Force
    Remove-Item $wixZip -Force
    $candle = Join-Path $wixDir "candle.exe"
    $light = Join-Path $wixDir "light.exe"
}

Write-Host "Using WiX: $candle"

# 4. Compile & Link MSI
$distDir = Join-Path $repoRoot "dist"
New-Item -ItemType Directory -Force -Path $distDir | Out-Null
$wixObj = Join-Path $distDir "Hitam.wixobj"
$msiOut = Join-Path $distDir "Hitam-$version-x64.msi"

& $candle -nologo -arch x64 `
    "-dVersion=$version" `
    "-dBinDir=$binDir" `
    "-dMpvDll=$mpvDll" `
    -out $wixObj `
    (Join-Path $repoRoot "installer\Hitam.wxs")
if ($LASTEXITCODE -ne 0) { throw "WiX candle failed" }

& $light -nologo -ext WixUIExtension `
    -spdb `
    -out $msiOut `
    $wixObj
if ($LASTEXITCODE -ne 0) { throw "WiX light failed" }

Remove-Item $wixObj -Force -ErrorAction SilentlyContinue

$info = Get-Item $msiOut
$mb = [math]::Round($info.Length / 1MB, 2)
Write-Host "=== SUCCESS: $($info.FullName) ($mb MB) ==="
