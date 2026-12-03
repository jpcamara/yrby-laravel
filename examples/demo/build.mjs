// Builds the pages' scripts into public/build: `npm run build`.
import { readFile } from "node:fs/promises";
import { build } from "esbuild";
import { compileScript, parse } from "vue/compiler-sfc";

// One copy of each of these, the app's. yrby-laravel is installed from a
// folder here, and would otherwise bring its own.
const shared = ["yjs", "y-protocols", "lib0", "yrby-client", "react", "react-dom", "vue", "laravel-echo", "pusher-js"];

// Enough of a Vue build for the two components in resources/js/vue: a
// `<script setup>` and its template. An app made with `laravel new` has
// Vite's Vue plugin for this.
const vue = {
  name: "vue",
  setup(build) {
    build.onLoad({ filter: /\.vue$/ }, async ({ path }) => {
      const { descriptor } = parse(await readFile(path, "utf8"), { filename: path });
      const { content } = compileScript(descriptor, { id: path, inlineTemplate: true });
      return { contents: content, loader: "ts" };
    });
  },
};

await build({
  entryPoints: ["resources/js/editor.js", "resources/js/react.jsx", "resources/js/vue.js"],
  bundle: true,
  format: "esm",
  target: "es2022",
  jsx: "automatic",
  alias: Object.fromEntries(shared.map((name) => [name, `./node_modules/${name}`])),
  // What Vite's Vue plugin sets for a production build.
  define: {
    __VUE_OPTIONS_API__: "true",
    __VUE_PROD_DEVTOOLS__: "false",
    __VUE_PROD_HYDRATION_MISMATCH_DETAILS__: "false",
  },
  plugins: [vue],
  outdir: "public/build",
  logLevel: "warning",
});
