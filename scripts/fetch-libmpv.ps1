$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$mpvDir = Join-Path $repoRoot "libs\mpv"
$dllPath = Join-Path $mpvDir "libmpv-2.dll"

if (Test-Path $dllPath) {
    Write-Host "libmpv-2.dll sudah ada di $dllPath"
    exit 0
}

New-Item -ItemType Directory -Force -Path $mpvDir | Out-Null

Write-Host "Mencari rilis terbaru shinchiro/mpv-winbuild-cmake..."
$release = Invoke-RestMethod -Uri "https://api.github.com/repos/shinchiro/mpv-winbuild-cmake/releases/latest" -Headers @{ "User-Agent" = "HitamBuild" }
$asset = $release.assets | Where-Object { $_.name -match "^mpv-dev-x86_64-[0-9].*\.7z$" } | Select-Object -First 1
if (-not $asset) {
    $asset = $release.assets | Where-Object { $_.name -match "mpv-dev-x86_64.*\.7z$" } | Select-Object -First 1
}
if (-not $asset) {
    throw "Asset mpv-dev-x86_64 tidak ditemukan pada rilis $($release.tag_name)"
}

$archive = Join-Path $mpvDir "mpv-dev.7z"
Write-Host "Mengunduh $($asset.name)..."
curl.exe -L --fail --silent --show-error -o $archive $asset.browser_download_url
if ($LASTEXITCODE -ne 0) { throw "Gagal mengunduh $($asset.browser_download_url)" }

Write-Host "Mengekstrak arsip..."
tar.exe -xf $archive -C $mpvDir
if ($LASTEXITCODE -ne 0) {
    if (Get-Command 7z -ErrorAction SilentlyContinue) {
        7z x $archive "-o$mpvDir" -y | Out-Null
    } else {
        throw "Gagal mengekstrak $archive (butuh Windows 11 tar.exe atau 7z)"
    }
}
Remove-Item $archive -Force -ErrorAction SilentlyContinue

if (-not (Test-Path $dllPath)) {
    throw "libmpv-2.dll tidak ditemukan setelah ekstraksi!"
}
Write-Host "Selesai: $dllPath"
