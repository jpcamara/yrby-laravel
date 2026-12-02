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

// The post's body is a route in the app, which checks on every request that
// this person is signed in and may edit the post. If it ever says no, the
// document stops syncing and the page says so.
let refused = null;
const { doc, provider, awareness, session } = openDocument(`/posts/${postId}/body`, {
  echo,
  user,
  onRefused(httpStatus) {
    refused = httpStatus;
    editor.setEditable(false);
    showStatus();
  },
});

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
function showStatus() {
  if (refused) status.textContent = `no access (${refused})`;
  else status.textContent = session.hasPending ? `${provider.status}, saving` : provider.status;
}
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

// The button asks the server to write into the document itself (see
// `posts::review`). Nothing here applies the change: it arrives the way
// everyone else's changes do.
document.querySelector("#review").addEventListener("click", async () => {
  const token = document.cookie.split("; ").find((pair) => pair.startsWith("XSRF-TOKEN="));
  await fetch(`/posts/${postId}/review`, {
    method: "POST",
    headers: {
      accept: "application/json",
      "x-xsrf-token": decodeURIComponent(token?.slice("XSRF-TOKEN=".length) ?? ""),
    },
  });
});

// For the browser test, and for poking at it from the console.
window.yrby = { editor, session };
