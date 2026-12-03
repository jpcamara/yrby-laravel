//! The demo behind yrby.dev/laravel: a Laravel Rust app anyone can open,
//! where each visitor gets a room and everyone in a room edits one document
//! together. Nobody signs in, so the app defends itself in other ways: a
//! room's document has a size limit, each address has a rate limit, there
//! is a cap on rooms, and a room nobody has written in for a day is
//! deleted.
//!
//! It runs behind a proxy that serves it under a path and strips that path
//! before the request gets here (`LIVE_PREFIX`), so the app's own routes
//! start at `/`.
//!
//! On yrby.dev it is the whole `/laravel` page. The site supplies its own
//! `resources/views/room.html`, which is why the app has a `highlight`
//! filter for that page's code samples.

use std::process::ExitCode;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use laravel::Application;
use laravel::config::Section;
use laravel::db;
use laravel::http::middleware::{LimitBody, Throttle};
use laravel::prelude::*;
use laravel::view::View;
use laravel::view::minijinja::Value as Markup;
use serde_json::Value;
use syntect::easy::HighlightLines;
use syntect::highlighting::{Theme, ThemeSet};
use syntect::html::{IncludeBackground, styled_line_to_highlighted_html};
use syntect::parsing::SyntaxSet;
use syntect::util::LinesWithEndings;
use yrby_laravel::YrbyServiceProvider;

/// The most a room's document may take in the database.
const ROOM_BYTES: i64 = 256 * 1024;
/// The most rooms the app keeps at once.
const ROOMS: i64 = 2_000;

#[derive(Clone, Section)]
pub struct Live {
    /// The path the proxy serves the app under, such as `/laravel`.
    /// Links and URLs the pages use start with it.
    #[env("LIVE_PREFIX")]
    pub prefix: String,
    /// The least time, in seconds, between two looks for rooms to delete.
    #[env("LIVE_SWEEP_EVERY", default = 600)]
    pub sweep_every: u64,
}

fn main() -> ExitCode {
    Application::configure()
        // Reads `Live` from the environment.
        .with_config(|config, env| {
            config.discover(env!("CARGO_CRATE_NAME"), env);
        })
        // Adds yrby's two tables to `migrate`.
        .with_providers(|providers| {
            providers.add(YrbyServiceProvider);
        })
        .with_views(|views, _| {
            views.minijinja(|environment| {
                environment.add_filter("highlight", highlight);
            });
        })
        .with_middleware(|middleware, _| {
            // The proxy is on this machine. Its X-Forwarded-For is the
            // visitor's address, which is what the rate limit counts by.
            middleware.trust_proxies(["127.0.0.1/32", "::1/128"]);
        })
        .with_routing(|routing, _| {
            // No session and no CSRF check: nobody signs in, so there is
            // nothing for either to protect, and the app sets no cookies.
            routing.health("/up").routes(|route: &mut Router| {
                route.get("/", enter);
                route.get("/r/{room}", show);
                // Where the app was served on yrby.dev at first.
                route.get("/live", moved);
                route.get("/live/r/{room}", moved_room);
                // A room's document. The editor posts each change here.
                // yrby saves it, then sends it to everyone else in the
                // room through Reverb.
                route
                    .post("/r/{room}/body", sync)
                    .middleware(LimitBody::bytes(128 * 1024))
                    .middleware(Throttle::per_minute(900).bucket("live"));
            });
        })
        .run()
}

/// `GET /`: the page, with a new room.
async fn enter(live: Section<Live>) -> laravel::Result<View> {
    sweep(live.sweep_every).await?;
    Ok(page(&live, laravel::str::random(10), false))
}

/// `GET /r/{room}`: the page, in a room someone shared.
async fn show(Params(room): Params<String>, live: Section<Live>) -> laravel::Result<View> {
    Ok(page(&live, a_room(room)?, true))
}

fn page(live: &Live, room: String, shared: bool) -> View {
    view(
        "room",
        data! {
            base => &live.prefix,
            // Whether the visitor came by a room's link.
            shared => shared,
            path => format!("{}/r/{room}", live.prefix),
            // The URL of the document's route, for the page's tag.
            body => format!("{}/r/{room}/body", live.prefix),
        },
    )
    // A room is one visitor's, so nothing in front may keep a copy.
    .with_header("cache-control", "no-store")
}

async fn moved(live: Section<Live>) -> Redirect {
    Redirect::to(format!("{}/", live.prefix))
}

async fn moved_room(
    Params(room): Params<String>,
    live: Section<Live>,
) -> laravel::Result<Redirect> {
    Ok(Redirect::to(format!("{}/r/{}", live.prefix, a_room(room)?)))
}

/// `POST /r/{room}/body`: one request from a room's editor.
async fn sync(Params(room): Params<String>, request: Request) -> laravel::Result<Json<Value>> {
    let key = format!("live/{}", a_room(room)?);
    let size = db::query!(
        "SELECT COALESCE(LENGTH(d.state), 0)
              + COALESCE((SELECT SUM(LENGTH(u.payload)) FROM y_document_updates u
                          WHERE u.document_id = d.id), 0)
         FROM y_documents d WHERE d.key = {key}"
    )
    .scalar::<i64>()
    .await?;
    match size {
        Some(size) if size > ROOM_BYTES => {
            // A 403 is what the editor takes as "stop": it gives up on the
            // document and the page says so. Any other failure it retries.
            return Err(laravel::abort_with(
                403,
                "This room is full. Open a new one to keep writing.",
            ));
        }
        Some(_) => {}
        // A room nobody has written in yet. There is room for it unless
        // the app is at its cap.
        None => {
            let rooms = db::query!("SELECT COUNT(*) FROM y_documents WHERE key LIKE 'live/%'")
                .scalar::<i64>()
                .await?
                .unwrap_or(0);
            if rooms >= ROOMS {
                return Err(laravel::abort_with(
                    403,
                    "The demo is busy. Try again in a while.",
                ));
            }
        }
    }
    yrby_laravel::document(key).sync(&request).await
}

/// A room's name comes from the URL, so it is checked before it goes into
/// a document's key: letters, digits, `_` and `-`, and not long.
fn a_room(room: String) -> laravel::Result<String> {
    let valid = (6..=24).contains(&room.len())
        && room
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    if valid {
        Ok(room)
    } else {
        Err(laravel::abort(404))
    }
}

/// Delete the rooms nobody has written in for a day. It runs when someone
/// asks for a new room, at most once every `every` seconds.
async fn sweep(every: u64) -> laravel::Result<()> {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let last = LAST.load(Ordering::Relaxed);
    if now.saturating_sub(last) < every
        || LAST
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return Ok(());
    }
    let cutoff = laravel::now().minus(1.days()).timestamp();
    let stale = db::query!(
        "SELECT d.key FROM y_documents d
         WHERE d.key LIKE 'live/%' AND d.updated_at < {cutoff}
           AND NOT EXISTS (SELECT 1 FROM y_document_updates u
                           WHERE u.document_id = d.id AND u.created_at >= {cutoff})"
    )
    .select()
    .await?;
    for room in stale {
        let key: String = room.try_get("key")?;
        yrby_laravel::document(key).forget().await?;
    }
    Ok(())
}

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
static THEME: LazyLock<Theme> = LazyLock::new(|| {
    let mut themes = ThemeSet::load_defaults().themes;
    themes
        .remove("InspiredGitHub")
        .expect("syntect ships this theme")
});

/// `{% filter highlight("rust") %}...{% endfilter %}`: a code sample as
/// highlighted HTML, for a page that explains itself. It writes what
/// yrby.dev's other pages get from Commonmarker, which uses the same
/// highlighter and theme, so samples look the same across the site.
fn highlight(source: String, language: String) -> Markup {
    let syntax = SYNTAXES
        .find_syntax_by_token(&language)
        .unwrap_or_else(|| SYNTAXES.find_syntax_plain_text());
    let mut highlighter = HighlightLines::new(syntax, &THEME);
    let mut html = format!(
        "<pre lang=\"{}\" style=\"background-color:#ffffff;\"><code>",
        language.replace(|character: char| !character.is_ascii_alphanumeric(), "")
    );
    let source = format!("{}\n", source.trim());
    for line in LinesWithEndings::from(&source) {
        let line = highlighter
            .highlight_line(line, &SYNTAXES)
            .ok()
            .and_then(|regions| {
                styled_line_to_highlighted_html(&regions, IncludeBackground::No).ok()
            })
            // A line the highlighter can't read is shown plain.
            .unwrap_or_else(|| laravel::view::minijinja::HtmlEscape(line).to_string());
        html.push_str(&line);
    }
    html.push_str("</code></pre>");
    Markup::from_safe_string(html)
}
