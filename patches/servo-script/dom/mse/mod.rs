/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Arara (ADR 0024): Media Source Extensions. A análise dos segmentos e o
//! buffer de cada `SourceBuffer` ficam no crate `arara-mse`; aqui só o DOM.

pub(crate) mod mediasource;
pub(crate) mod sourcebuffer;
pub(crate) mod sourcebufferlist;
