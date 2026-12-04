//! yrby's sync and storage rules, for PHP.
//!
//! A PHP extension over `yrby-core`, the crate yrby's Ruby gem and
//! yrby-laravel's Rust package are built on. It has no state and does no
//! I/O: every function takes the bytes PHP read from the database or the
//! request, and gives back the bytes to store or send. The PHP package
//! (`../src`) owns the routes, the database and broadcasting.
//!
//! Every PHP string here is binary.
#![cfg_attr(windows, feature(abi_vectorcall))]

use ext_php_rs::binary::Binary;
use ext_php_rs::boxed::ZBox;
use ext_php_rs::prelude::*;
use ext_php_rs::types::ZendHashTable;
use lexical_yjs_html::Lexical;
use prosemirror_yjs_html::ProseMirror;
use yrby_core::yrs::sync::{Message, SyncMessage};
use yrby_core::yrs::updates::decoder::Decode;
use yrby_core::yrs::updates::encoder::Encode;
use yrby_core::yrs::{
    Doc, ReadTxn, StateVector, Transact, Update, XmlElementPrelim, XmlFragment, XmlTextPrelim,
};
use yrby_core::{compaction, protocol};

type Bytes = Binary<u8>;

fn fail(error: impl std::fmt::Display) -> PhpException {
    PhpException::from_message(format!("yrby: {error}"))
}

fn rows(tail: Vec<Bytes>) -> Vec<Vec<u8>> {
    tail.into_iter().map(Vec::from).collect()
}

fn frame(message: SyncMessage) -> Bytes {
    Message::Sync(message).encode_v1().into()
}

/// What kind of frame a client sent: 0 to drop, 1 a sync request, 2 a
/// document change, 3 presence, 4 a presence query.
#[php_function]
pub fn yrby_frame_kind(frame: Bytes) -> i64 {
    i64::from(protocol::classify_message(&frame))
}

/// The server's first frame for a client: a SyncStep1 that asks for whatever
/// the stored document lacks. `state_vector` is the snapshot's (null before
/// the first compaction) and `tail` the updates stored since.
#[php_function]
pub fn yrby_handshake(state_vector: Option<Bytes>, tail: Vec<Bytes>) -> PhpResult<Bytes> {
    let stored = compaction::sync_state(state_vector.as_deref().map(Vec::as_slice), &rows(tail))
        .map_err(fail)?;
    let stored = if stored.is_empty() {
        StateVector::default()
    } else {
        StateVector::decode_v1(&stored).map_err(fail)?
    };
    Ok(frame(SyncMessage::SyncStep1(stored)))
}

/// The frames that answer a client's sync request, from the stored snapshot
/// and tail: updates, then the SyncStep2 that tells the client it has
/// loaded. An empty array for any other frame.
#[php_function]
pub fn yrby_answer(
    request: Bytes,
    state: Option<Bytes>,
    tail: Vec<Bytes>,
) -> PhpResult<Vec<Bytes>> {
    if protocol::classify_message(&request) != protocol::FRAME_SYNC_REQUEST {
        return Ok(Vec::new());
    }
    let Ok(Message::Sync(SyncMessage::SyncStep1(theirs))) = Message::decode_v1(&request) else {
        return Ok(Vec::new());
    };
    let parts = compaction::sync_diff(
        state.as_deref().map(Vec::as_slice),
        &rows(tail),
        &theirs.encode_v1(),
    )
    .map_err(fail)?;
    let last = parts.len().saturating_sub(1);
    Ok(parts
        .into_iter()
        .enumerate()
        .map(|(index, part)| {
            frame(if index == last {
                SyncMessage::SyncStep2(part)
            } else {
                SyncMessage::Update(part)
            })
        })
        .collect())
}

/// The change a frame carries: `update`, the bytes to store, and `relay`,
/// the frame to send everyone else. Null when there is nothing to store: a
/// frame of another kind, an empty handshake, or an update that fails the
/// checks.
#[php_function]
pub fn yrby_change(change: Bytes) -> PhpResult<Option<ZBox<ZendHashTable>>> {
    if protocol::classify_message(&change) != protocol::FRAME_UPDATE {
        return Ok(None);
    }
    let Ok(Some(update)) = protocol::merged_doc_update(&change) else {
        return Ok(None);
    };
    // A client's SyncStep2 is its answer to the server. Peers get it as a
    // plain update, so the only SyncStep2 a client sees is the server's.
    let relay: Bytes = if change.get(1) == Some(&1) {
        frame(SyncMessage::Update(update.clone()))
    } else {
        change
    };
    let mut out = ZendHashTable::new();
    out.insert("update", Bytes::from(update)).map_err(fail)?;
    out.insert("relay", relay).map_err(fail)?;
    Ok(Some(out))
}

/// Fold `tail` (in id order) into the snapshot: the new `state` and its
/// `state_vector`. The caller deletes the rows it passed.
#[php_function]
pub fn yrby_compact(state: Option<Bytes>, tail: Vec<Bytes>) -> PhpResult<ZBox<ZendHashTable>> {
    let numbered: Vec<(i64, Vec<u8>)> = rows(tail)
        .into_iter()
        .enumerate()
        .map(|(index, payload)| (index as i64, payload))
        .collect();
    let compacted =
        compaction::compact(state.as_deref().map(Vec::as_slice), &numbered).map_err(fail)?;
    let mut out = ZendHashTable::new();
    out.insert("state", Bytes::from(compacted.state))
        .map_err(fail)?;
    out.insert("state_vector", Bytes::from(compacted.state_vector))
        .map_err(fail)?;
    Ok(out)
}

/// The whole document as one update, or null for a document nobody has
/// written in.
#[php_function]
pub fn yrby_merged_state(state: Option<Bytes>, tail: Vec<Bytes>) -> PhpResult<Option<Bytes>> {
    let merged = compaction::merged_state(state.as_deref().map(Vec::as_slice), &rows(tail))
        .map_err(fail)?;
    Ok(merged.map(Bytes::from))
}

/// Wrap an update the server made as the frame browsers expect.
#[php_function]
pub fn yrby_update_frame(update: Bytes) -> PhpResult<Bytes> {
    protocol::check_update(&update).map_err(fail)?;
    Ok(frame(SyncMessage::Update(update.into())))
}

fn built(state: &[u8]) -> PhpResult<Doc> {
    let doc = Doc::new();
    let state = protocol::buildable_update(state).map_err(fail)?;
    let update = Update::decode_v1(&state).map_err(fail)?;
    doc.transact_mut().apply_update(update).map_err(fail)?;
    Ok(doc)
}

enum Rendering {
    Html,
    Text,
}

fn render(state: &[u8], editor: &str, rendering: Rendering) -> PhpResult<Option<String>> {
    let doc = built(state)?;
    Ok(match (editor, rendering) {
        ("tiptap", Rendering::Html) => ProseMirror::tiptap().to_html(&doc),
        ("tiptap", Rendering::Text) => ProseMirror::tiptap().to_text(&doc),
        ("prosemirror", Rendering::Html) => ProseMirror::new().to_html(&doc),
        ("prosemirror", Rendering::Text) => ProseMirror::new().to_text(&doc),
        ("lexical", Rendering::Html) => Lexical::new().to_html(&doc),
        ("lexical", Rendering::Text) => Lexical::new().to_text(&doc),
        (other, _) => return Err(fail(format!("no renderer named {other:?}"))),
    })
}

/// A stored document as HTML. `editor` is `tiptap`, `prosemirror` or
/// `lexical`. Null when that editor didn't write the document.
#[php_function]
pub fn yrby_to_html(state: Bytes, editor: String) -> PhpResult<Option<String>> {
    render(&state, &editor, Rendering::Html)
}

/// A stored document as plain text, one line per block.
#[php_function]
pub fn yrby_to_text(state: Bytes, editor: String) -> PhpResult<Option<String>> {
    render(&state, &editor, Rendering::Text)
}

/// The update that adds a paragraph to the end of a Tiptap document. This
/// is the one server edit the spike has: a general way to edit a document
/// from PHP needs a design of its own.
#[php_function]
pub fn yrby_tiptap_append_paragraph(state: Option<Bytes>, text: String) -> PhpResult<Bytes> {
    let doc = match state {
        Some(state) => built(&state)?,
        None => Doc::new(),
    };
    let before = doc.transact().state_vector();
    {
        let body = doc.get_or_insert_xml_fragment("default");
        let paragraph = XmlElementPrelim::new("paragraph", [XmlTextPrelim::new(text).into()]);
        body.push_back(&mut doc.transact_mut(), paragraph);
    }
    Ok(doc.transact().encode_state_as_update_v1(&before).into())
}

#[php_module]
pub fn get_module(module: ModuleBuilder) -> ModuleBuilder {
    module
        .name("yrby")
        .function(wrap_function!(yrby_frame_kind))
        .function(wrap_function!(yrby_handshake))
        .function(wrap_function!(yrby_answer))
        .function(wrap_function!(yrby_change))
        .function(wrap_function!(yrby_compact))
        .function(wrap_function!(yrby_merged_state))
        .function(wrap_function!(yrby_update_frame))
        .function(wrap_function!(yrby_to_html))
        .function(wrap_function!(yrby_to_text))
        .function(wrap_function!(yrby_tiptap_append_paragraph))
}
