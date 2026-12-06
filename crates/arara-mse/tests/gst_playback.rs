//! A fonte `araramsesrc` num `playbin3` sem janela (saídas `fakesink`):
//! toca as amostras até o fim, e um seek recomeça do quadro-chave certo.
//! Precisa do GStreamer: `cargo test -p arara-mse --features gstreamer`.
#![cfg(feature = "gstreamer")]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use arara_mse::gst::{MseSource, URI, register};
use arara_mse::{ContentType, SourceBufferState};
use gstreamer as gst;
use gstreamer::prelude::*;

fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(path).unwrap()
}

fn buffer(mime: &str, file: &str) -> Arc<Mutex<SourceBufferState>> {
    let mut sb = SourceBufferState::new(ContentType::parse(mime).unwrap());
    sb.append(&fixture(file)).unwrap();
    Arc::new(Mutex::new(sb))
}

struct Run {
    pipeline: gst::Element,
    /// PTS (s) dos quadros de vídeo que chegaram à saída, em ordem.
    video_pts: Arc<Mutex<Vec<f64>>>,
    audio_buffers: Arc<Mutex<usize>>,
}

fn pipeline(buffers: Vec<Arc<Mutex<SourceBufferState>>>) -> Run {
    gst::init().unwrap();
    register().unwrap();
    let playbin = gst::ElementFactory::make("playbin3")
        .property("uri", URI)
        .build()
        .expect("playbin3");
    let video_pts = Arc::new(Mutex::new(Vec::new()));
    let audio_buffers = Arc::new(Mutex::new(0));
    let vsink = gst::ElementFactory::make("fakesink")
        .property("sync", false)
        .build()
        .unwrap();
    let asink = gst::ElementFactory::make("fakesink")
        .property("sync", false)
        .build()
        .unwrap();
    let pts = video_pts.clone();
    vsink
        .static_pad("sink")
        .unwrap()
        .add_probe(gst::PadProbeType::BUFFER, move |_, info| {
            if let Some(b) = info.buffer()
                && let Some(t) = b.pts()
            {
                pts.lock().unwrap().push(t.nseconds() as f64 / 1e9);
            }
            gst::PadProbeReturn::Ok
        });
    let count = audio_buffers.clone();
    asink
        .static_pad("sink")
        .unwrap()
        .add_probe(gst::PadProbeType::BUFFER, move |_, _| {
            *count.lock().unwrap() += 1;
            gst::PadProbeReturn::Ok
        });
    playbin.set_property("video-sink", &vsink);
    playbin.set_property("audio-sink", &asink);
    playbin.connect("source-setup", false, move |args| {
        let element = args[1].get::<gst::Element>().unwrap();
        let source = MseSource::from_element(&element).expect("araramsesrc");
        source.attach(&buffers).expect("attach");
        source.set_duration(Some(3.0));
        source.set_ended(true);
        source.feed();
        None
    });
    Run {
        pipeline: playbin,
        video_pts,
        audio_buffers,
    }
}

/// Espera EOS (ou o estado pedido), falhando em erro ou depois de 20 s.
fn wait(pipeline: &gst::Element, until: impl Fn(&gst::MessageRef) -> bool) {
    let bus = pipeline.bus().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "tempo esgotado");
        let Some(msg) = bus.timed_pop(gst::ClockTime::from_mseconds(left.as_millis() as u64)) else {
            panic!("tempo esgotado");
        };
        if let gst::MessageView::Error(e) = msg.view() {
            panic!("erro do GStreamer: {} ({:?})", e.error(), e.debug());
        }
        if until(&msg) {
            return;
        }
    }
}

fn is_eos(msg: &gst::MessageRef) -> bool {
    matches!(msg.view(), gst::MessageView::Eos(_))
}

fn async_done(msg: &gst::MessageRef) -> bool {
    matches!(msg.view(), gst::MessageView::AsyncDone(_))
}

#[test]
fn plays_h264_and_aac_to_the_end() {
    let run = pipeline(vec![
        buffer(r#"video/mp4; codecs="avc1.42c00d""#, "video-h264.mp4"),
        buffer(r#"audio/mp4; codecs="mp4a.40.2""#, "audio-aac.mp4"),
    ]);
    run.pipeline.set_state(gst::State::Playing).unwrap();
    wait(&run.pipeline, is_eos);
    run.pipeline.set_state(gst::State::Null).unwrap();
    let pts = run.video_pts.lock().unwrap();
    assert!(pts.len() >= 85, "{} quadros de vídeo", pts.len());
    assert!(
        pts[0] < 0.1 && *pts.last().unwrap() > 2.9,
        "{:?}",
        (pts[0], pts.last())
    );
    assert!(*run.audio_buffers.lock().unwrap() > 50);
}

#[test]
fn plays_vp9_and_opus_from_webm() {
    let run = pipeline(vec![
        buffer(r#"video/webm; codecs="vp9""#, "video-vp9.webm"),
        buffer(r#"audio/webm; codecs="opus""#, "audio-opus.webm"),
    ]);
    run.pipeline.set_state(gst::State::Playing).unwrap();
    wait(&run.pipeline, is_eos);
    run.pipeline.set_state(gst::State::Null).unwrap();
    assert!(run.video_pts.lock().unwrap().len() >= 85);
    assert!(*run.audio_buffers.lock().unwrap() > 50);
}

#[test]
fn seek_restarts_from_keyframe() {
    let run = pipeline(vec![buffer(
        r#"video/mp4; codecs="avc1.42c00d""#,
        "video-h264.mp4",
    )]);
    run.pipeline.set_state(gst::State::Paused).unwrap();
    wait(&run.pipeline, async_done);
    run.video_pts.lock().unwrap().clear();
    run.pipeline
        .seek_simple(
            gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
            gst::ClockTime::from_mseconds(2_500),
        )
        .unwrap();
    wait(&run.pipeline, async_done);
    run.pipeline.set_state(gst::State::Playing).unwrap();
    wait(&run.pipeline, is_eos);
    run.pipeline.set_state(gst::State::Null).unwrap();
    let pts = run.video_pts.lock().unwrap();
    // O decodificador começa no quadro-chave de 2 s; o seek preciso só
    // mostra a partir de 2.5 s.
    assert!(!pts.is_empty());
    assert!(pts[0] >= 2.0 - 1e-6, "primeiro quadro em {}", pts[0]);
    assert!(pts.len() < 40, "{} quadros: não voltou ao começo", pts.len());
}
