# Empacota o Arara para Windows: target\package\arara-<versão>-windows-x64.zip
# Uso: pwsh tools/package-windows.ps1 [-SkipBuild]
# MSIX e Authenticode exigem certificado de assinatura (etapa de lançamento).
# Mídia (ADR 0023): com GStreamer (tools/gstreamer.ps1) o build leva
# `--features media` e um GStreamer mínimo (plugins que o Servo carrega e suas
# DLLs) vai ao lado do arara.exe. -NoMedia empacota sem.
param([switch]$SkipBuild, [switch]$NoMedia)
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
# Avisos de licença (embutidos em arara://about/licencas e copiados no pacote).
if (-not (Test-Path THIRD_PARTY_NOTICES) -or (Get-Item THIRD_PARTY_NOTICES).Length -eq 0) {
  python -I tools/third_party_notices.py
  if ($LASTEXITCODE -ne 0) { throw "falha ao gerar THIRD_PARTY_NOTICES" }
}
if (-not $SkipBuild) {
  if ($NoMedia) { cargo build --release -p arara-app }
  else { ./tools/gstreamer.ps1; cargo build --release -p arara-app --features media }
}

$out = "target\package"
$name = "arara-$version-windows-x64"
$dir = Join-Path $out $name
Remove-Item -Recurse -Force $dir, "$dir.zip", "$dir.tar.gz" -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item target\release\arara.exe $dir
if (-not $NoMedia) {
  $gst = $env:ARARA_GSTREAMER_PREFIX
  if (-not $gst) {
    $txt = Get-ChildItem ".toolchain\gstreamer" -Recurse -Filter prefix.txt -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($txt) { $gst = (Get-Content $txt.FullName -Raw).Trim() }
  }
  if ($gst) {
    python -I tools/gst_bundle.py --gst $gst --bin (Join-Path $dir "arara.exe") --out $dir
    if ($LASTEXITCODE -ne 0) { throw "falha ao empacotar o GStreamer" }
  } else {
    Write-Warning "GStreamer não encontrado: pacote sem as bibliotecas de mídia"
  }
}
Copy-Item README.md $dir
Copy-Item LICENSE, THIRD_PARTY_NOTICES $dir
# Marca de instalação portátil: só esta se atualiza sozinha (o MSIX não).
New-Item -ItemType File (Join-Path $dir ".arara-portatil") | Out-Null
python tools/make_icon.py (Join-Path $dir "arara.png") 256
Compress-Archive -Path "$dir\*" -DestinationPath "$dir.zip"
# Pacote da atualização silenciosa (tar.exe vem no Windows 10 ou mais novo).
tar -czf "$dir.tar.gz" -C $out $name
$size = [math]::Round((Get-Item "$dir.zip").Length / 1MB, 1)
Write-Host "Pacote: $dir.zip ($size MB)"
Write-Host "Atualização: $dir.tar.gz"
