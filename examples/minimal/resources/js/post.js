// The whole browser side: open the document, hand it to an editor.
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import Collaboration from "@tiptap/extension-collaboration";
import CollaborationCaret from "@tiptap/extension-collaboration-caret";
import { openDocument } from "yrby-laravel";

// Nobody signs in here, so each window makes up a name for its caret.
const names = ["Ada", "Grace", "Linus", "Margaret", "Alan", "Barbara"];
const colors = ["#2563eb", "#db2777", "#059669", "#d97706", "#7c3aed", "#0891b2"];
const pick = Math.floor(Math.random() * names.length);
const user = { name: names[pick], color: colors[pick] };

// The post's body is the route in src/main.rs. It also tells the page where
// Reverb is, so there is nothing else to configure.
const element = document.querySelector("#editor");
const { doc, provider } = openDocument(`/posts/${element.dataset.postId}/body`, { user });

const editor = new Editor({
  element,
  extensions: [
    // The document keeps its own history, so Tiptap's undo is turned off.
    StarterKit.configure({ undoRedo: false }),
    Collaboration.configure({ document: doc }),
    CollaborationCaret.configure({ provider, user }),
  ],
});

// For the browser test, and for poking at it from the console.
window.yrby = { editor, provider };
