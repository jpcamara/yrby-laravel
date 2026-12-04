//! A [`DocumentStore`] in the app's database, through `laravel::db`: yrby-rails'
//! storage, in `y_documents` and `y_document_updates`.
//!
//! Every query goes through Laravel's query builder, which writes the SQL for
//! whichever database the app uses (PostgreSQL, MySQL, MariaDB or SQLite).

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use laravel::db::{self, Driver, col, values};
use laravel::{crypt, task};
use yrby_core::compaction::{self, Compaction};
use yrby_core::store::{DocumentStore, StoreError};

/// A document's row, without its contents.
#[derive(Debug, Clone, PartialEq, Eq, db::FromRow)]
pub struct Document {
    pub id: i64,
    /// What the sync routes address it by, such as `post/42/body`.
    pub key: String,
    /// The record and attribute it holds, when it is bound to one.
    pub record_type: Option<String>,
    pub record_id: Option<i64>,
    pub name: Option<String>,
}

const DOCUMENT_COLUMNS: [&str; 5] = ["id", "key", "record_type", "record_id", "name"];

/// The fewest tail rows a compaction folds, as in yrby-rails.
pub const DEFAULT_COMPACT_EVERY: i64 = 64;

/// How large the tail has to be before it is folded, as a percentage of
/// the snapshot it is folded into.
pub const DEFAULT_COMPACT_PERCENT: i64 = 10;

/// The most rows a tail holds, however small they are.
pub const DEFAULT_COMPACT_AT_MOST: i64 = 1024;

const DOCUMENTS: &str = "y_documents";
const UPDATES: &str = "y_document_updates";

/// An append inserts one tail row, and compacts when the tail is due: under
/// a row lock, it merges the snapshot with every row it read and deletes
/// exactly those rows.
///
/// A compaction rewrites the whole snapshot, so how often it runs is what a
/// change costs to store. Every `compact_every` rows is fine for a small
/// document and expensive for a large one: 64 keystrokes into a 2 MB
/// document would rewrite 2 MB. So the tail is due once it has
/// `compact_every` rows and has also grown to `compact_percent` of the
/// snapshot's size, which keeps what is rewritten in proportion to what
/// was written. `compact_at_most` rows is the limit whatever their size,
/// because every join reads the tail. A row past a causal gap
/// is merged in, gap and all, and heals when the missing update arrives (see
/// [`yrby_core::compaction`]). The handshake is answered from the stored rows
/// and the snapshot's stored state vector, without building the document.
///
/// With [`encrypt`](Self::encrypt), updates and snapshots are encrypted at
/// rest with Laravel's encrypter, so with `APP_KEY`, and readable after a key
/// rotation through `APP_PREVIOUS_KEYS`. Reading never depends on the
/// setting: an encrypted value says so itself, so turning encryption on (or
/// off) leaves existing documents readable. The state vector stays plain. It
/// holds client ids and counters, no content.
#[derive(Clone)]
pub struct DatabaseStore {
    compact_every: i64,
    compact_percent: i64,
    compact_at_most: i64,
    encrypt: bool,
}

impl Default for DatabaseStore {
    fn default() -> Self {
        Self {
            compact_every: DEFAULT_COMPACT_EVERY,
            compact_percent: DEFAULT_COMPACT_PERCENT,
            compact_at_most: DEFAULT_COMPACT_AT_MOST,
            encrypt: false,
        }
    }
}

/// What an encrypted value starts with. A Yjs update that begins `00 00` is
/// the empty update and ends there, so no stored update can start this way.
const ENCRYPTED: &[u8] = b"\0\0YL1";

/// Encrypt `bytes` for the document `key`. Laravel's encrypter works on
/// strings, so the bytes go in as base64, after the key they belong to.
fn seal(key: &str, bytes: &[u8]) -> laravel::Result<Vec<u8>> {
    let sealed = crypt::encrypt_string(&format!("{key}\n{}", STANDARD.encode(bytes)))?;
    Ok([ENCRYPTED, sealed.as_bytes()].concat())
}

/// A stored value as plain bytes: decrypted if it was encrypted. A value
/// encrypted for another document is refused, so rows can't be swapped
/// between documents.
fn open(key: &str, stored: Vec<u8>) -> laravel::Result<Vec<u8>> {
    let Some(sealed) = stored.strip_prefix(ENCRYPTED) else {
        return Ok(stored);
    };
    let text = crypt::decrypt_string(std::str::from_utf8(sealed).map_err(plain)?)?;
    match text.split_once('\n') {
        Some((owner, bytes)) if owner == key => STANDARD.decode(bytes).map_err(plain),
        _ => Err(laravel::Error::msg(format!(
            "yrby-laravel: a stored value for {key:?} was encrypted for another document"
        ))),
    }
}

fn open_all(key: &str, stored: Vec<Vec<u8>>) -> laravel::Result<Vec<Vec<u8>>> {
    stored.into_iter().map(|value| open(key, value)).collect()
}

fn error(error: laravel::Error) -> StoreError {
    error.to_string().into()
}

fn plain(error: impl std::fmt::Display) -> laravel::Error {
    laravel::Error::msg(error.to_string())
}

impl DatabaseStore {
    /// The fewest tail rows a compaction folds.
    pub fn compact_every(mut self, rows: i64) -> Self {
        self.compact_every = rows.max(1);
        self
    }

    /// How large the tail has to be before it is folded, as a percentage
    /// of the snapshot. Zero compacts every `compact_every` rows whatever
    /// the document's size.
    pub fn compact_percent(mut self, percent: i64) -> Self {
        self.compact_percent = percent.max(0);
        self
    }

    /// The most rows a tail holds before it is folded whatever its size.
    pub fn compact_at_most(mut self, rows: i64) -> Self {
        self.compact_at_most = rows.max(1);
        self
    }

    /// Whether the document's tail is worth rewriting its snapshot for: it
    /// has `compact_every` rows, and has reached `compact_percent` of the
    /// snapshot's size or `compact_at_most` rows. One statement, since it
    /// runs on every append. The length of a stored value is read without
    /// reading the value.
    async fn due(&self, id: i64) -> Result<bool, StoreError> {
        let (every, percent, at_most) = (
            self.compact_every,
            self.compact_percent,
            self.compact_at_most,
        );
        // MySQL casts to SIGNED where the others cast to BIGINT.
        let mysql = matches!(
            db::default_connection().map_err(error)?.driver(),
            Driver::MySql | Driver::MariaDb
        );
        let due = if mysql {
            db::query!(
                "SELECT CAST(CASE
                     WHEN tail.n < {every} THEN 0
                     WHEN tail.n >= {at_most} THEN 1
                     WHEN tail.bytes * 100 >= COALESCE((SELECT LENGTH(state) FROM y_documents WHERE id = {id}), 0) * {percent} THEN 1
                     ELSE 0
                 END AS SIGNED)
                 FROM (SELECT COUNT(*) AS n, COALESCE(SUM(LENGTH(payload)), 0) AS bytes
                       FROM y_document_updates WHERE document_id = {id}) tail"
            )
            .scalar::<i64>()
            .await
        } else {
            db::query!(
                "SELECT CAST(CASE
                     WHEN tail.n < {every} THEN 0
                     WHEN tail.n >= {at_most} THEN 1
                     WHEN tail.bytes * 100 >= COALESCE((SELECT LENGTH(state) FROM y_documents WHERE id = {id}), 0) * {percent} THEN 1
                     ELSE 0
                 END AS BIGINT)
                 FROM (SELECT COUNT(*) AS n, COALESCE(SUM(LENGTH(payload)), 0) AS bytes
                       FROM y_document_updates WHERE document_id = {id}) tail"
            )
            .scalar::<i64>()
            .await
        }
        .map_err(error)?;
        Ok(due == Some(1))
    }

    /// Encrypt what this store writes from now on.
    pub fn encrypt(mut self, encrypt: bool) -> Self {
        self.encrypt = encrypt;
        self
    }

    async fn document_id(key: &str) -> Result<Option<i64>, StoreError> {
        db::table(DOCUMENTS)
            .filter(col("key").eq(key))
            .value::<i64>("id")
            .await
            .map_err(error)
    }

    /// The document's id, inserting a key-only row on first use. Two racing
    /// first appends both insert; the unique key makes one a no-op.
    async fn document_id_or_create(key: &str) -> Result<i64, StoreError> {
        if let Some(id) = Self::document_id(key).await? {
            return Ok(id);
        }
        let now = laravel::now();
        db::table(DOCUMENTS)
            .insert_or_ignore([values! { key: key, created_at: now.clone(), updated_at: now }])
            .await
            .map_err(error)?;
        Self::document_id(key)
            .await?
            .ok_or_else(|| format!("document {key:?} vanished after insert").into())
    }

    /// Make sure the document `key` exists and records which attribute of
    /// which record it holds, as yrby-rails' `Y::Document.for` does. A row
    /// that only had a key (changes arrived before any binding) is adopted.
    pub async fn bind(
        &self,
        key: &str,
        record_type: &str,
        record_id: i64,
        name: &str,
    ) -> Result<(), StoreError> {
        let existing = db::table(DOCUMENTS)
            .filter(col("key").eq(key))
            .select(DOCUMENT_COLUMNS)
            .first::<Document>()
            .await
            .map_err(error)?;
        let now = laravel::now();
        match existing {
            Some(Document {
                record_type: Some(_),
                ..
            }) => {}
            Some(_) => {
                db::table(DOCUMENTS)
                    .filter(col("key").eq(key) & col("record_type").is_null())
                    .update(values! {
                        record_type: record_type,
                        record_id: record_id,
                        name: name,
                        updated_at: now,
                    })
                    .await
                    .map_err(error)?;
            }
            None => {
                // Two racing binds both insert; the unique key makes one a no-op.
                db::table(DOCUMENTS)
                    .insert_or_ignore([values! {
                        key: key,
                        record_type: record_type,
                        record_id: record_id,
                        name: name,
                        created_at: now.clone(),
                        updated_at: now,
                    }])
                    .await
                    .map_err(error)?;
            }
        }
        Ok(())
    }

    /// The document stored under `key`, if there is one.
    pub async fn find(&self, key: &str) -> Result<Option<Document>, StoreError> {
        db::table(DOCUMENTS)
            .filter(col("key").eq(key))
            .select(DOCUMENT_COLUMNS)
            .first::<Document>()
            .await
            .map_err(error)
    }

    /// The document that holds attribute `name` of a record, if there is one.
    pub async fn bound(
        &self,
        record_type: &str,
        record_id: i64,
        name: &str,
    ) -> Result<Option<Document>, StoreError> {
        db::table(DOCUMENTS)
            .filter(
                col("record_type").eq(record_type)
                    & col("record_id").eq(record_id)
                    & col("name").eq(name),
            )
            .select(DOCUMENT_COLUMNS)
            .first::<Document>()
            .await
            .map_err(error)
    }

    /// Delete the document `key` and every change stored for it.
    pub async fn delete(&self, key: &str) -> Result<(), StoreError> {
        let key = key.to_string();
        db::transaction(async |_| {
            let Some(id) = db::table(DOCUMENTS)
                .filter(col("key").eq(&key))
                .value::<i64>("id")
                .await?
            else {
                return Ok(());
            };
            db::table(UPDATES)
                .filter(col("document_id").eq(id))
                .delete()
                .await?;
            db::table(DOCUMENTS)
                .filter(col("id").eq(id))
                .delete()
                .await?;
            Ok(())
        })
        .await
        .map_err(error)
    }

    /// The tail, read before the snapshot (see [`compaction::merged_state`]).
    async fn tail(id: i64) -> Result<Vec<Vec<u8>>, StoreError> {
        db::table(UPDATES)
            .filter(col("document_id").eq(id))
            .order_by("id")
            .pluck::<Vec<u8>>("payload")
            .await
            .map_err(error)
    }

    async fn snapshot(id: i64) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(db::table(DOCUMENTS)
            .filter(col("id").eq(id))
            .value::<Option<Vec<u8>>>("state")
            .await
            .map_err(error)?
            .flatten())
    }

    /// Fold the document's tail into its snapshot. Safe to run concurrently
    /// with appends: a row that lands mid-compaction is not read, so it
    /// survives and compacts next time.
    pub async fn compact(&self, document_id: i64) -> Result<(), StoreError> {
        self.compact_from(document_id, 1, true).await
    }

    /// Fold the tail into the snapshot if it holds `at_least` rows by the
    /// time this compaction has the document to itself. With `wait` false,
    /// a compaction that finds another already running leaves it to it.
    async fn compact_from(
        &self,
        document_id: i64,
        at_least: usize,
        wait: bool,
    ) -> Result<(), StoreError> {
        db::transaction(async |tx| {
            // One compaction of a document at a time. The others wait here.
            let key = match tx.driver() {
                // SQLite has no row locks, and a transaction that starts by
                // reading can't count on writing later: if another writes
                // first, SQLite refuses the second outright. A write that
                // changes nothing takes the write lock now, so compactions
                // queue up for it and none is thrown away after its merge.
                Driver::Sqlite => {
                    db::query!("UPDATE y_documents SET id = id WHERE id = {document_id}")
                        .update()
                        .await?;
                    db::table(DOCUMENTS)
                        .filter(col("id").eq(document_id))
                        .value::<String>("key")
                        .await?
                }
                // An append checks its row's foreign key, which takes a
                // shared lock on the document's key. FOR UPDATE conflicts
                // with that, so every append to a document would wait out
                // its compaction. FOR NO KEY UPDATE keeps other compactions
                // out and lets appends through: a compaction changes the
                // snapshot, never the key.
                Driver::Postgres if wait => {
                    db::query!(
                        "SELECT key FROM y_documents WHERE id = {document_id} FOR NO KEY UPDATE"
                    )
                    .scalar::<String>()
                    .await?
                }
                // An append that crosses the threshold while the document
                // is compacting has nothing to wait for: its row is stored,
                // and the tail will be folded by this compaction or the
                // next. SKIP LOCKED finds no row, and the append answers.
                Driver::Postgres => {
                    db::query!(
                        "SELECT key FROM y_documents WHERE id = {document_id} FOR NO KEY UPDATE SKIP LOCKED"
                    )
                    .scalar::<String>()
                    .await?
                }
                _ => {
                    db::table(DOCUMENTS)
                        .filter(col("id").eq(document_id))
                        .lock_for_update()
                        .value::<String>("key")
                        .await?
                }
            };
            let Some(key) = key else {
                return Ok(());
            };
            let rows: Vec<(i64, Vec<u8>)> = db::table(UPDATES)
                .filter(col("document_id").eq(document_id))
                .order_by("id")
                .select(["id", "payload"])
                .get()
                .await?;
            // Appends that crossed the threshold while another was
            // compacting arrive here one at a time, and find the tail
            // already folded. The snapshot hasn't been read yet, so each of
            // them costs a few small rows and not the whole document.
            if rows.len() < at_least.max(1) {
                return Ok(());
            }
            let state = db::table(DOCUMENTS)
                .filter(col("id").eq(document_id))
                .value::<Option<Vec<u8>>>("state")
                .await?
                .flatten();
            let bytes = state.as_ref().map_or(0, Vec::len);
            tracing::debug!(document_id, rows = rows.len(), bytes, "[yrby] compacting");
            let encrypt = self.encrypt;
            // Decrypting, merging and encrypting are CPU work, so they run on
            // the blocking pool. Laravel's spawn_blocking carries the app
            // with it, which the encrypter needs.
            let Compaction {
                state,
                state_vector,
                delete,
            } = task::spawn_blocking(move || {
                let state = state.map(|state| open(&key, state)).transpose()?;
                let rows = rows
                    .into_iter()
                    .map(|(id, payload)| Ok((id, open(&key, payload)?)))
                    .collect::<laravel::Result<Vec<_>>>()?;
                let mut compacted = compaction::compact(state.as_deref(), &rows).map_err(plain)?;
                if encrypt {
                    compacted.state = seal(&key, &compacted.state)?;
                }
                Ok::<_, laravel::Error>(compacted)
            })
            .await
            .map_err(plain)??;

            let now = laravel::now();
            db::table(DOCUMENTS)
                .filter(col("id").eq(document_id))
                .update(values! { state: state, state_vector: state_vector, updated_at: now })
                .await?;
            db::table(UPDATES)
                .filter(col("id").is_in(&delete))
                .delete()
                .await?;
            Ok(())
        })
        .await
        .map_err(error)
    }
}

#[async_trait::async_trait]
impl DocumentStore for DatabaseStore {
    async fn load(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        let Some(id) = Self::document_id(key).await? else {
            return Ok(None);
        };
        let tail = Self::tail(id).await?;
        let state = Self::snapshot(id).await?;
        let key = key.to_string();
        task::spawn_blocking(move || {
            let state = state.map(|state| open(&key, state)).transpose()?;
            let tail = open_all(&key, tail)?;
            compaction::merged_state(state.as_deref(), &tail).map_err(plain)
        })
        .await
        .map_err(plain)
        .and_then(|merged| merged)
        .map_err(error)
    }

    async fn append(&self, key: &str, update: &[u8]) -> Result<(), StoreError> {
        let id = Self::document_id_or_create(key).await?;
        let payload = if self.encrypt {
            let (key, update) = (key.to_string(), update.to_vec());
            task::spawn_blocking(move || seal(&key, &update))
                .await
                .map_err(plain)
                .and_then(|sealed| sealed)
                .map_err(error)?
        } else {
            update.to_vec()
        };
        let now = laravel::now();
        db::table(UPDATES)
            .insert(values! { document_id: id, payload: payload, created_at: now })
            .await
            .map_err(error)?;

        // The trigger is at-or-over: concurrent appends can jump past it.
        if self.due(id).await? {
            // The update is already durable, so the append has succeeded. A
            // failed compaction only leaves the tail longer; the next append
            // over the threshold tries again.
            let due = usize::try_from(self.compact_every.unsigned_abs()).unwrap_or(usize::MAX);
            if let Err(error) = self.compact_from(id, due, false).await {
                tracing::warn!(key, %error, "[yrby] compaction failed; will retry on a later append");
            }
        }
        Ok(())
    }

    async fn sync_state(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        let Some(id) = Self::document_id(key).await? else {
            return Ok(Some(compaction::sync_state(None, &[])?));
        };
        let tail = Self::tail(id).await?;
        let stored = db::table(DOCUMENTS)
            .filter(col("id").eq(id))
            .value::<Option<Vec<u8>>>("state_vector")
            .await
            .map_err(error)?
            .flatten();
        // Without a stored state vector, it is read from the snapshot's bytes.
        let snapshot = match stored {
            Some(_) => None,
            None => Self::snapshot(id).await?,
        };
        let key = key.to_string();
        task::spawn_blocking(move || {
            let state_vector = match (stored, snapshot) {
                (Some(state_vector), _) => Some(state_vector),
                (None, Some(snapshot)) => Some(
                    yrby_core::protocol::state_vector_of(&open(&key, snapshot)?).map_err(plain)?,
                ),
                (None, None) => None,
            };
            let tail = open_all(&key, tail)?;
            compaction::sync_state(state_vector.as_deref(), &tail).map_err(plain)
        })
        .await
        .map_err(plain)
        .and_then(|state| state)
        .map(Some)
        .map_err(error)
    }

    async fn sync_diff(
        &self,
        key: &str,
        state_vector: &[u8],
    ) -> Result<Option<Vec<Vec<u8>>>, StoreError> {
        let (tail, state) = match Self::document_id(key).await? {
            Some(id) => (Self::tail(id).await?, Self::snapshot(id).await?),
            None => (Vec::new(), None),
        };
        let (key, state_vector) = (key.to_string(), state_vector.to_vec());
        task::spawn_blocking(move || {
            let state = state.map(|state| open(&key, state)).transpose()?;
            let tail = open_all(&key, tail)?;
            // A tail can now be hundreds of rows, and each would go to the
            // client as a frame of its own. Merged, they are one.
            let tail = match compaction::merged_state(None, &tail).map_err(plain)? {
                Some(merged) if tail.len() > 1 => vec![merged],
                _ => tail,
            };
            compaction::sync_diff(state.as_deref(), &tail, &state_vector).map_err(plain)
        })
        .await
        .map_err(plain)
        .and_then(|parts| parts)
        .map(Some)
        .map_err(error)
    }
}
