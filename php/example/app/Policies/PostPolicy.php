<?php

namespace App\Policies;

use App\Models\Post;
use App\Models\User;

class PostPolicy
{
    /** Everyone on a post's team may edit it. */
    public function edit(User $user, Post $post): bool
    {
        return $user->team_id === $post->team_id;
    }
}
