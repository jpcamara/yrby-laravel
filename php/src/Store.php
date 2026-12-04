<?php

namespace Yrby\Laravel;

use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Log;

/**
 * Where documents live: a snapshot in y_documents and a tail of updates in
 * y_document_updates. Nothing is kept in memory between requests, so any
 * process can serve any document.
 *
 * An append inserts one tail row. Once a document has `compact_every` rows,
 * the append also folds them into the snapshot, under a row lock.
 */
class Store
{
    private const DOCUMENTS = 'y_documents';

    private const UPDATES = 'y_document_updates';

    public function __construct(private int $compactEvery = 64) {}

    /**
     * Binary goes to the database as a stream, which Laravel binds as a
     * blob. A string would be bound as text, and PostgreSQL refuses bytes
     * that aren't UTF-8 there.
     *
     * @return resource
     */
    private static function blob(string $bytes)
    {
        $stream = fopen('php://memory', 'r+');
        fwrite($stream, $bytes);
        rewind($stream);

        return $stream;
    }

    /** PostgreSQL hands a bytea back as a stream. The others give a string. */
    private static function bytes(mixed $value): ?string
    {
        if (is_resource($value)) {
            return stream_get_contents($value);
        }

        return $value;
    }

    public function id(string $key): ?int
    {
        return DB::table(self::DOCUMENTS)->where('key', $key)->value('id');
    }

    /** The document's id, inserting a key-only row on first use. */
    private function idOrCreate(string $key): int
    {
        return $this->id($key) ?? $this->create($key, []);
    }

    private function create(string $key, array $values): int
    {
        // Two racing first writes both insert. The unique key makes one a no-op.
        DB::table(self::DOCUMENTS)->insertOrIgnore([
            'key' => $key, 'created_at' => now(), 'updated_at' => now(), ...$values,
        ]);

        return $this->id($key);
    }

    /** Record which attribute of which record a document holds. */
    public function bind(string $key, string $type, int $id, string $name): void
    {
        $binding = ['record_type' => $type, 'record_id' => $id, 'name' => $name];
        $existing = DB::table(self::DOCUMENTS)->where('key', $key)->first(['id', 'record_type']);
        if ($existing === null) {
            $this->create($key, $binding);
        } elseif ($existing->record_type === null) {
            DB::table(self::DOCUMENTS)->where('id', $existing->id)->update($binding);
        }
    }

    public function find(string $key): ?Document
    {
        return Document::query()->where('key', $key)->first();
    }

    public function delete(string $key): void
    {
        DB::transaction(function () use ($key) {
            $id = $this->id($key);
            if ($id !== null) {
                DB::table(self::UPDATES)->where('document_id', $id)->delete();
                DB::table(self::DOCUMENTS)->where('id', $id)->delete();
            }
        });
    }

    /**
     * The tail, which is always read before the snapshot. A compaction that
     * commits between the two reads then pairs a fresh snapshot with rows it
     * already holds, and merging twice is harmless. The other order could
     * pair an old snapshot with an emptied tail and lose changes.
     *
     * @return list<string>
     */
    private function tail(int $id): array
    {
        return DB::table(self::UPDATES)->where('document_id', $id)->orderBy('id')
            ->pluck('payload')->map(self::bytes(...))->all();
    }

    private function snapshot(int $id): ?object
    {
        $row = DB::table(self::DOCUMENTS)->where('id', $id)->first(['state', 'state_vector']);
        if ($row === null) {
            return null;
        }

        return (object) ['state' => self::bytes($row->state), 'state_vector' => self::bytes($row->state_vector)];
    }

    /** The whole document as one update, or null for one nobody has written in. */
    public function state(string $key): ?string
    {
        $id = $this->id($key);
        if ($id === null) {
            return null;
        }
        $tail = $this->tail($id);

        return yrby_merged_state($this->snapshot($id)?->state, $tail);
    }

    /** The server's first frame for a client that opens the document. */
    public function handshake(string $key): string
    {
        $id = $this->id($key);
        if ($id === null) {
            return yrby_handshake(null, []);
        }
        $tail = $this->tail($id);

        return yrby_handshake($this->snapshot($id)?->state_vector, $tail);
    }

    /**
     * The frames that answer a client's sync request.
     *
     * @return list<string>
     */
    public function answer(string $key, string $request): array
    {
        $id = $this->id($key);
        if ($id === null) {
            return yrby_answer($request, null, []);
        }
        $tail = $this->tail($id);

        return yrby_answer($request, $this->snapshot($id)?->state, $tail);
    }

    /** Store a change. It is durable when this returns. */
    public function append(string $key, string $update): void
    {
        $id = $this->idOrCreate($key);
        DB::table(self::UPDATES)->insert([
            'document_id' => $id, 'payload' => self::blob($update), 'created_at' => now(),
        ]);

        // The trigger is at-or-over: concurrent appends can jump past it.
        if (DB::table(self::UPDATES)->where('document_id', $id)->count() >= $this->compactEvery) {
            try {
                $this->compact($id);
            } catch (\Throwable $error) {
                // The update is already stored, so the append has succeeded.
                // A failed compaction only leaves the tail longer.
                Log::warning("[yrby] compaction failed and will be retried on a later append: {$error->getMessage()}");
            }
        }
    }

    /** Fold the document's tail into its snapshot. */
    public function compact(int $id): void
    {
        DB::transaction(function () use ($id) {
            $document = DB::table(self::DOCUMENTS)->where('id', $id)->lockForUpdate()->first(['state']);
            $rows = DB::table(self::UPDATES)->where('document_id', $id)->orderBy('id')->get(['id', 'payload']);
            if ($document === null || $rows->isEmpty()) {
                return;
            }
            $compacted = yrby_compact(
                self::bytes($document->state),
                $rows->map(fn ($row) => self::bytes($row->payload))->all(),
            );
            DB::table(self::DOCUMENTS)->where('id', $id)->update([
                'state' => self::blob($compacted['state']),
                'state_vector' => self::blob($compacted['state_vector']),
                'updated_at' => now(),
            ]);
            // Exactly the rows that were read. One that arrived since stays.
            DB::table(self::UPDATES)->whereIn('id', $rows->pluck('id'))->delete();
        });
    }
}
