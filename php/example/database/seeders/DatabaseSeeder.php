<?php

namespace Database\Seeders;

use App\Models\Post;
use App\Models\User;
use Illuminate\Database\Seeder;

class DatabaseSeeder extends Seeder
{
    public function run(): void
    {
        foreach ([['Ada', 'ada@example.com', 1], ['Grace', 'grace@example.com', 1], ['Mallory', 'mallory@example.com', 2]] as [$name, $email, $team]) {
            User::firstOrCreate(['email' => $email], ['name' => $name, 'password' => 'password', 'team_id' => $team]);
        }
        foreach ([['Team notes', 1], ["Mallory's plans", 2], ['Scratch pad', 1]] as [$title, $team]) {
            Post::firstOrCreate(['title' => $title], ['team_id' => $team]);
        }
    }
}
