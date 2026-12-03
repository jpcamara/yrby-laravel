// The room's page: its <yrby-document> opens the room's document, and this
// hands it to an editor.
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import Collaboration from "@tiptap/extension-collaboration";
import CollaborationCaret from "@tiptap/extension-collaboration-caret";
import "yrby-laravel/element";

const status = document.querySelector("#status");
const people = document.querySelector("#people");

// Nobody signs in, so each window makes up a name for its caret.
const names = ["Ada", "Grace", "Linus", "Margaret", "Alan", "Barbara", "Edsger", "Hedy"];
const colors = ["#2563eb", "#db2777", "#059669", "#d97706", "#7c3aed", "#0891b2", "#dc2626", "#65a30d"];
const pick = Math.floor(Math.random() * names.length);
const user = { name: names[pick], color: colors[pick] };
// A page shows what it wants of these: its own name, a status line, who
// else is here.
const show = (element, text) => { if (element) element.textContent = text; };
show(document.querySelector("#me"), user.name);
document.querySelector("yrby-document").setAttribute("user", JSON.stringify(user));

let editor;
document.addEventListener("yrby:synced", ({ target, detail }) => {
  const { doc, provider, awareness, session } = detail;
  editor = new Editor({
    element: target,
    extensions: [
      // The document keeps its own history, so Tiptap's undo is turned off.
      StarterKit.configure({ undoRedo: false }),
      Collaboration.configure({ document: doc }),
      CollaborationCaret.configure({ provider, user: detail.user }),
    ],
  });
  detail.signal.addEventListener("abort", () => editor.destroy(), { once: true });

  const showStatus = () => {
    if (target.dataset.refused) return;
    show(status, session.hasPending ? "saving" : provider.status === "synced" ? "saved" : provider.status);
  };
  provider.onStatusChange(showStatus);
  doc.on("update", () => queueMicrotask(showStatus));
  showStatus();

  const showPeople = () => {
    const others = [...awareness.getStates()]
      .filter(([clientId, state]) => clientId !== doc.clientID && state?.user?.name)
      .map(([, state]) => state.user.name);
    show(people, others.length ? others.sort().join(", ") : "just you");
  };
  awareness.on("change", showPeople);
  showPeople();

  // For the browser test, and for poking at it from the console.
  window.yrby = { editor, provider, session };
});

// The app said no: the room is full, or the demo is at its limit.
document.addEventListener("yrby:refused", ({ target }) => {
  target.dataset.refused = "true";
  editor?.setEditable(false);
  show(status, "this room is full, or the demo is busy: open a new room");
});
