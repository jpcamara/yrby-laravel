<?php

namespace App\Providers;

use App\Models\Post;
use Illuminate\Database\Eloquent\Relations\Relation;
use Illuminate\Support\ServiceProvider;

class AppServiceProvider extends ServiceProvider
{
    public function boot(): void
    {
        // Short names for polymorphic relationships, as Laravel recommends.
        // yrby uses the same name in a document's key and URL.
        Relation::enforceMorphMap(['post' => Post::class]);
    }
}
