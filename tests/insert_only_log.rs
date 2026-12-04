//! The insert-only log on Postgres (`yrby_laravel::insert_only_log`).
//!
//! These tests need transactions that really commit, on connections of
//! their own, so they don't use `refresh_database`, which runs a test in one
//! transaction that never commits. Each test creates a database, migrates
//! it, and drops it. They are skipped unless `YRBY_TEST_DATABASE_URL` names
//! a Postgres server whose user may create databases.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use laravel::container::Registrar;
use laravel::db::sqlx::AssertSqlSafe;
use laravel::db::{self, AnyTransaction};
use laravel::foundation::ServiceProvider;
use laravel::testing::prelude::*;
use yrby_core::store::DocumentStore;
use yrby_laravel::insert_only_log::{self, NotReadCommitted, OtherCluster};
use yrby_laravel::{DatabaseStore, YrbyServiceProvider};
use yrs::updates::decoder::Decode;
use yrs::{Doc, GetString, StateVector, Text, Transact, Update};

/// The app's migration that installs the log.
struct InsertOnlyLog;

impl ServiceProvider for InsertOnlyLog {
    fn register(&self, app: &mut Registrar) {
        app.migrations()
            .add(laravel::db::migrations!("tests/log_migrations"));
    }
}

/// The Postgres server to test on, if there is one.
fn server() -> Option<String> {
    std::env::var("YRBY_TEST_DATABASE_URL")
        .ok()
        .filter(|url| url.starts_with("postgres"))
}

/// An app on the database at `url`, which nothing refreshes.
fn app_on(url: &str, log: bool) -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("QUEUE_CONNECTION", "sync"),
            ("BROADCAST_CONNECTION", "discard"),
            ("DB_CONNECTION", "postgres"),
            ("DB_MAX_CONNECTIONS", "20"),
            ("DATABASE_URL", url),
        ])
        .with_providers(move |providers| {
            providers.add(YrbyServiceProvider);
            if log {
                providers.add(InsertOnlyLog);
            }
        })
        .create()
}

/// Run `test` in an app with a migrated database of its own, called after
/// `name`. A database a failed run left behind is replaced.
async fn on_a_database(name: &str, log: bool, test: impl AsyncFnOnce()) {
    let Some(url) = server() else {
        eprintln!("skipped: set YRBY_TEST_DATABASE_URL to a postgres:// URL");
        return;
    };
    let database = format!("yrby_laravel_log_{name}");
    let (server, _) = url.rsplit_once('/').expect("a database in the URL");
    // Databases are created from the server's own, as Laravel does it.
    let admin = app_on(&format!("{server}/postgres"), false);
    let run = async |statement: String| {
        admin
            .scope(async || {
                db::default_connection()
                    .unwrap()
                    .query(AssertSqlSafe(statement))
                    .statement()
                    .await
                    .unwrap();
            })
            .await;
    };
    run(format!("DROP DATABASE IF EXISTS {database} WITH (FORCE)")).await;
    run(format!("CREATE DATABASE {database}")).await;
    let app = app_on(&format!("{server}/{database}"), log);
    app.scope(async || {
        app.command("migrate --force").await.assert_successful();
        test().await;
    })
    .await;
    run(format!("DROP DATABASE IF EXISTS {database} WITH (FORCE)")).await;
}

/// Run `test` on a database with the insert-only log installed.
async fn on_the_log(name: &str, test: impl AsyncFnOnce()) {
    on_a_database(name, true, test).await;
}

/// A store that compacts and rotates only when told to.
fn manual() -> DatabaseStore {
    DatabaseStore::default()
        .compact_every(1_000_000)
        .rotate_log_every(0)
}

/// A small seeded generator, so a test's choices repeat.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % u64::from(limit)) as u32
    }
}

/// A typing session from one client: its updates, and the text it ends with.
fn typing(edits: usize, seed: u64) -> (Vec<Vec<u8>>, String) {
    let mut random = Random(seed);
    let doc = Doc::new();
    let body = doc.get_or_insert_text("body");
    let updates = (0..edits)
        .map(|_| {
            let mut txn = doc.transact_mut();
            let len = body.len(&txn);
            if random.below(5) == 0 && len > 3 {
                body.remove_range(&mut txn, random.below(len - 2), 1);
            } else {
                let at = random.below(len + 1);
                body.insert(
                    &mut txn,
                    at,
                    ["a", "bc", "d", "e"][random.below(4) as usize],
                );
            }
            txn.encode_update_v1()
        })
        .collect();
    (updates, body.get_string(&doc.transact()))
}

/// The sum of a state vector's clocks.
fn clocks(state_vector: &[u8]) -> u64 {
    StateVector::decode_v1(state_vector)
        .unwrap()
        .iter()
        .map(|(_, clock)| u64::from(*clock))
        .sum()
}

/// How many clocks an update holds, gaps or not.
fn held(update: &[u8]) -> u64 {
    Update::decode_v1(update)
        .unwrap()
        .insertions(true)
        .iter()
        .flat_map(|(_, ranges)| ranges.iter())
        .map(|range| u64::from(range.end - range.start))
        .sum()
}

/// The text of `name` in a document built from `update`.
fn text_in(update: &[u8], name: &str) -> String {
    let doc = Doc::new();
    let text = doc.get_or_insert_text(name);
    doc.transact_mut()
        .apply_update(Update::decode_v1(update).unwrap())
        .unwrap();
    text.get_string(&doc.transact())
}

fn text_of(update: &[u8]) -> String {
    text_in(update, "body")
}

async fn loaded(store: &DatabaseStore, key: &str) -> String {
    text_of(&store.load(key).await.unwrap().unwrap())
}

async fn number(sql: &'static str) -> i64 {
    db::default_connection()
        .unwrap()
        .query(sql)
        .scalar::<i64>()
        .await
        .unwrap()
        .unwrap()
}

/// Every row in the log, folded or not.
async fn stored_rows() -> i64 {
    number("SELECT count(*) FROM y_document_updates").await
}

async fn current_slot() -> i64 {
    number("SELECT slot::bigint FROM y_document_updates_slot").await
}

async fn partition_rows(slot: i64) -> i64 {
    match slot {
        0 => number("SELECT count(*) FROM y_document_updates_0").await,
        _ => number("SELECT count(*) FROM y_document_updates_1").await,
    }
}

async fn document_id(key: &str) -> i64 {
    db::query!("SELECT id FROM y_documents WHERE key = {key}")
        .scalar::<i64>()
        .await
        .unwrap()
        .unwrap()
}

/// The rows of a document that its snapshot hasn't folded, read here
/// without the store.
async fn tail(key: &str) -> Vec<Vec<u8>> {
    db::query!(
        "SELECT u.payload FROM y_document_updates u JOIN y_documents d ON d.id = u.document_id \
         WHERE d.key = {key} AND (d.folded IS NULL OR NOT pg_visible_in_snapshot(u.txid, d.folded)) \
         ORDER BY u.id"
    )
    .select_as::<Vec<u8>>()
    .await
    .unwrap()
}

async fn folded(key: &str) -> Option<String> {
    db::query!("SELECT folded::text FROM y_documents WHERE key = {key}")
        .scalar::<Option<String>>()
        .await
        .unwrap()
        .flatten()
}

/// Append a row to a document through an open transaction, as a slow
/// request would.
async fn insert_through(transaction: &mut AnyTransaction<'_>, document: i64, payload: &[u8]) {
    db::query!(
        transaction,
        "INSERT INTO y_document_updates (document_id, payload, created_at) \
         VALUES ({document}, {payload}, now())"
    )
    .insert()
    .await
    .unwrap();
}

/// Commit a transaction of its own on another connection, so the snapshots
/// taken from now on end after it.
async fn another_transaction_commits() {
    db::default_connection()
        .unwrap()
        .outside_transaction()
        .query("SELECT pg_current_xact_id()::text")
        .scalar::<String>()
        .await
        .unwrap();
}

#[laravel::test]
async fn the_store_finds_the_log_once_the_apps_migration_has_run() {
    on_the_log("found", async || {
        assert!(manual().insert_only_log().await.unwrap());
    })
    .await;
    on_a_database("not_found", false, async || {
        assert!(!manual().insert_only_log().await.unwrap());
        assert!(!manual().rotate_log().await.unwrap(), "nothing to rotate");
    })
    .await;
}

#[laravel::test]
async fn compaction_folds_without_deleting() {
    on_the_log("folds", async || {
        let store = manual();
        let (updates, expected) = typing(20, 2);
        for update in &updates {
            store.append("doc", update).await.unwrap();
        }
        store.compact(document_id("doc").await).await.unwrap();

        assert_eq!(stored_rows().await, 20, "nothing deleted");
        assert!(tail("doc").await.is_empty(), "every row folded");
        assert_eq!(loaded(&store, "doc").await, expected);
        assert!(folded("doc").await.is_some());
    })
    .await;
}

// The race that rules out a high-water id: a row gets its id before its
// transaction commits, so a compaction can see later ids first. The row
// isn't in the snapshot the compaction records, so it stays in the tail.
// The compaction doesn't wait for the open append either (FOR NO KEY
// UPDATE).
#[laravel::test]
async fn a_row_committing_after_a_compaction_stays_in_the_tail() {
    on_the_log("late_commit", async || {
        let store = manual();
        let fast = Doc::new();
        let late = Doc::new();
        let edits: Vec<Vec<u8>> = (0..5)
            .map(|at| {
                let body = fast.get_or_insert_text("body");
                let mut txn = fast.transact_mut();
                body.insert(&mut txn, at, "a");
                txn.encode_update_v1()
            })
            .collect();
        let late_edit = {
            let other = late.get_or_insert_text("other");
            let mut txn = late.transact_mut();
            other.insert(&mut txn, 0, "late");
            txn.encode_update_v1()
        };
        store.append("doc", &edits[0]).await.unwrap();
        let id = document_id("doc").await;

        let mut slow = db::begin().await.unwrap();
        insert_through(&mut slow, id, &late_edit).await;
        for edit in &edits[1..] {
            store.append("doc", edit).await.unwrap();
        }
        let compacted = tokio::time::timeout(Duration::from_secs(5), store.compact(id)).await;
        slow.commit().await.unwrap();
        compacted
            .expect("the compaction waited for the open append")
            .unwrap();

        assert_eq!(tail("doc").await, [late_edit], "only the late row is left");
        store.compact(id).await.unwrap();
        assert!(tail("doc").await.is_empty());
        let state = store.load("doc").await.unwrap().unwrap();
        assert_eq!(
            [text_of(&state), text_in(&state, "other")],
            ["aaaaa", "late"]
        );
    })
    .await;
}

// A row appended after a compaction inside the same transaction carries the
// compaction's own transaction id, which Postgres reads as visible in its
// own snapshot once a later transaction has committed. The recorded
// snapshot must still leave it unfolded.
#[laravel::test]
async fn a_row_appended_after_compaction_in_the_same_transaction_stays_in_the_tail() {
    on_the_log("same_transaction", async || {
        let store = manual();
        let (updates, expected) = typing(3, 14);
        store.append("doc", &updates[0]).await.unwrap();
        let id = document_id("doc").await;

        db::transaction(async |_| {
            store.append("doc", &updates[1]).await.unwrap();
            another_transaction_commits().await;
            store.compact(id).await.unwrap();
            store.append("doc", &updates[2]).await.unwrap();
            Ok(())
        })
        .await
        .unwrap();

        assert!(
            tail("doc").await.contains(&updates[2]),
            "the late row is in the tail"
        );
        assert_eq!(loaded(&store, "doc").await, expected);
        store.compact(id).await.unwrap();
        for _ in 0..2 {
            assert!(store.rotate_log().await.unwrap());
        }
        assert_eq!(loaded(&store, "doc").await, expected);
    })
    .await;
}

// A writer still inserting into the older partition when a rotation starts:
// the rotation waits for it, so the copy sees its row.
#[laravel::test]
async fn rotation_waits_for_writers_in_the_older_partition() {
    on_the_log("waits_for_writers", async || {
        let store = manual().rotate_lock_timeout(Duration::from_secs(5));
        let (updates, expected) = typing(2, 10);
        store.append("doc", &updates[0]).await.unwrap();
        let id = document_id("doc").await;
        let mut slow = db::begin().await.unwrap();
        insert_through(&mut slow, id, &updates[1]).await;

        // Now the slow row's partition is the older one.
        assert!(
            store.rotate_log().await.unwrap(),
            "the older partition was empty"
        );
        let rotation = store.rotate_log();
        tokio::pin!(rotation);
        let waited = tokio::time::timeout(Duration::from_millis(300), &mut rotation).await;
        assert!(waited.is_err(), "the rotation didn't wait for the writer");
        slow.commit().await.unwrap();

        assert!(rotation.await.unwrap());
        assert_eq!(stored_rows().await, 2);
        assert_eq!(loaded(&store, "doc").await, expected);
    })
    .await;
}

// A rotation keeps what isn't folded yet and drops what is.
#[laravel::test]
async fn rotation_carries_unfolded_rows_and_truncates_the_rest() {
    on_the_log("carries", async || {
        let store = manual();
        let (updates, expected) = typing(30, 4);
        for update in &updates[..20] {
            store.append("doc", update).await.unwrap();
        }
        store.compact(document_id("doc").await).await.unwrap();
        for update in &updates[20..] {
            store.append("doc", update).await.unwrap();
        }
        store.append("gone", &updates[0]).await.unwrap();
        store.delete("gone").await.unwrap();

        assert!(
            store.rotate_log().await.unwrap(),
            "the first rotation empties the unused partition"
        );
        assert_eq!(stored_rows().await, 30);
        assert!(store.rotate_log().await.unwrap());

        assert_eq!(
            stored_rows().await,
            10,
            "only the unfolded rows were carried"
        );
        assert_eq!(tail("doc").await.len(), 10);
        assert_eq!(loaded(&store, "doc").await, expected);
    })
    .await;
}

#[laravel::test]
async fn new_rows_go_to_the_current_partition() {
    on_the_log("current_partition", async || {
        let store = manual();
        let slot = current_slot().await;
        let (updates, _) = typing(2, 1);
        store.append("doc", &updates[0]).await.unwrap();
        assert_eq!(
            [partition_rows(slot).await, partition_rows(1 - slot).await],
            [1, 0]
        );

        assert!(store.rotate_log().await.unwrap());
        store.append("doc", &updates[1]).await.unwrap();
        assert_eq!(
            [partition_rows(slot).await, partition_rows(1 - slot).await],
            [1, 1],
            "the new row went to the other partition"
        );
    })
    .await;
}

#[laravel::test]
async fn rotation_waits_for_no_transaction() {
    on_the_log("no_transaction", async || {
        let store = manual();
        let slot = current_slot().await;
        db::transaction(async |_| {
            assert!(!store.rotate_log().await.unwrap());
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(current_slot().await, slot);
        assert!(store.rotate_log().await.unwrap());
    })
    .await;
}

#[laravel::test]
async fn rotation_gives_up_when_the_older_partition_is_busy() {
    on_the_log("busy", async || {
        let store = manual();
        let slot = current_slot().await;
        let mut holder = db::begin().await.unwrap();
        let lock = match 1 - slot {
            0 => "LOCK TABLE y_document_updates_0 IN ACCESS SHARE MODE",
            _ => "LOCK TABLE y_document_updates_1 IN ACCESS SHARE MODE",
        };
        holder.query(lock).statement().await.unwrap();

        assert!(
            !store.rotate_log().await.unwrap(),
            "gave up after the lock timeout"
        );
        assert_eq!(current_slot().await, slot);
        holder.rollback().await.unwrap();

        assert!(store.rotate_log().await.unwrap());
    })
    .await;
}

#[laravel::test]
async fn append_rotates_on_one_append_in_rotate_log_every() {
    on_the_log("rotates_on_append", async || {
        let store = manual().rotate_log_every(1);
        let slot = current_slot().await;
        let (updates, expected) = typing(3, 5);
        for update in &updates {
            store.append("doc", update).await.unwrap();
        }

        assert_ne!(current_slot().await, slot, "three rotations");
        assert_eq!(
            [partition_rows(slot).await, partition_rows(1 - slot).await],
            [3, 0],
            "the last rotation carried every row"
        );
        assert_eq!(loaded(&store, "doc").await, expected);

        // Inside a transaction an append leaves the log alone.
        let slot = current_slot().await;
        let (more, _) = typing(1, 6);
        db::transaction(async |_| {
            store.append("doc", &more[0]).await.unwrap();
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(current_slot().await, slot);
    })
    .await;
}

// A gap is folded into the snapshot like anything else. A rotation drops
// the folded row, and the gap heals when the missing update arrives.
#[laravel::test]
async fn a_gap_folds_into_state_survives_rotation_and_heals() {
    on_the_log("gap", async || {
        let store = manual();
        let doc = Doc::new();
        let body = doc.get_or_insert_text("body");
        let mut changes = ["a", "b"].iter().map(|part| {
            let mut txn = doc.transact_mut();
            let len = body.len(&txn);
            body.insert(&mut txn, len, part);
            txn.encode_update_v1()
        });
        let (first, dependent) = (changes.next().unwrap(), changes.next().unwrap());

        store.append("doc", &dependent).await.unwrap();
        let id = document_id("doc").await;
        store.compact(id).await.unwrap();
        for _ in 0..2 {
            assert!(store.rotate_log().await.unwrap());
        }
        assert_eq!(stored_rows().await, 0);

        store.append("doc", &first).await.unwrap();
        store.compact(id).await.unwrap();
        assert_eq!(loaded(&store, "doc").await, "ab");
    })
    .await;
}

#[laravel::test]
async fn another_cluster_must_be_adopted_before_compaction_or_rotation() {
    on_the_log("other_cluster", async || {
        let store = manual();
        let (updates, expected) = typing(20, 6);
        for update in &updates[..10] {
            store.append("doc", update).await.unwrap();
        }
        let id = document_id("doc").await;
        store.compact(id).await.unwrap();
        for update in &updates[10..] {
            store.append("doc", update).await.unwrap();
        }
        db::query!("UPDATE y_document_updates_slot SET system_identifier = 0")
            .update()
            .await
            .unwrap();

        let refused = store.compact(id).await.unwrap_err();
        assert!(refused.is::<OtherCluster>(), "{refused}");
        let refused = store.rotate_log().await.unwrap_err();
        assert!(refused.is::<OtherCluster>(), "{refused}");
        assert_eq!(loaded(&store, "doc").await, expected);

        db::transaction(async |tx| insert_only_log::adopt(tx).await)
            .await
            .unwrap();
        assert_eq!(folded("doc").await, None);
        store.compact(id).await.unwrap();
        for _ in 0..2 {
            assert!(store.rotate_log().await.unwrap());
        }

        assert_eq!(stored_rows().await, 0);
        assert_eq!(loaded(&store, "doc").await, expected);
    })
    .await;
}

// In another cluster, what the log says is folded is in transaction ids
// that mean nothing there. A row written there could read as folded when no
// snapshot holds it, so until the log is adopted every row is read.
#[laravel::test]
async fn in_another_cluster_every_row_is_read_until_the_log_is_adopted() {
    on_the_log("other_cluster_reads", async || {
        let (updates, expected) = typing(13, 11);
        let before = manual();
        for update in &updates[..6] {
            before.append("doc", update).await.unwrap();
        }
        let id = document_id("doc").await;
        before.compact(id).await.unwrap();

        // As a restore into a new cluster leaves things: a folded snapshot
        // from a cluster whose transaction ids ran far ahead of this one's.
        let foreign = "9000000000:9000000000:";
        db::query!("UPDATE y_documents SET folded = {foreign}::pg_snapshot WHERE id = {id}")
            .update()
            .await
            .unwrap();
        db::query!("UPDATE y_document_updates_slot SET system_identifier = 0")
            .update()
            .await
            .unwrap();

        // A store that starts in the new cluster, and would compact.
        let store = manual().compact_every(4).compact_percent(0);
        for update in &updates[6..12] {
            store.append("doc", update).await.unwrap();
        }
        assert!(
            tail("doc").await.is_empty(),
            "by its ids, every row is folded"
        );
        // A compaction that finds no document has learnt nothing about the
        // cluster.
        store.compact(i64::MAX).await.unwrap();
        let state = store.load("doc").await.unwrap().unwrap();
        assert_eq!(
            text_of(&state),
            text_of(&yrs::merge_updates_v1(&updates[..12]).unwrap())
        );
        let known = store.sync_state("doc").await.unwrap().unwrap();
        let whole = yrs::encode_state_vector_from_update_v1(&state).unwrap();
        assert_eq!(
            StateVector::decode_v1(&known).unwrap(),
            StateVector::decode_v1(&whole).unwrap(),
            "the handshake counts them too"
        );
        assert_eq!(
            folded("doc").await.as_deref(),
            Some(foreign),
            "and no compaction ran"
        );

        db::transaction(async |tx| insert_only_log::adopt(tx).await)
            .await
            .unwrap();
        // The next append is over the threshold, and compacts again.
        store.append("doc", &updates[12]).await.unwrap();
        assert!(folded("doc").await.is_some(), "compaction is back");
        assert_ne!(folded("doc").await.as_deref(), Some(foreign));
        assert!(tail("doc").await.is_empty());
        assert_eq!(loaded(&store, "doc").await, expected);
    })
    .await;
}

// A rotation truncates a partition, which a snapshot taken before it sees as
// empty, while the rows the rotation carried over are too new for it. A
// compaction under such a snapshot would record rows as folded that it never
// read, so it refuses.
#[laravel::test]
async fn compaction_refuses_a_transaction_that_is_not_read_committed() {
    on_the_log("repeatable_read", async || {
        let store = manual();
        let (updates, expected) = typing(4, 15);
        for update in &updates {
            store.append("doc", update).await.unwrap();
        }
        let id = document_id("doc").await;

        let mut transaction = db::begin().await.unwrap();
        transaction
            .query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .statement()
            .await
            .unwrap();
        let refused = transaction
            .scope(async |_| Ok(store.compact(id).await))
            .await
            .unwrap()
            .unwrap_err();
        assert!(refused.is::<NotReadCommitted>(), "{refused}");
        transaction.rollback().await.unwrap();

        assert_eq!(folded("doc").await, None);
        assert_eq!(tail("doc").await.len(), 4);
        store.compact(id).await.unwrap();
        assert_eq!(loaded(&store, "doc").await, expected);
    })
    .await;
}

// The tail a compaction waits for is the unfolded rows: the folded ones
// are still in the table, and counting them would compact on every append.
#[laravel::test]
async fn a_compaction_is_due_by_the_rows_no_snapshot_has_folded() {
    on_the_log("due", async || {
        let store = DatabaseStore::default()
            .compact_every(4)
            .compact_percent(0)
            .rotate_log_every(0);
        let (updates, expected) = typing(11, 16);
        for update in &updates[..4] {
            store.append("doc", update).await.unwrap();
        }
        let first = folded("doc").await.expect("the fourth row compacts");
        assert!(tail("doc").await.is_empty());

        for update in &updates[4..7] {
            store.append("doc", update).await.unwrap();
        }
        assert_eq!(
            folded("doc").await.as_deref(),
            Some(first.as_str()),
            "three unfolded rows wait"
        );
        assert_eq!(tail("doc").await.len(), 3);

        store.append("doc", &updates[7]).await.unwrap();
        assert_ne!(folded("doc").await, Some(first));
        assert!(tail("doc").await.is_empty());
        for update in &updates[8..] {
            store.append("doc", update).await.unwrap();
        }
        assert_eq!(stored_rows().await, 11);
        assert_eq!(loaded(&store, "doc").await, expected);
    })
    .await;
}

// The same for their size: a large row that is folded already doesn't make
// a few keystrokes worth rewriting the snapshot for.
#[laravel::test]
async fn a_large_document_waits_for_its_unfolded_tail_to_reach_a_share_of_it() {
    on_the_log("due_by_size", async || {
        let store = DatabaseStore::default()
            .compact_every(2)
            .compact_percent(10)
            .rotate_log_every(0);
        let doc = Doc::new();
        let body = doc.get_or_insert_text("body");
        let (big, more) = ("x".repeat(50_000), "y".repeat(6_000));
        let changes: Vec<Vec<u8>> = [&big, "a", "b", "c", "d", &more]
            .iter()
            .map(|part| {
                let mut txn = doc.transact_mut();
                let len = body.len(&txn);
                body.insert(&mut txn, len, part);
                txn.encode_update_v1()
            })
            .collect();

        // The first compaction has no snapshot to weigh the tail against.
        store.append("doc", &changes[0]).await.unwrap();
        store.append("doc", &changes[1]).await.unwrap();
        assert!(tail("doc").await.is_empty());

        // Three keystrokes are nothing next to 50 KB, so they wait.
        for change in &changes[2..5] {
            store.append("doc", change).await.unwrap();
        }
        assert_eq!(tail("doc").await.len(), 3);

        // A tenth of the snapshot is worth rewriting it for.
        store.append("doc", &changes[5]).await.unwrap();
        assert!(tail("doc").await.is_empty());
        assert_eq!(stored_rows().await, 6);
        assert_eq!(loaded(&store, "doc").await, format!("{big}abcd{more}"));
    })
    .await;
}

#[laravel::test]
async fn an_encrypted_document_folds_and_rotates_the_same_way() {
    on_the_log("encrypted", async || {
        let store = manual().encrypt(true);
        let (updates, expected) = typing(12, 17);
        for update in &updates[..8] {
            store.append("doc", update).await.unwrap();
        }
        let id = document_id("doc").await;
        store.compact(id).await.unwrap();
        for update in &updates[8..] {
            store.append("doc", update).await.unwrap();
        }
        for _ in 0..2 {
            assert!(store.rotate_log().await.unwrap());
        }

        assert_eq!(stored_rows().await, 4);
        for payload in tail("doc").await {
            assert!(payload.starts_with(b"\0\0YL1"), "stored encrypted");
        }
        assert_eq!(loaded(&store, "doc").await, expected);
        let state_vector = store.sync_state("doc").await.unwrap().unwrap();
        let parts = store
            .sync_diff("doc", &state_vector)
            .await
            .unwrap()
            .unwrap();
        assert!(!parts.is_empty());
    })
    .await;
}

/// The two tables as the catalog describes them.
async fn schema() -> String {
    db::default_connection()
        .unwrap()
        .query(
            "SELECT string_agg(line, E'\\n' ORDER BY line) FROM (
               SELECT 'column ' || c.relname || '.' || a.attname || ' ' || format_type(a.atttypid, a.atttypmod)
                      || CASE WHEN a.attnotnull THEN ' not null' ELSE '' END
                      || coalesce(' default ' || pg_get_expr(d.adbin, d.adrelid), '') AS line
                 FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid
                 LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
                WHERE c.relname IN ('y_documents', 'y_document_updates') AND a.attnum > 0 AND NOT a.attisdropped
               UNION ALL
               SELECT 'index ' || pg_get_indexdef(i.indexrelid) FROM pg_index i JOIN pg_class c ON c.oid = i.indrelid
                WHERE c.relname IN ('y_documents', 'y_document_updates')
               UNION ALL
               SELECT 'constraint ' || c.relname || ' ' || n.conname || ' ' || pg_get_constraintdef(n.oid)
                 FROM pg_constraint n JOIN pg_class c ON c.oid = n.conrelid
                WHERE c.relname IN ('y_documents', 'y_document_updates')
               UNION ALL
               SELECT 'table ' || relname || ' ' || relkind::text FROM pg_class
                WHERE relname LIKE 'y\\_document%' AND relkind IN ('r', 'p')
               UNION ALL
               SELECT 'sequence ' || s.relname || ' owned by ' || t.relname
                 FROM pg_depend p JOIN pg_class s ON s.oid = p.objid AND s.relkind = 'S'
                 JOIN pg_class t ON t.oid = p.refobjid
                WHERE p.deptype = 'a' AND t.relname LIKE 'y\\_document%'
             ) described",
        )
        .scalar::<String>()
        .await
        .unwrap()
        .unwrap()
}

// The way in keeps the rows that are there, and the way back keeps the
// rows no snapshot has folded and leaves the table as the package's own
// migration made it.
#[laravel::test]
async fn installing_and_uninstalling_keep_the_rows_and_the_table() {
    on_a_database("install", false, async || {
        let (updates, expected) = typing(30, 18);
        let plain = manual();
        for update in &updates[..10] {
            plain.append("doc", update).await.unwrap();
        }
        let id = document_id("doc").await;
        plain.compact(id).await.unwrap();
        for update in &updates[10..15] {
            plain.append("doc", update).await.unwrap();
        }
        assert_eq!(
            stored_rows().await,
            5,
            "a plain table deletes what it folds"
        );
        let before = schema().await;

        db::transaction(async |tx| insert_only_log::install(tx).await)
            .await
            .unwrap();
        // The app restarts after a migration: a new store looks again.
        let log = manual();
        assert!(log.insert_only_log().await.unwrap());
        assert_eq!(tail("doc").await.len(), 5);
        for update in &updates[15..25] {
            log.append("doc", update).await.unwrap();
        }
        log.compact(id).await.unwrap();
        for update in &updates[25..] {
            log.append("doc", update).await.unwrap();
        }
        assert_eq!(stored_rows().await, 20);
        assert_eq!(loaded(&log, "doc").await, expected);

        // A process that started before the migration still deletes what
        // it folds, which the log allows.
        let (stale, also) = typing(3, 19);
        for update in &stale {
            plain.append("other", update).await.unwrap();
        }
        plain.compact(document_id("other").await).await.unwrap();
        assert_eq!(loaded(&log, "other").await, also);
        assert_eq!(stored_rows().await, 20);

        db::transaction(async |tx| insert_only_log::uninstall(tx).await)
            .await
            .unwrap();
        let plain = manual();
        assert!(!plain.insert_only_log().await.unwrap());
        assert_eq!(stored_rows().await, 5, "the unfolded rows came back");
        assert_eq!(loaded(&plain, "doc").await, expected);
        assert_eq!(loaded(&plain, "other").await, also);
        assert_eq!(schema().await, before);

        let (more, _) = typing(1, 20);
        plain.append("doc", &more[0]).await.unwrap();
        plain.compact(id).await.unwrap();
        assert_eq!(stored_rows().await, 0);
    })
    .await;
}

#[laravel::test]
async fn the_log_of_another_cluster_is_not_uninstalled() {
    on_the_log("uninstall_other_cluster", async || {
        db::query!("UPDATE y_document_updates_slot SET system_identifier = 0")
            .update()
            .await
            .unwrap();
        let refused = db::transaction(async |tx| insert_only_log::uninstall(tx).await)
            .await
            .unwrap_err();
        assert!(refused.is::<OtherCluster>(), "{refused}");
        assert!(manual().insert_only_log().await.unwrap());
    })
    .await;
}

// An app's own tests use `refresh_database`, which runs a whole test in one
// transaction that never commits. Every row then carries that transaction's
// id, and a compaction never records its own transaction as folded, so the
// tail only grows. Everything still reads, and a rotation carries it all.
#[laravel::test]
async fn in_a_test_that_is_one_transaction_nothing_folds_and_everything_reads() {
    let Some(url) = server() else {
        eprintln!("skipped: set YRBY_TEST_DATABASE_URL to a postgres:// URL");
        return;
    };
    // `refresh_database` works on copies of the database it is given.
    let (server, _) = url.rsplit_once('/').expect("a database in the URL");
    let admin = app_on(&format!("{server}/postgres"), false);
    admin
        .scope(async || {
            let exists = db::query!(
                "SELECT count(*) FROM pg_database WHERE datname = 'yrby_laravel_log_refresh'"
            )
            .scalar::<i64>()
            .await
            .unwrap();
            if exists != Some(1) {
                db::query!("CREATE DATABASE yrby_laravel_log_refresh")
                    .statement()
                    .await
                    .unwrap();
            }
        })
        .await;
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("QUEUE_CONNECTION", "sync"),
            ("BROADCAST_CONNECTION", "discard"),
            ("DB_CONNECTION", "postgres"),
        ])
        .with_env("DATABASE_URL", format!("{server}/yrby_laravel_log_refresh"))
        .with_providers(|providers| {
            providers.add(YrbyServiceProvider);
            providers.add(InsertOnlyLog);
        })
        .refresh_database()
        .create();
    app.scope(async || {
        let store = DatabaseStore::default()
            .compact_every(4)
            .compact_percent(0)
            .rotate_log_every(0);
        assert!(store.insert_only_log().await.unwrap());
        let (updates, expected) = typing(12, 21);
        for update in &updates {
            store.append("doc", update).await.unwrap();
        }

        assert!(folded("doc").await.is_some(), "compactions ran");
        assert_eq!(tail("doc").await.len(), 12, "and folded nothing");
        assert_eq!(loaded(&store, "doc").await, expected);
        for _ in 0..2 {
            assert!(store.rotate_log().await.unwrap());
        }
        assert_eq!(stored_rows().await, 12);
        assert_eq!(loaded(&store, "doc").await, expected);
    })
    .await;
}

// A compaction doesn't wait for an append that is still open, so it can fold
// a later change of a client's while an earlier one hasn't committed. The
// snapshot then has a hole, and its state vector stops there. Until the next
// compaction, the handshake says less than is stored (a client then sends
// something twice). It must never say more.
#[laravel::test]
async fn a_compaction_past_an_open_append_never_overstates_the_handshake() {
    on_the_log("handshake", async || {
        let store = manual();
        let doc = Doc::new();
        let body = doc.get_or_insert_text("body");
        let changes: Vec<Vec<u8>> = ["one ", "two ", "three"]
            .iter()
            .map(|part| {
                let mut txn = doc.transact_mut();
                let len = body.len(&txn);
                body.insert(&mut txn, len, part);
                txn.encode_update_v1()
            })
            .collect();
        store.append("doc", &changes[0]).await.unwrap();
        let id = document_id("doc").await;
        store.compact(id).await.unwrap();

        let mut slow = db::begin().await.unwrap();
        insert_through(&mut slow, id, &changes[1]).await;
        store.append("doc", &changes[2]).await.unwrap();
        let compacted = tokio::time::timeout(Duration::from_secs(5), store.compact(id)).await;
        slow.commit().await.unwrap();
        compacted
            .expect("the compaction waited for the open append")
            .unwrap();

        let state = store.load("doc").await.unwrap().unwrap();
        assert_eq!(text_of(&state), "one two three");
        let whole = clocks(&yrs::encode_state_vector_from_update_v1(&state).unwrap());
        let claimed = clocks(&store.sync_state("doc").await.unwrap().unwrap());
        assert!(claimed <= whole, "{claimed} claimed of {whole}");

        store.compact(id).await.unwrap();
        let claimed = clocks(&store.sync_state("doc").await.unwrap().unwrap());
        assert_eq!(claimed, whole, "the next compaction closes the hole");
    })
    .await;
}

#[laravel::test]
async fn concurrent_writers_compactions_rotations_and_reads_converge() {
    on_the_log("concurrent", async || {
        let store = manual().rotate_lock_timeout(Duration::from_millis(20));
        let (updates, expected) = typing(400, 7);
        // Some updates twice, and all of them out of order.
        let mut random = Random(8);
        let mut order = updates.clone();
        for _ in 0..40 {
            order.push(updates[random.below(400) as usize].clone());
        }
        for at in (1..order.len()).rev() {
            order.swap(at, random.below(at as u32 + 1) as usize);
        }
        store.append("doc", &order[0]).await.unwrap();
        let id = document_id("doc").await;
        let order = Arc::new(order);
        let writing = Arc::new(AtomicBool::new(true));
        let rotations = Arc::new(AtomicU64::new(0));
        let compactions = Arc::new(AtomicU64::new(0));
        let lost = Arc::new(AtomicU64::new(0));
        let overstated = Arc::new(AtomicU64::new(0));

        let writers: Vec<_> = (0..6)
            .map(|writer| {
                let (store, order) = (store.clone(), order.clone());
                laravel::task::spawn(async move {
                    for (at, update) in order.iter().enumerate().skip(1) {
                        if at % 6 != writer {
                            continue;
                        }
                        // Two of the writers are slow to commit, so
                        // compactions run while their rows are still open
                        // and later ones have committed.
                        if writer % 3 == 0 {
                            db::transaction(async |_| {
                                store.append("doc", update).await.unwrap();
                                tokio::time::sleep(Duration::from_millis(2)).await;
                                Ok(())
                            })
                            .await
                            .unwrap();
                        } else {
                            store.append("doc", update).await.unwrap();
                        }
                    }
                })
            })
            .collect();
        let compactor = {
            let (store, writing, compactions) =
                (store.clone(), writing.clone(), compactions.clone());
            laravel::task::spawn(async move {
                while writing.load(Ordering::Acquire) {
                    store.compact(id).await.unwrap();
                    // Mostly back to back, to catch appends mid-commit. Now
                    // and then a pause, long enough for two rotations to
                    // find unfolded rows in the partition they empty.
                    if compactions.fetch_add(1, Ordering::AcqRel) % 4 == 3 {
                        tokio::time::sleep(Duration::from_millis(8)).await;
                    }
                }
            })
        };
        let rotator = {
            let (store, writing, rotations) = (store.clone(), writing.clone(), rotations.clone());
            laravel::task::spawn(async move {
                while writing.load(Ordering::Acquire) {
                    if store.rotate_log().await.unwrap() {
                        rotations.fetch_add(1, Ordering::AcqRel);
                    }
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
        };
        // A read never holds less than the one before it, and the handshake
        // never claims more than is stored. (What the handshake claims can
        // dip: see `a_compaction_past_an_open_append_never_overstates_the_handshake`.)
        let reader = {
            let (store, writing) = (store.clone(), writing.clone());
            let (lost, overstated) = (lost.clone(), overstated.clone());
            laravel::task::spawn(async move {
                let mut before = 0;
                while writing.load(Ordering::Acquire) {
                    let claimed = clocks(&store.sync_state("doc").await.unwrap().unwrap());
                    let state = store.load("doc").await.unwrap().unwrap();
                    let whole = yrs::encode_state_vector_from_update_v1(&state).unwrap();
                    if claimed > clocks(&whole) {
                        overstated.fetch_add(1, Ordering::AcqRel);
                    }
                    let held = held(&state);
                    if held < before {
                        lost.fetch_add(1, Ordering::AcqRel);
                    }
                    before = held;
                }
            })
        };
        for writer in writers {
            writer.await.unwrap();
        }
        writing.store(false, Ordering::Release);
        for task in [compactor, rotator, reader] {
            task.await.unwrap();
        }
        store.compact(id).await.unwrap();
        for _ in 0..2 {
            assert!(store.rotate_log().await.unwrap());
        }

        assert!(rotations.load(Ordering::Acquire) > 0, "no rotation ran");
        assert!(compactions.load(Ordering::Acquire) > 0, "no compaction ran");
        assert_eq!(
            stored_rows().await,
            0,
            "two rotations after the last compaction leave nothing"
        );
        assert_eq!(
            lost.load(Ordering::Acquire),
            0,
            "a read held less than the one before it"
        );
        assert_eq!(
            overstated.load(Ordering::Acquire),
            0,
            "the handshake claimed more than was stored"
        );
        assert_eq!(loaded(&store, "doc").await, expected);
    })
    .await;
}
