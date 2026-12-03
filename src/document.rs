//! A handle on one collaborative document: what `post.document("body")` and
//! [`document`] give you.

use laravel::container::Inject;
use laravel::prelude::*;
use serde::ser::Error as _;
use serde::{Serialize, Serializer};
use serde_json::Value;
use yrby_core::yrs::Doc;

use crate::render::Render;
use crate::store::Document;
use crate::{Collaborative, Yrby};

/// One collaborative document: an attribute of a record, from
/// [`Collaborative::document`], or a document with a key of its own, from
/// [`document`]. Getting one reads nothing. Each method below goes to the
/// database when you call it.
///
/// ```ignore
/// // In a route, after deciding who may edit: answer the editor's request.
/// post.document("body").sync(&request).await
///
/// // In a job, a command or a handler: change it, or read it.
/// post.document("body").edit(|doc| { /* ... */ }).await?;
/// let html = post.document("body").to_html(&ProseMirror::tiptap()).await?;
/// ```
///
/// **None of this checks who is asking.** It is for code that already may.
#[derive(Debug, Clone)]
pub struct CollaborativeDocument {
    pub(crate) key: String,
    /// The record and attribute it holds, when it belongs to a record.
    pub(crate) binding: Option<Binding>,
    /// Whether it is written encrypted: its model declares it, or
    /// [`encrypted`](Self::encrypted) said so.
    pub(crate) encrypt: bool,
    /// Why the name is wrong, when the model lists its documents and this
    /// isn't one of them.
    undeclared: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct Binding {
    pub(crate) record_type: String,
    pub(crate) record_id: i64,
    pub(crate) name: String,
}

/// Handed to a page, a record's document is its URL
/// ([`path`](CollaborativeDocument::path)), so nobody writes one by hand:
///
/// ```ignore
/// view("post", data! { body => post.document("body") })          // {{ yrby_document(body) }}
/// inertia::render("Post", props! { body => post.document("body") }) // useDocument(body)
/// ```
///
/// A document with a key of its own has no URL to give: pass the URL of the
/// route you wrote for it.
impl Serialize for CollaborativeDocument {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if let Some(message) = &self.undeclared {
            return Err(S::Error::custom(message));
        }
        if self.binding.is_none() {
            return Err(S::Error::custom(format!(
                "yrby-laravel: the document {:?} has a key of its own, so it has no URL to hand \
                 to a page. Pass the URL of its route instead.",
                self.key
            )));
        }
        serializer.serialize_str(&self.path())
    }
}

/// A document that belongs to no record, under a key of your choosing, such
/// as one shared pad or a document per room:
///
/// ```ignore
/// route.post("/pad", |request: Request| async move {
///     yrby_laravel::document("pad").sync(&request).await
/// });
/// ```
///
/// For a record's attribute, use [`Collaborative::document`] instead, so the
/// document is tied to the record.
pub fn document(key: impl Into<String>) -> CollaborativeDocument {
    CollaborativeDocument {
        key: key.into(),
        binding: None,
        encrypt: false,
        undeclared: None,
    }
}

impl CollaborativeDocument {
    pub(crate) fn of<M: Collaborative>(record: &M, name: &str) -> Self {
        let declared = M::DOCUMENTS.iter().map(|document| document.name);
        let undeclared = (!M::DOCUMENTS.is_empty()
            && !declared.clone().any(|declared| declared == name))
        .then(|| {
            format!(
                "yrby-laravel: {name:?} isn't a document of `{}`, which declares: {}",
                M::META.morph,
                declared.collect::<Vec<_>>().join(", ")
            )
        });
        CollaborativeDocument {
            key: Yrby::key_for(record, name),
            binding: Some(Binding {
                record_type: M::META.morph.to_string(),
                record_id: *M::META.key.get(record),
                name: name.to_string(),
            }),
            encrypt: M::encrypts(name),
            undeclared,
        }
    }

    /// A model that lists its documents has only those.
    pub(crate) fn declared(&self) -> laravel::Result<()> {
        match &self.undeclared {
            Some(message) => Err(laravel::Error::msg(message.clone())),
            None => Ok(()),
        }
    }

    /// Store this document encrypted at rest, for a document with a key of
    /// its own, as `Y::EncryptedDocument` is in yrby's Rails gem:
    ///
    /// ```ignore
    /// yrby_laravel::document("pad").encrypted().sync(&request).await
    /// ```
    ///
    /// Say it wherever the document is written, the route and any job that
    /// edits it. Reading needs no telling. A record's document is declared
    /// encrypted on its model instead
    /// ([`DocumentOptions::encrypted`](crate::DocumentOptions::encrypted)),
    /// so every caller agrees.
    pub fn encrypted(mut self) -> Self {
        self.encrypt = true;
        self
    }

    /// What the document is stored and synced under, such as `post/42/body`.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Where [`route.documents`](crate::DocumentRoutes::documents) serves
    /// this document, such as `/yrby/post/42/body`: what the page gives
    /// `openDocument`, `useDocument` or `<yrby-document src>`. It is for a
    /// record's document. One with a key of its own is served wherever you
    /// put its route.
    ///
    /// ```ignore
    /// view("post", data! { body => post.document("body").path() })
    /// ```
    pub fn path(&self) -> String {
        format!("{}/{}", crate::routes::PREFIX, self.key)
    }

    /// The private channel its changes go out on, such as
    /// `yrby.post.42.body`.
    pub fn channel(&self) -> String {
        Yrby::channel(&self.key)
    }

    /// Answer one request from the editor: opening the document, a change,
    /// or joining its channel. This is what a document's route returns.
    ///
    /// ```ignore
    /// user.authorize(PostPolicy::edit, &post).await?;
    /// post.document("body").sync(&request).await
    /// ```
    ///
    /// Whoever reaches this may read and change the document, so authorize
    /// first, on every request. [`route.document`](crate::DocumentRoutes)
    /// writes this route for you.
    pub async fn sync(&self, request: &Request) -> laravel::Result<Json<Value>> {
        yrby().await?.sync_at(self, request).await
    }

    /// Change the document the way a browser does: `change` gets the current
    /// document, what it changed is saved, and every open editor is sent the
    /// change. Returns the change as a Yjs update, or `None` when `change`
    /// wrote nothing.
    ///
    /// ```ignore
    /// use yrby_laravel::yrs::{Text, Transact};
    ///
    /// post.document("notes").edit(|doc| {
    ///     let text = doc.get_or_insert_text("notes");
    ///     let mut txn = doc.transact_mut();
    ///     let end = text.len(&txn);
    ///     text.insert(&mut txn, end, "Reviewed by ops.");
    /// })
    /// .await?;
    /// ```
    pub async fn edit(&self, change: impl FnOnce(&Doc)) -> laravel::Result<Option<Vec<u8>>> {
        yrby().await?.edit_at(self, change).await
    }

    /// Save a Yjs update you already have, such as an import. Nobody is
    /// told: open editors pick it up when they next sync. [`edit`](Self::edit)
    /// saves a change and tells them.
    pub async fn append(&self, update: &[u8]) -> laravel::Result<()> {
        yrby().await?.append_at(self, update).await
    }

    /// The document as a `yrs::Doc`, built from the database on each call.
    /// It is empty if nothing has been written. Changing it changes only
    /// this copy: use [`edit`](Self::edit) to change the document.
    pub async fn y_doc(&self) -> laravel::Result<Doc> {
        self.declared()?;
        yrby().await?.y_doc_at(&self.key).await
    }

    /// The document's contents as one Yjs update, or `None` if nothing has
    /// been written.
    pub async fn state(&self) -> laravel::Result<Option<Vec<u8>>> {
        self.declared()?;
        yrby().await?.state_at(&self.key).await
    }

    /// The document as HTML, such as `to_html(&ProseMirror::tiptap())` for
    /// what a Tiptap editor wrote. `None` when nothing has been written, and
    /// when the renderer is for the other kind of editor.
    pub async fn to_html(&self, renderer: &impl Render) -> laravel::Result<Option<String>> {
        Ok(renderer.html(&self.y_doc().await?))
    }

    /// The document as plain text, one line per block, for a search index
    /// or a preview. `None` in the same cases as [`to_html`](Self::to_html).
    pub async fn to_text(&self, renderer: &impl Render) -> laravel::Result<Option<String>> {
        Ok(renderer.text(&self.y_doc().await?))
    }

    /// The document's row: its key and the record it belongs to. `None`
    /// until someone has opened or written the document.
    pub async fn row(&self) -> laravel::Result<Option<Document>> {
        self.declared()?;
        yrby().await?.row_at(self).await
    }

    /// Delete the document and every change stored for it. Call it when the
    /// record is deleted.
    pub async fn forget(&self) -> laravel::Result<()> {
        self.declared()?;
        yrby().await?.forget_at(&self.key).await
    }
}

/// The service [`YrbyServiceProvider`](crate::YrbyServiceProvider)
/// registered, with the app's settings.
async fn yrby() -> laravel::Result<Inject<Yrby>> {
    laravel::resolve::<Yrby>().await
}
