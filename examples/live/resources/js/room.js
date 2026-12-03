// The room's page: its <yrby-document> opens the room's document, and this
// hands it to an editor.
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import Collaboration from "@tiptap/extension-collaboration";
import CollaborationCaret from "@tiptap/extension-collaboration-caret";
import Highlight from "@tiptap/extension-highlight";
import { TaskItem, TaskList } from "@tiptap/extension-list";
import { Placeholder } from "@tiptap/extensions";
import "yrby-laravel/element";

const status = document.querySelector("#status");
const people = document.querySelector("#people");
// The page's formatting buttons, if it has any: each names a command below.
const toolbar = document.querySelector("#editor-toolbar");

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
      // StarterKit brings paragraphs, headings, lists, quotes, code blocks,
      // links and the basic marks. The document keeps its own history, so
      // its undo is turned off: Collaboration's undo only takes back this
      // window's changes.
      StarterKit.configure({ undoRedo: false, link: { openOnClick: false } }),
      Highlight,
      TaskList,
      TaskItem.configure({ nested: true }),
      Placeholder.configure({ placeholder: "Write something, then open this room in another window." }),
      Collaboration.configure({ document: doc }),
      CollaborationCaret.configure({ provider, user: detail.user }),
    ],
  });
  detail.signal.addEventListener("abort", () => editor.destroy(), { once: true });
  if (toolbar) {
    toolbar.hidden = false;
    editor.on("transaction", showToolbar);
    showToolbar();
  }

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

// What each toolbar button does. `chain` already has the editor focused.
const commands = {
  bold: (chain) => chain.toggleBold(),
  italic: (chain) => chain.toggleItalic(),
  underline: (chain) => chain.toggleUnderline(),
  strike: (chain) => chain.toggleStrike(),
  highlight: (chain) => chain.toggleHighlight(),
  code: (chain) => chain.toggleCode(),
  link: (chain) => {
    if (editor.isActive("link")) return chain.unsetLink();
    const href = window.prompt("Link to");
    return href ? chain.extendMarkRange("link").setLink({ href }) : chain;
  },
  heading: (chain, button) => chain.toggleHeading({ level: Number(button.dataset.level) }),
  bulletList: (chain) => chain.toggleBulletList(),
  orderedList: (chain) => chain.toggleOrderedList(),
  taskList: (chain) => chain.toggleTaskList(),
  blockquote: (chain) => chain.toggleBlockquote(),
  codeBlock: (chain) => chain.toggleCodeBlock(),
  horizontalRule: (chain) => chain.setHorizontalRule(),
  undo: (chain) => chain.undo(),
  redo: (chain) => chain.redo(),
};

toolbar?.addEventListener("click", (event) => {
  const button = event.target.closest("button[data-command]");
  if (!button || !editor) return;
  commands[button.dataset.command]?.(editor.chain().focus(), button).run();
});
// Keep the selection in the editor when a button is pressed.
toolbar?.addEventListener("mousedown", (event) => event.preventDefault());

// Light up the buttons that describe the text under the cursor, and grey
// out the ones that can't run.
function showToolbar() {
  for (const button of toolbar.querySelectorAll("button[data-command]")) {
    const { command, level } = button.dataset;
    if (command === "undo" || command === "redo") {
      button.disabled = !editor.isEditable || !editor.can()[command]();
    } else {
      button.disabled = !editor.isEditable;
      if (command !== "horizontalRule") {
        button.setAttribute("aria-pressed", editor.isActive(command, level ? { level: Number(level) } : undefined));
      }
    }
  }
}

// The app said no: the room is full, or the demo is at its limit.
document.addEventListener("yrby:refused", ({ target }) => {
  target.dataset.refused = "true";
  editor?.setEditable(false);
  if (editor && toolbar) showToolbar();
  show(status, "this room is full, or the demo is busy: open a new room");
});
