<?php

use App\Http\Controllers\LoginController;
use App\Http\Controllers\PostController;
use App\Models\Post;
use Illuminate\Support\Facades\Route;

Route::middleware('guest')->group(function () {
    Route::get('/login', [LoginController::class, 'show'])->name('login');
    Route::post('/login', [LoginController::class, 'login']);
});
Route::post('/logout', [LoginController::class, 'logout']);

Route::middleware('auth')->group(function () {
    Route::get('/', [PostController::class, 'index']);
    Route::get('/posts/{post}', [PostController::class, 'show']);
    Route::get('/posts/{post}/react', [PostController::class, 'showReact']);
    Route::get('/posts/{post}/vue', [PostController::class, 'showVue']);
    Route::get('/posts/{post}/read', [PostController::class, 'read']);
    Route::get('/posts/{post}/documents', [PostController::class, 'documents']);
    Route::post('/posts/{post}/review', [PostController::class, 'review']);
});

// A post's documents, at /yrby/post/{post}/{name}. This line is all the
// wiring they need. Every change comes through here, and so does every
// request to listen, so each is checked against the session and the policy.
Route::documents(Post::class, 'edit');
