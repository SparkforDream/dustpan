# Dustpan v1.0.0 本地一键构建与发布打包脚本
param(
    [string]$Version = "v1.0.0",
    [string]$OutDir = ""
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
if (-not $OutDir) { $OutDir = Join-Path $repoRoot "dist-release" }
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$tmpDir = Join-Path $repoRoot "target\tmp"
New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null
$env:TEMP = $tmpDir
$env:TMP = $tmpDir

Set-Location $repoRoot
Write-Host "[1/5] Building Release CLI (agentsweep.exe)..." -ForegroundColor Cyan
cargo build --release -p agentsweep-cli
if ($LASTEXITCODE -ne 0) { throw "CLI release build failed" }

Write-Host "[2/5] Building Desktop Frontend (pnpm build)..." -ForegroundColor Cyan
Set-Location (Join-Path $repoRoot "desktop")
pnpm build
if ($LASTEXITCODE -ne 0) { throw "Frontend build failed" }

Write-Host "[3/5] Building Desktop App + NSIS Installer (cargo tauri build)..." -ForegroundColor Cyan
$tauriBin = Get-Command cargo-tauri -ErrorAction SilentlyContinue
if ($tauriBin) {
    cargo tauri build --bundles nsis
} else {
    npx tauri build --bundles nsis
}
if ($LASTEXITCODE -ne 0) { throw "Tauri build failed" }

Write-Host "[4/5] Packaging Portable ZIP & NSIS Installer..." -ForegroundColor Cyan
Set-Location $repoRoot
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
Get-ChildItem $OutDir -Force | Remove-Item -Recurse -Force

$portableDir = Join-Path $OutDir "dustpan-portable"
New-Item -ItemType Directory -Force -Path $portableDir | Out-Null
Copy-Item "desktop\src-tauri\target\release\dustpan.exe" $portableDir
Copy-Item "target\release\agentsweep.exe" $portableDir
Copy-Item -Recurse "examples" (Join-Path $portableDir "examples")
Copy-Item "docs\PLUGIN_API_V1.md" $portableDir

$zipPath = Join-Path $OutDir "Dustpan_${Version}_windows_x64_portable.zip"
Compress-Archive -Path "$portableDir\*" -DestinationPath $zipPath -Force
Remove-Item -Recurse -Force $portableDir

$verPlain = $Version.TrimStart('v', 'V')
$nsis = Get-ChildItem "desktop\src-tauri\target\release\bundle\nsis\*${verPlain}*-setup.exe" -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $nsis) {
    $nsis = Get-ChildItem "desktop\src-tauri\target\release\bundle\nsis\*-setup.exe" -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 1
}
if ($nsis) {
    Copy-Item $nsis.FullName (Join-Path $OutDir "Dustpan_${Version}_x64-setup.exe")
}
Copy-Item "target\release\agentsweep.exe" (Join-Path $OutDir "agentsweep_${Version}_windows_x64.exe")

Write-Host "[5/5] Generating SHA256SUMS.txt..." -ForegroundColor Cyan
$sumsPath = Join-Path $OutDir "SHA256SUMS.txt"
$sha = [System.Security.Cryptography.SHA256]::Create()
try {
    Get-ChildItem $OutDir -File | Where-Object { $_.Name -ne "SHA256SUMS.txt" } | Sort-Object Name | ForEach-Object {
        $fs = [System.IO.File]::OpenRead($_.FullName)
        try {
            $bytes = $sha.ComputeHash($fs)
            $hash = ([System.BitConverter]::ToString($bytes) -replace '-', '').ToLower()
            "$hash  $($_.Name)"
        } finally {
            $fs.Dispose()
        }
    } | Set-Content -Encoding UTF8 $sumsPath
} finally {
    $sha.Dispose()
}

Write-Host "Done! Artifacts in: $OutDir" -ForegroundColor Green
Get-ChildItem $OutDir -File | Format-Table Name, Length -AutoSize
