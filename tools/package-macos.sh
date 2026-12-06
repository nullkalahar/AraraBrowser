#!/usr/bin/env bash
# Empacota o Arara para macOS: Arara.app + Arara.dmg em target/package/.
# Uso: source ./env.sh && tools/package-macos.sh [--skip-build]
#
# Mídia (ADR 0023): o build leva `--features media` quando há GStreamer
# (tools/gstreamer.sh). Um GStreamer mínimo — só os plugins que o Servo carrega
# e as bibliotecas de que eles dependem — vai em Contents/MacOS/lib.
# ARARA_NO_MEDIA=1 empacota sem mídia.
#
# Assinatura: ad-hoc por padrão (roda na máquina local). Para distribuir,
# defina ARARA_SIGN_IDENTITY="Developer ID Application: ..." e depois
# notarize com `xcrun notarytool submit target/package/Arara.dmg`.
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
OUT=target/package
APP="$OUT/Arara.app"
IDENTITY="${ARARA_SIGN_IDENTITY:--}"

# Avisos de licença (embutidos em arara://about/licencas e copiados no pacote).
if [[ ! -s THIRD_PARTY_NOTICES ]]; then
  python3 -I tools/third_party_notices.py
fi
GST_FW="${ARARA_GSTREAMER_FRAMEWORK:-$(tools/gstreamer.sh --prefix)}"
if [[ "${1:-}" != "--skip-build" ]]; then
  if [[ "${ARARA_NO_MEDIA:-}" != 1 ]]; then
    eval "$(tools/gstreamer.sh --env)"
    cargo build --release -p arara-app --features media
  else
    cargo build --release -p arara-app
  fi
fi

rm -rf "$APP" "$OUT/Arara.dmg" "$OUT/icon.iconset"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$OUT/icon.iconset"
cp target/release/arara "$APP/Contents/MacOS/arara"
cp LICENSE THIRD_PARTY_NOTICES "$APP/Contents/Resources/"
SIZE_BEFORE_GST=$(du -sk "$APP" | cut -f1)
if otool -L "$APP/Contents/MacOS/arara" | grep -q libgstreamer; then
  python3 -I tools/gst_bundle.py --gst "$GST_FW" --bin "$APP/Contents/MacOS/arara" \
    --out "$APP/Contents/MacOS/lib"
  echo "GStreamer: +$(( ($(du -sk "$APP" | cut -f1) - SIZE_BEFORE_GST) / 1024 )) MB no .app"
fi

# Ícone (.icns) a partir do PNG gerado.
python3 tools/make_icon.py "$OUT/icon-1024.png"
for s in 16 32 128 256 512; do
  sips -z $s $s "$OUT/icon-1024.png" --out "$OUT/icon.iconset/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2))
  sips -z $d $d "$OUT/icon-1024.png" --out "$OUT/icon.iconset/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$OUT/icon.iconset" -o "$APP/Contents/Resources/Arara.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Arara</string>
  <key>CFBundleDisplayName</key><string>Arara</string>
  <key>CFBundleIdentifier</key><string>br.arara.browser</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleExecutable</key><string>arara</string>
  <key>CFBundleIconFile</key><string>Arara</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleDevelopmentRegion</key><string>pt-BR</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
  <!-- Navegador padrão: o macOS só oferece o app para http/https e HTML se
       ele declarar os esquemas e os documentos (ADR 0019). -->
  <key>CFBundleURLTypes</key>
  <array>
    <dict>
      <key>CFBundleURLName</key><string>Web site URL</string>
      <key>CFBundleURLSchemes</key><array><string>http</string><string>https</string></array>
      <key>LSHandlerRank</key><string>Default</string>
    </dict>
  </array>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>HTML</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key>
      <array><string>public.html</string><string>public.xhtml</string></array>
    </dict>
  </array>
  <!-- Mídia (ADR 0023): o VideoToolbox precisa do IOKit, que a sandbox do
       processo de conteúdo nega; os decodificadores de software (libav, vpx)
       ficam com a vez. O registro de plugins não forka (exec é negado). -->
  <key>LSEnvironment</key>
  <dict>
    <key>GST_PLUGIN_FEATURE_RANK</key><string>vtdec:NONE,vtdec_hw:NONE</string>
    <key>GST_REGISTRY_FORK</key><string>no</string>
  </dict>
</dict>
</plist>
PLIST

ENTITLEMENTS=tools/macos-entitlements.plist
if [[ -d "$APP/Contents/MacOS/lib" ]]; then
  # Cada biblioteca é assinada antes do pacote (o codesign do .app não desce nelas).
  find "$APP/Contents/MacOS/lib" -type f -name '*.dylib' -print0 |
    xargs -0 codesign --force --options runtime --timestamp=none -s "$IDENTITY"
  if [[ "$IDENTITY" == "-" ]]; then
    # Assinatura ad-hoc não tem Team ID, e a validação de bibliotecas do
    # runtime endurecido recusaria as do GStreamer. Só em builds locais/CI;
    # o pacote distribuído (Developer ID) assina tudo com a mesma identidade.
    ENTITLEMENTS="$OUT/entitlements-adhoc.plist"
    cp tools/macos-entitlements.plist "$ENTITLEMENTS"
    /usr/libexec/PlistBuddy -c "Add :com.apple.security.cs.disable-library-validation bool true" "$ENTITLEMENTS"
  fi
fi
codesign --force --options runtime --entitlements "$ENTITLEMENTS" --timestamp=none -s "$IDENTITY" "$APP"
codesign --verify --strict "$APP"

hdiutil create -quiet -volname "Arara" -srcfolder "$APP" -ov -format UDZO "$OUT/Arara.dmg"
rm -rf "$OUT/icon.iconset"
# Pacote da atualização silenciosa (uma pasta no topo, sem metadados ._ do macOS).
UPDATE="$OUT/Arara-${VERSION}-macos-$(uname -m | sed 's/arm64/aarch64/').app.tar.gz"
COPYFILE_DISABLE=1 tar -C "$OUT" --no-xattrs -czf "$UPDATE" Arara.app
echo "Pacote: $APP"
echo "Atualização: $UPDATE"
echo "Imagem: $OUT/Arara.dmg ($(du -h "$OUT/Arara.dmg" | cut -f1))"
