# Gera target\package\arara-<versão>-x64.msix assinado.
# Uso: pwsh tools/package-msix.ps1 [-SkipBuild]
#
# Assinatura (Authenticode): defina ARARA_SIGN_PFX (caminho do .pfx) ou
# ARARA_SIGN_PFX_BASE64 (conteúdo, para segredos do CI) e ARARA_SIGN_PASSWORD; o Publisher do manifesto vem do certificado. Sem eles,
# o script cria um certificado autoassinado de TESTE (só instala onde ele for
# confiado; serve para validar o pacote no CI, nunca para distribuir).
# Atualizações do MSIX vêm de um novo MSIX (ou da Store), não do atualizador
# interno: o pacote não tem a marca .arara-portatil.
param([switch]$SkipBuild)
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
# Avisos de licença (embutidos em arara://about/licencas e copiados no pacote).
if (-not (Test-Path THIRD_PARTY_NOTICES) -or (Get-Item THIRD_PARTY_NOTICES).Length -eq 0) {
  python -I tools/third_party_notices.py
  if ($LASTEXITCODE -ne 0) { throw "falha ao gerar THIRD_PARTY_NOTICES" }
}
if (-not $SkipBuild) { ./tools/gstreamer.ps1; cargo build --release -p arara-app --features media }

# Ferramentas do Windows SDK.
$sdk = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin" -Directory |
  Where-Object { Test-Path (Join-Path $_.FullName "x64\makeappx.exe") } |
  Sort-Object Name -Descending | Select-Object -First 1
if (-not $sdk) { throw "Windows SDK (makeappx.exe) não encontrado" }
$makeappx = Join-Path $sdk.FullName "x64\makeappx.exe"
$signtool = Join-Path $sdk.FullName "x64\signtool.exe"

$out = "target\package"
$stage = "target\msix"
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force "$stage\Assets", $out | Out-Null

# Certificado.
$pfx = $env:ARARA_SIGN_PFX
if (-not $pfx -and $env:ARARA_SIGN_PFX_BASE64) {
  $pfx = "target\assinatura.pfx"
  [IO.File]::WriteAllBytes($pfx, [Convert]::FromBase64String($env:ARARA_SIGN_PFX_BASE64))
}
$password = $env:ARARA_SIGN_PASSWORD
if (-not $pfx) {
  $password = [guid]::NewGuid().ToString()
  $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject "CN=Arara Teste" `
    -CertStoreLocation Cert:\CurrentUser\My -NotAfter (Get-Date).AddDays(30)
  $pfx = "target\msix-teste.pfx"
  Export-PfxCertificate -Cert $cert -FilePath $pfx `
    -Password (ConvertTo-SecureString $password -AsPlainText -Force) | Out-Null
  Export-Certificate -Cert $cert -FilePath "$out\arara-teste.cer" | Out-Null
  Write-Host "AVISO: certificado autoassinado de teste ($out\arara-teste.cer)"
}
$certObj = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2($pfx, $password)
$publisher = $certObj.Subject

# Conteúdo: executável assinado, ícones e manifesto.
Copy-Item target\release\arara.exe $stage
Copy-Item LICENSE, THIRD_PARTY_NOTICES $stage
# GStreamer mínimo ao lado do executável (ADR 0023); sem mídia, não faz nada.
if ($env:ARARA_GSTREAMER_PREFIX) {
  python -I tools/gst_bundle.py --gst $env:ARARA_GSTREAMER_PREFIX --bin "$stage\arara.exe" --out $stage
  if ($LASTEXITCODE -ne 0) { throw "falha ao empacotar o GStreamer" }
  $dlls = @(Get-ChildItem $stage -Filter *.dll | ForEach-Object { $_.FullName })
  if ($dlls.Count -gt 0) {
    & $signtool sign /fd SHA256 /f $pfx /p $password /tr http://timestamp.digicert.com /td SHA256 @dlls
    if ($LASTEXITCODE -ne 0) { throw "falha ao assinar as DLLs do GStreamer" }
  }
}
& $signtool sign /fd SHA256 /f $pfx /p $password /tr http://timestamp.digicert.com /td SHA256 "$stage\arara.exe"
if ($LASTEXITCODE -ne 0) { throw "falha ao assinar arara.exe" }
python tools/make_icon.py "$stage\Assets\Square44x44Logo.png" 44
python tools/make_icon.py "$stage\Assets\Square150x150Logo.png" 150
python tools/make_icon.py "$stage\Assets\StoreLogo.png" 50
(Get-Content packaging\msix\AppxManifest.xml -Raw).
  Replace("__VERSION__", "$version.0").
  Replace("__PUBLISHER__", [System.Security.SecurityElement]::Escape($publisher)) |
  Set-Content -Encoding UTF8 "$stage\AppxManifest.xml"

$msix = "$out\arara-$version-x64.msix"
Remove-Item -Force $msix -ErrorAction SilentlyContinue
& $makeappx pack /o /d $stage /p $msix
if ($LASTEXITCODE -ne 0) { throw "makeappx falhou" }
& $signtool sign /fd SHA256 /f $pfx /p $password /tr http://timestamp.digicert.com /td SHA256 $msix
if ($LASTEXITCODE -ne 0) { throw "falha ao assinar o MSIX" }
# Com o certificado autoassinado de teste a cadeia não é confiável no runner:
# a verificação só avisa. Com certificado real, falhar aqui é erro.
& $signtool verify /pa $msix | Out-Null
if ($LASTEXITCODE -ne 0) {
  if ($env:ARARA_SIGN_PFX -or $env:ARARA_SIGN_PFX_BASE64) { throw "assinatura do MSIX não verifica" }
  Write-Host "AVISO: assinatura de teste não confiável neste Windows (esperado sem certificado real)"
  $global:LASTEXITCODE = 0
}
Write-Host "Pacote: $msix (Publisher: $publisher)"
