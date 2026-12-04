<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Schema;

// yrby's two tables, the same ones its Rails engine and its Laravel Rust
// package use. A document is found by its key, and may also record which
// attribute (name) of which record (record_type, record_id) it holds.
return new class extends Migration
{
    public function up(): void
    {
        Schema::create('y_documents', function (Blueprint $table) {
            $table->id();
            $table->string('key')->unique();
            $table->nullableMorphs('record');
            $table->string('name')->nullable();
            $table->binary('state')->nullable();
            $table->binary('state_vector')->nullable();
            $table->timestamps();
            // One document per attribute of a record.
            $table->unique(['record_type', 'record_id', 'name']);
        });

        Schema::create('y_document_updates', function (Blueprint $table) {
            $table->id();
            $table->foreignId('document_id')->constrained('y_documents')->cascadeOnDelete();
            $table->binary('payload');
            $table->timestamp('created_at');
        });

        // A binary column is a 64 KB blob on MySQL and MariaDB, too small
        // for a document.
        if (in_array(DB::getDriverName(), ['mysql', 'mariadb'])) {
            DB::statement('ALTER TABLE y_documents MODIFY state LONGBLOB NULL');
            DB::statement('ALTER TABLE y_documents MODIFY state_vector MEDIUMBLOB NULL');
            DB::statement('ALTER TABLE y_document_updates MODIFY payload LONGBLOB NOT NULL');
        }
    }

    public function down(): void
    {
        Schema::dropIfExists('y_document_updates');
        Schema::dropIfExists('y_documents');
    }
};
