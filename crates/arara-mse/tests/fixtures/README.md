# Amostras de mídia segmentada

Geradas com o GStreamer de `tools/gstreamer.sh` (padrões de teste, sem
conteúdo de terceiros). Para refazer, rode em bash, na raiz do repositório:

```bash
eval "$(tools/gstreamer.sh --env)"; GB=$(tools/gstreamer.sh --prefix)/bin; F=crates/arara-mse/tests/fixtures
V="videotestsrc num-buffers=90 ! video/x-raw,width=160,height=90,framerate=30/1"
A="audiotestsrc num-buffers=140 samplesperbuffer=1024 ! audio/x-raw,rate=48000,channels=2"
$GB/gst-launch-1.0 -q $V ! x264enc key-int-max=30 bitrate=100 ! h264parse ! mp4mux fragment-duration=1000 streamable=true ! filesink location=$F/video-h264.mp4
$GB/gst-launch-1.0 -q $A ! avenc_aac ! aacparse ! mp4mux fragment-duration=1000 streamable=true ! filesink location=$F/audio-aac.mp4
$GB/gst-launch-1.0 -q $V ! vp9enc deadline=1 target-bitrate=100000 keyframe-max-dist=30 ! webmmux streamable=true ! filesink location=$F/video-vp9-live.webm
$GB/gst-launch-1.0 -q $V ! vp9enc deadline=1 target-bitrate=100000 keyframe-max-dist=30 ! webmmux ! filesink location=$F/video-vp9.webm
$GB/gst-launch-1.0 -q $A ! opusenc ! webmmux ! filesink location=$F/audio-opus.webm
```

`video-vp9-live.webm` tem `Segment` e `Cluster` de tamanho desconhecido
(como uma transmissão ao vivo).
