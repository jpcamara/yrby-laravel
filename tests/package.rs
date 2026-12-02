use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use laravel::broadcast;
use laravel::container::{Inject, Registrar};
use laravel::db::{self, col};
use laravel::foundation::{ApplicationBuilder, ServiceProvider};
use laravel::model::model;
use laravel::prelude::*;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use yrby_core::store::DocumentStore;
use yrby_laravel::{Collaborative, DatabaseStore, DocumentOptions, Yrby, YrbyServiceProvider};
use yrs::sync::{Message, SyncMessage};
use yrs::updates::decoder::Decode;
use yrs::updates::encoder::Encode;
use yrs::{Doc, GetString, StateVector, Text, Transact, Update};

/// The app's side of things. yrby-laravel adds no routes: an app owns one
/// per document, decides there who may use it, and hands the request over.
struct Routes;

impl ServiceProvider for Routes {
    fn register(&self, app: &mut Registrar) {
        app.routing().api(|route| {
            route.post("/sync", sync_named);
            route.post("/posts/{post}/body", sync_post);
            route.post("/notes/{note}/body", sync_note);
        });
        app.migrations()
            .add(laravel::db::migrations!("tests/migrations"));
    }
}

/// A document under any key, named in `x-document`. `x-refuse` stands in for
/// an app whose policy says no.
async fn sync_named(yrby: Inject<Yrby>, request: Request) -> laravel::Result<Json<Value>> {
    if request.header("x-refuse").is_some() {
        return Err(laravel::abort(403));
    }
    let key = request.header("x-document").or_abort(400)?.to_string();
    yrby.sync(&key, &request).await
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

async fn sync_note(
    note: Note,
    yrby: Inject<Yrby>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    yrby.sync_for(&note, "body", &request).await
}

/// A record's document, with the post bound from the route.
async fn sync_post(
    post: Post,
    yrby: Inject<Yrby>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    yrby.sync_for(&post, "body", &request).await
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
    app.post("/api/sync")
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
    let step1 = frame(Message::Sync(
        SyncMessage::SyncStep1(StateVector::default()),
    ));
    let replies: Value = message(app, "posts/1/body", json!({ "update": step1 }))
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
    assert_eq!(Yrby::channel("posts/42/body"), "yrby.posts.42.body");
    // Anything else is escaped, so two keys never share a channel.
    assert_eq!(Yrby::channel("a.b"), "yrby.a=2Eb");
    assert_ne!(Yrby::channel("a.b"), Yrby::channel("a/b"));
    assert_eq!(
        Yrby::channel("Admin::Post/7/body"),
        "yrby.Admin=3A=3APost.7.body"
    );
    assert_eq!(Yrby::channel("x=y"), "yrby.x=3Dy");
}

#[laravel::test(app = create)]
async fn open_refuses_a_key_too_long_for_a_channel_name(app: Application) {
    let key = "k".repeat(200);
    open(&app, &key).await.assert_status(500);
}

#[laravel::test(app = create)]
async fn opening_a_records_document_binds_it_to_the_record(app: Application) {
    let yrby = Yrby::new();
    let post = laravel::model::create!(Post { title: "Notes" })
        .await
        .unwrap();
    let route = format!("/api/posts/{}/body", post.id);
    assert_eq!(yrby.document_for(&post, "body").await.unwrap(), None);

    let response = app
        .post(&route)
        .header("content-type", "application/json")
        .body(json!({ "op": "open" }).to_string())
        .await;
    response.assert_ok();
    let opened: Value = response.json();
    // The key is the model's morph name, its id and the attribute.
    assert_eq!(opened["channel"], format!("yrby.post.{}.body", post.id));

    let document = yrby
        .document_for(&post, "body")
        .await
        .unwrap()
        .expect("bound");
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
    let state = yrby
        .state_for(&post, "body")
        .await
        .unwrap()
        .expect("written");
    assert_eq!(text_of(&state), "for this post");

    yrby.forget(&post, "body").await.unwrap();
    assert_eq!(yrby.document_for(&post, "body").await.unwrap(), None);
    assert_eq!(yrby.state_for(&post, "body").await.unwrap(), None);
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

fn create_encrypting() -> Application {
    configure()
        .with_envs([("YRBY_ENCRYPT", "true"), ("YRBY_COMPACT_EVERY", "4")])
        .create()
}

#[laravel::test(app = create_encrypting)]
async fn documents_are_encrypted_at_rest(app: Application) {
    for (id, update) in edits(&["launch ", "codes: ", "swordfish", " and ", "more"])
        .iter()
        .enumerate()
    {
        send(&app, update, id as i64).await;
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
    assert_eq!(loaded(&app).await, "launch codes: swordfish and more");
}

// Encryption is declared per model and attribute, with YRBY_ENCRYPT off.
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
    let yrby = Yrby::new();
    for state in [
        yrby.state_for(&post, "body").await.unwrap().unwrap(),
        yrby.state_for(&note, "body").await.unwrap().unwrap(),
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
