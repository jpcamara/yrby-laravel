// The editor page: sign-in already happened on the server, so this only has
// to ask for a grant, open the document, and hand it to an editor.
import Echo from "laravel-echo";
import Pusher from "pusher-js";
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import Collaboration from "@tiptap/extension-collaboration";
import CollaborationCaret from "@tiptap/extension-collaboration-caret";
import { DocumentSessionStore } from "yrby-client";
import { createLaravelConsumer } from "yrby-laravel";

const element = document.querySelector("#editor");
const { postId, userName, reverbKey, reverbHost, reverbPort } = element.dataset;
const status = document.querySelector("#status");
const people = document.querySelector("#people");

// Echo authorizes the private channel with POST /broadcasting/auth. The
// browser sends the session cookie, and Echo adds the CSRF token it finds in
// <meta name="csrf-token">.
const echo = new Echo({
  broadcaster: "reverb",
  key: reverbKey,
  wsHost: reverbHost,
  wsPort: Number(reverbPort),
  forceTLS: false,
  enabledTransports: ["ws"],
  Pusher,
});
const store = DocumentSessionStore.for(createLaravelConsumer({ echo }));

// The app decides who gets a grant: this route answers 403 for a post the
// signed-in user may not edit. `refresh` lets the session fetch a new grant
// when this one expires.
const grantUrl = `/posts/${postId}/grant`;
const response = await fetch(grantUrl, { headers: { accept: "application/json" } });
if (!response.ok) {
  status.textContent = `no access (${response.status})`;
  throw new Error(`grant refused: ${response.status}`);
}
const { grant } = await response.json();
const lease = store.acquire({ channel: "yrby", grant, name: "body", refresh: grantUrl });
const { session } = lease;

const colors = ["#2563eb", "#db2777", "#059669", "#d97706", "#7c3aed"];
const user = { name: userName, color: colors[session.doc.clientID % colors.length] };
lease.setPresence({ user });

const editor = new Editor({
  element,
  extensions: [
    // The document keeps its own history, so Tiptap's undo is turned off.
    StarterKit.configure({ undoRedo: false }),
    Collaboration.configure({ document: session.doc }),
    CollaborationCaret.configure({ provider: session.provider, user }),
  ],
});

const showStatus = () => {
  status.textContent = session.hasPending ? `${session.provider.status}, saving` : session.provider.status;
};
session.provider.onStatusChange(showStatus);
showStatus();

const awareness = session.provider.awareness;
const showPeople = () => {
  const names = [...awareness.getStates()]
    .filter(([clientId, state]) => clientId !== session.doc.clientID && state?.user?.name)
    .map(([, state]) => state.user.name);
  people.textContent = names.length ? [...new Set(names)].sort().join(", ") : "just you";
};
awareness.on("change", showPeople);
showPeople();

// Presence goes from browser to browser, and the server keeps none of it. So
// when someone new shows up, say who we are again, or they wouldn't see us
// until our presence next renews (every 15 seconds). yrby-client will do this
// itself once jpcamara/yrby#147 is released.
let answering;
awareness.on("change", ({ added }) => {
  if (!added.some((clientId) => clientId !== session.doc.clientID) || answering) return;
  answering = setTimeout(() => {
    answering = undefined;
    const state = awareness.getLocalState();
    if (state) awareness.setLocalState(state);
  }, 250);
});

// For the browser test, and for poking at it from the console.
window.yrby = { editor, session };
