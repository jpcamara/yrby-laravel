@extends('layout')
@section('title', 'Sign in')
@section('body')
<h1>Sign in</h1>
<p class="muted">Try ada@example.com or grace@example.com (same team), or mallory@example.com (another team). The password is "password".</p>
<form method="POST" action="/login">
    @csrf
    <label for="email">Email</label>
    <input id="email" name="email" type="email" value="{{ old('email') }}" required autofocus>
    @error('email')<p class="error">{{ $message }}</p>@enderror
    <label for="password">Password</label>
    <input id="password" name="password" type="password" required>
    @error('password')<p class="error">{{ $message }}</p>@enderror
    <p><button class="primary" type="submit">Sign in</button></p>
</form>
@endsection
