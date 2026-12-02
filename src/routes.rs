//! A document's route in one line, for the usual case: a record's attribute,
//! guarded by one policy method. The route also declares the document's
//! channel, and one `channel.documents()` in the app's channel list
//! registers them all.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use laravel::auth::{Ability, Authenticatable, Authenticated};
use laravel::broadcast::Channels;
use laravel::container::Inject;
use laravel::prelude::*;
use laravel::routing::{Bound, Route, RouteModel};

use crate::{Collaborative, Yrby};

/// A document some `route.document` declared, and how to register its
/// channel. The router and the channel list are built by separate callbacks
/// that share nothing, so the declarations wait here, for the process.
struct Declared {
    /// `yrby.post.{post}.body`
    pattern: String,
    add: Arc<dyn Fn(&mut Channels) + Send + Sync>,
    /// Whether some channel list has registered it.
    registered: Arc<AtomicBool>,
}

static DECLARED: Mutex<Vec<Declared>> = Mutex::new(Vec::new());

/// The channel that attribute `name` of an `M` broadcasts on, with the
/// record's id as the parameter route model binding looks for:
/// `yrby.post.{post}.body`. It is the channel of [`Yrby::key_for`]'s key.
fn pattern<M: Collaborative + RouteModel>(name: &str) -> String {
    let part = |part: &str| Yrby::channel(part)["yrby.".len()..].to_string();
    format!(
        "yrby.{}.{{{}}}.{}",
        part(M::META.morph),
        M::PARAMETER,
        part(name)
    )
}

/// Record that the document behind `pattern` exists, and answer the flag
/// that says whether its channel is registered. Declaring it again (a
/// second app in the same process, as in tests) returns the same flag.
fn declare(pattern: &str, add: impl Fn(&mut Channels) + Send + Sync + 'static) -> Arc<AtomicBool> {
    let mut declared = DECLARED.lock().unwrap();
    if let Some(known) = declared.iter().find(|known| known.pattern == pattern) {
        return known.registered.clone();
    }
    let registered = Arc::new(AtomicBool::new(false));
    declared.push(Declared {
        pattern: pattern.to_string(),
        add: Arc::new(add),
        registered: registered.clone(),
    });
    registered
}

/// Adds [`document`](DocumentRoutes::document) to the router.
pub trait DocumentRoutes {
    /// `POST uri`: attribute `name` of the record the route names, as a yrby
    /// document, for whoever `ability` allows. Every request is checked.
    ///
    /// This also declares the document's private channel, with the same
    /// check. [`DocumentChannels::documents`] registers every declared
    /// channel; call it once in the app's channel list.
    fn document<M, U, A, K>(&mut self, uri: &str, name: &'static str, ability: A) -> &mut Route
    where
        M: Collaborative + RouteModel,
        U: Authenticatable,
        A: for<'a> Ability<U, &'a M, K> + 'static,
        K: 'static;
}

impl DocumentRoutes for Router {
    fn document<M, U, A, K>(&mut self, uri: &str, name: &'static str, ability: A) -> &mut Route
    where
        M: Collaborative + RouteModel,
        U: Authenticatable,
        A: for<'a> Ability<U, &'a M, K> + 'static,
        K: 'static,
    {
        let pattern = pattern::<M>(name);
        let registered = declare(&pattern, move |channels| {
            channels.document::<M, U, A, K>(name, ability);
        });
        let uri_for_error = uri.to_string();
        self.post(
            uri,
            move |user: Authenticated<U>,
                  Bound(record): Bound<M>,
                  yrby: Inject<Yrby>,
                  request: Request| {
                let (registered, uri) = (registered.clone(), uri_for_error.clone());
                async move {
                    // Without its channel a document saves what is typed
                    // and nobody else ever sees it. Say so, loudly.
                    if !registered.load(Ordering::Relaxed) {
                        return Err(laravel::Error::msg(format!(
                            "yrby-laravel: the document at `{uri}` has no channel. Add \
                             `channel.documents();` to the app's channel list \
                             (src/routes/channels.rs), and register `.web(..)` before \
                             `.channels(..)` in `with_routing`."
                        )));
                    }
                    user.authorize(ability, &record).await?;
                    yrby.sync_for(&record, name, &request).await
                }
            },
        )
    }
}

/// Adds [`documents`](DocumentChannels::documents) and
/// [`document`](DocumentChannels::document) to the channel list.
pub trait DocumentChannels {
    /// The private channel of every document a `route.document` declared,
    /// each open to whoever its route allows. Call it once:
    ///
    /// ```ignore
    /// pub fn routes(channel: &mut Channels) {
    ///     channel.documents();
    /// }
    /// ```
    fn documents(&mut self) -> &mut Self;

    /// One document's channel, for a document whose route you wrote
    /// yourself: the private channel that attribute `name` of an `M`
    /// broadcasts on, open to whoever `ability` allows.
    fn document<M, U, A, K>(&mut self, name: &str, ability: A) -> &mut Self
    where
        M: Collaborative + RouteModel,
        U: Authenticatable,
        A: for<'a> Ability<U, &'a M, K> + 'static,
        K: 'static;
}

impl DocumentChannels for Channels {
    fn documents(&mut self) -> &mut Self {
        // Collected first: adding a channel takes the lock again.
        let declared: Vec<_> = DECLARED
            .lock()
            .unwrap()
            .iter()
            .map(|declared| declared.add.clone())
            .collect();
        for add in declared {
            add(self);
        }
        self
    }

    fn document<M, U, A, K>(&mut self, name: &str, ability: A) -> &mut Self
    where
        M: Collaborative + RouteModel,
        U: Authenticatable,
        A: for<'a> Ability<U, &'a M, K> + 'static,
        K: 'static,
    {
        let pattern = pattern::<M>(name);
        // Known from here on, so a route declared later finds it registered.
        let owned = name.to_string();
        declare(&pattern, move |channels| {
            channels.document::<M, U, A, K>(&owned, ability);
        })
        .store(true, Ordering::Relaxed);
        self.private(
            &pattern,
            move |Bound(record): Bound<M>, user: Authenticated<U>| async move {
                user.can(ability, &record).await
            },
        )
    }
}
