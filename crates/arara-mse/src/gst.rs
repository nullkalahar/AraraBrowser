//! Fonte GStreamer do MSE: o elemento `araramsesrc` (URI `servomse://`).
//!
//! Um `appsrc` por faixa de áudio ou vídeo, em formato de tempo e
//! "seekable": os quadros saem do [`SourceBufferState`] já com tempo, flag de
//! quadro-chave e a configuração do codec nas caps, e o `playbin3` liga
//! decodificadores a cada pad. Um seek do pipeline chega a cada `appsrc` como
//! `seek-data(tempo)`, que só reposiciona o cursor da faixa; os quadros voltam
//! a sair no `need-data` seguinte.
//!
//! As pads só aparecem em [`MseSource::attach`], quando todos os
//! `SourceBuffer` já receberam o segmento de inicialização (até lá o
//! pipeline espera, como pede o `HAVE_NOTHING` da especificação).

// O sistema de tipos do GObject exige `unsafe` nos `impl` gerados pelas
// macros do glib (subclasse de `GstBin` com a interface `GstURIHandler`).
#![allow(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use glib::subclass::prelude::*;
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer::subclass::prelude::*;
use gstreamer_app as gst_app;

use crate::{SourceBufferState, TrackInfo, TrackKind};

/// URI que o `playbin3` usa para criar a fonte.
pub const URI: &str = "servomse://";

/// Teto da fila de cada `appsrc` antes do `enough-data`.
const VIDEO_QUEUE_BYTES: u64 = 8 * 1024 * 1024;
const AUDIO_QUEUE_BYTES: u64 = 1024 * 1024;

/// Uma faixa ligada a um `appsrc`.
struct Slot {
    buffer: Arc<Mutex<SourceBufferState>>,
    track: u32,
    appsrc: gst_app::AppSrc,
    enough: AtomicBool,
    progress: Mutex<Progress>,
}

#[derive(Default)]
struct Progress {
    /// Segmento de inicialização cujas caps estão no `appsrc`.
    generation: Option<usize>,
    eos_sent: bool,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct MseSrc {
        pub(super) slots: Mutex<Vec<Arc<Slot>>>,
        pub(super) ended: AtomicBool,
        pub(super) attached: AtomicBool,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MseSrc {
        const NAME: &'static str = "AraraMseSrc";
        type Type = super::MseSrc;
        type ParentType = gst::Bin;
        type Interfaces = (gst::URIHandler,);
    }

    impl ObjectImpl for MseSrc {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().set_element_flags(gst::ElementFlags::SOURCE);
        }
    }

    impl GstObjectImpl for MseSrc {}

    impl ElementImpl for MseSrc {
        fn metadata() -> Option<&'static gst::subclass::ElementMetadata> {
            static META: LazyLock<gst::subclass::ElementMetadata> = LazyLock::new(|| {
                gst::subclass::ElementMetadata::new(
                    "Arara Media Source",
                    "Source/Audio/Video",
                    "Quadros de Media Source Extensions, uma pad por faixa",
                    "Arara",
                )
            });
            Some(&*META)
        }

        fn pad_templates() -> &'static [gst::PadTemplate] {
            static TEMPLATES: LazyLock<Vec<gst::PadTemplate>> = LazyLock::new(|| {
                vec![
                    gst::PadTemplate::new(
                        "src_%u",
                        gst::PadDirection::Src,
                        gst::PadPresence::Sometimes,
                        &gst::Caps::new_any(),
                    )
                    .expect("template de pad"),
                ]
            });
            TEMPLATES.as_ref()
        }
    }

    impl BinImpl for MseSrc {}

    impl URIHandlerImpl for MseSrc {
        const URI_TYPE: gst::URIType = gst::URIType::Src;

        fn protocols() -> &'static [&'static str] {
            &["servomse"]
        }

        fn uri(&self) -> Option<String> {
            Some(URI.to_string())
        }

        fn set_uri(&self, uri: &str) -> Result<(), glib::Error> {
            if uri.starts_with("servomse:") {
                Ok(())
            } else {
                Err(glib::Error::new(
                    gst::URIError::BadUri,
                    &format!("URI inválida: {uri}"),
                ))
            }
        }
    }
}

glib::wrapper! {
    /// O elemento `araramsesrc`.
    pub struct MseSrc(ObjectSubclass<imp::MseSrc>)
        @extends gst::Bin, gst::Element, gst::Object, @implements gst::URIHandler;
}

/// Registra o elemento `araramsesrc` (pode ser chamado mais de uma vez).
pub fn register() -> Result<(), glib::BoolError> {
    gst::Element::register(None, "araramsesrc", gst::Rank::NONE, MseSrc::static_type())
}

/// Controle da fonte a partir do `MediaSource` (pode ir para outras threads).
#[derive(Clone, Debug, PartialEq)]
pub struct MseSource {
    element: gst::Element,
}

impl MseSource {
    /// A fonte criada pelo `playbin3` (sinal `source-setup`), se for a nossa.
    pub fn from_element(element: &gst::Element) -> Option<Self> {
        element.downcast_ref::<MseSrc>()?;
        Some(Self {
            element: element.clone(),
        })
    }

    fn imp(&self) -> &imp::MseSrc {
        self.element.downcast_ref::<MseSrc>().expect("araramsesrc").imp()
    }

    pub fn is_attached(&self) -> bool {
        self.imp().attached.load(Ordering::SeqCst)
    }

    /// Cria uma pad por faixa de áudio/vídeo dos `SourceBuffer` (todos já com
    /// o segmento de inicialização) e avisa que não haverá outras.
    pub fn attach(&self, buffers: &[Arc<Mutex<SourceBufferState>>]) -> Result<(), String> {
        let imp = self.imp();
        if imp.attached.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let bin = self.element.downcast_ref::<gst::Bin>().expect("bin");
        let mut slots = Vec::new();
        for buffer in buffers {
            let state = buffer.lock().map_err(|_| "SourceBuffer envenenado")?;
            for track in state.track_ids() {
                let info = state
                    .track_info(0, track)
                    .or_else(|| state.tracks().iter().find(|t| t.id == track))
                    .ok_or("faixa sem segmento de inicialização")?;
                let caps = caps_for(info)?;
                let video = info.kind == TrackKind::Video;
                let appsrc = gst_app::AppSrc::builder()
                    .caps(&caps)
                    .format(gst::Format::Time)
                    .stream_type(gst_app::AppStreamType::Seekable)
                    .is_live(false)
                    .block(false)
                    .max_bytes(if video {
                        VIDEO_QUEUE_BYTES
                    } else {
                        AUDIO_QUEUE_BYTES
                    })
                    .build();
                slots.push(Arc::new(Slot {
                    buffer: buffer.clone(),
                    track,
                    appsrc,
                    enough: AtomicBool::new(false),
                    progress: Mutex::new(Progress {
                        generation: Some(0),
                        eos_sent: false,
                    }),
                }));
            }
        }
        if slots.is_empty() {
            return Err("nenhuma faixa de áudio ou vídeo".into());
        }
        let weak = self.element.downgrade();
        for (n, slot) in slots.iter().enumerate() {
            let need = Arc::downgrade(slot);
            let enough = Arc::downgrade(slot);
            let seek = Arc::downgrade(slot);
            let weak_need = weak.clone();
            slot.appsrc.set_callbacks(
                gst_app::AppSrcCallbacks::builder()
                    .need_data(move |_, _| {
                        let (Some(slot), Some(element)) = (need.upgrade(), weak_need.upgrade()) else {
                            return;
                        };
                        slot.enough.store(false, Ordering::SeqCst);
                        if let Some(source) = MseSource::from_element(&element) {
                            source.feed_slot(&slot);
                        }
                    })
                    .enough_data(move |_| {
                        if let Some(slot) = enough.upgrade() {
                            slot.enough.store(true, Ordering::SeqCst);
                        }
                    })
                    .seek_data(move |_, offset| {
                        let Some(slot) = seek.upgrade() else {
                            return false;
                        };
                        let time = offset as f64 / 1e9;
                        if let Ok(mut state) = slot.buffer.lock() {
                            state.seek_track(slot.track, time);
                        }
                        if let Ok(mut progress) = slot.progress.lock() {
                            progress.eos_sent = false;
                        }
                        true
                    })
                    .build(),
            );
            bin.add(&slot.appsrc).map_err(|e| e.to_string())?;
            let target = slot.appsrc.static_pad("src").ok_or("appsrc sem pad")?;
            let pad = gst::GhostPad::builder_with_target(&target)
                .map_err(|e| e.to_string())?
                .name(format!("src_{n}"))
                .build();
            pad.set_active(true).map_err(|e| e.to_string())?;
            self.element.add_pad(&pad).map_err(|e| e.to_string())?;
            slot.appsrc.sync_state_with_parent().map_err(|e| e.to_string())?;
        }
        *imp.slots.lock().map_err(|_| "fonte envenenada")? = slots;
        self.element.no_more_pads();
        Ok(())
    }

    /// Entrega o que houver de novo (depois de um `appendBuffer`).
    pub fn feed(&self) {
        let slots = self.imp().slots.lock().map(|s| s.clone()).unwrap_or_default();
        for slot in &slots {
            self.feed_slot(slot);
        }
    }

    /// `endOfStream()` (ou a volta ao estado "open" com `false`).
    pub fn set_ended(&self, ended: bool) {
        self.imp().ended.store(ended, Ordering::SeqCst);
        if ended {
            self.feed();
        }
    }

    /// `duration` do `MediaSource`, para as consultas de duração do pipeline.
    pub fn set_duration(&self, seconds: Option<f64>) {
        let duration = seconds
            .filter(|s| s.is_finite() && *s >= 0.0)
            .map(|s| gst::ClockTime::from_nseconds((s * 1e9) as u64));
        let slots = self.imp().slots.lock().map(|s| s.clone()).unwrap_or_default();
        for slot in slots {
            slot.appsrc.set_duration(duration);
        }
    }

    fn feed_slot(&self, slot: &Slot) {
        let ended = self.imp().ended.load(Ordering::SeqCst);
        let Ok(mut progress) = slot.progress.lock() else {
            return;
        };
        while !slot.enough.load(Ordering::SeqCst) {
            let (sample, caps, more) = {
                let Ok(mut state) = slot.buffer.lock() else {
                    return;
                };
                let sample = state.next_sample(slot.track);
                let caps = sample.as_ref().and_then(|s| {
                    (progress.generation != Some(s.generation))
                        .then(|| state.track_info(s.generation, slot.track))
                        .flatten()
                        .and_then(|info| caps_for(info).ok())
                        .map(|caps| (s.generation, caps))
                });
                (sample, caps, state.has_more(slot.track))
            };
            let Some(sample) = sample else {
                if ended && !more && !progress.eos_sent {
                    let _ = slot.appsrc.end_of_stream();
                    progress.eos_sent = true;
                }
                return;
            };
            progress.eos_sent = false;
            let mut buffer = gst::Buffer::from_slice(sample.data().to_vec());
            {
                let b = buffer.get_mut().expect("buffer novo");
                let f = sample.frame;
                b.set_pts(clock(f.pts.max(0.0)));
                b.set_dts(if f.dts >= 0.0 { clock(f.dts) } else { None });
                b.set_duration(clock(f.duration));
                if !f.keyframe {
                    b.set_flags(gst::BufferFlags::DELTA_UNIT);
                }
            }
            let result = match caps {
                Some((generation, caps)) => {
                    progress.generation = Some(generation);
                    let sample = gst::Sample::builder().buffer(&buffer).caps(&caps).build();
                    slot.appsrc.push_sample(&sample)
                },
                None => slot.appsrc.push_buffer(buffer),
            };
            if result.is_err() {
                // Fluxo parado (flush de seek, pipeline encerrando): o próximo
                // need-data recomeça do cursor.
                return;
            }
        }
    }
}

fn clock(seconds: f64) -> Option<gst::ClockTime> {
    Some(gst::ClockTime::from_nseconds((seconds * 1e9).round() as u64))
}

/// Caps de uma faixa a partir do formato e da configuração do codec.
pub fn caps_for(info: &TrackInfo) -> Result<gst::Caps, String> {
    let cfg = &info.config;
    let private = || cfg.private.clone().map(gst::Buffer::from_slice);
    let mut caps = match info.codec.as_str() {
        "avc1" | "avc3" => {
            let mut b = gst::Caps::builder("video/x-h264")
                .field("stream-format", &info.codec)
                .field("alignment", "au");
            if let Some(p) = private() {
                b = b.field("codec_data", p);
            }
            b.build()
        },
        "hvc1" | "hev1" => {
            let mut b = gst::Caps::builder("video/x-h265")
                .field("stream-format", &info.codec)
                .field("alignment", "au");
            if let Some(p) = private() {
                b = b.field("codec_data", p);
            }
            b.build()
        },
        "vp09" | "V_VP9" => gst::Caps::builder("video/x-vp9").build(),
        "vp08" | "V_VP8" => gst::Caps::builder("video/x-vp8").build(),
        "av01" | "V_AV1" => {
            let mut b = gst::Caps::builder("video/x-av1")
                .field("stream-format", "obu-stream")
                .field("alignment", "tu");
            if let Some(p) = private() {
                b = b.field("codec_data", p);
            }
            b.build()
        },
        "mp4a" | "A_AAC" => match private() {
            Some(asc) => gst::Caps::builder("audio/mpeg")
                .field("mpegversion", 4i32)
                .field("stream-format", "raw")
                .field("codec_data", asc)
                .build(),
            None => gst::Caps::builder("audio/mpeg")
                .field("mpegversion", 1i32)
                .field("layer", 3i32)
                .build(),
        },
        "A_MPEG/L3" | ".mp3" => gst::Caps::builder("audio/mpeg")
            .field("mpegversion", 1i32)
            .field("layer", 3i32)
            .build(),
        "Opus" | "A_OPUS" => {
            let head = cfg.private.clone().ok_or("Opus sem OpusHead")?;
            if head.len() < 19 || &head[..8] != b"OpusHead" {
                return Err("OpusHead inválido".into());
            }
            let family = i32::from(head[18]);
            let mut tags = b"OpusTags".to_vec();
            tags.extend_from_slice(&[0; 8]);
            gst::Caps::builder("audio/x-opus")
                .field("channel-mapping-family", family)
                .field(
                    "streamheader",
                    gst::Array::new([
                        gst::Buffer::from_slice(head).to_send_value(),
                        gst::Buffer::from_slice(tags).to_send_value(),
                    ]),
                )
                .build()
        },
        "A_VORBIS" => {
            let headers = xiph_headers(cfg.private.as_deref().ok_or("Vorbis sem cabeçalhos")?)
                .ok_or("cabeçalhos Vorbis inválidos")?;
            gst::Caps::builder("audio/x-vorbis")
                .field(
                    "streamheader",
                    gst::Array::new(
                        headers
                            .into_iter()
                            .map(|h| gst::Buffer::from_slice(h).to_send_value()),
                    ),
                )
                .build()
        },
        "ac-3" | "A_AC3" => gst::Caps::builder("audio/x-ac3").build(),
        "ec-3" | "A_EAC3" => gst::Caps::builder("audio/x-eac3").build(),
        other => return Err(format!("formato sem decodificador: {other}")),
    };
    let caps_mut = caps.get_mut().expect("caps novas");
    let s = caps_mut.structure_mut(0).expect("estrutura");
    if cfg.width > 0 && cfg.height > 0 {
        s.set("width", cfg.width as i32);
        s.set("height", cfg.height as i32);
    }
    if cfg.channels > 0 && cfg.sample_rate > 0 && info.kind == TrackKind::Audio {
        s.set("channels", cfg.channels as i32);
        s.set("rate", cfg.sample_rate as i32);
    }
    Ok(caps)
}

/// Cabeçalhos do `CodecPrivate` do Vorbis (contagem − 1, tamanhos em laços
/// Xiph, e os cabeçalhos em seguida).
fn xiph_headers(data: &[u8]) -> Option<Vec<Vec<u8>>> {
    let (&count, mut rest) = data.split_first()?;
    let mut sizes = Vec::new();
    for _ in 0..count {
        let mut size = 0usize;
        loop {
            let (&b, r) = rest.split_first()?;
            rest = r;
            size += usize::from(b);
            if b != 255 {
                break;
            }
        }
        sizes.push(size);
    }
    let mut out = Vec::new();
    for size in sizes {
        out.push(rest.get(..size)?.to_vec());
        rest = &rest[size..];
    }
    out.push(rest.to_vec());
    Some(out)
}
