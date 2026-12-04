@extends('layout')
@section('title', $title)
@section('body')
<div class="heading">
    <h1>{{ $title }}</h1>
    <span class="muted">the React page</span>
</div>
<div id="root"
     data-body="{{ $body }}"
     data-user-name="{{ $name }}"></div>
<script type="module" src="/build/react.js"></script>
@endsection
