// The same post, as a React component: what a page looks like in an app
// made with `laravel new`. useDocument is the whole browser side.
import Collaboration from "@tiptap/extension-collaboration";
import CollaborationCaret from "@tiptap/extension-collaboration-caret";
import Highlight from "@tiptap/extension-highlight";
import { TaskItem, TaskList } from "@tiptap/extension-list";
import { Placeholder } from "@tiptap/extensions";
import { EditorContent, useEditor, useEditorState } from "@tiptap/react";
import StarterKit from "@tiptap/starter-kit";
import { useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { useDocument } from "yrby-laravel/react";

const root = document.querySelector("#root");
// `body` is the document's URL: the handler passed `post.document("body")`.
const { body, userName } = root.dataset;

const user = { name: userName, color: "#059669" };

function Post() {
  // A new key remounts Body, which closes the document and opens it again.
  const [mounts, setMounts] = useState(0);
  return (
    <>
      <button type="button" id="remount" onClick={() => setMounts(mounts + 1)}>Remount</button>
      <Body key={mounts} />
    </>
  );
}

function Body() {
  const { document, refused } = useDocument(body, { user });
  return (
    <>
      <p className="muted"><span id="status" data-state={refused ? "no access" : document ? "synced" : "connecting"}>{refused ? `no access (${refused})` : document ? "synced" : "connecting"}</span></p>
      {document && <Editor document={document} editable={!refused} />}
    </>
  );
}

// The toolbar's buttons: a label, the name Tiptap knows the formatting by,
// and what pressing it does.
const tools = [
  ["Bold", "bold", (chain) => chain.toggleBold()],
  ["Italic", "italic", (chain) => chain.toggleItalic()],
  ["Highlight", "highlight", (chain) => chain.toggleHighlight()],
  ["Heading", "heading", (chain) => chain.toggleHeading({ level: 2 })],
  ["List", "bulletList", (chain) => chain.toggleBulletList()],
  ["Tasks", "taskList", (chain) => chain.toggleTaskList()],
  ["Quote", "blockquote", (chain) => chain.toggleBlockquote()],
  ["Code", "codeBlock", (chain) => chain.toggleCodeBlock()],
];

function Editor({ document, editable }) {
  const editor = useEditor(
    {
      editable,
      extensions: [
        // The document keeps its own history, so Tiptap's undo is turned off.
        StarterKit.configure({ undoRedo: false }),
        Highlight,
        TaskList,
        TaskItem.configure({ nested: true }),
        Placeholder.configure({ placeholder: "Write something…" }),
        Collaboration.configure({ document: document.doc }),
        CollaborationCaret.configure({ provider: document.provider, user }),
      ],
    },
    [document],
  );
  // For the browser test.
  useEffect(() => {
    window.yrby = { editor, session: document.session };
  }, [editor, document]);
  return (
    <div className="card">
      <Toolbar editor={editor} />
      <EditorContent id="editor" className="prose" editor={editor} />
    </div>
  );
}

function Toolbar({ editor }) {
  // Which formats the cursor is in. useEditorState re-renders the toolbar
  // when the answer changes.
  const active = useEditorState({ editor, selector: ({ editor }) => tools.map(([, name]) => editor.isActive(name)) });
  return (
    <div className="toolbar">
      {tools.map(([label, , run], index) => (
        <button
          key={label}
          type="button"
          aria-pressed={active[index]}
          // Keep the selection in the editor while the button is pressed.
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => run(editor.chain().focus()).run()}
        >
          {label}
        </button>
      ))}
    </div>
  );
}

createRoot(root).render(<Post />);
