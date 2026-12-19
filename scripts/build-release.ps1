param(
    [string]$Version = "",
    [switch]$SkipTests
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
$RepoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $RepoRoot

if (-not $Version) {
    $toml = Get-Content "crates\oniri-desktop\Cargo.toml" -Raw
    if ($toml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "No se pudo leer la versión desde crates\oniri-desktop\Cargo.toml"
    }
}

Write-Host "== Oniri Release Build v$Version ==" -ForegroundColor Cyan

if (-not $SkipTests) {
    Write-Host "-> Ejecutando cargo test --workspace..."
    cargo test --workspace
    if ($LASTEXITCODE -ne 0) { throw "Las pruebas fallaron." }
}

Write-Host "-> Compilando cargo build --release -p oniri-desktop..."
cargo build --release -p oniri-desktop
if ($LASTEXITCODE -ne 0) { throw "La compilación release falló." }

$OutDir = Join-Path $RepoRoot "release-artifacts"
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

# Paquete portátil ZIP
$Stage = Join-Path $OutDir "portable"
if (Test-Path $Stage) { Remove-Item -Recurse -Force $Stage }
New-Item -ItemType Directory -Force -Path $Stage | Out-Null
Copy-Item "target\release\oniri-desktop.exe" (Join-Path $Stage "Oniri.exe") -Force
Copy-Item "README_MCP.md" (Join-Path $Stage "README_MCP.md") -Force
$ZipPath = Join-Path $OutDir "Oniri-$Version-windows-x64-portable.zip"
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
Compress-Archive -Path "$Stage\*" -DestinationPath $ZipPath -Force
Remove-Item -Recurse -Force $Stage
Write-Host "-> Creado: $ZipPath" -ForegroundColor Green

# Instalador Inno Setup 6 (si está instalado)
$IsccCandidates = @(
    "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
    "C:\Program Files\Inno Setup 6\ISCC.exe"
)
$Iscc = $IsccCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $Iscc) {
    $cmd = Get-Command iscc -ErrorAction SilentlyContinue
    if ($cmd) { $Iscc = $cmd.Source }
}

if ($Iscc) {
    Write-Host "-> Generando instalador con $Iscc..."
    & $Iscc "/DAppVersion=$Version" "installer\oniri.iss"
    if ($LASTEXITCODE -ne 0) { throw "Inno Setup falló." }
    $SetupSrc = "installer\Output\Oniri-Setup-$Version.exe"
    if (Test-Path $SetupSrc) {
        Copy-Item $SetupSrc $OutDir -Force
        Write-Host "-> Creado: $(Join-Path $OutDir "Oniri-Setup-$Version.exe")" -ForegroundColor Green
    }
} else {
    Write-Warning "Inno Setup 6 (ISCC.exe) no encontrado; solo se generó el ZIP portátil."
}

# Checksums SHA-256
$SumsPath = Join-Path $OutDir "SHA256SUMS.txt"
$Sums = Get-ChildItem $OutDir -File | Where-Object { $_.Name -ne "SHA256SUMS.txt" } | Sort-Object Name | ForEach-Object {
    $h = (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower()
    "$h  $($_.Name)"
}
$Sums | Set-Content $SumsPath -Encoding UTF8
Write-Host "-> Checksums guardados en: $SumsPath" -ForegroundColor Green
