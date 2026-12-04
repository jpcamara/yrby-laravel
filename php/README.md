# yrby-laravel for Laravel (PHP)

This is a spike, to find out whether yrby-laravel can run on Laravel's PHP framework as well as on Laravel Rust. It can: the demo app from `examples/demo` is ported to Laravel 13 here, and both end-to-end suites pass against it without any changes to the browser package.

It isn't published and it isn't finished. See [what's missing](#whats-missing) before reading too much into it.

## How it works

The browser side is the same `yrby-laravel` npm package. It only talks to a route and to Reverb, so it doesn't know or care which Laravel is on the other end.

The server side has two parts:

- [`ext/`](ext) is a PHP extension written in Rust with [ext-php-rs](https://github.com/extphprs/ext-php-rs). It wraps `yrby-core`, which is the same crate the Ruby gem and the Laravel Rust package use, so the sync rules and the checks on what a browser sends are the same code everywhere. It has no state and does no I/O. You give it bytes from the database or the request, and it gives back the bytes to store or send.
- [`src/`](src) is an ordinary Laravel package. It has the migration, `Route::documents`, a `Collaborative` trait for Eloquent models, the Reverb relay and a Blade directive.

Here's what using it looks like:

```php
// app/Models/Post.php
class Post extends Model
{
    use Collaborative;
}

// routes/web.php
Route::documents(Post::class, 'edit');   // 'edit' is the policy method

// a controller
return view('post', ['body' => $post->document('body')]);
```

```blade
@yrbyDocument($body, ['user' => $user])
```

A record's documents are a normal relationship (`$post->documents`), and `$post->document('body')->toHtml()` renders one on the server.

## Running it

You need Docker. From the repository root:

```sh
cd js && npm install && npm run build
E2E_APP=php npm run e2e            # Node clients
E2E_APP=php npm run e2e:browser    # real browsers
```

That builds the extension, creates a fresh Laravel app with Reverb, installs this package into it through Composer, copies the demo from [`example/`](example) over the top, and runs the same checks the Laravel Rust demo gets.

## What's missing

- It has only run on SQLite, PHP 8.4 and Linux. Binary columns are bound as blobs so that PostgreSQL and MySQL should work, but I haven't tried them.
- The extension is built from source in the image. There's no PIE package or prebuilt binary yet, and that's the part that decides how easy this is to install.
- There's no encryption at rest, no `Route::document` for a single document, and no Lexxy renderer.
- Editing a document from the server is one helper, `appendParagraph`. A real API for that needs a design of its own, since PHP can't hold a `yrs` document the way Rust can.
- The tests run on `php artisan serve`, not on FPM or Octane.
