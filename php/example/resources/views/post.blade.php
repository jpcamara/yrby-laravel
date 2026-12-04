@extends('layout')
@section('title', $title)
@section('body')
<div class="heading">
    <h1>{{ $title }}</h1>
    {{-- Who else has the post open, filled in by editor.js. --}}
    <div id="people" class="people" aria-label="Here now"></div>
</div>
<div class="card">
    {{-- Each button names a command in editor.js. They work once the document has synced. --}}
    <div id="toolbar" class="toolbar" role="toolbar" aria-label="Formatting">
        <button type="button" data-command="bold" title="Bold" disabled>B</button>
        <button type="button" data-command="italic" title="Italic" disabled><em>I</em></button>
        <button type="button" data-command="underline" title="Underline" disabled><u>U</u></button>
        <button type="button" data-command="strike" title="Strikethrough" disabled><s>S</s></button>
        <button type="button" data-command="highlight" title="Highlight" disabled><svg viewBox="0 0 24 24"><path d="m9 11-6 6v3h9l3-3"/><path d="m22 12-4.6 4.6a2 2 0 0 1-2.8 0l-5.2-5.2a2 2 0 0 1 0-2.8L14 4"/></svg></button>
        <button type="button" data-command="code" title="Code" disabled><svg viewBox="0 0 24 24"><path d="m16 18 6-6-6-6M8 6l-6 6 6 6"/></svg></button>
        <button type="button" data-command="link" title="Link" disabled><svg viewBox="0 0 24 24"><path d="M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.7 1.7"/><path d="M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.7-1.7"/></svg></button>
        <i></i>
        <button type="button" data-command="heading" data-level="1" title="Heading 1" disabled>H1</button>
        <button type="button" data-command="heading" data-level="2" title="Heading 2" disabled>H2</button>
        <button type="button" data-command="bulletList" title="Bullet list" disabled><svg viewBox="0 0 24 24"><path d="M9 6h12M9 12h12M9 18h12M4 6h.01M4 12h.01M4 18h.01"/></svg></button>
        <button type="button" data-command="orderedList" title="Numbered list" disabled><svg viewBox="0 0 24 24"><path d="M10 6h11M10 12h11M10 18h11M4 4.5 5 4v4M4 8h2M4 14h2l-2 2.5h2M4 20h2"/></svg></button>
        <button type="button" data-command="taskList" title="Task list" disabled><svg viewBox="0 0 24 24"><path d="m3 6 1.5 1.5L7 5M3 12l1.5 1.5L7 11M11 6h10M11 12h10M11 18h10"/><rect x="3" y="16" width="4" height="4" rx="1"/></svg></button>
        <button type="button" data-command="blockquote" title="Quote" disabled><svg viewBox="0 0 24 24"><path d="M4 5v14M9 8h11M9 12h11M9 16h7"/></svg></button>
        <button type="button" data-command="codeBlock" title="Code block" disabled><svg viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="m9 10-2 2 2 2M15 10l2 2-2 2"/></svg></button>
        <button type="button" data-command="horizontalRule" title="Divider" disabled><svg viewBox="0 0 24 24"><path d="M4 12h16"/></svg></button>
        <i></i>
        <button type="button" data-command="undo" title="Undo" disabled><svg viewBox="0 0 24 24"><path d="M3 7v6h6"/><path d="M21 17a9 9 0 0 0-15-6.7L3 13"/></svg></button>
        <button type="button" data-command="redo" title="Redo" disabled><svg viewBox="0 0 24 24"><path d="M21 7v6h-6"/><path d="M3 17a9 9 0 0 1 15-6.7L21 13"/></svg></button>
    </div>
    @yrbyDocument($body, ['user' => $user, 'id' => 'editor', 'class' => 'prose'])
    <div class="footer">
        <span id="status" data-state="connecting">Connecting…</span>
        <span class="actions">
            <button type="button" id="review" data-post-id="{{ $post_id }}">Add a note from the server</button>
            <a href="/posts/{{ $post_id }}/read">Read</a>
        </span>
    </div>
</div>
<script type="module" src="/build/editor.js"></script>
@endsection
