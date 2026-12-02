$ErrorActionPreference = "Stop"

Write-Host "== ImLauncher native build ==" -ForegroundColor Green

if (-not (Get-Command rustc -ErrorAction SilentlyContinue)) {
    Write-Host "Rust is not installed. Install stable Rust with rustup and run this script again." -ForegroundColor Yellow
    exit 1
}

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Host "Cargo is missing from PATH. Restart PowerShell after installing Rust." -ForegroundColor Yellow
    exit 1
}

Write-Host ("Rust: " + (rustc --version)) -ForegroundColor DarkGreen
Write-Host ("Cargo: " + (cargo --version)) -ForegroundColor DarkGreen

cargo build --release

$exe = Join-Path $PSScriptRoot "..\target\release\imlauncher.exe"
if (Test-Path $exe) {
    Write-Host "Built: $exe" -ForegroundColor Green
    Write-Host "Run it with: & '$exe'" -ForegroundColor Green
}
