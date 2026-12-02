// The same post, as a React component: what a page looks like in an app
// made with `laravel new`. Echo is set up once with configureEcho, and
// useDocument does the rest.
import { configureEcho } from "@laravel/echo-react";
import Collaboration from "@tiptap/extension-collaboration";
import CollaborationCaret from "@tiptap/extension-collaboration-caret";
import { EditorContent, useEditor } from "@tiptap/react";
import StarterKit from "@tiptap/starter-kit";
import { useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { useDocument } from "yrby-laravel/react";

const root = document.querySelector("#root");
const { postId, userName, reverbKey, reverbHost, reverbPort } = root.dataset;

// A new app reads these from Vite's environment, and needs only
// `configureEcho({ broadcaster: "reverb", namespace: false })`.
configureEcho({
  broadcaster: "reverb",
  namespace: false,
  key: reverbKey,
  wsHost: reverbHost,
  wsPort: Number(reverbPort),
  wssPort: Number(reverbPort),
  forceTLS: false,
  enabledTransports: ["ws"],
});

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
  const { document, refused } = useDocument(`/posts/${postId}/body`, { user });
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
