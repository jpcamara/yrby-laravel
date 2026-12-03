// The editor page. The view's `yrby_document(body)` puts a <yrby-document>
// in the page, which opens the post's document, and this binds a Tiptap
// editor to it. There is no Echo to set up: the document's route says where
// the app's Reverb server is.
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
const toolbar = document.querySelector("#toolbar");
let editor;

// Every <yrby-document> in the app announces itself here once its document
// has caught up with the server, so this is written once, whatever the
// model. `target` is the element, and `detail` is its document.
document.addEventListener("yrby:synced", ({ target, detail }) => {
  const { doc, provider, awareness, session, user } = detail;
  editor = new Editor({
    element: target,
    extensions: [
      // StarterKit brings paragraphs, headings, lists, quotes, code blocks,
      // links and the basic marks. The document keeps its own history, so
      // its undo is turned off: Collaboration's undo only takes back this
      // person's changes.
      StarterKit.configure({ undoRedo: false, link: { openOnClick: false } }),
      Highlight,
      TaskList,
      TaskItem.configure({ nested: true }),
      Placeholder.configure({ placeholder: "Write something. Everyone on your team sees it as you type." }),
      Collaboration.configure({ document: doc }),
      CollaborationCaret.configure({ provider, user }),
    ],
  });
  // The element left the page, or now names another document.
  detail.signal.addEventListener("abort", () => editor.destroy(), { once: true });

  // The rest is this page's own interface: the toolbar, a status line, and
  // who else is here.
  editor.on("transaction", showToolbar);
  showToolbar();

  const showStatus = () => {
    if (target.dataset.refused) return;
    const state = session.hasPending ? `${provider.status}, saving` : provider.status;
    status.dataset.state = state;
    status.textContent = { synced: "Saved", "synced, saving": "Saving…", connecting: "Connecting…" }[state] ?? state;
  };
  provider.onStatusChange(showStatus);
  showStatus();

  const showPeople = () => {
    const here = new Map();
    for (const [clientId, state] of awareness.getStates()) {
      if (clientId !== doc.clientID && state?.user?.name) here.set(state.user.name, state.user.color);
    }
    people.replaceChildren(...[...here].sort().map(([name, color]) => {
      const person = document.createElement("span");
      person.title = name;
      person.textContent = name.slice(0, 1).toUpperCase();
      person.style.background = color;
      return person;
    }));
  };
  awareness.on("change", showPeople);
  showPeople();

  // For the browser test, and for poking at it from the console.
  window.yrby = { editor, session };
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

toolbar.addEventListener("click", (event) => {
  const button = event.target.closest("button[data-command]");
  if (!button || !editor) return;
  commands[button.dataset.command](editor.chain().focus(), button).run();
});
// Keep the selection in the editor when a button is pressed.
toolbar.addEventListener("mousedown", (event) => event.preventDefault());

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

// The app said no: the route checks on every request that this person is
// signed in and may edit the post. The document has stopped syncing, so stop
// them typing into it.
document.addEventListener("yrby:refused", ({ target, detail }) => {
  target.dataset.refused = detail.status;
  editor?.setEditable(false);
  if (editor) showToolbar();
  status.dataset.state = `no access (${detail.status})`;
  status.textContent = "You no longer have access";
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
