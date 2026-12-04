//! `y_document_updates` as an insert-only log, on PostgreSQL 13 or later:
//! yrby-rails' `yrby:insert_only_log`, for an app whose compactions leave
//! more dead rows than autovacuum clears.
//!
//! The package's own migration creates a plain table, and a compaction
//! deletes the rows it folded. [`install`], called from a migration of the
//! app's, rebuilds the table as two partitions, and from then on nothing is
//! deleted:
//!
//! - Each row records the transaction that wrote it (`txid`).
//! - A compaction merges the snapshot with every row it read, and records
//!   the MVCC snapshot it read them under in `y_documents.folded`. Reads skip
//!   the rows that snapshot saw. A row whose transaction was still open is not
//!   in the snapshot, so it stays in the tail however its id or its commit
//!   fell. That is the race a high-water mark on ids would lose: a row gets
//!   its id before it commits.
//! - A rotation copies the older partition's unfolded rows into the current
//!   one, truncates the older one and makes it the current one. Truncating
//!   leaves no dead rows, so there is nothing for autovacuum to fall behind
//!   on, and a long transaction elsewhere can't make the log grow.
//!
//! Transaction ids belong to one cluster, so the log records the cluster's
//! system identifier. In a cluster with another one (after a dump and
//! restore or a logical replication cutover, for example) compaction and
//! rotation fail with [`OtherCluster`] until [`adopt`] has run. A physical
//! replica or a failover keeps the identifier.
//!
//! [`DatabaseStore`](crate::DatabaseStore) finds out which table it has the
//! first time it is used, and remembers. Without the migration, or on another
//! database, nothing here runs.

use laravel::db::{self, AnyConnection, AnyTransaction, Driver, sqlx};

use crate::Yrby;

/// Compaction or rotation of a log that another cluster wrote. Transaction
/// ids from there mean nothing here: run [`adopt`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OtherCluster;

impl std::fmt::Display for OtherCluster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "yrby-laravel: y_document_updates was written by another PostgreSQL cluster: run \
             yrby_laravel::insert_only_log::adopt",
        )
    }
}

impl std::error::Error for OtherCluster {}

/// Compaction of the log in a transaction that isn't `READ COMMITTED`.
///
/// A rotation truncates a partition, which a snapshot taken earlier sees as
/// empty, while the rows it carried over are too new for that snapshot. A
/// compaction reading under such a snapshot would record rows as folded that
/// it never read. Under `READ COMMITTED` every statement takes its snapshot
/// after its locks, so it sees the log either before a rotation or after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotReadCommitted;

impl std::fmt::Display for NotReadCommitted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "yrby-laravel: the insert-only log is compacted and rotated under READ COMMITTED \
             only, and this transaction has another isolation level",
        )
    }
}

impl std::error::Error for NotReadCommitted {}

/// The rows of the log `u` that their document `d` has not folded into its
/// snapshot. The lower bound on `txid` is a condition of its own so the
/// `(document_id, txid)` index skips folded rows that are waiting for their
/// partition to be truncated.
macro_rules! unfolded {
    () => {
        "u.txid >= coalesce(pg_snapshot_xmin(d.folded), '0'::xid8) \
         AND (d.folded IS NULL OR NOT pg_visible_in_snapshot(u.txid, d.folded))"
    };
}

const TAIL: &str = concat!(
    "SELECT u.payload FROM y_document_updates u JOIN y_documents d ON d.id = u.document_id \
     WHERE u.document_id = $1 AND ",
    unfolded!(),
    " ORDER BY u.id"
);

const TAIL_SIZE: &str = concat!(
    "SELECT count(*), coalesce(sum(length(u.payload)), 0)::bigint \
     FROM y_document_updates u JOIN y_documents d ON d.id = u.document_id \
     WHERE u.document_id = $1 AND ",
    unfolded!()
);

// The rows and the snapshot they were read under come from one statement,
// so the snapshot covers exactly the rows read.
const COMPACTION_ROWS: &str = concat!(
    "SELECT u.id, u.payload, c.snapshot, c.xid \
     FROM (SELECT pg_current_snapshot()::text AS snapshot, pg_current_xact_id()::text AS xid) c, \
          y_document_updates u JOIN y_documents d ON d.id = u.document_id \
     WHERE u.document_id = $1 AND ",
    unfolded!(),
    " ORDER BY u.id"
);

const SAME_CLUSTER: &str = "SELECT s.system_identifier = c.system_identifier \
     FROM y_document_updates_slot s, pg_control_system() c";

const GUARD: &str = "SELECT s.system_identifier = c.system_identifier, \
            current_setting('transaction_isolation') = 'read committed' \
     FROM y_document_updates_slot s, pg_control_system() c";

const INSTALL: &str = "
    ALTER TABLE y_documents ADD COLUMN folded pg_snapshot;

    CREATE TABLE y_document_updates_slot (slot smallint NOT NULL, system_identifier bigint NOT NULL);
    INSERT INTO y_document_updates_slot SELECT 0, system_identifier FROM pg_control_system();
    CREATE FUNCTION y_document_updates_slot() RETURNS smallint LANGUAGE sql STABLE
      AS 'SELECT slot FROM y_document_updates_slot';

    ALTER TABLE y_document_updates RENAME TO y_document_updates_before_log;
    CREATE TABLE y_document_updates (
      id bigint NOT NULL DEFAULT nextval('y_document_updates_id_seq'),
      document_id bigint NOT NULL,
      payload bytea NOT NULL,
      created_at timestamp(6) NOT NULL,
      txid xid8 NOT NULL DEFAULT pg_current_xact_id(),
      slot smallint NOT NULL DEFAULT y_document_updates_slot(),
      CONSTRAINT y_document_updates_document_id_foreign
        FOREIGN KEY (document_id) REFERENCES y_documents (id) ON DELETE CASCADE
    ) PARTITION BY LIST (slot);
    CREATE TABLE y_document_updates_0 PARTITION OF y_document_updates FOR VALUES IN (0);
    CREATE TABLE y_document_updates_1 PARTITION OF y_document_updates FOR VALUES IN (1);
    CREATE INDEX y_document_updates_document_id_txid_index ON y_document_updates (document_id, txid);

    INSERT INTO y_document_updates (id, document_id, payload, created_at)
      SELECT id, document_id, payload, created_at FROM y_document_updates_before_log;
    ALTER SEQUENCE y_document_updates_id_seq OWNED BY y_document_updates.id;
    DROP TABLE y_document_updates_before_log;
";

// The lock comes before the copy, so a change that is being written is
// waited for and copied, and none lands in the log after it.
const UNINSTALL: &str = "
    LOCK TABLE y_document_updates IN ACCESS EXCLUSIVE MODE;
    CREATE TABLE y_document_updates_plain (
      id bigint NOT NULL DEFAULT nextval('y_document_updates_id_seq'),
      document_id bigint NOT NULL,
      payload bytea NOT NULL,
      created_at timestamp(6) NOT NULL,
      CONSTRAINT y_document_updates_document_id_foreign
        FOREIGN KEY (document_id) REFERENCES y_documents (id) ON DELETE CASCADE
    );
    INSERT INTO y_document_updates_plain (id, document_id, payload, created_at)
      SELECT u.id, u.document_id, u.payload, u.created_at
        FROM y_document_updates u JOIN y_documents d ON d.id = u.document_id
       WHERE d.folded IS NULL OR NOT pg_visible_in_snapshot(u.txid, d.folded);
    ALTER SEQUENCE y_document_updates_id_seq OWNED BY y_document_updates_plain.id;
    DROP TABLE y_document_updates;
    ALTER TABLE y_document_updates_plain RENAME TO y_document_updates;
    ALTER TABLE y_document_updates ADD CONSTRAINT y_document_updates_pkey PRIMARY KEY (id);
    CREATE INDEX y_document_updates_document_id_index ON y_document_updates (document_id);
    DROP FUNCTION y_document_updates_slot();
    DROP TABLE y_document_updates_slot;
    ALTER TABLE y_documents DROP COLUMN folded;
";

// The documents first: a compaction holds its document's row and then reads
// the log, so taking the log first could deadlock with one.
const ADOPT: &str = "
    UPDATE y_documents SET folded = NULL WHERE folded IS NOT NULL;
    LOCK TABLE y_document_updates IN ACCESS EXCLUSIVE MODE;
    UPDATE y_document_updates SET txid = pg_current_xact_id();
    UPDATE y_document_updates_slot
       SET system_identifier = (SELECT system_identifier FROM pg_control_system());
";

/// Turn `y_document_updates` into an insert-only log. Call it from a
/// migration of your own, dated after yrby-laravel's
/// (`2026_12_01_000000_create_y_tables`):
///
/// ```ignore
/// // database/migrations/2026_12_10_000000_insert_only_y_document_updates.rs
/// use laravel::db::AnyTransaction;
///
/// pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
///     yrby_laravel::insert_only_log::install(tx).await
/// }
/// ```
///
/// The rows already in the table are kept. On a database other than
/// PostgreSQL it does nothing, so an app that also runs on SQLite can keep
/// the migration. Restart the app afterwards: a running process goes on
/// deleting what it folds until it does, which the log allows.
///
/// # Errors
///
/// Fails on PostgreSQL older than 13, in a transaction that isn't
/// `READ COMMITTED`, and when the log is already installed.
pub async fn install(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if !matches!(tx.driver(), Driver::Postgres) {
        return Ok(());
    }
    let version = tx
        .query("SELECT current_setting('server_version_num')::int")
        .scalar::<i32>()
        .await?
        .unwrap_or(0);
    if version < 130_000 {
        return Err(laravel::Error::msg(
            "yrby-laravel: the insert-only log needs PostgreSQL 13 or later",
        ));
    }
    read_committed(tx).await?;
    tx.query(INSTALL).unprepared().await?;
    Ok(())
}

/// Turn the insert-only log back into the plain table yrby-laravel's
/// migration creates, holding the rows no snapshot has folded yet. For a
/// later migration of your own, like [`install`]. Restart the app
/// afterwards: a process that still expects the log fails until it does.
///
/// # Errors
///
/// Fails with [`OtherCluster`] when another cluster wrote the log (run
/// [`adopt`] first), in a transaction that isn't `READ COMMITTED`, and when
/// the log isn't installed.
pub async fn uninstall(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if !matches!(tx.driver(), Driver::Postgres) {
        return Ok(());
    }
    read_committed(tx).await?;
    if tx.query(SAME_CLUSTER).scalar::<bool>().await? != Some(true) {
        return Err(OtherCluster.into());
    }
    tx.query(UNINSTALL).unprepared().await?;
    Ok(())
}

/// After the database has moved to a cluster with another system identifier:
/// give every log row this transaction's id and forget every folded
/// snapshot. The whole log then reads as unfolded (merging a row that is
/// already in a snapshot changes nothing), and the next compaction of each
/// document folds it in this cluster. Run it from a migration, or in a
/// `db::transaction` of your own.
pub async fn adopt(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if !matches!(tx.driver(), Driver::Postgres) {
        return Ok(());
    }
    tx.query(ADOPT).unprepared().await?;
    Ok(())
}

/// Rotate the log now: copy the older partition's unfolded rows into the
/// current one, truncate it, and make it the current one. An append does
/// this on about one change in `YRBY_ROTATE_LOG_EVERY`. Call it from a
/// scheduled job to rotate on the clock as well, or instead.
///
/// Returns `false` without doing anything when the store has no insert-only
/// log, inside an open transaction (the lock would be held until it ends),
/// and when the older partition is still busy after `YRBY_ROTATE_LOCK_TIMEOUT`
/// milliseconds.
///
/// # Errors
///
/// Fails with [`OtherCluster`] when another cluster wrote the log.
pub async fn rotate() -> laravel::Result<bool> {
    let yrby = laravel::resolve::<Yrby>().await?;
    yrby.database()
        .rotate_log()
        .await
        .map_err(|error| match error.downcast::<OtherCluster>() {
            Ok(other) => (*other).into(),
            Err(error) => laravel::Error::msg(error.to_string()),
        })
}

async fn read_committed(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let level = tx
        .query("SELECT current_setting('transaction_isolation')")
        .scalar::<String>()
        .await?;
    match level.as_deref() {
        Some("read committed") => Ok(()),
        _ => Err(NotReadCommitted.into()),
    }
}

/// The default connection. Its queries join the transaction this task is
/// in, as `db::query!` does.
fn connection() -> laravel::Result<AnyConnection> {
    db::default_connection()
}

/// Whether `y_document_updates` on the default connection is the log.
pub(crate) async fn installed() -> laravel::Result<bool> {
    Ok(connection()?
        .query(
            "SELECT EXISTS (SELECT 1 FROM pg_attribute \
              WHERE attrelid = to_regclass('y_document_updates') \
                AND attname = 'txid' AND NOT attisdropped)",
        )
        .scalar::<bool>()
        .await?
        .unwrap_or(false))
}

/// Whether the log's fold tracking belongs to this cluster.
pub(crate) async fn same_cluster() -> laravel::Result<bool> {
    connection()?
        .query(SAME_CLUSTER)
        .scalar::<bool>()
        .await?
        .ok_or_else(|| laravel::Error::msg("yrby-laravel: y_document_updates_slot has no row"))
}

/// What a compaction and a rotation check before they touch the log: that
/// its fold tracking belongs to this cluster, and that this transaction
/// reads under `READ COMMITTED`.
pub(crate) async fn guard() -> laravel::Result<()> {
    let checked = connection()?
        .query(GUARD)
        .select_one_as::<(bool, bool)>()
        .await?;
    match checked {
        Some((true, true)) => Ok(()),
        Some((false, _)) => Err(OtherCluster.into()),
        Some((true, false)) => Err(NotReadCommitted.into()),
        None => Err(laravel::Error::msg(
            "yrby-laravel: y_document_updates_slot has no row",
        )),
    }
}

/// The unfolded rows of a document, oldest first.
pub(crate) async fn tail(document_id: i64) -> laravel::Result<Vec<Vec<u8>>> {
    connection()?
        .query(TAIL)
        .bind(document_id)
        .select_as::<Vec<u8>>()
        .await
}

/// How many unfolded rows a document has, and their size in bytes.
pub(crate) async fn tail_size(document_id: i64) -> laravel::Result<(i64, i64)> {
    Ok(connection()?
        .query(TAIL_SIZE)
        .bind(document_id)
        .select_one_as::<(i64, i64)>()
        .await?
        .unwrap_or((0, 0)))
}

/// Store one row, returning its id.
pub(crate) async fn insert(document_id: i64, payload: &[u8]) -> laravel::Result<i64> {
    let now = laravel::now();
    db::query!(
        "INSERT INTO y_document_updates (document_id, payload, created_at) \
         VALUES ({document_id}, {payload}, {now}) RETURNING id"
    )
    .insert_returning_id()
    .await?
    .ok_or_else(|| laravel::Error::msg("yrby-laravel: the inserted row returned no id"))
}

/// The rows a compaction folds, as `(id, payload)`, and the snapshot to
/// record as folded: the one they were read under, with this transaction
/// marked as still running (see [`with_running`]). `None` for an empty tail.
pub(crate) async fn compaction_rows(
    document_id: i64,
) -> laravel::Result<(Vec<(i64, Vec<u8>)>, Option<String>)> {
    let read = connection()?
        .query(COMPACTION_ROWS)
        .bind(document_id)
        .select_as::<(i64, Vec<u8>, String, String)>()
        .await?;
    let folded = match read.first() {
        Some((_, _, snapshot, xid)) => Some(with_running(snapshot, xid)?),
        None => None,
    };
    let rows = read
        .into_iter()
        .map(|(id, payload, _, _)| (id, payload))
        .collect();
    Ok((rows, folded))
}

/// Write a compaction's snapshot and the MVCC snapshot that says which rows
/// it holds.
pub(crate) async fn fold(
    document_id: i64,
    state: &[u8],
    state_vector: &[u8],
    folded: &str,
) -> laravel::Result<()> {
    let now = laravel::now();
    db::query!(
        "UPDATE y_documents SET state = {state}, state_vector = {state_vector}, \
         updated_at = {now}, folded = {folded}::pg_snapshot WHERE id = {document_id}"
    )
    .update()
    .await?;
    Ok(())
}

/// A PostgreSQL snapshot (`xmin:xmax:xip,...`) with the transaction `xid`
/// marked as still running.
///
/// PostgreSQL leaves a transaction's own id out of the snapshots it takes,
/// so once a later transaction has completed, the id reads as visible in
/// its own snapshot. A compaction can run inside a transaction of the app's
/// that appends again afterwards, and those rows carry that same id. They
/// were never read, so the snapshot must not claim them. Rows the
/// transaction appended before compacting were read, and are merged again
/// by the next compaction, which changes nothing.
pub(crate) fn with_running(snapshot: &str, xid: &str) -> laravel::Result<String> {
    let malformed =
        || laravel::Error::msg(format!("yrby-laravel: unreadable snapshot {snapshot:?}"));
    let number = |text: &str| text.parse::<u64>().map_err(|_| malformed());
    let mut parts = snapshot.splitn(3, ':');
    let (Some(xmin), Some(xmax), Some(running)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(malformed());
    };
    let (xmin, xmax, xid) = (number(xmin)?, number(xmax)?, number(xid)?);
    // At or past xmax is not visible already.
    if xid >= xmax {
        return Ok(snapshot.to_string());
    }
    let mut running = running
        .split(',')
        .filter(|xid| !xid.is_empty())
        .map(number)
        .collect::<laravel::Result<Vec<u64>>>()?;
    if let Err(at) = running.binary_search(&xid) {
        running.insert(at, xid);
    }
    let running = running
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    Ok(format!("{}:{xmax}:{running}", xmin.min(xid)))
}

/// Copy the older partition's unfolded rows into the current one, truncate
/// it, and make it the current one, waiting at most `lock_timeout` for any
/// lock. `Ok(false)` when a lock wasn't granted in time.
///
/// The lock on the older partition waits for writers still in it, so the
/// copy sees their rows, and a writer that arrives later waits for the
/// truncate and lands in an empty partition. Rows of deleted documents are
/// dropped.
pub(crate) async fn rotate_partitions(lock_timeout: std::time::Duration) -> laravel::Result<bool> {
    let timeout = format!("{}ms", lock_timeout.as_millis().max(1));
    let rotated = db::transaction(async |tx| {
        db::query!(tx, "SELECT set_config('lock_timeout', {timeout}, true)")
            .select()
            .await?;
        // READ COMMITTED, so the copy sees the rows of the writers the
        // lock waited for.
        guard().await?;
        let slot = tx
            .query("SELECT slot FROM y_document_updates_slot FOR UPDATE")
            .scalar::<i16>()
            .await?
            .ok_or_else(|| {
                laravel::Error::msg("yrby-laravel: y_document_updates_slot has no row")
            })?;
        let older = 1 - slot;
        let (lock, copy, truncate) = match older {
            0 => (LOCK_0, COPY_0, TRUNCATE_0),
            _ => (LOCK_1, COPY_1, TRUNCATE_1),
        };
        tx.query(lock).statement().await?;
        let carried = tx.query(copy).insert().await?.rows_affected();
        tx.query(truncate).statement().await?;
        db::query!(tx, "UPDATE y_document_updates_slot SET slot = {older}")
            .update()
            .await?;
        tracing::debug!(carried, slot = older, "[yrby] rotated the log");
        Ok(())
    })
    .await;
    match rotated {
        Ok(()) => Ok(true),
        Err(error) if lock_not_available(&error) => Ok(false),
        Err(error) => Err(error),
    }
}

/// PostgreSQL's `lock_not_available`: `lock_timeout` ran out.
fn lock_not_available(error: &laravel::Error) -> bool {
    matches!(
        error.downcast_ref::<sqlx::Error>(),
        Some(sqlx::Error::Database(error)) if error.code().as_deref() == Some("55P03")
    )
}

/// The statements of a rotation that empties partition `$older` into
/// partition `$current`.
macro_rules! rotation {
    ($lock:ident, $copy:ident, $truncate:ident, $older:literal, $current:literal) => {
        const $lock: &str = concat!(
            "LOCK TABLE y_document_updates_",
            $older,
            " IN ACCESS EXCLUSIVE MODE"
        );
        const $copy: &str = concat!(
            "INSERT INTO y_document_updates (id, document_id, payload, created_at, txid, slot) \
             SELECT u.id, u.document_id, u.payload, u.created_at, u.txid, ",
            $current,
            " FROM y_document_updates_",
            $older,
            " u JOIN y_documents d ON d.id = u.document_id WHERE ",
            unfolded!()
        );
        const $truncate: &str = concat!("TRUNCATE y_document_updates_", $older);
    };
}
rotation!(LOCK_0, COPY_0, TRUNCATE_0, "0", "1");
rotation!(LOCK_1, COPY_1, TRUNCATE_1, "1", "0");

#[cfg(test)]
mod tests {
    use super::with_running;

    #[test]
    fn a_transaction_past_the_snapshot_is_left_alone() {
        assert_eq!(
            with_running("100:105:101,103", "105").unwrap(),
            "100:105:101,103"
        );
        assert_eq!(with_running("100:100:", "250").unwrap(), "100:100:");
    }

    #[test]
    fn a_transaction_the_snapshot_would_see_is_marked_running() {
        assert_eq!(
            with_running("100:105:101,103", "102").unwrap(),
            "100:105:101,102,103"
        );
        assert_eq!(
            with_running("100:105:101,103", "104").unwrap(),
            "100:105:101,103,104"
        );
        assert_eq!(with_running("100:105:", "100").unwrap(), "100:105:100");
    }

    #[test]
    fn a_transaction_older_than_the_snapshot_lowers_its_xmin() {
        assert_eq!(
            with_running("100:105:101,103", "90").unwrap(),
            "90:105:90,101,103"
        );
        assert_eq!(with_running("100:100:", "99").unwrap(), "99:100:99");
    }

    #[test]
    fn a_transaction_already_running_is_listed_once() {
        assert_eq!(
            with_running("100:105:101,103", "103").unwrap(),
            "100:105:101,103"
        );
    }

    #[test]
    fn ids_past_32_bits_are_kept_whole() {
        assert_eq!(
            with_running("8589934592:8589934600:8589934595", "8589934593").unwrap(),
            "8589934592:8589934600:8589934593,8589934595"
        );
    }

    #[test]
    fn a_snapshot_that_does_not_parse_is_an_error() {
        assert!(with_running("100:105", "1").is_err());
        assert!(with_running("a:105:", "1").is_err());
        assert!(with_running("100:105:1,x", "1").is_err());
        assert!(with_running("100:105:", "").is_err());
    }
}
