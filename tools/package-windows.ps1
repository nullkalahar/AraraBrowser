# Empacota o Arara para Windows: target\package\arara-<versão>-windows-x64.zip
# Uso: pwsh tools/package-windows.ps1 [-SkipBuild]
# MSIX e Authenticode exigem certificado de assinatura (etapa de lançamento).
param([switch]$SkipBuild)
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
if (-not $SkipBuild) { cargo build --release -p arara-app }

$out = "target\package"
$name = "arara-$version-windows-x64"
$dir = Join-Path $out $name
Remove-Item -Recurse -Force $dir, "$dir.zip", "$dir.tar.gz" -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item target\release\arara.exe $dir
Copy-Item README.md $dir
# Marca de instalação portátil: só esta se atualiza sozinha (o MSIX não).
New-Item -ItemType File (Join-Path $dir ".arara-portatil") | Out-Null
python tools/make_icon.py (Join-Path $dir "arara.png") 256
Compress-Archive -Path "$dir\*" -DestinationPath "$dir.zip"
# Pacote da atualização silenciosa (tar.exe vem no Windows 10 ou mais novo).
tar -czf "$dir.tar.gz" -C $out $name
$size = [math]::Round((Get-Item "$dir.zip").Length / 1MB, 1)
Write-Host "Pacote: $dir.zip ($size MB)"
Write-Host "Atualização: $dir.tar.gz"
