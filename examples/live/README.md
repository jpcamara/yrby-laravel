# The app behind yrby.dev/laravel

A Laravel Rust app anyone can open. Each visitor gets a room, and everyone
in a room edits one document together: text, carets and names, saved in
SQLite and sent through Reverb. Nobody signs in.

[yrby.dev/laravel](https://yrby.dev/laravel) is this app. The rest of that
site is a Rails app, and the proxy in front of both sends `/laravel` here.
The page you get there is the site's own template, rendered by this app
(see [The page on yrby.dev](#the-page-on-yrbydev)). Run from this
directory, the app shows a plain page of its own.
For the smallest app, see [`examples/minimal`](../minimal). For sign-in and
a policy, see [`examples/demo`](../demo).

## Run it

```sh
cd js && npm install && npm run build && cd ..   # the browser package, once
cd examples/live
npm install && npm run build        # bundles the page's JavaScript
cargo run -- key:generate           # creates .env from .env.example
cargo run -- migrate
cargo run                           # http://localhost:8000
cargo run -- reverb:start           # in another terminal
```

Open http://localhost:8000 and the page has a new room. Open the room's
link in a second window and type in either.

## What it does in place of sign-in

Anyone on the internet can write here, so the app limits what a visitor can
do:

- **A room's name is checked** before it becomes part of a document's key:
  6 to 24 letters, digits, `_` and `-`.
- **A room's document may take 256 KB** in the database. Past that its route
  answers `403`, which the editor takes as "stop", and the page says the
  room is full.
- **There are at most 2,000 rooms.** A new one past that is refused the same
  way.
- **Each address gets 900 requests a minute** to the document route
  (Laravel's `Throttle`), and a request body may be 128 KB.
- **A room nobody has written in for a day is deleted,** with its changes.
  The check runs when someone asks for a new room, at most every ten
  minutes (`LIVE_SWEEP_EVERY`, in seconds).
- **The app sets no cookies.** Its routes run without the session or the
  CSRF check, since there is no signed-in user for either to protect.
- **Opening a room writes nothing.** A room has a row only once someone
  types in it.

## Running under a path of another site

On yrby.dev the app is not at the root of a domain. Caddy serves it under
`/laravel` and Reverb under `/laravel/reverb`, and strips those paths
before passing requests on, so the app's own routes start at `/`:

```
handle_path /laravel/reverb/* {
	reverse_proxy 127.0.0.1:4711
}
handle_path /laravel/* {
	reverse_proxy 127.0.0.1:4710
}
handle /laravel {
	rewrite * /
	reverse_proxy 127.0.0.1:4710
}
```

Check how your host treats custom Caddy lines before adding these. On
Hatchbox they replace the app's whole routing block instead of adding to
it, so the block has to be kept alongside them (yrby's `site/README.md`
has the full config).

Two settings tell the app about that:

| Setting | What it is |
|---|---|
| `LIVE_PREFIX=/laravel` | The path the app is served under. The links and URLs its pages use start with it. |
| `YRBY_REVERB_URL=https://yrby.dev/laravel/reverb` | Where browsers reach Reverb. The app itself still publishes straight to Reverb on `REVERB_HOST` and `REVERB_PORT`. |

`npm run e2e:live` (from `js/`) runs the app this way, behind a small proxy
that does what the Caddy lines do.

## The page on yrby.dev

The app renders one view, `room`, for `/` (a new room) and `/r/{room}` (a
room someone shared). It gives the view four values:

| Value | What it is |
|---|---|
| `body` | The URL of the room's document, for `{{ yrby_document(body) }}`. |
| `path` | The room's own URL, for a link to share. |
| `base` | The path the app is served under, for links and the script. |
| `shared` | Whether the visitor came by a room's link. |

yrby.dev replaces `resources/views/room.html` with its own page, which
extends the site's layout and explains yrby-laravel around the editor. The
site's repository holds that template, and its deploy copies it in after
unpacking this app. Two things here exist for that page:

- **`{% filter highlight("rust") %}`** turns a code sample into highlighted
  HTML with [syntect](https://crates.io/crates/syntect), in the theme the
  site's other pages use, so samples look the same across the site.
- **`public/build/room.js`** binds the editor to the page's
  `<yrby-document>`. It fills in `#me`, `#status` and `#people` if the page
  has them. If the page has an `#editor-toolbar`, each `button[data-command]` in it
  runs that formatting command (`bold`, `taskList`, `undo` and so on), and
  the bar is shown once the document has synced.

## How it gets to the server

The server never compiles Rust. [`.github/workflows/live.yml`](../../.github/workflows/live.yml)
builds the binary and the page's JavaScript on every change and publishes
them as the [`live` release](https://github.com/jpcamara/yrby-laravel/releases/tag/live).
On the server, each deploy downloads that, unpacks it and runs
[`deploy/install`](deploy/install):

```sh
mkdir -p ~/yrby-laravel-live
curl -fsSL https://github.com/jpcamara/yrby-laravel/releases/download/live/yrby-laravel-live-x86_64-linux.tar.gz \
  | tar -xz -C ~/yrby-laravel-live
~/yrby-laravel-live/install https://yrby.dev /laravel /laravel/reverb 4710 4711
```

`install` writes `.env` from its arguments, keeps the app key and the Reverb
secret it generated the first time, and migrates. Two processes then run
from that directory: `./yrby-laravel-live` and
`./yrby-laravel-live reverb:start`.

Laravel's documentation describes `reverb:start` as a server for local
development: one process, with its connections in memory. That is enough
for one demo on one machine. An app with real traffic should use a managed
Reverb, which here would mean changing the `REVERB_*` lines and
`YRBY_REVERB_URL`.
