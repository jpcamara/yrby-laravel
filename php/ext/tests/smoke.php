<?php
// A walk through every function of the extension, with no framework.
echo "loaded: ", extension_loaded("yrby") ? "yes" : "no", "\n";
echo "functions: ", implode(", ", array_keys((new ReflectionExtension("yrby"))->getFunctions())), "\n";

$first = yrby_tiptap_append_paragraph(null, "Hello from PHP");
$compacted = yrby_compact(null, [$first]);
echo "html: ", yrby_to_html($compacted["state"], "tiptap"), "\n";
echo "text: ", yrby_to_text($compacted["state"], "tiptap"), "\n";

$second = yrby_tiptap_append_paragraph($compacted["state"], "A second <paragraph>");
$frame = yrby_update_frame($second);
$change = yrby_change($frame);
echo "frame kind: ", yrby_frame_kind($frame), ", stores what was sent: ", var_export($change["update"] === $second, true), "\n";

$handshake = yrby_handshake($compacted["state_vector"], [$second]);
echo "handshake kind: ", yrby_frame_kind($handshake), "\n";

$newcomer = yrby_handshake(null, []);
$answer = yrby_answer($newcomer, $compacted["state"], [$second]);
echo "answer kinds: ", implode(",", array_map("yrby_frame_kind", $answer)), "\n";
echo "merged: ", yrby_to_html(yrby_merged_state($compacted["state"], [$second]), "tiptap"), "\n";

try {
    yrby_to_html("\xff\xff\xff\xff\xff", "tiptap");
    echo "bad bytes were accepted\n";
} catch (Throwable $error) {
    echo "bad bytes refused: ", $error->getMessage(), "\n";
}
$hostile = "\x00\x02\xff\xff\xff\xff\xff\xff\xff\xff\x7f";
echo "hostile frame: kind ", yrby_frame_kind($hostile), ", change ", var_export(yrby_change($hostile), true), "\n";
