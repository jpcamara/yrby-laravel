// The whole browser side: the page's <yrby-document> opens the document, and
// this hands it to an editor.
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import Collaboration from "@tiptap/extension-collaboration";
import CollaborationCaret from "@tiptap/extension-collaboration-caret";
import "yrby-laravel/element";

// Nobody signs in here, so each window makes up a name for its caret.
const names = ["Ada", "Grace", "Linus", "Margaret", "Alan", "Barbara"];
const colors = ["#2563eb", "#db2777", "#059669", "#d97706", "#7c3aed", "#0891b2"];
const pick = Math.floor(Math.random() * names.length);
const user = { name: names[pick], color: colors[pick] };
document.querySelector("yrby-document").setAttribute("user", JSON.stringify(user));

// Written once for every <yrby-document> in the app: it fires when the
// element's document has caught up with the server.
document.addEventListener("yrby:synced", ({ target, detail }) => {
  const editor = new Editor({
    element: target,
    extensions: [
      // The document keeps its own history, so Tiptap's undo is turned off.
      StarterKit.configure({ undoRedo: false }),
      Collaboration.configure({ document: detail.doc }),
      CollaborationCaret.configure({ provider: detail.provider, user: detail.user }),
    ],
  });
  detail.signal.addEventListener("abort", () => editor.destroy(), { once: true });

  // For the browser test, and for poking at it from the console.
  window.yrby = { editor, provider: detail.provider };
});
