//! A document's route in one line, for the usual case: a record's attribute,
//! guarded by one policy method.

use std::any::TypeId;
use std::collections::HashSet;
use std::sync::{LazyLock, RwLock};

use laravel::auth::{Ability, Authenticatable, Authenticated};
use laravel::prelude::*;
use laravel::routing::{Bound, Route, RouteModel};
use serde::Deserialize;

use crate::Collaborative;

/// The documents that have a route of their own, from
/// [`document`](DocumentRoutes::document). [`documents`](DocumentRoutes::documents)
/// leaves them to that route, so a stricter rule there can't be walked
/// around through the model's shared route.
static OWN_ROUTE: LazyLock<RwLock<HashSet<(TypeId, &'static str)>>> =
    LazyLock::new(Default::default);

/// Where [`documents`](DocumentRoutes::documents) serves a model's documents:
/// `/yrby/` and the document's key, such as `/yrby/post/42/body`.
pub(crate) const PREFIX: &str = "/yrby";

#[derive(Deserialize)]
struct Named {
    document_name: String,
}

/// Adds [`documents`](DocumentRoutes::documents) and
/// [`document`](DocumentRoutes::document) to the router.
pub trait DocumentRoutes {
    /// Every document of a model, for whoever `ability` allows: one line per
    /// model, whatever attributes it has.
    ///
    /// ```ignore
    /// route.documents(PostPolicy::edit);
    /// ```
    ///
    /// It registers `POST /yrby/post/{post}/{document_name}`, so a post's
    /// body is at `/yrby/post/42/body`, which is `/yrby/` and the document's
    /// key ([`CollaborativeDocument::path`](crate::CollaborativeDocument::path)
    /// gives it). The model comes from the policy method. Every request is
    /// checked: opening the document, each change, and joining its channel.
    ///
    /// - A model that lists its documents ([`Collaborative::DOCUMENTS`])
    ///   serves only those names. Any other is a `404`.
    /// - A model that lists none serves any name made of letters, digits,
    ///   `_` and `-`: whoever may edit the record may start a document on it.
    /// - A document with a [`document`](Self::document) route of its own is
    ///   left to that route, so it keeps its own rule.
    ///
    /// # Panics
    ///
    /// When the model's morph name can't be a URL segment. Give such a
    /// model's documents their own routes with [`document`](Self::document).
    fn documents<M, U, A, K>(&mut self, ability: A) -> &mut Route
    where
        M: Collaborative + RouteModel,
        U: Authenticatable,
        A: for<'a> Ability<U, &'a M, K> + 'static,
        K: 'static;

    /// `POST uri`: attribute `name` of the record the route names, as a yrby
    /// document, for whoever `ability` allows. Use it for a document that
    /// needs a URL or a rule of its own; [`documents`](Self::documents)
    /// covers the rest. Every request is checked: opening the document,
    /// each change, and joining its channel.
    fn document<M, U, A, K>(&mut self, uri: &str, name: &'static str, ability: A) -> &mut Route
    where
        M: Collaborative + RouteModel,
        U: Authenticatable,
        A: for<'a> Ability<U, &'a M, K> + 'static,
        K: 'static;
}

impl DocumentRoutes for Router {
    fn documents<M, U, A, K>(&mut self, ability: A) -> &mut Route
    where
        M: Collaborative + RouteModel,
        U: Authenticatable,
        A: for<'a> Ability<U, &'a M, K> + 'static,
        K: 'static,
    {
        let morph = M::META.morph;
        assert!(
            is_segment(morph),
            "yrby-laravel: the morph name {morph:?} can't be part of a URL, so `route.documents` \
             can't serve it. Give its documents routes with `route.document`."
        );
        let uri = format!("{PREFIX}/{morph}/{{{}}}/{{document_name}}", M::PARAMETER);
        self.post(
            &uri,
            move |user: Authenticated<U>,
                  Bound(record): Bound<M>,
                  Params(named): Params<Named>,
                  request: Request| async move {
                user.authorize(ability, &record).await?;
                let name = named.document_name.as_str();
                let listed = M::DOCUMENTS.iter().any(|document| document.name == name);
                let served = if M::DOCUMENTS.is_empty() {
                    is_segment(name)
                } else {
                    listed
                };
                let own_route = OWN_ROUTE
                    .read()
                    .is_ok_and(|own| own.contains(&(TypeId::of::<M>(), name)));
                if !served || own_route {
                    return Err(laravel::abort(404));
                }
                record.document(name).sync(&request).await
            },
        )
    }

    fn document<M, U, A, K>(&mut self, uri: &str, name: &'static str, ability: A) -> &mut Route
    where
        M: Collaborative + RouteModel,
        U: Authenticatable,
        A: for<'a> Ability<U, &'a M, K> + 'static,
        K: 'static,
    {
        if let Ok(mut own) = OWN_ROUTE.write() {
            own.insert((TypeId::of::<M>(), name));
        }
        self.post(
            uri,
            move |user: Authenticated<U>, Bound(record): Bound<M>, request: Request| async move {
                user.authorize(ability, &record).await?;
                record.document(name).sync(&request).await
            },
        )
    }
}

/// Letters, digits, `_` and `-`, and not too long: safe in a URL, a key and
/// a channel name.
fn is_segment(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}
