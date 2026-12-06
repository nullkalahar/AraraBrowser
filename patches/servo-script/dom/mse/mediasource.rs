/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Arara (ADR 0024): <https://w3c.github.io/media-source/#mediasource>

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use arara_mse::{CodecFamily, Container, ContentType};
use dom_struct::dom_struct;
use js::context::JSContext;
use js::rust::HandleObject;
use script_bindings::reflector::reflect_dom_object_with_proto;
use servo_media::{ServoMedia, SupportsMediaType};
use stylo_atoms::Atom;

use crate::dom::bindings::codegen::Bindings::MediaSourceBinding::{
    EndOfStreamError, MediaSourceMethods, ReadyState,
};
use crate::dom::bindings::error::{Error, ErrorResult, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::num::Finite;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot, MutNullableDom};
use crate::dom::bindings::str::DOMString;
use crate::dom::eventtarget::EventTarget;
use crate::dom::html::htmlmediaelement::HTMLMediaElement;
use crate::dom::mse::sourcebuffer::SourceBuffer;
use crate::dom::mse::sourcebufferlist::SourceBufferList;
use crate::dom::window::Window;

thread_local! {
    /// Blob URLs de `URL.createObjectURL(mediaSource)`. A referência forte
    /// mantém o `MediaSource` vivo até o `revokeObjectURL`, como na
    /// especificação.
    static OBJECT_URLS: RefCell<HashMap<String, Trusted<MediaSource>>> =
        RefCell::new(HashMap::new());
}

pub(crate) fn register_object_url(url: &str, source: &MediaSource) {
    OBJECT_URLS.with(|urls| {
        urls.borrow_mut().insert(url.to_owned(), Trusted::new(source));
    });
}

/// `true` se o URL era de um `MediaSource`.
pub(crate) fn revoke_object_url(url: &str) -> bool {
    OBJECT_URLS.with(|urls| urls.borrow_mut().remove(url).is_some())
}

pub(crate) fn lookup_object_url(url: &str) -> Option<DomRoot<MediaSource>> {
    OBJECT_URLS.with(|urls| urls.borrow().get(url).map(|source| source.root()))
}

/// `MediaSource.isTypeSupported`: o tipo precisa ser de mídia segmentada que
/// o `arara-mse` sabe analisar, e os codecs precisam de decodificador no
/// GStreamer empacotado.
pub(crate) fn is_type_supported(mime: &str) -> bool {
    let Some(content) = ContentType::parse(mime) else {
        return false;
    };
    let Some(families) = content.codec_families() else {
        return false;
    };
    let container = match (content.container, content.audio_only) {
        (Container::Mp4, false) => "video/mp4",
        (Container::Mp4, true) => "audio/mp4",
        (Container::WebM, false) => "video/webm",
        (Container::WebM, true) => "audio/webm",
    };
    // O scanner do GStreamer só conhece a forma curta dos codecs
    // (`vp9`, `avc1`...), não `vp09.00.10.08`.
    let mut codecs = Vec::new();
    for family in families {
        let codec = match family {
            CodecFamily::H264 => "avc1",
            CodecFamily::Vp8 => "vp8",
            CodecFamily::Vp9 => "vp9",
            CodecFamily::Av1 => "av01",
            CodecFamily::Aac | CodecFamily::Mp3 => "mp4a",
            CodecFamily::Opus => "opus",
            CodecFamily::Vorbis => "vorbis",
            CodecFamily::H265 | CodecFamily::Flac | CodecFamily::Ac3 | CodecFamily::Eac3 => {
                return false;
            },
        };
        codecs.push(codec);
    }
    let query = if codecs.is_empty() {
        container.to_owned()
    } else {
        format!("{container}; codecs=\"{}\"", codecs.join(","))
    };
    ServoMedia::get().can_play_type(&query) != SupportsMediaType::No
}

#[dom_struct]
pub(crate) struct MediaSource {
    eventtarget: EventTarget,
    source_buffers: Dom<SourceBufferList>,
    active_source_buffers: Dom<SourceBufferList>,
    ready_state: Cell<ReadyState>,
    duration: Cell<f64>,
    media_element: MutNullableDom<HTMLMediaElement>,
    /// Os `SourceBuffer` já foram entregues ao player (`mse_attach`).
    player_attached: Cell<bool>,
    live_seekable_start: Cell<f64>,
    live_seekable_end: Cell<f64>,
}

impl MediaSource {
    fn new_inherited(
        source_buffers: &SourceBufferList,
        active_source_buffers: &SourceBufferList,
    ) -> MediaSource {
        MediaSource {
            eventtarget: EventTarget::new_inherited(),
            source_buffers: Dom::from_ref(source_buffers),
            active_source_buffers: Dom::from_ref(active_source_buffers),
            ready_state: Cell::new(ReadyState::Closed),
            duration: Cell::new(f64::NAN),
            media_element: MutNullableDom::new(None),
            player_attached: Cell::new(false),
            live_seekable_start: Cell::new(f64::NAN),
            live_seekable_end: Cell::new(f64::NAN),
        }
    }

    fn new(cx: &mut JSContext, window: &Window, proto: Option<HandleObject>) -> DomRoot<MediaSource> {
        let source_buffers = SourceBufferList::new(cx, window);
        let active_source_buffers = SourceBufferList::new(cx, window);
        reflect_dom_object_with_proto(
            cx,
            Box::new(MediaSource::new_inherited(
                &source_buffers,
                &active_source_buffers,
            )),
            window,
            proto,
        )
    }

    pub(crate) fn is_open(&self) -> bool {
        self.ready_state.get() == ReadyState::Open
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.ready_state.get() == ReadyState::Closed
    }

    pub(crate) fn duration(&self) -> f64 {
        self.duration.get()
    }

    pub(crate) fn current_time(&self) -> f64 {
        self.media_element
            .get()
            .map_or(0.0, |element| element.mse_current_time())
    }

    pub(crate) fn media_element_has_error(&self) -> bool {
        self.media_element
            .get()
            .is_some_and(|element| element.mse_has_error())
    }

    fn queue_event(&self, name: &'static str) {
        let this = Trusted::new(self);
        self.global()
            .task_manager()
            .media_element_task_source()
            .queue(task!(media_source_event: move |cx| {
                let this = this.root();
                this.upcast::<EventTarget>().fire_event(cx, Atom::from(name));
            }));
    }

    /// <https://w3c.github.io/media-source/#mediasource-attach>: o elemento
    /// abriu o blob URL deste `MediaSource`.
    pub(crate) fn attach(&self, element: &HTMLMediaElement) {
        self.media_element.set(Some(element));
        self.player_attached.set(false);
        self.ready_state.set(ReadyState::Open);
        self.queue_event("sourceopen");
    }

    /// <https://w3c.github.io/media-source/#mediasource-detach>
    pub(crate) fn detach(&self, cx: &mut JSContext) {
        self.media_element.set(None);
        self.player_attached.set(false);
        self.ready_state.set(ReadyState::Closed);
        self.duration.set(f64::NAN);
        for buffer in self.source_buffers.buffers() {
            buffer.detach(cx);
        }
        self.active_source_buffers.clear();
        self.source_buffers.clear();
        self.queue_event("sourceclose");
    }

    /// Um `appendBuffer`, `remove`, `mode` ou `timestampOffset` com o
    /// `readyState` "ended" volta a "open".
    pub(crate) fn reopen_if_ended(&self) {
        if self.ready_state.get() == ReadyState::Ended {
            self.ready_state.set(ReadyState::Open);
            if let Some(element) = self.media_element.get() {
                element.mse_set_ended(false);
            }
            self.queue_event("sourceopen");
        }
    }

    /// Fim de um `appendBuffer` ou `remove` de `buffer`: na primeira vez em
    /// que todos têm o segmento de inicialização, entrega-os ao player; depois,
    /// avisa que há quadros novos.
    pub(crate) fn segments_appended(&self, buffer: &SourceBuffer) {
        // "Initialization segment received": sem duração, ela vira infinita
        // até o site defini-la.
        if buffer.has_init() && self.duration.get().is_nan() {
            self.duration_change(f64::INFINITY);
        }
        let Some(element) = self.media_element.get() else {
            return;
        };
        if self.player_attached.get() {
            element.mse_feed();
            return;
        }
        let buffers = self.source_buffers.buffers();
        if buffers.is_empty() || !buffers.iter().all(|b| b.has_init()) {
            return;
        }
        let states = buffers.iter().map(|b| b.state()).collect();
        if element.mse_attach_player(states) {
            self.player_attached.set(true);
            element.mse_feed();
        }
    }

    fn highest_buffered_end(&self) -> Option<f64> {
        self.source_buffers
            .buffers()
            .iter()
            .filter_map(|b| b.highest_end())
            .reduce(f64::max)
    }

    /// <https://w3c.github.io/media-source/#duration-change-algorithm>
    fn duration_change(&self, duration: f64) {
        if self.duration.get() == duration {
            return;
        }
        self.duration.set(duration);
        if let Some(element) = self.media_element.get() {
            element.mse_duration_changed(duration);
        }
    }

    /// <https://w3c.github.io/media-source/#end-of-stream-algorithm> sem erro.
    fn end_of_stream(&self) {
        self.ready_state.set(ReadyState::Ended);
        self.queue_event("sourceended");
        if let Some(end) = self.highest_buffered_end() {
            self.duration_change(end);
        }
        if let Some(element) = self.media_element.get() {
            element.mse_set_ended(true);
        }
    }

    /// Fim com erro (`endOfStream("decode")`, `endOfStream("network")` ou um
    /// segmento que não se analisa).
    pub(crate) fn end_of_stream_with_error(&self, cx: &mut JSContext) {
        self.ready_state.set(ReadyState::Ended);
        self.queue_event("sourceended");
        if let Some(element) = self.media_element.get() {
            element.mse_failure(cx);
        }
    }

    /// `HTMLMediaElement.buffered` com um `MediaSource`:
    /// <https://w3c.github.io/media-source/#htmlmediaelement-extensions-buffered>
    pub(crate) fn buffered(&self) -> arara_mse::TimeRanges {
        let buffers = self.active_source_buffers.buffers();
        let Some(highest) = self.highest_buffered_end() else {
            return arara_mse::TimeRanges::new();
        };
        let ended = self.ready_state.get() == ReadyState::Ended;
        let mut result = arara_mse::TimeRanges::from_unsorted(vec![(0.0, highest)], 0.0);
        for buffer in buffers {
            let mut ranges = buffer.buffered_ranges();
            if ended {
                ranges.extend_last_to(highest);
            }
            result = result.intersect(&ranges);
        }
        result
    }

    /// `HTMLMediaElement.seekable` com um `MediaSource`:
    /// <https://w3c.github.io/media-source/#htmlmediaelement-extensions-seekable>
    pub(crate) fn seekable(&self) -> Vec<(f64, f64)> {
        let duration = self.duration.get();
        if duration.is_nan() {
            return Vec::new();
        }
        if duration.is_finite() {
            return vec![(0.0, duration)];
        }
        let buffered = self.buffered();
        let live = (self.live_seekable_start.get(), self.live_seekable_end.get());
        if !live.0.is_nan() {
            let start = buffered.start(0).map_or(live.0, |s| s.min(live.0));
            let end = buffered.highest_end().map_or(live.1, |e| e.max(live.1));
            return vec![(start, end)];
        }
        match buffered.highest_end() {
            Some(end) => vec![(0.0, end)],
            None => Vec::new(),
        }
    }

    fn any_updating(&self) -> bool {
        self.source_buffers
            .buffers()
            .iter()
            .any(|buffer| buffer.is_updating())
    }
}

impl MediaSourceMethods<crate::DomTypeHolder> for MediaSource {
    /// <https://w3c.github.io/media-source/#dom-mediasource-constructor>
    fn Constructor(cx: &mut JSContext, window: &Window, proto: Option<HandleObject>) -> DomRoot<MediaSource> {
        MediaSource::new(cx, window, proto)
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-sourcebuffers>
    fn SourceBuffers(&self) -> DomRoot<SourceBufferList> {
        DomRoot::from_ref(&*self.source_buffers)
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-activesourcebuffers>
    fn ActiveSourceBuffers(&self) -> DomRoot<SourceBufferList> {
        DomRoot::from_ref(&*self.active_source_buffers)
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-readystate>
    fn ReadyState(&self) -> ReadyState {
        self.ready_state.get()
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-duration>
    fn Duration(&self) -> f64 {
        if self.is_closed() {
            return f64::NAN;
        }
        self.duration.get()
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-duration>
    fn SetDuration(&self, duration: f64) -> ErrorResult {
        if duration.is_nan() || duration < 0.0 {
            return Err(Error::Type(c"duração inválida".to_owned()));
        }
        if !self.is_open() || self.any_updating() {
            return Err(Error::InvalidState(None));
        }
        if self.highest_buffered_end().is_some_and(|end| duration < end) {
            return Err(Error::InvalidState(Some(
                "a duração não pode ficar antes dos quadros no buffer".into(),
            )));
        }
        self.duration_change(duration);
        Ok(())
    }

    // https://w3c.github.io/media-source/#dom-mediasource-onsourceopen
    event_handler!(sourceopen, GetOnsourceopen, SetOnsourceopen);
    // https://w3c.github.io/media-source/#dom-mediasource-onsourceended
    event_handler!(sourceended, GetOnsourceended, SetOnsourceended);
    // https://w3c.github.io/media-source/#dom-mediasource-onsourceclose
    event_handler!(sourceclose, GetOnsourceclose, SetOnsourceclose);

    /// <https://w3c.github.io/media-source/#dom-mediasource-addsourcebuffer>
    fn AddSourceBuffer(&self, cx: &mut JSContext, type_: DOMString) -> Fallible<DomRoot<SourceBuffer>> {
        let mime = type_.str().to_string();
        if mime.is_empty() {
            return Err(Error::Type(c"tipo vazio".to_owned()));
        }
        if !is_type_supported(&mime) {
            return Err(Error::NotSupported(Some(format!("tipo não suportado: {mime}"))));
        }
        let Some(content) = ContentType::parse(&mime) else {
            return Err(Error::NotSupported(None));
        };
        // O player já recebeu as faixas: não dá para acrescentar outra.
        if self.player_attached.get() {
            return Err(Error::QuotaExceeded {
                quota: None,
                requested: None,
            });
        }
        if !self.is_open() {
            return Err(Error::InvalidState(None));
        }
        let buffer = SourceBuffer::new(cx, self.global().as_window(), content, self);
        self.source_buffers.add(&buffer);
        self.active_source_buffers.add(&buffer);
        Ok(buffer)
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-removesourcebuffer>
    fn RemoveSourceBuffer(&self, cx: &mut JSContext, buffer: &SourceBuffer) -> ErrorResult {
        if !self.source_buffers.contains(buffer) {
            return Err(Error::NotFound(None));
        }
        buffer.detach(cx);
        self.active_source_buffers.remove(buffer);
        self.source_buffers.remove(buffer);
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-endofstream>
    fn EndOfStream(&self, cx: &mut JSContext, error: Option<EndOfStreamError>) -> ErrorResult {
        if !self.is_open() || self.any_updating() {
            return Err(Error::InvalidState(None));
        }
        match error {
            None => self.end_of_stream(),
            Some(_) => self.end_of_stream_with_error(cx),
        }
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-setliveseekablerange>
    fn SetLiveSeekableRange(&self, start: Finite<f64>, end: Finite<f64>) -> ErrorResult {
        if !self.is_open() {
            return Err(Error::InvalidState(None));
        }
        if *start < 0.0 || *start > *end {
            return Err(Error::Type(c"intervalo inválido".to_owned()));
        }
        self.live_seekable_start.set(*start);
        self.live_seekable_end.set(*end);
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-clearliveseekablerange>
    fn ClearLiveSeekableRange(&self) -> ErrorResult {
        if !self.is_open() {
            return Err(Error::InvalidState(None));
        }
        self.live_seekable_start.set(f64::NAN);
        self.live_seekable_end.set(f64::NAN);
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-istypesupported>
    fn IsTypeSupported(_window: &Window, type_: DOMString) -> bool {
        is_type_supported(&type_.str())
    }
}
