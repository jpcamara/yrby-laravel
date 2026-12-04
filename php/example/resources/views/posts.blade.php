@extends('layout')
@section('body')
<h1>Posts</h1>
<ul class="posts">
    @forelse ($posts as $post)
    <li><a href="/posts/{{ $post->id }}">{{ $post->title }}</a>@if ($post->written)<span class="muted">has a draft</span>@endif</li>
    @empty
    <li class="muted">Your team has no posts.</li>
    @endforelse
</ul>
@endsection
