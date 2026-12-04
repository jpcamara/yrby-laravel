<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        Schema::table('users', function (Blueprint $table) {
            $table->bigInteger('team_id')->default(0);
        });
        Schema::create('posts', function (Blueprint $table) {
            $table->id();
            $table->bigInteger('team_id');
            $table->string('title');
            $table->timestamps();
        });
    }
};
