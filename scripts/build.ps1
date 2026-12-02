$ErrorActionPreference = "Stop"

Set-Location (Join-Path $PSScriptRoot "..")

Write-Host "==> checking formatting"
cargo fmt --check

Write-Host "==> checking with clippy"
cargo clippy --all-targets -- -D warnings

Write-Host "==> building release"
cargo build --release

New-Item -ItemType Directory -Force -Path "dist" | Out-Null
Copy-Item "target\release\SeewoWheelBridge.exe" "dist\SeewoWheelBridge.exe" -Force

$hash = Get-FileHash "dist\SeewoWheelBridge.exe" -Algorithm SHA256
Write-Host ""
Write-Host "built: dist\SeewoWheelBridge.exe"
Write-Host ("SHA256: " + $hash.Hash)
