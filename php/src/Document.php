<?php

namespace Yrby\Laravel;

use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Relations\MorphTo;

/**
 * A row of yrby's y_documents table: a document's key and the record it
 * belongs to. Its contents are left hidden, so loading a record's documents
 * doesn't serialize every snapshot. Read them with $record->document($name).
 */
class Document extends Model
{
    protected $table = 'y_documents';

    protected $hidden = ['state', 'state_vector'];

    public function record(): MorphTo
    {
        return $this->morphTo();
    }
}
