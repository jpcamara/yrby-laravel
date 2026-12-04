<?php

return [
    // How many changes a document collects before they are folded into its
    // snapshot.
    'compact_every' => (int) env('YRBY_COMPACT_EVERY', 64),

    // Where browsers reach Reverb, when that isn't where the app does: behind
    // a proxy, or under a path, such as https://example.com/reverb.
    'reverb_url' => env('YRBY_REVERB_URL'),

    // The largest frame a browser may send, in bytes.
    'max_frame_bytes' => 8 * 1024 * 1024,
];
