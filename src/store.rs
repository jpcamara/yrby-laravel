//! A [`DocumentStore`] in the app's database, through `laravel::db`: yrby-rails'
//! storage, in `y_documents` and `y_document_updates`.
//!
//! Every query goes through Laravel's query builder, which writes the SQL for
//! whichever database the app uses (PostgreSQL, MySQL, MariaDB or SQLite).

use laravel::db::{self, col, values};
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

/// How many tail rows trigger a compaction, as in yrby-rails.
pub const DEFAULT_COMPACT_EVERY: i64 = 64;

const DOCUMENTS: &str = "y_documents";
const UPDATES: &str = "y_document_updates";

/// An append inserts one tail row. Once a document has `compact_every` rows,
/// the append also compacts: under a row lock, it merges the snapshot with
/// every row it read and deletes exactly those rows. A row past a causal gap
/// is merged in, gap and all, and heals when the missing update arrives (see
/// [`yrby_core::compaction`]). The handshake is answered from the stored rows
/// and the snapshot's stored state vector, without building the document.
#[derive(Clone)]
pub struct DatabaseStore {
    compact_every: i64,
}

impl Default for DatabaseStore {
    fn default() -> Self {
        Self {
            compact_every: DEFAULT_COMPACT_EVERY,
        }
    }
}

fn error(error: laravel::Error) -> StoreError {
    error.to_string().into()
}

fn plain(error: impl std::fmt::Display) -> laravel::Error {
    laravel::Error::msg(error.to_string())
}

impl DatabaseStore {
    pub fn compact_every(mut self, rows: i64) -> Self {
        self.compact_every = rows.max(1);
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
        db::transaction(async |_| {
            // Serialize racing compactions on the document row. SQLite has no
            // row locks; its single writer serializes the transactions instead.
            // The id comes back with the snapshot so that a missing row and
            // a row with no snapshot yet stay apart.
            let Some((_, state)) = db::table(DOCUMENTS)
                .filter(col("id").eq(document_id))
                .lock_for_update()
                .select(["id", "state"])
                .first::<(i64, Option<Vec<u8>>)>()
                .await?
            else {
                return Ok(());
            };
            let rows: Vec<(i64, Vec<u8>)> = db::table(UPDATES)
                .filter(col("document_id").eq(document_id))
                .order_by("id")
                .select(["id", "payload"])
                .get()
                .await?;
            if rows.is_empty() {
                return Ok(());
            }
            let Compaction {
                state,
                state_vector,
                delete,
            } = tokio::task::spawn_blocking(move || compaction::compact(state.as_deref(), &rows))
                .await
                .map_err(plain)?
                .map_err(plain)?;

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
        Ok(
            tokio::task::spawn_blocking(move || compaction::merged_state(state.as_deref(), &tail))
                .await??,
        )
    }

    async fn append(&self, key: &str, update: &[u8]) -> Result<(), StoreError> {
        let id = Self::document_id_or_create(key).await?;
        let payload = update.to_vec();
        let now = laravel::now();
        db::table(UPDATES)
            .insert(values! { document_id: id, payload: payload, created_at: now })
            .await
            .map_err(error)?;

        // The trigger is at-or-over: concurrent appends can jump past it.
        let rows = db::table(UPDATES)
            .filter(col("document_id").eq(id))
            .count()
            .await
            .map_err(error)?;
        if rows >= self.compact_every.unsigned_abs() {
            // The update is already durable, so the append has succeeded. A
            // failed compaction only leaves the tail longer; the next append
            // over the threshold tries again.
            if let Err(error) = self.compact(id).await {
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
        // Without a stored state vector, read it from the snapshot's bytes.
        let state_vector = match stored {
            Some(sv) => Some(sv),
            None => Self::snapshot(id)
                .await?
                .map(|state| yrby_core::protocol::state_vector_of(&state))
                .transpose()?,
        };
        Ok(Some(
            tokio::task::spawn_blocking(move || {
                compaction::sync_state(state_vector.as_deref(), &tail)
            })
            .await??,
        ))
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
        let state_vector = state_vector.to_vec();
        Ok(Some(
            tokio::task::spawn_blocking(move || {
                compaction::sync_diff(state.as_deref(), &tail, &state_vector)
            })
            .await??,
        ))
    }
}
