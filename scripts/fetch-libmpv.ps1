$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$mpvDir = Join-Path $repoRoot "libs\mpv"
$dllPath = Join-Path $mpvDir "libmpv-2.dll"

if (Test-Path $dllPath) {
    Write-Host "libmpv-2.dll already exists at $dllPath"
    exit 0
}

New-Item -ItemType Directory -Force -Path $mpvDir | Out-Null

Write-Host "Looking up the latest shinchiro/mpv-winbuild-cmake release..."
$release = Invoke-RestMethod -Uri "https://api.github.com/repos/shinchiro/mpv-winbuild-cmake/releases/latest" -Headers @{ "User-Agent" = "HitamBuild" }
$asset = $release.assets | Where-Object { $_.name -match "^mpv-dev-x86_64-[0-9].*\.7z$" } | Select-Object -First 1
if (-not $asset) {
    $asset = $release.assets | Where-Object { $_.name -match "mpv-dev-x86_64.*\.7z$" } | Select-Object -First 1
}
if (-not $asset) {
    throw "No mpv-dev-x86_64 asset in release $($release.tag_name)"
}

$archive = Join-Path $mpvDir "mpv-dev.7z"
Write-Host "Downloading $($asset.name)..."
curl.exe -L --fail --silent --show-error -o $archive $asset.browser_download_url
if ($LASTEXITCODE -ne 0) { throw "Failed to download $($asset.browser_download_url)" }

Write-Host "Extracting the archive..."
tar.exe -xf $archive -C $mpvDir
if ($LASTEXITCODE -ne 0) {
    if (Get-Command 7z -ErrorAction SilentlyContinue) {
        7z x $archive "-o$mpvDir" -y | Out-Null
    } else {
        throw "Failed to extract $archive (needs Windows 11 tar.exe or 7z)"
    }
}
Remove-Item $archive -Force -ErrorAction SilentlyContinue

if (-not (Test-Path $dllPath)) {
    throw "libmpv-2.dll not found after extraction!"
}
Write-Host "Done: $dllPath"
