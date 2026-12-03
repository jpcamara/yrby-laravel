// The same post, as a React component: what a page looks like in an app
// made with `laravel new`. useDocument is the whole browser side.
import Collaboration from "@tiptap/extension-collaboration";
import CollaborationCaret from "@tiptap/extension-collaboration-caret";
import { EditorContent, useEditor } from "@tiptap/react";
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
      <p className="muted">Status: <span id="status">{refused ? `no access (${refused})` : document ? "synced" : "connecting"}</span></p>
      {document && <Editor document={document} editable={!refused} />}
    </>
  );
}

function Editor({ document, editable }) {
  const editor = useEditor(
    {
      editable,
      extensions: [
        StarterKit.configure({ undoRedo: false }),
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
  return <EditorContent id="editor" editor={editor} />;
}

createRoot(root).render(<Post />);
