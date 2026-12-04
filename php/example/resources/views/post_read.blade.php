@extends('layout')
@section('title', $title)
@section('body')
<div class="heading">
    <h1>{{ $title }}</h1>
    <a class="button" href="/posts/{{ $post_id }}">Edit</a>
</div>
<p class="muted">Rendered on the server from the stored document, with no editor and no JavaScript.</p>
{{-- The renderer escapes the document's text and attribute values, so its
   output goes in as markup. --}}
<article id="body" class="card prose">{!! $body !!}</article>
<h2>As plain text</h2>
<pre id="text">{{ $text }}</pre>
@endsection
