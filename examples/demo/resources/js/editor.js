// The editor page. Sign-in already happened on the server, so this sets up
// Echo, opens the post's document, and hands it to an editor.
import Echo from "laravel-echo";
import Pusher from "pusher-js";
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import Collaboration from "@tiptap/extension-collaboration";
import CollaborationCaret from "@tiptap/extension-collaboration-caret";
import { openDocument } from "yrby-laravel";

const element = document.querySelector("#editor");
const { postId, userName, reverbKey, reverbHost, reverbPort } = element.dataset;
const status = document.querySelector("#status");
const people = document.querySelector("#people");

const echo = new Echo({
  broadcaster: "reverb",
  key: reverbKey,
  wsHost: reverbHost,
  wsPort: Number(reverbPort),
  forceTLS: false,
  enabledTransports: ["ws"],
  Pusher,
});

// Who this person is, for everyone else's carets and "here now" lists.
const colors = ["#2563eb", "#db2777", "#059669", "#d97706", "#7c3aed"];
const user = { name: userName, color: colors[userName.length % colors.length] };

// The app decides who gets a grant: the route answers 403 for a post the
// signed-in person may not edit.
let opened;
try {
  // SPIKE: ?mode=signed uses a temporary signed URL, ?mode=session no grant.
  const mode = new URLSearchParams(location.search).get("mode") ?? "grant";
  opened = mode === "session"
    ? await openDocument("", { echo, user, name: "body", documentUrl: `/posts/${postId}/sync` })
    : await openDocument(`/posts/${postId}/${mode === "signed" ? "signed" : "grant"}`, { echo, user });
} catch (error) {
  status.textContent = error.status ? `no access (${error.status})` : "couldn't open the document";
  throw error;
}
const { doc, provider, awareness, session } = opened;

const editor = new Editor({
  element,
  extensions: [
    // The document keeps its own history, so Tiptap's undo is turned off.
    StarterKit.configure({ undoRedo: false }),
    Collaboration.configure({ document: doc }),
    CollaborationCaret.configure({ provider, user }),
  ],
});

// The rest is this page's own interface: a status line and a "here now" list.
const showStatus = () => {
  status.textContent = session.hasPending ? `${provider.status}, saving` : provider.status;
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
