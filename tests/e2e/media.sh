#!/usr/bin/env bash
# E2E de áudio e vídeo (ADR 0023): gera um MP4 (H.264 + AAC) e um WebM
# (VP9 + Opus) com o ffmpeg, serve-os localmente e confere pelo WebDriver que
# os dois tocam. Só no CI do Linux (sob xvfb); no Mac abriria uma janela.
# Também a Media Source Extensions (ADR 0024): mse.html entrega segmentos
# fMP4 e WebM por SourceBuffer, como os players de sites.
# Uso: tests/e2e/media.sh [binário]
set -euo pipefail
BIN="${1:-./target/release/arara}"
DIR=target/e2e/media
PORT=8767
WD=4445
mkdir -p "$DIR"
cp tests/pages/media/index.html tests/pages/media/mse.html "$DIR/"
# 4 s de barras de teste e um tom de 440 Hz; arquivos pequenos (< 200 KB).
ffmpeg -v error -y -f lavfi -i testsrc2=size=320x240:rate=30:duration=4 \
  -f lavfi -i sine=frequency=440:duration=4 \
  -c:v libx264 -pix_fmt yuv420p -profile:v baseline -c:a aac -b:a 64k \
  -movflags +faststart "$DIR/h264-aac.mp4"
ffmpeg -v error -y -f lavfi -i testsrc2=size=320x240:rate=30:duration=4 \
  -f lavfi -i sine=frequency=440:duration=4 \
  -c:v libvpx-vp9 -b:v 200k -deadline realtime -c:a libopus -b:a 48k \
  "$DIR/vp9-opus.webm"
# MSE: fMP4 de vídeo e de áudio separados (como o YouTube) e um WebM com as
# duas faixas, todos com um quadro-chave por segundo. (O `-dash 1` do WebM
# só aceita uma faixa por arquivo; sem ele, o muxer abre um Cluster a cada
# quadro-chave depois de 1 s.)
ffmpeg -v error -y -f lavfi -i testsrc2=size=320x240:rate=30:duration=4 \
  -c:v libx264 -pix_fmt yuv420p -profile:v baseline -g 30 \
  -movflags frag_keyframe+empty_moov+default_base_moof "$DIR/mse-video.mp4"
ffmpeg -v error -y -f lavfi -i sine=frequency=440:duration=4 \
  -c:a aac -b:a 64k -movflags frag_keyframe+empty_moov+default_base_moof \
  -frag_duration 1000000 "$DIR/mse-audio.mp4"
ffmpeg -v error -y -f lavfi -i testsrc2=size=320x240:rate=30:duration=4 \
  -f lavfi -i sine=frequency=440:duration=4 \
  -c:v libvpx-vp9 -b:v 200k -deadline realtime -g 30 -c:a libopus -b:a 48k \
  -f webm -cluster_time_limit 1000 "$DIR/mse-vp9-opus.webm"

(cd "$DIR" && exec python3 -m http.server "$PORT" --bind 127.0.0.1 >/dev/null 2>&1) &
SERVER=$!
"$BIN" --private --no-restore --webdriver "$WD" >"$DIR/arara.log" 2>&1 &
APP=$!
cleanup() { kill "$APP" "$SERVER" 2>/dev/null || true; }
trap cleanup EXIT
if ! python3 -I tools/media_e2e.py --port "$WD" --url "http://127.0.0.1:$PORT/index.html" \
    --shot "$DIR/media.png"; then
  echo "--- log do navegador ---"
  tail -n 80 "$DIR/arara.log" || true
  exit 1
fi
if ! python3 -I tools/media_e2e.py --port "$WD" --url "http://127.0.0.1:$PORT/mse.html" \
    --mse --shot "$DIR/mse.png"; then
  echo "--- log do navegador ---"
  tail -n 80 "$DIR/arara.log" || true
  exit 1
fi
