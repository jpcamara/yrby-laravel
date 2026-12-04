<?php

namespace Yrby\Laravel;

use Illuminate\Database\Eloquent\Relations\MorphMany;

/**
 * For an Eloquent model whose attributes are collaborative documents.
 *
 *     class Post extends Model
 *     {
 *         use Collaborative;
 *     }
 *
 * A model serves any document name by default. To pin the list down, give
 * the model a DOCUMENTS constant: `const DOCUMENTS = ['body', 'summary'];`
 */
trait Collaborative
{
    /** The document that holds one of this record's attributes. */
    public function document(string $name): CollaborativeDocument
    {
        return CollaborativeDocument::of($this, $name);
    }

    /** Every document this record has, as an ordinary relationship. */
    public function documents(): MorphMany
    {
        return $this->morphMany(Document::class, 'record');
    }
}
