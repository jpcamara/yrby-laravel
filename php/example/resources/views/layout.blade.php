<!doctype html>
<html lang="en">
<head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>@yield('title', 'yrby on Laravel')</title>
    @verbatim
<style>
        :root {
            --ink: #1c1917; --soft: #57534e; --faint: #a8a29e; --line: #e7e5e4;
            --paper: #faf9f7; --card: #fff; --accent: #e11d48; --accent-soft: #fff1f2;
        }
        * { box-sizing: border-box; }
        body { margin: 0; background: var(--paper); color: var(--ink); font: 16px/1.6 ui-sans-serif, system-ui, -apple-system, "Segoe UI", sans-serif; -webkit-font-smoothing: antialiased; }
        main { max-width: 46rem; margin: 0 auto; padding: 1.5rem 1.25rem 4rem; }
        a { color: var(--accent); text-underline-offset: 2px; }
        h1 { font-size: 1.75rem; line-height: 1.2; letter-spacing: -.02em; margin: 0; }
        .muted { color: var(--soft); }
        .error { color: #b91c1c; font-size: .875rem; margin: .25rem 0 0; }

        /* The bar across the top of every page. */
        .bar { display: flex; align-items: center; justify-content: space-between; gap: 1rem; padding-bottom: 1.25rem; margin-bottom: 1.75rem; border-bottom: 1px solid var(--line); font-size: .875rem; }
        .bar .brand { font-weight: 650; color: var(--ink); text-decoration: none; letter-spacing: -.01em; }
        .bar .brand span { color: var(--accent); }
        .bar form { display: flex; align-items: center; gap: .75rem; margin: 0; }

        label { display: block; margin: 1rem 0 .3rem; font-size: .875rem; font-weight: 550; }
        input[type=email], input[type=password] { font: inherit; width: 100%; max-width: 22rem; padding: .5rem .7rem; border: 1px solid var(--line); border-radius: .5rem; background: var(--card); }
        input:focus-visible, button:focus-visible, a:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
        button, .button { font: inherit; font-size: .875rem; font-weight: 550; padding: .4rem .8rem; border: 1px solid var(--line); border-radius: .5rem; background: var(--card); color: var(--ink); cursor: pointer; text-decoration: none; }
        button:hover, .button:hover { border-color: var(--faint); }
        button.primary { background: var(--ink); border-color: var(--ink); color: #fff; }

        .posts { list-style: none; padding: 0; margin: 1.5rem 0 0; border: 1px solid var(--line); border-radius: .75rem; background: var(--card); overflow: hidden; }
        .posts li { display: flex; justify-content: space-between; gap: 1rem; padding: .8rem 1rem; border-top: 1px solid var(--line); }
        .posts li:first-child { border-top: 0; }
        .posts a { color: var(--ink); font-weight: 550; text-decoration: none; }
        .posts a:hover { color: var(--accent); }

        /* The editor: a card with a toolbar, the document, and a footer. */
        .heading { display: flex; align-items: center; justify-content: space-between; gap: 1rem; margin-bottom: 1rem; }
        .people { display: flex; align-items: center; }
        .people span { display: grid; place-items: center; width: 1.9rem; height: 1.9rem; margin-left: -.4rem; border: 2px solid var(--paper); border-radius: 50%; color: #fff; font-size: .75rem; font-weight: 650; }
        .card { border: 1px solid var(--line); border-radius: .75rem; background: var(--card); box-shadow: 0 1px 2px rgb(28 25 23 / .04), 0 8px 24px -12px rgb(28 25 23 / .12); }
        .toolbar { display: flex; flex-wrap: wrap; align-items: center; gap: .125rem; padding: .4rem .5rem; border-bottom: 1px solid var(--line); }
        .toolbar button { display: grid; place-items: center; min-width: 2rem; height: 2rem; padding: 0 .4rem; border: 0; border-radius: .4rem; background: none; color: var(--soft); font-size: .8125rem; font-weight: 650; }
        .toolbar button:hover { background: var(--paper); color: var(--ink); }
        .toolbar button[aria-pressed=true] { background: var(--accent-soft); color: var(--accent); }
        .toolbar button:disabled { opacity: .35; cursor: default; background: none; }
        .toolbar svg { width: 1.05rem; height: 1.05rem; fill: none; stroke: currentColor; stroke-width: 2; stroke-linecap: round; stroke-linejoin: round; }
        .toolbar i { width: 1px; height: 1.25rem; margin: 0 .3rem; background: var(--line); }
        .footer { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: .75rem; padding: .55rem .9rem; border-top: 1px solid var(--line); font-size: .8125rem; color: var(--soft); }
        .footer .actions { display: flex; align-items: center; gap: .9rem; }
        .footer button { font-size: .8125rem; padding: .25rem .6rem; }
        #status { display: inline-flex; align-items: center; gap: .45rem; }
        #status::before { content: ""; width: .5rem; height: .5rem; border-radius: 50%; background: var(--faint); }
        #status[data-state=synced]::before { background: #16a34a; }
        #status[data-state^="synced,"]::before, #status[data-state=connecting]::before { background: #d97706; }
        #status[data-state^="no access"]::before { background: #dc2626; }

        yrby-document { display: block; }
        .tiptap { min-height: 16rem; padding: 1.1rem 1.4rem 1.4rem; outline: none; }
        .tiptap > :first-child, article > :first-child { margin-top: 0; }
        .tiptap > :last-child, article > :last-child { margin-bottom: 0; }
        .tiptap p.is-editor-empty:first-child::before { content: attr(data-placeholder); float: left; height: 0; color: var(--faint); pointer-events: none; }
        .prose h1 { font-size: 1.6rem; margin: 1.4rem 0 .5rem; }
        .prose h2 { font-size: 1.25rem; line-height: 1.3; letter-spacing: -.01em; margin: 1.4rem 0 .4rem; }
        .prose h3 { font-size: 1.05rem; margin: 1.2rem 0 .3rem; }
        .prose p { margin: .6rem 0; }
        .prose ul, .prose ol { margin: .6rem 0; padding-left: 1.4rem; }
        .prose li p { margin: .15rem 0; }
        .prose blockquote { margin: .9rem 0; padding: .1rem 0 .1rem 1rem; border-left: 3px solid var(--line); color: var(--soft); }
        .prose code { font: .875em ui-monospace, SFMono-Regular, Menlo, monospace; padding: .12em .35em; border-radius: .3rem; background: #f5f5f4; }
        .prose pre { margin: .9rem 0; padding: .8rem 1rem; border-radius: .5rem; background: #1c1917; color: #f5f5f4; overflow-x: auto; }
        .prose pre code { padding: 0; background: none; color: inherit; }
        .prose mark { padding: .05em .15em; border-radius: .2rem; background: #fef08a; }
        .prose hr { margin: 1.4rem 0; border: 0; border-top: 1px solid var(--line); }
        .prose ul[data-type=taskList] { list-style: none; padding-left: .1rem; }
        .prose ul[data-type=taskList] li { display: flex; gap: .55rem; }
        .prose ul[data-type=taskList] li > label { margin: .2rem 0 0; }
        .prose ul[data-type=taskList] li > div { flex: 1; }
        .prose ul[data-type=taskList] li[data-checked=true] > div { color: var(--faint); text-decoration: line-through; }
        .prose input[type=checkbox] { width: 1rem; height: 1rem; accent-color: var(--accent); }

        /* Other people's carets and selections. */
        .collaboration-carets__caret { position: relative; margin: 0 -1px; border-left: 2px solid; border-right: 0; word-break: normal; pointer-events: none; }
        .collaboration-carets__label { position: absolute; top: -1.45em; left: -2px; padding: .05rem .4rem; border-radius: .3rem .3rem .3rem 0; color: #fff; font-size: .6875rem; font-weight: 650; line-height: 1.5; white-space: nowrap; user-select: none; }

        article.card { padding: 1.1rem 1.4rem 1.4rem; }
        pre#text { padding: .8rem 1rem; border: 1px solid var(--line); border-radius: .5rem; background: var(--card); font-size: .8125rem; white-space: pre-wrap; }
    </style>
@endverbatim
</head>
<body>
<main>
    <div class="bar">
        <a class="brand" href="/">yrby <span>on Laravel</span></a>
        @isset($name)<form method="POST" action="/logout">@csrf<span class="muted">{{ $name }}</span> <button type="submit">Sign out</button></form>@endisset
    </div>
    @yield('body')
</main>
</body>
</html>
