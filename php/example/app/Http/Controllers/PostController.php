<?php

namespace App\Http\Controllers;

use App\Models\Post;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\Gate;

class PostController extends Controller
{
    public function index(Request $request)
    {
        $posts = Post::query()->where('team_id', $request->user()->team_id)->orderBy('id')->get()
            ->each(fn (Post $post) => $post->written = $post->document('body')->state() !== null);

        return view('posts', ['posts' => $posts, 'name' => $request->user()->name]);
    }

    public function show(Request $request, Post $post)
    {
        Gate::authorize('edit', $post);
        $user = $request->user();
        $colors = ['#2563eb', '#db2777', '#059669', '#d97706', '#7c3aed'];

        return view('post', [
            'post_id' => $post->id,
            'title' => $post->title,
            'name' => $user->name,
            'body' => $post->document('body'),
            'user' => ['name' => $user->name, 'color' => $colors[strlen($user->name) % count($colors)]],
        ]);
    }

    public function showReact(Request $request, Post $post)
    {
        Gate::authorize('edit', $post);

        return view('post_react', ['title' => $post->title, 'name' => $request->user()->name, 'body' => $post->document('body')]);
    }

    public function showVue(Request $request, Post $post)
    {
        Gate::authorize('edit', $post);

        return view('post_vue', ['title' => $post->title, 'name' => $request->user()->name, 'body' => $post->document('body')]);
    }

    // The post as a page to read: the server renders the document itself.
    public function read(Request $request, Post $post)
    {
        Gate::authorize('edit', $post);

        return view('post_read', [
            'post_id' => $post->id,
            'title' => $post->title,
            'name' => $request->user()->name,
            'body' => $post->document('body')->toHtml() ?? '',
            'text' => $post->document('body')->toText() ?? '',
        ]);
    }

    public function documents(Post $post)
    {
        Gate::authorize('edit', $post);

        return $post->documents()->orderBy('id')->get()->map->only(['name', 'key'])->values();
    }

    // The server edits the same document.
    public function review(Request $request, Post $post)
    {
        Gate::authorize('edit', $post);
        $post->document('body')->appendParagraph("Reviewed by {$request->user()->name}.");

        return ['changed' => true];
    }
}
