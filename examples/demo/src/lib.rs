//! A small Laravel Rust app with collaborative documents: people sign in,
//! and everyone on a post's team edits its body together.

pub mod config;
pub mod handlers;
pub mod models;
mod routes;
#[path = "../database/seeders/mod.rs"]
pub mod seeders;

use laravel::foundation::ApplicationBuilder;
use laravel::{Application, model};
use yrby_laravel::YrbyServiceProvider;

use crate::models::User;

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(laravel::db::migrations!("database/migrations"))
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_providers(|providers| {
            providers.add(YrbyServiceProvider);
        })
        .with_routing(|routing, _| {
            routing
                .web(routes::web)
                .channels(routes::channels)
                .health("/up");
        })
}

pub fn create() -> Application {
    configure().create()
}
