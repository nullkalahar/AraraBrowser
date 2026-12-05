# GStreamer para compilar e empacotar o Arara com áudio e vídeo no Windows (ADR 0017).
# Baixa os MSI oficiais (runtime + devel, MSVC x86_64), confere o SHA-256
# fixado e EXTRAI com `msiexec /a` (instalação administrativa: só copia os
# arquivos, nada é registrado no sistema) para .toolchain\gstreamer\<versão>.
# Ao final grava o prefixo em .toolchain\gstreamer\<versão>\prefix.txt e, no
# GitHub Actions, exporta PKG_CONFIG_PATH/PATH/ARARA_GSTREAMER_PREFIX.
# Uso: pwsh tools/gstreamer.ps1
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

$version = "1.26.11"
$files = @{
  "gstreamer-1.0-msvc-x86_64-$version.msi"       = "31cbc21fa0950b5c1e79c80959b2799805cb05a7a35953a13a9f790776137605"
  "gstreamer-1.0-devel-msvc-x86_64-$version.msi" = "af0a0720692052aaf5fb0cf2847ef34a87016ef0f914328d516f049e6c86f587"
}
$base = "https://gstreamer.freedesktop.org/data/pkg/windows/$version/msvc"
$root = if ($env:ARARA_ROOT) { $env:ARARA_ROOT } else { (Get-Location).Path }
$dl = Join-Path $root ".toolchain\downloads\gstreamer-$version"
$dest = if ($env:ARARA_GSTREAMER_DIR) { $env:ARARA_GSTREAMER_DIR } else { Join-Path $root ".toolchain\gstreamer\$version" }
New-Item -ItemType Directory -Force $dl, $dest | Out-Null

$pc = Get-ChildItem -Path $dest -Recurse -Filter "gstreamer-1.0.pc" -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $pc) {
  foreach ($f in $files.Keys) {
    $path = Join-Path $dl $f
    $ok = (Test-Path $path) -and ((Get-FileHash $path -Algorithm SHA256).Hash.ToLower() -eq $files[$f])
    if (-not $ok) {
      Write-Host "Baixando $f..."
      Invoke-WebRequest -Uri "$base/$f" -OutFile $path
    }
    $hash = (Get-FileHash $path -Algorithm SHA256).Hash.ToLower()
    if ($hash -ne $files[$f]) { throw "SHA-256 inesperado para ${f}: $hash" }
    $p = Start-Process msiexec.exe -Wait -PassThru -ArgumentList @("/a", "`"$path`"", "/qn", "TARGETDIR=`"$dest`"")
    if ($p.ExitCode -ne 0) { throw "msiexec /a $f terminou com $($p.ExitCode)" }
  }
  $pc = Get-ChildItem -Path $dest -Recurse -Filter "gstreamer-1.0.pc" | Select-Object -First 1
  if (-not $pc) { throw "extração sem gstreamer-1.0.pc" }
}
# <prefixo>\lib\pkgconfig\gstreamer-1.0.pc
$prefix = $pc.Directory.Parent.Parent.FullName
Set-Content -Path (Join-Path $dest "prefix.txt") -Value $prefix
# Os .pc trazem o prefixo da máquina de build; o pkg-config do GStreamer
# reloca pelo caminho do .pc, mas o pkgconf de outra origem precisa disto:
$env:PKG_CONFIG_PATH = "$prefix\lib\pkgconfig"
if ($env:GITHUB_ENV) {
  "PKG_CONFIG_PATH=$prefix\lib\pkgconfig" | Out-File -Append -Encoding utf8 $env:GITHUB_ENV
  "ARARA_GSTREAMER_PREFIX=$prefix" | Out-File -Append -Encoding utf8 $env:GITHUB_ENV
  "$prefix\bin" | Out-File -Append -Encoding utf8 $env:GITHUB_PATH
}
Write-Host "GStreamer $version em $prefix"
