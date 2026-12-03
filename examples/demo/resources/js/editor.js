// The editor page. The view's `yrby_document(body)` puts a <yrby-document>
// in the page, which opens the post's document, and this hands it to an
// editor. There is no Echo to set up: the
// document's route says where the app's Reverb server is.
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import Collaboration from "@tiptap/extension-collaboration";
import CollaborationCaret from "@tiptap/extension-collaboration-caret";
import "yrby-laravel/element";

const status = document.querySelector("#status");
const people = document.querySelector("#people");
let editor;

// Every <yrby-document> in the app announces itself here once its document
// has caught up with the server, so this is written once, whatever the
// model. `target` is the element, and `detail` is its document.
document.addEventListener("yrby:synced", ({ target, detail }) => {
  const { doc, provider, awareness, session, user } = detail;
  editor = new Editor({
    element: target,
    extensions: [
      // The document keeps its own history, so Tiptap's undo is turned off.
      StarterKit.configure({ undoRedo: false }),
      Collaboration.configure({ document: doc }),
      CollaborationCaret.configure({ provider, user }),
    ],
  });
  // The element left the page, or now names another document.
  detail.signal.addEventListener("abort", () => editor.destroy(), { once: true });

  // The rest is this page's own interface: a status line and a "here now" list.
  const showStatus = () => {
    if (target.dataset.refused) status.textContent = `no access (${target.dataset.refused})`;
    else status.textContent = session.hasPending ? `${provider.status}, saving` : provider.status;
  };
  provider.onStatusChange(showStatus);
  showStatus();

  const showPeople = () => {
    const names = [...awareness.getStates()]
      .filter(([clientId, state]) => clientId !== doc.clientID && state?.user?.name)
      .map(([, state]) => state.user.name);
    people.textContent = names.length ? [...new Set(names)].sort().join(", ") : "just you";
  };
  awareness.on("change", showPeople);
  showPeople();

  // For the browser test, and for poking at it from the console.
  window.yrby = { editor, session };
});

// The app said no: the route checks on every request that this person is
// signed in and may edit the post. The document has stopped syncing, so stop
// them typing into it.
document.addEventListener("yrby:refused", ({ target, detail }) => {
  target.dataset.refused = detail.status;
  editor?.setEditable(false);
  status.textContent = `no access (${detail.status})`;
});

// The button asks the server to write into the document itself (see
// `posts::review`). Nothing here applies the change: it arrives the way
// everyone else's changes do.
document.querySelector("#review").addEventListener("click", async (event) => {
  const { postId } = event.currentTarget.dataset;
  const token = document.cookie.split("; ").find((pair) => pair.startsWith("XSRF-TOKEN="));
  await fetch(`/posts/${postId}/review`, {
    method: "POST",
    headers: {
      accept: "application/json",
      "x-xsrf-token": decodeURIComponent(token?.slice("XSRF-TOKEN=".length) ?? ""),
    },
  });
});
