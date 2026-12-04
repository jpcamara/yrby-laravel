<?php

namespace Yrby\Laravel;

use Illuminate\Contracts\Support\Jsonable;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Relations\Relation;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\HtmlString;
use Illuminate\Support\Str;
use JsonSerializable;
use LogicException;
use Stringable;

/**
 * One collaborative document: `$post->document('body')`, or a document
 * under a key of its own, `CollaborativeDocument::keyed('pad')`.
 *
 * Getting one doesn't touch the database. Each method goes there when you
 * call it. Passed to a view or as an Inertia prop, it is its URL.
 */
class CollaborativeDocument implements Jsonable, JsonSerializable, Stringable
{
    private function __construct(
        private string $key,
        private ?Model $record = null,
        private ?string $name = null,
    ) {}

    public static function of(Model $record, string $name): self
    {
        $declared = defined($record::class.'::DOCUMENTS') ? $record::DOCUMENTS : null;
        if ($declared !== null && ! in_array($name, $declared, true)) {
            throw new LogicException(sprintf('%s has no document named "%s".', $record::class, $name));
        }

        return new self(self::morph($record::class).'/'.$record->getKey().'/'.$name, $record, $name);
    }

    public static function keyed(string $key): self
    {
        return new self($key);
    }

    /**
     * The short name a model's documents are keyed and served under: its
     * morph alias if the app has a morph map, otherwise its class name in
     * snake case. `App\Models\Post` is `post`.
     */
    public static function morph(string $model): string
    {
        $alias = array_search($model, Relation::morphMap(), true);

        return $alias !== false ? (string) $alias : Str::snake(class_basename($model));
    }

    /** What the document is stored under, such as `post/42/body`. */
    public function key(): string
    {
        return $this->key;
    }

    /**
     * The private channel the document's changes go out on, without
     * Pusher's `private-` prefix. `post/42/body` is `yrby.post.42.body`.
     * Any character that isn't a letter, a digit, `_` or `-` is written as
     * `=` and its byte in hex, so two keys never share a channel.
     */
    public function channel(): string
    {
        $name = 'yrby.';
        foreach (str_split($this->key) as $byte) {
            $name .= match (true) {
                $byte === '/' => '.',
                ctype_alnum($byte), $byte === '_', $byte === '-' => $byte,
                default => sprintf('=%02X', ord($byte)),
            };
        }

        return $name;
    }

    /** Where `Route::documents` serves it, such as `/yrby/post/42/body`. */
    public function path(): string
    {
        if ($this->record === null) {
            throw new LogicException(sprintf('The document "%s" has a key of its own and no URL. Pass the URL of the route you serve it from.', $this->key));
        }

        return '/yrby/'.$this->key;
    }

    public function __toString(): string
    {
        return $this->path();
    }

    public function jsonSerialize(): string
    {
        return $this->path();
    }

    public function toJson($options = 0): string
    {
        return json_encode($this->path(), $options);
    }

    /** The `<yrby-document>` tag for a template page. Attributes that aren't strings go in as JSON. */
    public function tag(array $attributes = []): HtmlString
    {
        $html = '<yrby-document src="'.e($this->path()).'"';
        foreach ($attributes as $name => $value) {
            if (! preg_match('/\A[A-Za-z0-9_-]+\z/', (string) $name)) {
                throw new LogicException(sprintf('"%s" can\'t be an attribute name.', $name));
            }
            if ($value === null) {
                continue;
            }
            $html .= ' '.$name.'="'.e(is_string($value) ? $value : json_encode($value)).'"';
        }

        return new HtmlString($html.'></yrby-document>');
    }

    /**
     * Answer the editor's request. This is what a document's route returns,
     * after it has decided the request is allowed: `sync` checks nothing.
     */
    public function sync(Request $request): JsonResponse
    {
        $store = app(Store::class);

        switch ($request->json('op')) {
            case 'open':
                if (strlen('private-'.$this->channel()) > Reverb::MAX_CHANNEL_NAME) {
                    abort(500, sprintf('The document key "%s" is too long for a channel name.', $this->key));
                }
                if ($this->record !== null) {
                    $store->bind($this->key, $this->record->getMorphClass(), $this->record->getKey(), $this->name);
                }

                return response()->json([
                    'channel' => $this->channel(),
                    'handshake' => ['update' => base64_encode($store->handshake($this->key))],
                    'reverb' => Reverb::browser(),
                ]);

            case 'subscribe':
                // Pusher's socket ids are two numbers and a dot. Nothing
                // else may go into what gets signed.
                $socket = $request->json('socket_id');
                if (! is_string($socket) || strlen($socket) > 200 || ! preg_match('/\A\d+\.\d+\z/', $socket)) {
                    abort(400);
                }
                $settings = Reverb::settings()
                    ?? abort(409, "BROADCAST_CONNECTION isn't `reverb`, so there is no channel to join.");

                return response()->json(['auth' => Reverb::sign($settings, $socket, $this->channel())]);

            case 'message':
                $data = $request->json('data');

                return response()->json($this->receive(is_array($data) ? $data : [], $request->header('X-Socket-ID') ?: null));

            default:
                abort(400);
        }
    }

    /**
     * Handle one message from a client. The reply is for that client alone:
     * the answer to its sync request, or an acknowledgment once its change
     * is stored and sent on.
     *
     * @return list<array>
     */
    private function receive(array $data, ?string $socket): array
    {
        $encoded = $data['update'] ?? null;
        if (! is_string($encoded)) {
            return [];
        }
        $cap = (int) config('yrby.max_frame_bytes');
        if (strlen($encoded) > intdiv($cap * 4, 3) + 4) {
            return [];
        }
        $frame = base64_decode($encoded, true);
        if ($frame === false || strlen($frame) > $cap) {
            return [];
        }

        $store = app(Store::class);
        switch (yrby_frame_kind($frame)) {
            // A sync request: answer with everything the client lacks.
            case 1:
                return array_map(fn (string $part) => ['update' => base64_encode($part)], $store->answer($this->key, $frame));

                // A change: store it, then send it on, then acknowledge it.
            case 2:
                $change = yrby_change($frame);
                if ($change === null) {
                    return [];
                }
                $store->append($this->key, $change['update']);
                Reverb::relay($this->channel(), base64_encode($change['relay']), $socket);

                return isset($data['id']) ? [['ack' => $data['id']]] : [];

                // Presence sent as a message: sent on, never stored.
            case 3:
                Reverb::relay($this->channel(), $encoded, $socket);

                return [];

            default:
                return [];
        }
    }

    /** The whole document as one Yjs update, or null if nobody has written in it. */
    public function state(): ?string
    {
        return app(Store::class)->state($this->key);
    }

    /** Store a Yjs update you already have. Nobody is told. Editors get it when they next sync. */
    public function append(string $update): void
    {
        app(Store::class)->append($this->key, $update);
    }

    /**
     * Add a paragraph to the end of a Tiptap document, store it and send it
     * to every open editor. The one server edit this spike has.
     */
    public function appendParagraph(string $text): void
    {
        $update = yrby_tiptap_append_paragraph($this->state(), $text);
        app(Store::class)->append($this->key, $update);
        Reverb::relay($this->channel(), base64_encode(yrby_update_frame($update)), null);
    }

    /** The document as HTML. `$editor` is `tiptap`, `prosemirror` or `lexical`. */
    public function toHtml(string $editor = 'tiptap'): ?string
    {
        $state = $this->state();

        return $state === null ? null : yrby_to_html($state, $editor);
    }

    /** The document as plain text, one line per block. */
    public function toText(string $editor = 'tiptap'): ?string
    {
        $state = $this->state();

        return $state === null ? null : yrby_to_text($state, $editor);
    }

    /** The document's row: its key and the record it belongs to. */
    public function row(): ?Document
    {
        return app(Store::class)->find($this->key);
    }

    /** Delete the document and every change stored for it. */
    public function forget(): void
    {
        app(Store::class)->delete($this->key);
    }
}
