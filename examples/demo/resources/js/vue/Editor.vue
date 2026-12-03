<script setup lang="ts">
import Collaboration from "@tiptap/extension-collaboration";
import CollaborationCaret from "@tiptap/extension-collaboration-caret";
import StarterKit from "@tiptap/starter-kit";
import { EditorContent, useEditor } from "@tiptap/vue-3";
import { watch } from "vue";
import type { OpenDocument } from "yrby-laravel";

const props = defineProps<{
  document: OpenDocument;
  user: { name: string; color: string };
  editable: boolean;
}>();

const editor = useEditor({
  editable: props.editable,
  extensions: [
    // The document keeps its own history, so Tiptap's undo is turned off.
    StarterKit.configure({ undoRedo: false }),
    Collaboration.configure({ document: props.document.doc }),
    CollaborationCaret.configure({ provider: props.document.provider, user: props.user }),
  ],
});
watch(() => props.editable, (editable) => editor.value?.setEditable(editable));

// For the browser test.
watch(editor, (editor) => (window.yrby = { editor, session: props.document.session }), { immediate: true });
</script>

<template>
  <EditorContent id="editor" class="card prose" :editor="editor" />
</template>
