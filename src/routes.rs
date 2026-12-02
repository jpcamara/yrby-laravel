//! A document's route in one line, for the usual case: a record's attribute,
//! guarded by one policy method.

use laravel::auth::{Ability, Authenticatable, Authenticated};
use laravel::container::Inject;
use laravel::prelude::*;
use laravel::routing::{Bound, Route, RouteModel};

use crate::{Collaborative, Yrby};

/// Adds [`document`](DocumentRoutes::document) to the router.
pub trait DocumentRoutes {
    /// `POST uri`: attribute `name` of the record the route names, as a yrby
    /// document, for whoever `ability` allows. Every request is checked:
    /// opening the document, each change, and joining its channel.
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
