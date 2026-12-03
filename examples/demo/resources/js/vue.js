// The Vue page: mounts resources/js/vue/Post.vue with what the handler put
// on #root, the way Inertia hands a page its props.
import { createApp, h, ref } from "vue";
import Post from "./vue/Post.vue";

const root = document.querySelector("#root");
const { body, userName } = root.dataset;

createApp({
  setup() {
    // A new key remounts Post, which closes the document and opens it again.
    const mounts = ref(0);
    return () => [
      h("button", { type: "button", id: "remount", onClick: () => mounts.value++ }, "Remount"),
      h(Post, { key: mounts.value, body, userName }),
    ];
  },
}).mount(root);
