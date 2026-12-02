//! An app that gives a document a route and forgets `channel.documents()`.
//! Without its channel a document saves what is typed and never shows it to
//! anyone else, so the route refuses to run and says what to add.
//!
//! This is its own test binary because declared documents are kept for the
//! process: in `package.rs`, another test's app would register the channel.

use laravel::auth::{Authenticatable, RememberToken, policy};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::hash::PasswordHash;
use laravel::model::model;
use laravel::prelude::*;
use laravel::testing::prelude::*;
use serde_json::json;
use yrby_laravel::{Collaborative, DocumentRoutes, YrbyServiceProvider};

#[model]
#[derive(Authenticatable)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub email: String,
    #[serde(skip)]
    pub password: PasswordHash,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
}

#[model]
pub struct Page {
    pub id: i64,
    pub user_id: i64,
    pub title: String,
}

impl Collaborative for Page {}

pub struct PagePolicy;

#[policy]
impl PagePolicy {
    pub fn edit(user: &User, page: &Page) -> bool {
        user.id == page.user_id
    }
}

struct Routes;

impl ServiceProvider for Routes {
    fn register(&self, app: &mut Registrar) {
        app.routing().web(|route| {
            route.document("/pages/{page}/body", "body", PagePolicy::edit);
        });
        // No `channel.documents()`.
        app.routing().channels(|_channel| {});
        app.migrations()
            .add(laravel::db::migrations!("tests/migrations"));
    }
}

fn create() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("QUEUE_CONNECTION", "sync"),
            ("BROADCAST_CONNECTION", "discard"),
            ("DB_CONNECTION", "sqlite"),
            (
                "DATABASE_URL",
                "sqlite://storage/test-missing-channel.sqlite?mode=rwc",
            ),
        ])
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<User>>();
        })
        .with_providers(|providers| {
            providers.add(YrbyServiceProvider);
            providers.add(Routes);
        })
        .refresh_database()
        .create()
}

#[laravel::test(app = create)]
async fn a_document_whose_channel_was_never_registered_says_so(app: Application) {
    let ada = laravel::model::create!(User {
        name: "ada",
        email: "ada@example.com",
        password: "password",
    })
    .await
    .unwrap();
    let page = laravel::model::create!(Page {
        user_id: ada.id,
        title: "Ada's page",
    })
    .await
    .unwrap();

    let response = app
        .post(format!("/pages/{}/body", page.id))
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .body(json!({ "op": "open" }).to_string())
        .acting_as(&ada)
        .await;
    response.assert_status(500);
    let body = response.text();
    assert!(body.contains("has no channel"), "{body}");
    assert!(body.contains("channel.documents();"), "{body}");
}
