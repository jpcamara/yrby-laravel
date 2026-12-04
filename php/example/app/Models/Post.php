<?php

namespace App\Models;

use Illuminate\Database\Eloquent\Model;
use Yrby\Laravel\Collaborative;

class Post extends Model
{
    // A post has collaborative documents: $post->document('body').
    use Collaborative;

    protected $fillable = ['title', 'team_id'];
}
