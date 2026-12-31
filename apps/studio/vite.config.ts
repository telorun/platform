import react from "@vitejs/plugin-react";
import path from "path";
import { defineConfig } from "vite";
import { bundledEnginePlugin } from "./vite-bundled-engine";
import { checkoutFilesPlugin } from "./vite-checkout-files";
import { releaseTeloPlugin } from "./vite-release-telo";

export default defineConfig({
  plugins: [
    react({
      babel: {
        plugins: ["babel-plugin-react-compiler"],
      },
    }),
    bundledEnginePlugin(),
    releaseTeloPlugin(),
    checkoutFilesPlugin(path.resolve(__dirname, "../../telo")),
  ],
  resolve: {
    // One instance of what telo's sources and Studio both use: theirs would
    // otherwise come from `telo/`'s own node_modules.
    dedupe: [
      "react",
      "react-dom",
      "@xyflow/react",
      "lucide-react",
      "yaml",
      "vscode-languageserver-protocol",
    ],
    alias: {
      "@/": path.resolve(__dirname, "./src") + "/",
      // Resolve debug-ui from source so Vite processes its TSX + CSS imports
      // (its tsc `dist` build doesn't copy the stylesheet). More specific entry
      // first — alias matching is prefix-based and order-sensitive.
      "@telorun/debug-ui/components": path.resolve(
        __dirname,
        "../../telo/packages/debug-ui/src/components/index.ts",
      ),
      "@telorun/debug-ui": path.resolve(__dirname, "../../telo/packages/debug-ui/src/index.ts"),
      // Likewise the analyzer, whose `exports` would otherwise resolve to its
      // tsc `dist`. Nothing rebuilds that — there is no watcher and no root dev
      // script — so an edit to the manifest projection was invisible here until
      // someone remembered `pnpm --filter @telorun/analyzer build`, and the
      // failure mode is a stale picture with no error anywhere. Safe from
      // source for the reason debug-ui is: the analyzer is browser-safe by
      // contract, importing no Node built-ins. Templating and ide-support are
      // browser-safe by the same contract and went stale the same way.
      "@telorun/analyzer": path.resolve(__dirname, "../../telo/analyzer/nodejs/src/index.ts"),
      "@telorun/templating": path.resolve(__dirname, "../../telo/templating/nodejs/src/index.ts"),
      "@telorun/ide-support": path.resolve(__dirname, "../../telo/packages/ide-support/src/index.ts"),
      "@telorun/language-host": path.resolve(__dirname, "../../telo/packages/language-host/src/index.ts"),
      "@telorun/editor-protocol": path.resolve(__dirname, "../../telo/packages/editor-protocol/src/index.ts"),
      "@telorun/deploy-protocol": path.resolve(__dirname, "../../telo/packages/deploy-protocol/nodejs/src/index.ts"),
      "@telorun/application-archive": path.resolve(__dirname, "../../telo/packages/application-archive/nodejs/src/index.ts"),
      "fs/promises": path.resolve(__dirname, "./src/empty.ts"),
      fs: path.resolve(__dirname, "./src/empty.ts"),
      path: path.resolve(__dirname, "./src/empty.ts"),
    },
  },
  server: {
    host: true,
    // The repo root: pnpm-workspace.yaml here makes this package the workspace
    // root, which would 403 files served from the root node_modules (fonts).
    fs: { allow: [path.resolve(__dirname, "../..")] },
  },
  build: {
    outDir: "dist",
  },
});
