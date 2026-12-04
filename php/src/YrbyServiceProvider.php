<?php

namespace Yrby\Laravel;

use Illuminate\Http\Request;
use Illuminate\Support\Facades\Blade;
use Illuminate\Support\Facades\Gate;
use Illuminate\Support\Facades\Route;
use Illuminate\Support\ServiceProvider;

/**
 * Adds yrby's migration, `Route::documents` and the `@yrbyDocument` Blade
 * directive. It adds no routes of its own: a document's route is your app's.
 */
class YrbyServiceProvider extends ServiceProvider
{
    public function register(): void
    {
        $this->mergeConfigFrom(__DIR__.'/../config/yrby.php', 'yrby');
        $this->app->singleton(Store::class, fn () => new Store(config('yrby.compact_every')));
    }

    public function boot(): void
    {
        $this->loadMigrationsFrom(__DIR__.'/../database/migrations');
        $this->publishes([__DIR__.'/../config/yrby.php' => config_path('yrby.php')], 'yrby-config');

        // @yrbyDocument($body, ['user' => $user, 'id' => 'editor'])
        Blade::directive('yrbyDocument', fn (string $expression) => "<?php echo \\Yrby\\Laravel\\YrbyServiceProvider::tag({$expression}); ?>");

        /*
         * One route for every document a model has, at
         * POST /yrby/{model}/{record}/{document}:
         *
         *     Route::documents(Post::class, 'edit');
         *
         * `$ability` is the policy method that decides who may edit. Every
         * change comes through here, and so does every request to listen,
         * so each one is checked. Leave it out and the route checks nothing.
         */
        Route::macro('documents', function (string $model, ?string $ability = null) {
            $name = CollaborativeDocument::morph($model);

            return Route::post("yrby/{$name}/{record}/{document}", function (Request $request, string $record, string $document) use ($model, $ability) {
                if ($ability !== null && $request->user() === null) {
                    abort(401);
                }
                $record = $model::query()->findOrFail($record);
                if ($ability !== null) {
                    Gate::authorize($ability, $record);
                }
                $declared = defined($model.'::DOCUMENTS') ? $model::DOCUMENTS : null;
                if ($declared !== null && ! in_array($document, $declared, true)) {
                    abort(404);
                }

                return $record->document($document)->sync($request);
            })->whereNumber('record')->where('document', '[A-Za-z0-9_-]+')->name("yrby.{$name}");
        });
    }

    public static function tag(CollaborativeDocument $document, array $attributes = []): string
    {
        return $document->tag($attributes)->toHtml();
    }
}
