import { defineConfig } from "vite";

// A browser bundle, which a cell runs with Bun: its `fetch` reads the `file:` URLs the bundle
// resolves its WebAssembly assets to, as a browser fetches them over HTTP.
export default defineConfig({
  // Assets resolve beside the bundle, which Bun reads from disk instead of a server's root.
  base: "./",
  build: {
    outDir: `out/vite-browser-${process.env.E2E_ENTRY}`,
    target: "esnext",
    // The preload helper adds `<link>` tags to `document`, which Bun has none of.
    modulePreload: false,
    rollupOptions: {
      input: `src/${process.env.E2E_ENTRY}.ts`,
      output: { entryFileNames: "index.js" },
    },
  },
});
