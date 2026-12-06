/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Arara (ADR 0024): <https://w3c.github.io/media-source/#sourcebuffer>
//!
//! O estado (segmentos analisados, quadros por faixa, `buffered`) é um
//! `arara_mse::SourceBufferState` dividido com o player: a fonte
//! `araramsesrc` lê os quadros dele nas threads do GStreamer.

use std::cell::Cell;
use std::sync::{Arc, Mutex};

use arara_mse::{AppendMode as MseAppendMode, ContentType, SourceBufferState};
use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::reflector::reflect_dom_object;
use stylo_atoms::Atom;

use crate::dom::bindings::codegen::Bindings::SourceBufferBinding::{AppendMode, SourceBufferMethods};
use crate::dom::bindings::codegen::UnionTypes::ArrayBufferViewOrArrayBuffer;
use crate::dom::bindings::error::{Error, ErrorResult, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::num::Finite;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{DomRoot, MutNullableDom};
use crate::dom::bindings::str::DOMString;
use crate::dom::eventtarget::EventTarget;
use crate::dom::mse::mediasource::MediaSource;
use crate::dom::timeranges::{TimeRanges, TimeRangesContainer};
use crate::dom::window::Window;

#[dom_struct]
pub(crate) struct SourceBuffer {
    eventtarget: EventTarget,
    #[ignore_malloc_size_of = "arara_mse"]
    #[no_trace]
    state: Arc<Mutex<SourceBufferState>>,
    /// O `MediaSource` dono; `None` depois de `removeSourceBuffer`.
    parent: MutNullableDom<MediaSource>,
    updating: Cell<bool>,
    /// Um `remove()` em andamento (o `abort()` não pode interrompê-lo).
    removing: Cell<bool>,
    /// Muda a cada `abort()`: a tarefa de um `appendBuffer` antigo não roda.
    generation: Cell<u32>,
}

impl SourceBuffer {
    fn new_inherited(content: ContentType, parent: &MediaSource) -> SourceBuffer {
        SourceBuffer {
            eventtarget: EventTarget::new_inherited(),
            state: Arc::new(Mutex::new(SourceBufferState::new(content))),
            parent: MutNullableDom::new(Some(parent)),
            updating: Cell::new(false),
            removing: Cell::new(false),
            generation: Cell::new(0),
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        window: &Window,
        content: ContentType,
        parent: &MediaSource,
    ) -> DomRoot<SourceBuffer> {
        reflect_dom_object(cx, Box::new(SourceBuffer::new_inherited(content, parent)), window)
    }

    pub(crate) fn state(&self) -> Arc<Mutex<SourceBufferState>> {
        self.state.clone()
    }

    pub(crate) fn has_init(&self) -> bool {
        self.state.lock().unwrap().has_init()
    }

    pub(crate) fn is_updating(&self) -> bool {
        self.updating.get()
    }

    pub(crate) fn buffered_ranges(&self) -> arara_mse::TimeRanges {
        self.state.lock().unwrap().buffered()
    }

    pub(crate) fn highest_end(&self) -> Option<f64> {
        self.state.lock().unwrap().highest_end()
    }

    /// `removeSourceBuffer`: interrompe o que estiver em andamento e solta o
    /// `MediaSource`.
    pub(crate) fn detach(&self, cx: &mut JSContext) {
        if self.updating.get() && !self.removing.get() {
            self.abort_append(cx);
        }
        self.parent.set(None);
    }

    fn fire(&self, cx: &mut JSContext, name: &str) {
        self.upcast::<EventTarget>().fire_event(cx, Atom::from(name));
    }

    /// Passos comuns de `appendBuffer`/`remove`/`mode`/`timestampOffset`.
    fn check_open(&self) -> Fallible<DomRoot<MediaSource>> {
        let Some(parent) = self.parent.get() else {
            return Err(Error::InvalidState(Some(
                "o SourceBuffer foi removido do MediaSource".into(),
            )));
        };
        if self.updating.get() {
            return Err(Error::InvalidState(Some(
                "o SourceBuffer ainda está atualizando".into(),
            )));
        }
        Ok(parent)
    }

    /// Passos do `abort()` que interrompem um `appendBuffer`.
    fn abort_append(&self, cx: &mut JSContext) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.updating.set(false);
        self.fire(cx, "abort");
        self.fire(cx, "updateend");
    }

    fn queue<F>(&self, steps: F)
    where
        F: FnOnce(&SourceBuffer, &mut JSContext) + Send + 'static,
    {
        let this = Trusted::new(self);
        let generation = self.generation.get();
        self.global().task_manager().media_element_task_source().queue(
            task!(source_buffer_steps: move |cx| {
                let this = this.root();
                if generation != this.generation.get() {
                    return;
                }
                steps(&this, cx);
            }),
        );
    }

    /// <https://w3c.github.io/media-source/#sourcebuffer-buffer-append>
    fn buffer_append(&self, cx: &mut JSContext, data: Vec<u8>) {
        let generation = self.generation.get();
        self.fire(cx, "updatestart");
        // Um `abort()` no tratador de `updatestart` cancela o resto.
        if generation != self.generation.get() {
            return;
        }
        let result = self.state.lock().unwrap().append(&data);
        match result {
            Ok(_) => {
                if let Some(parent) = self.parent.get() {
                    parent.segments_appended(self);
                }
                self.updating.set(false);
                self.fire(cx, "update");
                self.fire(cx, "updateend");
            },
            Err(error) => {
                warn!("MSE: appendBuffer recusado: {error:?}");
                self.append_error(cx);
            },
        }
    }

    /// <https://w3c.github.io/media-source/#sourcebuffer-append-error>
    fn append_error(&self, cx: &mut JSContext) {
        self.state.lock().unwrap().abort();
        self.updating.set(false);
        self.fire(cx, "error");
        self.fire(cx, "updateend");
        if let Some(parent) = self.parent.get() {
            parent.end_of_stream_with_error(cx);
        }
    }

    /// <https://w3c.github.io/media-source/#sourcebuffer-range-removal>
    fn range_removal(&self, cx: &mut JSContext, start: f64, end: f64) {
        self.fire(cx, "updatestart");
        self.state.lock().unwrap().remove(start, end);
        if let Some(parent) = self.parent.get() {
            parent.segments_appended(self);
        }
        self.removing.set(false);
        self.updating.set(false);
        self.fire(cx, "update");
        self.fire(cx, "updateend");
    }
}

impl SourceBufferMethods<crate::DomTypeHolder> for SourceBuffer {
    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-mode>
    fn Mode(&self) -> AppendMode {
        match self.state.lock().unwrap().mode() {
            MseAppendMode::Segments => AppendMode::Segments,
            MseAppendMode::Sequence => AppendMode::Sequence,
        }
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-mode>
    fn SetMode(&self, mode: AppendMode) -> ErrorResult {
        let parent = self.check_open()?;
        parent.reopen_if_ended();
        self.state.lock().unwrap().set_mode(match mode {
            AppendMode::Segments => MseAppendMode::Segments,
            AppendMode::Sequence => MseAppendMode::Sequence,
        });
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-updating>
    fn Updating(&self) -> bool {
        self.updating.get()
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-buffered>
    fn GetBuffered(&self, cx: &mut JSContext) -> Fallible<DomRoot<TimeRanges>> {
        if self.parent.get().is_none() {
            return Err(Error::InvalidState(None));
        }
        let mut ranges = TimeRangesContainer::default();
        for &(start, end) in self.buffered_ranges().as_slice() {
            let _ = ranges.add(start, end);
        }
        Ok(TimeRanges::new(cx, self.global().as_window(), ranges))
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-timestampoffset>
    fn TimestampOffset(&self) -> Finite<f64> {
        Finite::wrap(self.state.lock().unwrap().timestamp_offset())
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-timestampoffset>
    fn SetTimestampOffset(&self, offset: Finite<f64>) -> ErrorResult {
        let parent = self.check_open()?;
        parent.reopen_if_ended();
        self.state.lock().unwrap().set_timestamp_offset(*offset);
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-appendwindowstart>
    fn AppendWindowStart(&self) -> Finite<f64> {
        Finite::wrap(self.state.lock().unwrap().append_window().0)
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-appendwindowstart>
    fn SetAppendWindowStart(&self, start: Finite<f64>) -> ErrorResult {
        self.check_open()?;
        let (_, end) = self.state.lock().unwrap().append_window();
        if *start < 0.0 || *start >= end {
            return Err(Error::Type(c"appendWindowStart fora do intervalo".to_owned()));
        }
        self.state.lock().unwrap().set_append_window(*start, end);
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-appendwindowend>
    fn AppendWindowEnd(&self) -> f64 {
        self.state.lock().unwrap().append_window().1
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-appendwindowend>
    fn SetAppendWindowEnd(&self, end: f64) -> ErrorResult {
        self.check_open()?;
        let (start, _) = self.state.lock().unwrap().append_window();
        if end.is_nan() || end <= start {
            return Err(Error::Type(c"appendWindowEnd fora do intervalo".to_owned()));
        }
        self.state.lock().unwrap().set_append_window(start, end);
        Ok(())
    }

    // https://w3c.github.io/media-source/#dom-sourcebuffer-onupdatestart
    event_handler!(updatestart, GetOnupdatestart, SetOnupdatestart);
    // https://w3c.github.io/media-source/#dom-sourcebuffer-onupdate
    event_handler!(update, GetOnupdate, SetOnupdate);
    // https://w3c.github.io/media-source/#dom-sourcebuffer-onupdateend
    event_handler!(updateend, GetOnupdateend, SetOnupdateend);
    // https://w3c.github.io/media-source/#dom-sourcebuffer-onerror
    event_handler!(error, GetOnerror, SetOnerror);
    // https://w3c.github.io/media-source/#dom-sourcebuffer-onabort
    event_handler!(abort, GetOnabort, SetOnabort);

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-appendbuffer>
    fn AppendBuffer(&self, data: ArrayBufferViewOrArrayBuffer) -> ErrorResult {
        // Prepare append algorithm.
        let parent = self.check_open()?;
        if parent.media_element_has_error() {
            return Err(Error::InvalidState(None));
        }
        parent.reopen_if_ended();
        let bytes = match data {
            ArrayBufferViewOrArrayBuffer::ArrayBufferView(view) => view.to_vec(),
            ArrayBufferViewOrArrayBuffer::ArrayBuffer(buffer) => buffer.to_vec(),
        }
        .unwrap_or_default();
        // Coded frame eviction.
        let current_time = parent.current_time();
        if !self.state.lock().unwrap().make_room(bytes.len(), current_time) {
            return Err(Error::QuotaExceeded {
                quota: None,
                requested: None,
            });
        }
        self.updating.set(true);
        self.queue(move |this, cx| this.buffer_append(cx, bytes));
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-abort>
    fn Abort(&self, cx: &mut JSContext) -> ErrorResult {
        let Some(parent) = self.parent.get() else {
            return Err(Error::InvalidState(None));
        };
        if !parent.is_open() || self.removing.get() {
            return Err(Error::InvalidState(None));
        }
        if self.updating.get() {
            self.abort_append(cx);
        }
        self.state.lock().unwrap().abort();
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-changetype>
    fn ChangeType(&self, _type: DOMString) -> ErrorResult {
        Err(Error::NotSupported(Some(
            "SourceBuffer.changeType ainda não é suportado".into(),
        )))
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-remove>
    fn Remove(&self, start: Finite<f64>, end: f64) -> ErrorResult {
        let parent = self.check_open()?;
        let duration = parent.duration();
        if duration.is_nan() || *start < 0.0 || *start > duration {
            return Err(Error::Type(c"início de remove() fora do intervalo".to_owned()));
        }
        if end.is_nan() || end <= *start {
            return Err(Error::Type(c"fim de remove() fora do intervalo".to_owned()));
        }
        parent.reopen_if_ended();
        let start = *start;
        self.updating.set(true);
        self.removing.set(true);
        self.queue(move |this, cx| this.range_removal(cx, start, end));
        Ok(())
    }
}
