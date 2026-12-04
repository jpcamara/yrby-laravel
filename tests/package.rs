use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use laravel::auth::{Authenticatable, RememberToken, policy};
use laravel::broadcast;
use laravel::container::Registrar;
use laravel::db::{self, col};
use laravel::foundation::{ApplicationBuilder, ServiceProvider};
use laravel::hash::PasswordHash;
use laravel::model::model;
use laravel::prelude::*;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use yrby_core::store::DocumentStore;
use yrby_laravel::render::{Content, escape_attr};
use yrby_laravel::{
    Collaborative, DatabaseStore, DocumentOptions, DocumentRoutes, Lexical, ProseMirror, Yrby,
    YrbyServiceProvider,
};
use yrs::sync::{Message, SyncMessage};
use yrs::updates::decoder::Decode;
use yrs::updates::encoder::Encode;
use yrs::{
    Doc, GetString, ReadTxn, StateVector, Text, Transact, Update, Xml, XmlElementPrelim,
    XmlFragment, XmlTextPrelim,
};

/// The app's side of things. yrby-laravel adds no routes: an app owns one
/// per document, decides there who may use it, and hands the request over.
/// A page's body uses the one-line helper; the others are handlers of the
/// app's own. The app registers no channel: a document's route is what lets
/// a browser listen.
struct Routes;

impl ServiceProvider for Routes {
    fn register(&self, app: &mut Registrar) {
        app.routing().api(|route| {
            route.post("/sync", sync_named);
            route.post("/sealed", sync_sealed);
            route.post("/posts/{post}/body", sync_post);
            route.post("/notes/{note}/body", sync_note);
        });
        app.routing().web(|route| {
            route.document("/pages/{page}/body", "body", PagePolicy::edit);
            route.documents(PagePolicy::edit);
            route.documents(NotePolicy::signed_in);
        });
        app.migrations()
            .add(laravel::db::migrations!("tests/migrations"));
    }
}

/// A document under any key, named in `x-document`. `x-refuse` stands in for
/// an app whose policy says no.
async fn sync_named(request: Request) -> laravel::Result<Json<Value>> {
    if request.header("x-refuse").is_some() {
        return Err(laravel::abort(403));
    }
    let key = request.header("x-document").or_abort(400)?.to_string();
    yrby_laravel::document(key).sync(&request).await
}

/// A document with a key of its own, stored encrypted.
async fn sync_sealed(request: Request) -> laravel::Result<Json<Value>> {
    let key = request.header("x-document").or_abort(400)?.to_string();
    yrby_laravel::document(key).encrypted().sync(&request).await
}

#[model]
pub struct Post {
    pub id: i64,
    pub title: String,
}

impl Collaborative for Post {}

/// A model that declares its body encrypted, as
/// `has_collaborative_document :body, encrypted: true` does in Rails.
#[model]
pub struct Note {
    pub id: i64,
    pub title: String,
}

impl Collaborative for Note {
    const DOCUMENTS: &'static [DocumentOptions] = &[DocumentOptions::new("body").encrypted()];
}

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

/// A model whose document only its author may edit.
#[model]
pub struct Page {
    pub id: i64,
    pub user_id: i64,
    pub title: String,
}

impl Collaborative for Page {}

pub struct NotePolicy;

#[policy]
impl NotePolicy {
    pub fn signed_in(_user: &User, _note: &Note) -> bool {
        true
    }
}

pub struct PagePolicy;

#[policy]
impl PagePolicy {
    pub fn edit(user: &User, page: &Page) -> bool {
        user.id == page.user_id
    }
}

async fn sync_note(note: Note, request: Request) -> laravel::Result<Json<Value>> {
    note.document("body").sync(&request).await
}

/// A record's document, with the post bound from the route.
async fn sync_post(post: Post, request: Request) -> laravel::Result<Json<Value>> {
    post.document("body").sync(&request).await
}

/// Open the document `key`, as a page does first.
async fn open(app: &Application, key: &str) -> TestResponse {
    app.post("/api/sync")
        .header("content-type", "application/json")
        .header("x-document", key)
        .body(json!({ "op": "open" }).to_string())
        .await
}

/// Send one yrby message to the document `key`.
async fn message(app: &Application, key: &str, data: Value) -> TestResponse {
    message_to(app, "/api/sync", key, data).await
}

/// Send one yrby message to the document `key`, through the route at `uri`.
async fn message_to(app: &Application, uri: &str, key: &str, data: Value) -> TestResponse {
    app.post(uri)
        .header("content-type", "application/json")
        .header("x-document", key)
        .header("x-socket-id", "123.456")
        .body(json!({ "op": "message", "data": data }).to_string())
        .await
}

/// SQLite, or the server in `YRBY_TEST_DATABASE_URL` (a `postgres://`,
/// `mysql://` or `mariadb://` URL).
fn database() -> [(&'static str, &'static str); 2] {
    match std::env::var("YRBY_TEST_DATABASE_URL") {
        Ok(url) => {
            let driver = url.split(':').next().unwrap_or_default().to_string();
            [
                ("DB_CONNECTION", driver.leak()),
                ("DATABASE_URL", url.leak()),
            ]
        }
        Err(_) => [
            ("DB_CONNECTION", "sqlite"),
            ("DATABASE_URL", "sqlite://storage/test.sqlite?mode=rwc"),
        ],
    }
}

fn configure() -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("QUEUE_CONNECTION", "sync"),
            ("BROADCAST_CONNECTION", "discard"),
        ])
        .with_envs(database())
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<User>>();
        })
        .with_providers(|providers| {
            providers.add(YrbyServiceProvider);
            providers.add(Routes);
        })
        .refresh_database()
}

fn create() -> Application {
    configure().create()
}

/// Compacts every 4 clean changes.
fn create_compacting() -> Application {
    configure()
        .with_envs([("YRBY_COMPACT_EVERY", "4")])
        .create()
}

/// Successive edits by one client, each as its own yrby frame.
fn edits(parts: &[&str]) -> Vec<String> {
    let doc = Doc::new();
    let body = doc.get_or_insert_text("body");
    parts
        .iter()
        .map(|part| {
            let mut txn = doc.transact_mut();
            let len = body.len(&txn);
            body.insert(&mut txn, len, part);
            frame(Message::Sync(SyncMessage::Update(txn.encode_update_v1())))
        })
        .collect()
}

async fn send(app: &Application, update: &str, id: i64) {
    message(app, "posts/1/body", json!({ "update": update, "id": id }))
        .await
        .assert_ok();
}

/// The document's text, as a joining client loads it: every reply to its
/// SyncStep1 applied, the last being the SyncStep2.
async fn loaded(app: &Application) -> String {
    loaded_from(app, "/api/sync").await
}

async fn loaded_from(app: &Application, uri: &str) -> String {
    let step1 = frame(Message::Sync(
        SyncMessage::SyncStep1(StateVector::default()),
    ));
    let replies: Value = message_to(app, uri, "posts/1/body", json!({ "update": step1 }))
        .await
        .json();
    let replies = replies.as_array().expect("replies");
    let doc = Doc::new();
    let body = doc.get_or_insert_text("body");
    for (index, reply) in replies.iter().enumerate() {
        let bytes = STANDARD.decode(reply["update"].as_str().unwrap()).unwrap();
        let (Message::Sync(SyncMessage::SyncStep2(update))
        | Message::Sync(SyncMessage::Update(update))) = Message::decode_v1(&bytes).unwrap()
        else {
            panic!("expected a sync reply, got {reply}");
        };
        if index == replies.len() - 1 {
            assert!(
                matches!(
                    Message::decode_v1(&bytes).unwrap(),
                    Message::Sync(SyncMessage::SyncStep2(_))
                ),
                "the SyncStep2 comes last"
            );
        }
        doc.transact_mut()
            .apply_update(Update::decode_v1(&update).unwrap())
            .unwrap();
    }
    body.get_string(&doc.transact())
}

async fn tail_rows() -> i64 {
    laravel::db::query!("SELECT COUNT(*) FROM y_document_updates")
        .scalar::<i64>()
        .await
        .unwrap()
        .unwrap_or(0)
}

fn frame(message: Message) -> String {
    STANDARD.encode(message.encode_v1())
}

/// A client doc with `text` typed into it, and the change as a yrby frame.
fn typed(text: &str) -> (Doc, String) {
    let doc = Doc::new();
    let body = doc.get_or_insert_text("body");
    let update = {
        let mut txn = doc.transact_mut();
        body.insert(&mut txn, 0, text);
        txn.encode_update_v1()
    };
    (doc, frame(Message::Sync(SyncMessage::Update(update))))
}

#[laravel::test(app = create)]
async fn open_answers_the_channel_and_a_handshake(app: Application) {
    let response = open(&app, "posts/1/body").await;
    response.assert_ok();
    let body: Value = response.json();
    assert_eq!(body["channel"], "yrby.posts.1.body");
    assert!(body["handshake"]["update"].is_string());
}

#[laravel::test(app = create)]
async fn a_request_that_is_neither_an_open_nor_a_message_is_a_400(app: Application) {
    for body in [
        json!({ "op": "delete" }).to_string(),
        json!({ "op": "message" }).to_string(), // no data
        json!({}).to_string(),
        "not json".to_string(),
    ] {
        app.post("/api/sync")
            .header("content-type", "application/json")
            .header("x-document", "posts/1/body")
            .body(body)
            .await
            .assert_status(400);
    }
}

#[laravel::test(app = create)]
async fn a_change_is_stored_relayed_to_others_and_acked(app: Application) {
    let broadcasts = broadcast::fake();
    let (_, update) = typed("hello");

    let response = message(&app, "posts/1/body", json!({ "update": update, "id": 7 })).await;
    response.assert_ok();
    assert_eq!(response.json(), json!([{ "ack": 7 }]));

    let sent = broadcasts.broadcast_named(yrby_laravel::UPDATE_EVENT);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].channels, ["private-yrby.posts.1.body"]);
    assert_eq!(sent[0].socket.as_deref(), Some("123.456"));
    assert_eq!(sent[0].payload["update"], update);

    // A client joining later gets the change from the store.
    let step1 = frame(Message::Sync(
        SyncMessage::SyncStep1(StateVector::default()),
    ));
    let replies: Value = message(&app, "posts/1/body", json!({ "update": step1 }))
        .await
        .json();
    let encoded = replies[0]["update"].as_str().expect("a sync reply");
    let Message::Sync(SyncMessage::SyncStep2(state)) =
        Message::decode_v1(&STANDARD.decode(encoded).unwrap()).unwrap()
    else {
        panic!("expected SyncStep2, got {replies}");
    };
    let joined = Doc::new();
    let body = joined.get_or_insert_text("body");
    joined
        .transact_mut()
        .apply_update(Update::decode_v1(&state).unwrap())
        .unwrap();
    assert_eq!(body.get_string(&joined.transact()), "hello");
}

// A client that reconnects with edits made offline sends them as a SyncStep2.
// Everyone else gets them as a plain update: a browser counts itself synced
// when it receives a SyncStep2, and one that had just joined would stop
// waiting for the server's answer with an empty document.
#[laravel::test(app = create)]
async fn a_clients_sync_step2_is_broadcast_as_an_update(app: Application) {
    let broadcasts = broadcast::fake();
    let offline = Doc::new();
    let body = offline.get_or_insert_text("body");
    body.insert(&mut offline.transact_mut(), 0, "written offline");
    let edits = offline
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    let step2 = frame(Message::Sync(SyncMessage::SyncStep2(edits)));

    let response = message(&app, "posts/1/body", json!({ "update": step2, "id": 1 })).await;
    response.assert_ok();
    assert_eq!(response.json(), json!([{ "ack": 1 }]));

    let sent = broadcasts.broadcast_named(yrby_laravel::UPDATE_EVENT);
    assert_eq!(sent.len(), 1);
    let bytes = STANDARD
        .decode(sent[0].payload["update"].as_str().unwrap())
        .unwrap();
    let Message::Sync(SyncMessage::Update(update)) = Message::decode_v1(&bytes).unwrap() else {
        panic!("peers must get an Update, not a SyncStep2");
    };
    assert_eq!(text_of(&update), "written offline");
}

// The package checks nothing about who is asking, so what a refusal stores
// and relays is up to the route. One that refuses first leaves no trace.
#[laravel::test(app = create)]
async fn a_change_the_route_refuses_is_neither_stored_nor_relayed(app: Application) {
    let broadcasts = broadcast::fake();
    let (_, update) = typed("nope");
    app.post("/api/sync")
        .header("content-type", "application/json")
        .header("x-document", "posts/1/body")
        .header("x-refuse", "1")
        .body(json!({ "op": "message", "data": { "update": update, "id": 1 } }).to_string())
        .await
        .assert_status(403);
    broadcasts.assert_nothing_broadcasted();
    assert_eq!(tail_rows().await, 0);
}

#[laravel::test(app = create)]
async fn documents_are_kept_apart(app: Application) {
    let (_, update) = typed("one");
    message(&app, "posts/1/body", json!({ "update": update, "id": 1 }))
        .await
        .assert_ok();
    let sv_two: Value = open(&app, "posts/2/body").await.json();
    let encoded = sv_two["handshake"]["update"].as_str().unwrap();
    let Message::Sync(SyncMessage::SyncStep1(sv)) =
        Message::decode_v1(&STANDARD.decode(encoded).unwrap()).unwrap()
    else {
        panic!("expected SyncStep1");
    };
    assert_eq!(sv, StateVector::default(), "posts/2 is still empty");
}

#[laravel::test(app = create)]
async fn a_large_change_goes_out_in_parts_under_reverbs_limit(app: Application) {
    let broadcasts = broadcast::fake();
    let (_, update) = typed(&"x".repeat(20_000));

    message(&app, "posts/1/body", json!({ "update": update, "id": 3 }))
        .await
        .assert_ok();

    assert!(
        broadcasts
            .broadcast_named(yrby_laravel::UPDATE_EVENT)
            .is_empty()
    );
    let parts = broadcasts.broadcast_named(yrby_laravel::UPDATE_PART_EVENT);
    assert!(parts.len() > 1, "split into {} parts", parts.len());
    for (index, part) in parts.iter().enumerate() {
        assert_eq!(part.socket.as_deref(), Some("123.456"));
        assert_eq!(part.payload["index"], index);
        assert_eq!(part.payload["count"], parts.len());
        assert!(part.payload.to_string().len() < 10_000);
    }
    let joined: String = parts
        .iter()
        .map(|part| part.payload["data"].as_str().unwrap())
        .collect();
    assert_eq!(joined, update);
}

#[laravel::test(app = create_compacting)]
async fn changes_fold_into_the_snapshot(app: Application) {
    let updates = edits(&["a", "b", "c", "d", "e"]);
    for (id, update) in updates.iter().enumerate() {
        send(&app, update, id as i64).await;
    }
    // The fourth change compacted all four; the fifth is the tail.
    assert_eq!(tail_rows().await, 1);
    let snapshot = laravel::db::query!("SELECT COUNT(*) FROM y_documents WHERE state IS NOT NULL")
        .scalar::<i64>()
        .await
        .unwrap();
    assert_eq!(snapshot, Some(1));
    assert_eq!(loaded(&app).await, "abcde");
}

#[laravel::test(app = create_compacting)]
async fn a_change_missing_its_dependency_is_kept_and_heals(app: Application) {
    let updates = edits(&["a", "b", "c", "d", "e", "f"]);
    // "a" never arrives until the end: everything after it is a causal gap.
    for (id, update) in updates.iter().enumerate().skip(1) {
        send(&app, update, id as i64).await;
    }
    // Compaction merged the gapped rows into the snapshot anyway.
    assert_eq!(tail_rows().await, 1);
    assert_eq!(loaded(&app).await, "");

    send(&app, &updates[0], 0).await;
    assert_eq!(loaded(&app).await, "abcdef");
}

// MySQL's plain `blob` holds 64 KB, so the migration widens the columns there.
#[laravel::test(app = create_compacting)]
async fn a_document_larger_than_64_kb_is_stored_and_compacted(app: Application) {
    let big = "y".repeat(100_000);
    let updates = edits(&[&big, "a", "b", "c", "d"]);
    for (id, update) in updates.iter().enumerate() {
        send(&app, update, id as i64).await;
    }
    // The fourth change compacted the first four, the big one included.
    assert_eq!(tail_rows().await, 1);
    assert_eq!(loaded(&app).await, format!("{big}abcd"));
}

#[test]
fn a_channel_is_named_after_its_documents_key() {
    let channel = |key: &str| yrby_laravel::document(key).channel();
    assert_eq!(channel("posts/42/body"), "yrby.posts.42.body");
    // Anything else is escaped, so two keys never share a channel.
    assert_eq!(channel("a.b"), "yrby.a=2Eb");
    assert_ne!(channel("a.b"), channel("a/b"));
    assert_eq!(channel("Admin::Post/7/body"), "yrby.Admin=3A=3APost.7.body");
    assert_eq!(channel("x=y"), "yrby.x=3Dy");
}

#[laravel::test(app = create)]
async fn open_refuses_a_key_too_long_for_a_channel_name(app: Application) {
    let key = "k".repeat(200);
    open(&app, &key).await.assert_status(500);
}

#[laravel::test(app = create)]
async fn opening_a_records_document_binds_it_to_the_record(app: Application) {
    let post = laravel::model::create!(Post { title: "Notes" })
        .await
        .unwrap();
    let route = format!("/api/posts/{}/body", post.id);
    assert_eq!(post.document("body").row().await.unwrap(), None);

    let response = app
        .post(&route)
        .header("content-type", "application/json")
        .body(json!({ "op": "open" }).to_string())
        .await;
    response.assert_ok();
    let opened: Value = response.json();
    // The key is the model's morph name, its id and the attribute.
    assert_eq!(opened["channel"], format!("yrby.post.{}.body", post.id));

    let document = post.document("body").row().await.unwrap().expect("bound");
    assert_eq!(document.key, format!("post/{}/body", post.id));
    assert_eq!(document.record_type.as_deref(), Some("post"));
    assert_eq!(document.record_id, Some(post.id));
    assert_eq!(document.name.as_deref(), Some("body"));

    // What is written through the route is the record's document.
    let (_, update) = typed("for this post");
    app.post(&route)
        .header("content-type", "application/json")
        .body(json!({ "op": "message", "data": { "update": update, "id": 1 } }).to_string())
        .await
        .assert_ok();
    let state = post
        .document("body")
        .state()
        .await
        .unwrap()
        .expect("written");
    assert_eq!(text_of(&state), "for this post");

    post.document("body").forget().await.unwrap();
    assert_eq!(post.document("body").row().await.unwrap(), None);
    assert_eq!(post.document("body").state().await.unwrap(), None);
}

#[laravel::test(app = create)]
async fn a_document_is_bound_to_a_record_and_found_by_it(_app: Application) {
    let store = DatabaseStore::default();
    assert_eq!(store.bound("post", 42, "body").await.unwrap(), None);

    store
        .bind("post/42/body", "post", 42, "body")
        .await
        .unwrap();
    store
        .bind("post/42/body", "post", 42, "body")
        .await
        .unwrap(); // again: nothing changes
    store
        .bind("post/42/notes", "post", 42, "notes")
        .await
        .unwrap();

    let document = store
        .bound("post", 42, "body")
        .await
        .unwrap()
        .expect("bound");
    assert_eq!(document.key, "post/42/body");
    assert_eq!(document.record_type.as_deref(), Some("post"));
    assert_eq!(document.record_id, Some(42));
    assert_eq!(document.name.as_deref(), Some("body"));
    assert_eq!(
        store.bound("post", 42, "notes").await.unwrap().unwrap().key,
        "post/42/notes"
    );
    assert_eq!(store.bound("post", 43, "body").await.unwrap(), None);
    assert_eq!(store.bound("video", 42, "body").await.unwrap(), None);
}

#[laravel::test(app = create)]
async fn a_document_written_before_it_was_bound_is_adopted(app: Application) {
    // A change arrives for a key nothing has bound yet.
    let (_, update) = typed("early");
    message(&app, "post/7/body", json!({ "update": update, "id": 1 }))
        .await
        .assert_ok();
    let store = DatabaseStore::default();
    assert_eq!(store.bound("post", 7, "body").await.unwrap(), None);

    store.bind("post/7/body", "post", 7, "body").await.unwrap();

    let document = store
        .bound("post", 7, "body")
        .await
        .unwrap()
        .expect("adopted");
    assert_eq!(document.key, "post/7/body");
    assert!(
        store.load("post/7/body").await.unwrap().is_some(),
        "its contents are still there"
    );
    let rows = laravel::db::query!("SELECT COUNT(*) FROM y_documents")
        .scalar::<i64>()
        .await
        .unwrap();
    assert_eq!(rows, Some(1), "the same row, not a second one");
}

#[laravel::test(app = create)]
async fn deleting_a_document_removes_its_changes(app: Application) {
    let (_, update) = typed("gone soon");
    for key in ["post/1/body", "post/2/body"] {
        message(&app, key, json!({ "update": update, "id": 1 }))
            .await
            .assert_ok();
    }
    let store = DatabaseStore::default();

    store.delete("post/1/body").await.unwrap();
    store.delete("post/1/body").await.unwrap(); // already gone: fine

    assert_eq!(store.load("post/1/body").await.unwrap(), None);
    assert!(
        store.load("post/2/body").await.unwrap().is_some(),
        "other documents stay"
    );
    assert_eq!(tail_rows().await, 1);
}

// --- encryption at rest --------------------------------------------------------

const ENCRYPTED: &[u8] = b"\0\0YL1";

/// Successive edits by one client, each as a raw Yjs update.
fn updates(parts: &[&str]) -> Vec<Vec<u8>> {
    let doc = Doc::new();
    let body = doc.get_or_insert_text("body");
    parts
        .iter()
        .map(|part| {
            let mut txn = doc.transact_mut();
            let len = body.len(&txn);
            body.insert(&mut txn, len, part);
            txn.encode_update_v1()
        })
        .collect()
}

fn text_of(update: &[u8]) -> String {
    let doc = Doc::new();
    let body = doc.get_or_insert_text("body");
    doc.transact_mut()
        .apply_update(Update::decode_v1(update).unwrap())
        .unwrap();
    body.get_string(&doc.transact())
}

/// Every snapshot and update as it sits in the database.
async fn stored_values() -> Vec<Vec<u8>> {
    let mut values: Vec<Vec<u8>> = db::table("y_documents")
        .filter(col("state").is_not_null())
        .pluck("state")
        .await
        .unwrap();
    values.extend(
        db::table("y_document_updates")
            .pluck::<Vec<u8>>("payload")
            .await
            .unwrap(),
    );
    values
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

async fn document_id(key: &str) -> i64 {
    db::table("y_documents")
        .filter(col("key").eq(key))
        .value::<i64>("id")
        .await
        .unwrap()
        .unwrap()
}

// A document with a key of its own, written through a route that says
// `.encrypted()`.
#[laravel::test(app = create_compacting)]
async fn a_document_is_encrypted_at_rest_when_its_route_says_so(app: Application) {
    for (id, update) in edits(&["launch ", "codes: ", "swordfish", " and ", "more"])
        .iter()
        .enumerate()
    {
        let data = json!({ "update": update, "id": id as i64 });
        message_to(&app, "/api/sealed", "posts/1/body", data)
            .await
            .assert_ok();
    }
    // Four changes compacted into the snapshot; the fifth is the tail.
    let stored = stored_values().await;
    assert_eq!(stored.len(), 2);
    for value in &stored {
        assert!(value.starts_with(ENCRYPTED), "marked as encrypted");
        assert!(
            !contains(value, "swordfish") && !contains(value, "more"),
            "nothing readable"
        );
    }
    // Sync still works: the handshake reads the plain state vector, then
    // decrypts what the client is missing.
    assert_eq!(
        loaded_from(&app, "/api/sealed").await,
        "launch codes: swordfish and more"
    );
    // Server code reads it without being told it is encrypted, and writes
    // it encrypted when it says so.
    let pad = yrby_laravel::document("posts/1/body");
    assert_eq!(
        text_of(&pad.state().await.unwrap().unwrap()),
        "launch codes: swordfish and more"
    );
    let _broadcasts = broadcast::fake();
    pad.encrypted()
        .edit(|doc| append_text(doc, ", sealed"))
        .await
        .unwrap();
    assert!(
        stored_values()
            .await
            .iter()
            .all(|value| value.starts_with(ENCRYPTED) && !contains(value, "sealed"))
    );
}

/// The app registers a `Yrby` of its own after the provider's.
struct OwnStore;

impl ServiceProvider for OwnStore {
    fn register(&self, app: &mut Registrar) {
        app.singleton(async |_| Ok(Yrby::new().store(DatabaseStore::default().encrypt(true))));
    }
}

fn create_with_a_store_of_its_own() -> Application {
    configure()
        .with_providers(|providers| {
            providers.add(OwnStore);
        })
        .create()
}

// What every document handle uses is the service in the container, so an
// app can replace it. Here its store encrypts every document.
#[laravel::test(app = create_with_a_store_of_its_own)]
async fn an_app_can_register_a_store_of_its_own(app: Application) {
    let (_, update) = typed("swordfish");
    message(&app, "pad", json!({ "update": update, "id": 1 }))
        .await
        .assert_ok();
    let stored = stored_values().await;
    assert_eq!(stored.len(), 1);
    assert!(stored[0].starts_with(ENCRYPTED) && !contains(&stored[0], "swordfish"));
}

// A record's document is declared encrypted on its model, per attribute.
#[laravel::test(app = create)]
async fn one_models_document_is_encrypted_and_anothers_is_not(app: Application) {
    let post = laravel::model::create!(Post { title: "Public" })
        .await
        .unwrap();
    let note = laravel::model::create!(Note { title: "Private" })
        .await
        .unwrap();
    let (_, update) = typed("swordfish");
    for route in [
        format!("/api/posts/{}/body", post.id),
        format!("/api/notes/{}/body", note.id),
    ] {
        app.post(&route)
            .header("content-type", "application/json")
            .body(json!({ "op": "message", "data": { "update": update, "id": 1 } }).to_string())
            .await
            .assert_ok();
    }

    let stored = |key: String| async move {
        let id = document_id(&key).await;
        db::table("y_document_updates")
            .filter(col("document_id").eq(id))
            .pluck::<Vec<u8>>("payload")
            .await
            .unwrap()
    };
    let plain = stored(format!("post/{}/body", post.id)).await;
    assert_eq!(plain.len(), 1);
    assert!(!plain[0].starts_with(ENCRYPTED) && contains(&plain[0], "swordfish"));
    let sealed = stored(format!("note/{}/body", note.id)).await;
    assert_eq!(sealed.len(), 1);
    assert!(sealed[0].starts_with(ENCRYPTED) && !contains(&sealed[0], "swordfish"));

    // Both read back the same way: reading doesn't need to be told.
    for state in [
        post.document("body").state().await.unwrap().unwrap(),
        note.document("body").state().await.unwrap().unwrap(),
    ] {
        assert_eq!(text_of(&state), "swordfish");
    }
}

#[laravel::test(app = create)]
async fn turning_encryption_on_keeps_existing_documents_readable(_app: Application) {
    let plain = DatabaseStore::default().compact_every(100);
    let encrypted = DatabaseStore::default().compact_every(100).encrypt(true);
    let changes = updates(&["plain ", "then ", "secret"]);

    plain.append("doc", &changes[0]).await.unwrap();
    plain.append("doc", &changes[1]).await.unwrap();
    assert!(
        stored_values()
            .await
            .iter()
            .any(|value| contains(value, "plain")),
        "plain rows are readable"
    );

    encrypted.append("doc", &changes[2]).await.unwrap();
    assert!(
        !stored_values()
            .await
            .iter()
            .any(|value| contains(value, "secret"))
    );
    // Reading doesn't depend on the setting: an encrypted value says so itself.
    for store in [&plain, &encrypted] {
        assert_eq!(
            text_of(&store.load("doc").await.unwrap().unwrap()),
            "plain then secret"
        );
    }

    // Compaction folds the plain and encrypted rows into an encrypted snapshot.
    encrypted.compact(document_id("doc").await).await.unwrap();
    let stored = stored_values().await;
    assert_eq!(stored.len(), 1);
    assert!(stored[0].starts_with(ENCRYPTED));
    assert!(!contains(&stored[0], "plain") && !contains(&stored[0], "secret"));
    assert_eq!(
        text_of(&plain.load("doc").await.unwrap().unwrap()),
        "plain then secret"
    );
}

#[laravel::test(app = create)]
async fn a_large_document_waits_for_its_tail_to_reach_a_share_of_it(_app: Application) {
    let store = DatabaseStore::default()
        .compact_every(2)
        .compact_percent(10);
    let (big, more) = ("x".repeat(50_000), "y".repeat(6_000));
    let changes = updates(&[&big, "a", "b", "c", "d", &more]);

    // The first compaction has no snapshot to weigh the tail against.
    store.append("doc", &changes[0]).await.unwrap();
    store.append("doc", &changes[1]).await.unwrap();
    assert_eq!(tail_rows().await, 0);

    // Three keystrokes are nothing next to 50 KB, so they wait.
    for change in &changes[2..5] {
        store.append("doc", change).await.unwrap();
    }
    assert_eq!(tail_rows().await, 3);

    // A tenth of the snapshot is worth rewriting it for.
    store.append("doc", &changes[5]).await.unwrap();
    assert_eq!(tail_rows().await, 0);
    assert_eq!(
        text_of(&store.load("doc").await.unwrap().unwrap()),
        format!("{big}abcd{more}")
    );
}

#[laravel::test(app = create)]
async fn a_tail_is_folded_at_its_row_limit_whatever_its_size(_app: Application) {
    let store = DatabaseStore::default()
        .compact_every(2)
        .compact_percent(10)
        .compact_at_most(4);
    let big = "x".repeat(50_000);
    let changes = updates(&[&big, "a", "b", "c", "d", "e"]);

    store.append("doc", &changes[0]).await.unwrap();
    store.append("doc", &changes[1]).await.unwrap();
    for change in &changes[2..5] {
        store.append("doc", change).await.unwrap();
    }
    assert_eq!(tail_rows().await, 3);

    // The fourth row reaches the limit, small as the four are.
    store.append("doc", &changes[5]).await.unwrap();
    assert_eq!(tail_rows().await, 0);
    assert_eq!(
        text_of(&store.load("doc").await.unwrap().unwrap()),
        format!("{big}abcde")
    );
}

#[laravel::test(app = create)]
async fn with_no_percentage_a_tail_is_folded_every_few_rows(_app: Application) {
    let store = DatabaseStore::default().compact_every(2).compact_percent(0);
    let big = "x".repeat(50_000);
    let changes = updates(&[&big, "a", "b", "c"]);

    store.append("doc", &changes[0]).await.unwrap();
    store.append("doc", &changes[1]).await.unwrap();
    assert_eq!(tail_rows().await, 0);
    store.append("doc", &changes[2]).await.unwrap();
    assert_eq!(tail_rows().await, 1);
    store.append("doc", &changes[3]).await.unwrap();
    assert_eq!(tail_rows().await, 0);
}

#[laravel::test(app = create)]
async fn a_value_encrypted_for_another_document_is_refused(_app: Application) {
    let store = DatabaseStore::default().encrypt(true);
    store.append("a", &updates(&["for a"])[0]).await.unwrap();
    store.append("b", &updates(&["for b"])[0]).await.unwrap();

    // Someone with database access copies a's row over b's.
    let (a, b) = (document_id("a").await, document_id("b").await);
    let stolen: Vec<u8> = db::table("y_document_updates")
        .filter(col("document_id").eq(a))
        .value("payload")
        .await
        .unwrap()
        .unwrap();
    db::table("y_document_updates")
        .filter(col("document_id").eq(b))
        .update(db::values! { payload: stolen })
        .await
        .unwrap();

    assert!(store.load("b").await.is_err());
    assert_eq!(text_of(&store.load("a").await.unwrap().unwrap()), "for a");
}

#[laravel::test(app = create)]
async fn an_encrypted_value_is_about_two_and_a_half_times_its_size(_app: Application) {
    let store = DatabaseStore::default().encrypt(true);
    let change = &updates(&[&"lorem ipsum ".repeat(4_000)])[0]; // about 48 KB
    store.append("doc", change).await.unwrap();
    let stored = &stored_values().await[0];
    let ratio = stored.len() as f64 / change.len() as f64;
    eprintln!(
        "encrypted size: {} -> {} bytes ({ratio:.2}x)",
        change.len(),
        stored.len()
    );
    assert!((2.0..3.0).contains(&ratio), "{ratio}");
}

/// An app that signs channel subscriptions, as one with Reverb does.
fn create_with_reverb() -> Application {
    configure()
        .with_envs([
            ("BROADCAST_CONNECTION", "reverb"),
            ("REVERB_APP_ID", "app"),
            ("REVERB_APP_KEY", "key"),
            ("REVERB_APP_SECRET", "secret"),
            ("REVERB_HOST", "reverb.example.com"),
            ("REVERB_PORT", "8443"),
            ("REVERB_SCHEME", "https"),
        ])
        .create()
}

async fn user(name: &str) -> User {
    laravel::model::create!(User {
        name,
        email: format!("{name}@example.com"),
        password: "password",
    })
    .await
    .unwrap()
}

/// Ada, her page, and Mallory, who may not edit it.
async fn a_page() -> (User, User, Page) {
    let ada = user("ada").await;
    let mallory = user("mallory").await;
    let page = laravel::model::create!(Page {
        user_id: ada.id,
        title: "Ada's page",
    })
    .await
    .unwrap();
    (ada, mallory, page)
}

fn create_with_views() -> Application {
    configure()
        .with_views(|views, _| {
            views.namespace("t", concat!(env!("CARGO_MANIFEST_DIR"), "/tests/views"));
        })
        .create()
}

// As `collaborative_document_tag @post, :body` does in Rails: the page gets
// the document, and nobody writes its URL.
#[laravel::test(app = create_with_views)]
async fn a_page_is_handed_the_document_and_writes_no_url(_app: Application) {
    let post = laravel::model::create!(Post { title: "Notes" })
        .await
        .unwrap();
    let body = post.document("body");
    let src = format!("/yrby/post/{}/body", post.id);

    // To a view, and to an Inertia page's props, the document is its URL.
    assert_eq!(serde_json::to_value(&body).unwrap(), json!(src));

    let user = json!({ "name": "Ada \"<b>\"", "color": "#2563eb" });
    let html = laravel::view::view("t::tag", data! { body => &body, user => user })
        .render()
        .unwrap()
        .into_string();
    let lines: Vec<&str> = html.lines().collect();
    assert_eq!(
        lines[0],
        format!(
            "<yrby-document src=\"{src}\" user=\"{{&quot;name&quot;:&quot;Ada \\&quot;&lt;b&gt;\\&quot;&quot;,\
             &quot;color&quot;:&quot;#2563eb&quot;}}\" id=\"editor\"></yrby-document>"
        )
    );
    assert_eq!(
        lines[1],
        format!("<yrby-document src=\"{src}\"></yrby-document>")
    );
    assert_eq!(lines[2], format!("<a href=\"{src}\">the document</a>"));

    // A document with a key of its own has no URL to give, and a name the
    // model doesn't list is caught here too.
    let pad = laravel::view::view("t::tag", data! { body => yrby_laravel::document("pad") });
    let error = format!("{:?}", pad.render().unwrap_err());
    assert!(error.contains("has a key of its own"), "{error}");
    let note = laravel::model::create!(Note { title: "Private" })
        .await
        .unwrap();
    assert!(serde_json::to_value(note.document("bdoy")).is_err());
}

// `route.documents(ability)` is one line for every document of a model.
#[laravel::test(app = create)]
async fn one_route_serves_every_document_of_a_model(app: Application) {
    let _broadcasts = broadcast::fake();
    let (ada, mallory, page) = a_page().await;
    let notes = page.document("notes");
    assert_eq!(notes.path(), format!("/yrby/page/{}/notes", page.id));
    let post = |path: String, body: Value| {
        app.post(&path)
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .body(body.to_string())
    };
    let open = || json!({ "op": "open" });

    // The policy is checked as on any document route.
    post(notes.path(), open()).await.assert_status(401);
    post(notes.path(), open())
        .acting_as(&mallory)
        .await
        .assert_status(403);

    // Whoever may edit the page opens any of its documents, with no line
    // of the app's naming them.
    for name in ["notes", "summary"] {
        let document = page.document(name);
        let opened = post(document.path(), open()).acting_as(&ada).await;
        opened.assert_ok();
        let opened: Value = opened.json();
        assert_eq!(opened["channel"], document.channel());
    }
    let (_, update) = typed("to do");
    let change = json!({ "op": "message", "data": { "update": update, "id": 1 } });
    post(notes.path(), change).acting_as(&ada).await.assert_ok();
    assert_eq!(text_of(&notes.state().await.unwrap().unwrap()), "to do");
    assert_eq!(page.document("summary").state().await.unwrap(), None);

    // A page that doesn't exist, and a name that isn't one: 404.
    post("/yrby/page/999999/notes".into(), open())
        .acting_as(&ada)
        .await
        .assert_status(404);
    for name in ["no.dots", "a%20b", &"n".repeat(65)] {
        post(format!("/yrby/page/{}/{name}", page.id), open())
            .acting_as(&ada)
            .await
            .assert_status(404);
    }

    // The body has a route of its own (`route.document`), so it is served
    // there and not here: a stricter rule on it couldn't be walked around.
    post(page.document("body").path(), open())
        .acting_as(&ada)
        .await
        .assert_status(404);
    post(format!("/pages/{}/body", page.id), open())
        .acting_as(&ada)
        .await
        .assert_ok();
}

// A model that lists its documents serves those and no others.
#[laravel::test(app = create)]
async fn the_models_route_serves_only_the_documents_it_lists(app: Application) {
    let ada = user("ada").await;
    let note = laravel::model::create!(Note { title: "Private" })
        .await
        .unwrap();
    let post = |name: &str, body: Value| {
        app.post(format!("/yrby/note/{}/{name}", note.id))
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .body(body.to_string())
            .acting_as(&ada)
    };
    post("bdoy", json!({ "op": "open" }))
        .await
        .assert_status(404);
    post("body", json!({ "op": "open" })).await.assert_ok();

    // And it is stored the way the model declares: encrypted.
    let (_, update) = typed("swordfish");
    post(
        "body",
        json!({ "op": "message", "data": { "update": update, "id": 1 } }),
    )
    .await
    .assert_ok();
    let stored = stored_values().await;
    assert_eq!(stored.len(), 1);
    assert!(stored[0].starts_with(ENCRYPTED) && !contains(&stored[0], "swordfish"));
}

fn create_behind_a_proxy() -> Application {
    configure()
        .with_envs([
            ("BROADCAST_CONNECTION", "reverb"),
            ("REVERB_APP_ID", "app"),
            ("REVERB_APP_KEY", "key"),
            ("REVERB_APP_SECRET", "secret"),
            // Where the app publishes, and where browsers connect.
            ("REVERB_HOST", "127.0.0.1"),
            ("REVERB_PORT", "4711"),
            ("YRBY_REVERB_URL", "https://example.com/live/reverb/"),
        ])
        .create()
}

// Behind a proxy the app and the browser reach Reverb at different
// addresses, and the browser's may be under a path.
#[laravel::test(app = create_behind_a_proxy)]
async fn browsers_can_be_told_another_address_for_reverb(app: Application) {
    let opened: Value = open(&app, "pad").await.json();
    assert_eq!(
        opened["reverb"],
        json!({
            "key": "key",
            "host": "example.com",
            "port": 443,
            "scheme": "https",
            "path": "/live/reverb",
        })
    );
}

// `route.document(uri, name, ability)` is the whole route.
#[laravel::test(app = create)]
async fn the_document_route_checks_who_is_asking_on_every_request(app: Application) {
    let broadcasts = broadcast::fake();
    let (ada, mallory, page) = a_page().await;
    let route = format!("/pages/{}/body", page.id);
    let post = |body: Value| {
        app.post(&route)
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .body(body.to_string())
    };
    let (_, update) = typed("mine");
    let change = json!({ "op": "message", "data": { "update": update, "id": 1 } });

    // Nobody signed in, then someone the policy refuses: neither may open
    // the document or change it, and nothing they send is kept or sent on.
    post(json!({ "op": "open" })).await.assert_status(401);
    post(change.clone()).await.assert_status(401);
    post(json!({ "op": "open" }))
        .acting_as(&mallory)
        .await
        .assert_status(403);
    post(change.clone())
        .acting_as(&mallory)
        .await
        .assert_status(403);
    broadcasts.assert_nothing_broadcasted();
    assert_eq!(tail_rows().await, 0);

    // The author opens it and writes to it.
    let opened = post(json!({ "op": "open" })).acting_as(&ada).await;
    opened.assert_ok();
    let opened: Value = opened.json();
    assert_eq!(opened["channel"], format!("yrby.page.{}.body", page.id));
    let changed = post(change).acting_as(&ada).await;
    changed.assert_ok();
    assert_eq!(changed.json(), json!([{ "ack": 1 }]));
    let state = page.document("body").state().await.unwrap();
    assert_eq!(text_of(&state.expect("written")), "mine");

    // A page that doesn't exist is a 404, as with any bound route.
    app.post("/pages/999999/body")
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .body(json!({ "op": "open" }).to_string())
        .acting_as(&ada)
        .await
        .assert_status(404);
}

// A browser's socket joins the document's channel by asking the document's
// own route, so listening is guarded by the same check as writing.
#[laravel::test(app = create_with_reverb)]
async fn the_document_route_lets_whoever_may_edit_join_its_channel(app: Application) {
    use hmac::{Hmac, KeyInit, Mac};
    let (ada, mallory, page) = a_page().await;
    let route = format!("/pages/{}/body", page.id);
    let post = |body: Value| {
        app.post(&route)
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .body(body.to_string())
    };

    // Opening tells the browser where Reverb is, and its public key. The
    // secret stays here.
    let opened = post(json!({ "op": "open" })).acting_as(&ada).await;
    opened.assert_ok();
    let opened: Value = opened.json();
    assert_eq!(opened["reverb"]["key"], "key");
    assert_eq!(opened["reverb"]["host"], "reverb.example.com");
    assert_eq!(opened["reverb"]["port"], 8443);
    assert_eq!(opened["reverb"]["scheme"], "https");
    assert!(!opened.to_string().contains("secret"));

    // The author's socket is let in: the answer is the app key and the
    // socket and channel signed with the app secret, as Pusher's protocol
    // asks and as Laravel's own /broadcasting/auth answers.
    let subscribe = json!({ "op": "subscribe", "socket_id": "123.456" });
    let joined = post(subscribe.clone()).acting_as(&ada).await;
    joined.assert_ok();
    let channel = format!("private-yrby.page.{}.body", page.id);
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(b"secret").unwrap();
    mac.update(format!("123.456:{channel}").as_bytes());
    let signature = hex::encode(mac.finalize().into_bytes());
    assert_eq!(joined.json(), json!({ "auth": format!("key:{signature}") }));

    // Nobody else is.
    post(subscribe.clone())
        .acting_as(&mallory)
        .await
        .assert_status(403);
    post(subscribe).await.assert_status(401);
    // And only a real socket id is ever signed.
    for socket_id in ["", "123", "123.456:private-other", "abc.def"] {
        post(json!({ "op": "subscribe", "socket_id": socket_id }))
            .acting_as(&ada)
            .await
            .assert_status(400);
    }
}

// The skeleton's default is BROADCAST_CONNECTION=log. Saving still works
// there; the open says there is no Reverb, so the page can say why nobody
// else sees the changes.
#[laravel::test(app = create)]
async fn without_reverb_a_document_opens_and_says_there_is_no_channel(app: Application) {
    let (ada, _, page) = a_page().await;
    let route = format!("/pages/{}/body", page.id);
    let opened = app
        .post(&route)
        .header("content-type", "application/json")
        .body(json!({ "op": "open" }).to_string())
        .acting_as(&ada)
        .await;
    opened.assert_ok();
    let opened: Value = opened.json();
    assert_eq!(opened["reverb"], Value::Null);

    app.post(&route)
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .body(json!({ "op": "subscribe", "socket_id": "123.456" }).to_string())
        .acting_as(&ada)
        .await
        .assert_status(409);
}

/// The change a broadcast carries, as a raw Yjs update.
fn broadcast_update(payload: &Value) -> Vec<u8> {
    let bytes = STANDARD
        .decode(payload["update"].as_str().expect("an update"))
        .unwrap();
    let Message::Sync(SyncMessage::Update(update)) = Message::decode_v1(&bytes).unwrap() else {
        panic!("expected a document change, got {payload}");
    };
    update
}

fn append_text(doc: &Doc, text: &str) {
    let body = doc.get_or_insert_text("body");
    let mut txn = doc.transact_mut();
    let end = body.len(&txn);
    body.insert(&mut txn, end, text);
}

// As `post.collaborative_document(:body).edit { |doc| ... }` does in Rails.
#[laravel::test(app = create)]
async fn a_server_edit_is_stored_and_sent_to_every_open_editor(_app: Application) {
    let broadcasts = broadcast::fake();
    let post = laravel::model::create!(Post { title: "Notes" })
        .await
        .unwrap();

    // An editor that already has the page open, at the empty document.
    let editor = Doc::new();
    let seen = editor.get_or_insert_text("body");

    let update = post
        .document("body")
        .edit(|doc| append_text(doc, "Reviewed"))
        .await
        .unwrap()
        .expect("a change");
    // The block sees what is stored, so a second edit builds on the first.
    post.document("body")
        .edit(|doc| {
            assert_eq!(
                doc.get_or_insert_text("body").get_string(&doc.transact()),
                "Reviewed"
            );
            append_text(doc, " by ops.");
        })
        .await
        .unwrap()
        .expect("a change");

    // Each went out to everyone on the document's channel: no socket is
    // left out, because no browser made the change.
    let sent = broadcasts.broadcast_named(yrby_laravel::UPDATE_EVENT);
    assert_eq!(sent.len(), 2);
    assert_eq!(broadcast_update(&sent[0].payload), update);
    for broadcast in &sent {
        assert_eq!(
            broadcast.channels,
            [format!("private-yrby.post.{}.body", post.id)]
        );
        assert_eq!(broadcast.socket, None);
        editor
            .transact_mut()
            .apply_update(Update::decode_v1(&broadcast_update(&broadcast.payload)).unwrap())
            .unwrap();
    }
    assert_eq!(seen.get_string(&editor.transact()), "Reviewed by ops.");

    // And it is the record's document: stored, bound, and what a page
    // opening later loads.
    let stored = post.document("body").y_doc().await.unwrap();
    assert_eq!(
        stored
            .get_or_insert_text("body")
            .get_string(&stored.transact()),
        "Reviewed by ops."
    );
    let document = post.document("body").row().await.unwrap();
    assert_eq!(
        document.expect("bound").key,
        format!("post/{}/body", post.id)
    );
}

#[laravel::test(app = create)]
async fn a_server_edit_that_changes_nothing_stores_and_sends_nothing(_app: Application) {
    let broadcasts = broadcast::fake();
    let post = laravel::model::create!(Post { title: "Notes" })
        .await
        .unwrap();

    let update = post
        .document("body")
        .edit(|doc| {
            doc.get_or_insert_text("body");
        })
        .await
        .unwrap();
    assert_eq!(update, None);
    broadcasts.assert_nothing_broadcasted();
    assert_eq!(tail_rows().await, 0);
    // Reading a document nobody has written gives an empty one.
    assert_eq!(post.document("body").state().await.unwrap(), None);
    let empty = post.document("body").y_doc().await.unwrap();
    assert_eq!(
        empty
            .get_or_insert_text("body")
            .get_string(&empty.transact()),
        ""
    );
}

// Several transactions in one edit go out as one change, deletions included.
#[laravel::test(app = create)]
async fn a_server_edit_made_in_several_steps_is_one_change(_app: Application) {
    let broadcasts = broadcast::fake();
    let post = laravel::model::create!(Post { title: "Notes" })
        .await
        .unwrap();
    post.document("body")
        .edit(|doc| append_text(doc, "draft text"))
        .await
        .unwrap();

    post.document("body")
        .edit(|doc| {
            let body = doc.get_or_insert_text("body");
            body.remove_range(&mut doc.transact_mut(), 0, 6);
            append_text(doc, ", final");
        })
        .await
        .unwrap()
        .expect("a change");

    assert_eq!(
        broadcasts.broadcast_named(yrby_laravel::UPDATE_EVENT).len(),
        2
    );
    let state = post.document("body").state().await.unwrap().unwrap();
    assert_eq!(text_of(&state), "text, final");
}

// A server edit follows the model's declaration, as a browser's change does.
#[laravel::test(app = create)]
async fn a_server_edit_of_a_document_declared_encrypted_is_stored_encrypted(_app: Application) {
    let _broadcasts = broadcast::fake();
    let note = laravel::model::create!(Note { title: "Private" })
        .await
        .unwrap();
    note.document("body")
        .edit(|doc| append_text(doc, "swordfish"))
        .await
        .unwrap();

    let stored = stored_values().await;
    assert_eq!(stored.len(), 1);
    assert!(stored[0].starts_with(ENCRYPTED) && !contains(&stored[0], "swordfish"));
    let state = note.document("body").state().await.unwrap().unwrap();
    assert_eq!(text_of(&state), "swordfish");
}

// As `collaborative_document(:body).append(update)` does in Rails.
#[laravel::test(app = create)]
async fn append_stores_a_change_without_telling_anyone(_app: Application) {
    let broadcasts = broadcast::fake();
    let post = laravel::model::create!(Post { title: "Notes" })
        .await
        .unwrap();
    for update in updates(&["imported ", "text"]) {
        post.document("body").append(&update).await.unwrap();
    }
    broadcasts.assert_nothing_broadcasted();
    let state = post.document("body").state().await.unwrap().unwrap();
    assert_eq!(text_of(&state), "imported text");
    assert!(post.document("body").row().await.unwrap().is_some());
}

// As `Y::Tiptap.new(post.collaborative_document(:body).y_doc).to_html` does
// in Rails.
#[laravel::test(app = create)]
async fn a_stored_document_reads_as_html_and_as_text(_app: Application) {
    let post = laravel::model::create!(Post { title: "Notes" })
        .await
        .unwrap();
    let tiptap = ProseMirror::tiptap();

    // Nobody has written in it yet.
    let empty = post.document("body").y_doc().await.unwrap();
    assert_eq!(tiptap.to_html(&empty), None);
    assert_eq!(tiptap.to_text(&empty), None);

    // What a Tiptap editor stores: a heading, a paragraph with a bold run,
    // a task list, and a node of the app's own.
    post.document("body")
        .edit(|doc| {
            let body = doc.get_or_insert_xml_fragment("default");
            let mut txn = doc.transact_mut();
            let heading = body.push_back(&mut txn, XmlElementPrelim::empty("heading"));
            heading.insert_attribute(&mut txn, "level", 2);
            heading.push_back(&mut txn, XmlTextPrelim::new("Plan"));

            let paragraph = body.push_back(&mut txn, XmlElementPrelim::empty("paragraph"));
            let text = paragraph.push_back(&mut txn, XmlTextPrelim::new(""));
            text.insert(&mut txn, 0, "Ship it <soon> & ");
            let bold = yrs::types::Attrs::from([("bold".into(), yrs::Any::Bool(true))]);
            text.insert_with_attributes(&mut txn, 17, "safely", bold);

            let list = body.push_back(&mut txn, XmlElementPrelim::empty("taskList"));
            let item = list.push_back(&mut txn, XmlElementPrelim::empty("taskItem"));
            item.insert_attribute(&mut txn, "checked", true);
            let task = item.push_back(&mut txn, XmlElementPrelim::empty("paragraph"));
            task.push_back(&mut txn, XmlTextPrelim::new("Write the tests"));

            let callout = body.push_back(&mut txn, XmlElementPrelim::empty("callout"));
            callout.insert_attribute(&mut txn, "kind", "warning");
            let inside = callout.push_back(&mut txn, XmlElementPrelim::empty("paragraph"));
            inside.push_back(&mut txn, XmlTextPrelim::new("Mind the gap"));
        })
        .await
        .unwrap()
        .expect("a change");

    let doc = post.document("body").y_doc().await.unwrap();
    let task = concat!(
        r#"<ul data-type="taskList"><li data-checked="true" data-type="taskItem">"#,
        r#"<label><input type="checkbox" checked="checked"><span></span></label>"#,
        "<div><p>Write the tests</p></div></li></ul>",
    );
    assert_eq!(
        tiptap.to_html(&doc).unwrap(),
        format!(
            "<h2>Plan</h2><p>Ship it &lt;soon&gt; &amp; <strong>safely</strong></p>{task}<p>Mind the gap</p>"
        )
    );
    assert_eq!(
        tiptap.to_text(&doc).unwrap(),
        "Plan\nShip it <soon> & safely\nWrite the tests\nMind the gap"
    );

    // The app's own node has no markup until a rule gives it some.
    assert_eq!(tiptap.unknown_types(&doc), ["callout"]);
    let with_callout = ProseMirror::tiptap().node("callout", Content::Blocks, |node| {
        format!(
            r#"<aside class="callout--{}">{}</aside>"#,
            escape_attr(&node.text("kind").unwrap_or_default()),
            node.content
        )
    });
    assert!(with_callout.unknown_types(&doc).is_empty());
    assert!(
        with_callout
            .to_html(&doc)
            .unwrap()
            .ends_with(r#"<aside class="callout--warning"><p>Mind the gap</p></aside>"#)
    );

    // A renderer for the other kind of editor says so instead of guessing.
    assert_eq!(Lexical::new().to_html_in(&doc, "default"), None);
}

#[laravel::test(app = create)]
async fn a_document_declared_encrypted_reads_the_same_way(_app: Application) {
    let note = laravel::model::create!(Note { title: "Private" })
        .await
        .unwrap();

    note.document("body")
        .edit(|doc| {
            let body = doc.get_or_insert_xml_fragment("default");
            let mut txn = doc.transact_mut();
            let paragraph = body.push_back(&mut txn, XmlElementPrelim::empty("paragraph"));
            paragraph.push_back(&mut txn, XmlTextPrelim::new("For your eyes only"));
        })
        .await
        .unwrap()
        .expect("a change");

    let doc = note.document("body").y_doc().await.unwrap();
    assert_eq!(
        ProseMirror::tiptap().to_html(&doc).unwrap(),
        "<p>For your eyes only</p>"
    );
}

// As `post.collaborative_document(:body)` in Rails: the document hangs off
// the record, the way `Post::search` hangs off a searchable model.
#[laravel::test(app = create)]
async fn a_record_hands_out_its_documents(_app: Application) {
    let broadcasts = broadcast::fake();
    let post = laravel::model::create!(Post { title: "Notes" })
        .await
        .unwrap();
    let body = post.document("body");
    assert_eq!(body.key(), format!("post/{}/body", post.id));
    assert_eq!(body.channel(), format!("yrby.post.{}.body", post.id));

    // Nothing is stored until something is written.
    assert_eq!(body.state().await.unwrap(), None);
    assert_eq!(body.row().await.unwrap(), None);
    assert_eq!(body.to_html(&ProseMirror::tiptap()).await.unwrap(), None);

    let update = body
        .edit(|doc| {
            let fragment = doc.get_or_insert_xml_fragment("default");
            let mut txn = doc.transact_mut();
            let paragraph = fragment.push_back(&mut txn, XmlElementPrelim::empty("paragraph"));
            paragraph.push_back(&mut txn, XmlTextPrelim::new("Hello"));
        })
        .await
        .unwrap()
        .expect("a change");

    // Stored, bound to the record, and sent to the open editors.
    let sent = broadcasts.broadcast_named(yrby_laravel::UPDATE_EVENT);
    assert_eq!(sent.len(), 1);
    assert_eq!(broadcast_update(&sent[0].payload), update);
    let row = body.row().await.unwrap().expect("bound");
    assert_eq!(row.record_type.as_deref(), Some("post"));
    assert_eq!(row.record_id, Some(post.id));

    // It reads back as a document, as HTML and as text.
    let tiptap = ProseMirror::tiptap();
    assert_eq!(
        body.to_html(&tiptap).await.unwrap().as_deref(),
        Some("<p>Hello</p>")
    );
    assert_eq!(
        body.to_text(&tiptap).await.unwrap().as_deref(),
        Some("Hello")
    );
    assert_eq!(body.to_html(&Lexical::new()).await.unwrap(), None);
    let doc = body.y_doc().await.unwrap();
    assert_eq!(tiptap.to_html(&doc).as_deref(), Some("<p>Hello</p>"));

    // `append` saves without telling anyone.
    let notes = post.document("notes");
    for update in updates(&["imported ", "text"]) {
        notes.append(&update).await.unwrap();
    }
    assert_eq!(
        broadcasts.broadcast_named(yrby_laravel::UPDATE_EVENT).len(),
        1
    );
    assert_eq!(
        text_of(&notes.state().await.unwrap().unwrap()),
        "imported text"
    );

    body.forget().await.unwrap();
    assert_eq!(body.state().await.unwrap(), None);
    assert_eq!(body.row().await.unwrap(), None);
}

#[laravel::test(app = create)]
async fn a_model_that_lists_its_documents_has_only_those(_app: Application) {
    let note = laravel::model::create!(Note { title: "Private" })
        .await
        .unwrap();

    // `Note` declares `body`. A typo is an error, not a second document.
    let typo = note.document("bdoy");
    let error = typo.edit(|_| {}).await.unwrap_err().to_string();
    assert!(
        error.contains(r#""bdoy" isn't a document of `note`"#),
        "{error}"
    );
    assert!(error.contains("declares: body"), "{error}");
    assert!(typo.state().await.is_err());
    assert!(typo.y_doc().await.is_err());
    assert!(typo.append(&[0, 0]).await.is_err());
    assert!(typo.forget().await.is_err());

    // The declared one works, and is stored encrypted, as declared.
    note.document("body")
        .edit(|doc| append_text(doc, "secret"))
        .await
        .unwrap()
        .expect("a change");
    let stored = db::table("y_document_updates")
        .pluck::<Vec<u8>>("payload")
        .await
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert!(stored[0].starts_with(ENCRYPTED) && !contains(&stored[0], "secret"));

    // A model with an empty `impl Collaborative` takes any name.
    let post = laravel::model::create!(Post { title: "Notes" })
        .await
        .unwrap();
    post.document("anything")
        .edit(|doc| append_text(doc, "fine"))
        .await
        .unwrap()
        .expect("a change");
}

#[laravel::test(app = create)]
async fn a_document_with_a_key_of_its_own_needs_no_record(_app: Application) {
    let pad = yrby_laravel::document("pad");
    assert_eq!(pad.key(), "pad");
    assert_eq!(pad.channel(), "yrby.pad");
    assert_eq!(pad.row().await.unwrap(), None);

    pad.edit(|doc| append_text(doc, "shared"))
        .await
        .unwrap()
        .expect("a change");

    let doc = pad.y_doc().await.unwrap();
    assert_eq!(
        doc.get_or_insert_text("body").get_string(&doc.transact()),
        "shared"
    );
    let row = pad.row().await.unwrap().expect("stored");
    assert_eq!(row.key, "pad");
    assert_eq!(row.record_type, None);

    pad.forget().await.unwrap();
    assert_eq!(pad.state().await.unwrap(), None);
}
