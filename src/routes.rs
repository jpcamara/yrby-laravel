//! A document's route and channel in one line each, for the usual case: a
//! record's attribute, guarded by one policy method.

use laravel::auth::{Ability, Authenticatable, Authenticated};
use laravel::broadcast::Channels;
use laravel::container::Inject;
use laravel::model::Model;
use laravel::prelude::*;
use laravel::routing::{Bound, Route, RouteModel};

use crate::Yrby;

/// Adds [`document`](DocumentRoutes::document) to the router.
pub trait DocumentRoutes {
    /// `POST uri`: attribute `name` of the record the route names, as a yrby
    /// document, for whoever `ability` allows. Every request is checked.
    fn document<M, U, A, K>(&mut self, uri: &str, name: &'static str, ability: A) -> &mut Route
    where
        M: Model<Key = i64> + RouteModel,
        U: Authenticatable,
        A: for<'a> Ability<U, &'a M, K> + 'static,
        K: 'static;
}

impl DocumentRoutes for Router {
    fn document<M, U, A, K>(&mut self, uri: &str, name: &'static str, ability: A) -> &mut Route
    where
        M: Model<Key = i64> + RouteModel,
        U: Authenticatable,
        A: for<'a> Ability<U, &'a M, K> + 'static,
        K: 'static,
    {
        self.post(
            uri,
            move |user: Authenticated<U>,
                  Bound(record): Bound<M>,
                  yrby: Inject<Yrby>,
                  request: Request| async move {
                user.authorize(ability, &record).await?;
                yrby.sync_for(&record, name, &request).await
            },
        )
    }
}

/// Adds [`document`](DocumentChannels::document) to the channel list.
pub trait DocumentChannels {
    /// The private channel that attribute `name` of an `M` broadcasts on,
    /// open to whoever `ability` allows.
    fn document<M, U, A, K>(&mut self, name: &str, ability: A) -> &mut Self
    where
        M: Model<Key = i64> + RouteModel,
        U: Authenticatable,
        A: for<'a> Ability<U, &'a M, K> + 'static,
        K: 'static;
}

impl DocumentChannels for Channels {
    fn document<M, U, A, K>(&mut self, name: &str, ability: A) -> &mut Self
    where
        M: Model<Key = i64> + RouteModel,
        U: Authenticatable,
        A: for<'a> Ability<U, &'a M, K> + 'static,
        K: 'static,
    {
        // The channel of `Yrby::key_for`'s key, with the record's id as the
        // parameter route model binding looks for: `yrby.post.{post}.body`.
        let part = |part: &str| Yrby::channel(part)["yrby.".len()..].to_string();
        let pattern = format!(
            "yrby.{}.{{{}}}.{}",
            part(M::META.morph),
            M::PARAMETER,
            part(name)
        );
        self.private(
            &pattern,
            move |Bound(record): Bound<M>, user: Authenticated<U>| async move {
                user.can(ability, &record).await
            },
        )
    }
}
