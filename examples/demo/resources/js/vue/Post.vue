<!--
  The same post, as a Vue component: what a page looks like in an app whose
  pages are Vue. useDocument is the whole browser side.
-->
<script setup lang="ts">
import { useDocument } from "yrby-laravel/vue";
import Editor from "./Editor.vue";

// `body` is the document's URL: the handler passed `post.document("body")`.
const props = defineProps<{ body: string; userName: string }>();

const user = { name: props.userName, color: "#7c3aed" };
const { document, refused } = useDocument(() => props.body, { user });
</script>

<template>
  <p class="muted">
    <span id="status" :data-state="refused ? 'no access' : document ? 'synced' : 'connecting'">{{ refused ? `no access (${refused})` : document ? "synced" : "connecting" }}</span>
  </p>
  <!-- `document` is null until it has caught up with the server. -->
  <Editor v-if="document" :document="document" :user="user" :editable="!refused" />
</template>
