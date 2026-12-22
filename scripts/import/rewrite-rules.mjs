// Every edit the import makes beyond copying and link repointing, declared as data.
//
// A rule is `{ files, from, to, times? }`:
//   files  platform paths; each must be imported and each must match
//   from   a literal string, or a RegExp with the `g` flag
//   to     the replacement, as `String.prototype.replaceAll` takes it
//   times  the exact number of matches each file must have, when it matters
//
// Dependencies (`link:`, Cargo paths, `include_str!`) and module imports are not
// rules: `repoint-dependencies.mjs` and `publish-imports.mjs` read them from the
// files.
//
// Rules run on telo's text, in order, before links are repointed.
//
// `FORBIDDEN` is what may not remain in any imported text file (those `files`
// matches, when it is given), changelogs apart: it catches a mention telo gained
// since the rules were written. A relative path left pointing outside what moved
// is `dangling-paths.mjs`'s.

import { ImportError } from "./import-error.mjs";

export const REWRITES = [
  // What the move makes false: where the source of a program and its charts lives.
  {
    files: ["apps/agent/chart/Chart.yaml", "apps/control-plane/chart/Chart.yaml", "apps/studio/chart/Chart.yaml"],
    from: "  - https://github.com/telorun/telo\n",
    to: "  - https://github.com/telorun/platform\n",
    times: 1,
  },
  {
    files: ["apps/studio/package.json"],
    from: /github\.com\/telorun\/telo(?=\.git"|#readme"|\/issues")/g,
    to: "github.com/telorun/platform",
    times: 3,
  },
  {
    files: ["apps/authoring-agent/telo.yaml", "apps/authoring-agent/chat/telo.yaml"],
    from: "  repository: https://github.com/telorun/telo\n",
    to: "  repository: https://github.com/telorun/platform\n",
    times: 1,
  },
  // A moved page named in prose rather than linked.
  {
    files: ["apps/agent/CLAUDE.md", "apps/control-plane/README.md"],
    from: "`docs/deploy/kubernetes.md`",
    to: "`docs/kubernetes.md`",
  },
  {
    files: ["apps/agent/chart/values.yaml", "apps/control-plane/chart/values.yaml"],
    from: "docs/deploy/kubernetes.md",
    to: "docs/kubernetes.md",
  },
  // The primer's Telo half stays in telo.
  {
    files: ["apps/authoring-agent/CLAUDE.md", "apps/authoring-agent/README.md"],
    from: "`docs/authoring-primer.md`",
    to: "`telo/docs/authoring-primer.md`",
  },
  // The tests read the page (the text and the default of a path variable) from the checkout's root.
  {
    files: [
      "apps/authoring-agent/chat/tests/boundary-auth.yaml",
      "apps/authoring-agent/chat/tests/guide-tools.yaml",
    ],
    from: "docs/authoring-primer.md",
    to: "telo/docs/authoring-primer.md",
    times: 2,
  },
  // This link is about a control plane variable, whose section moves.
  {
    files: ["apps/authoring-agent/README.md"],
    from: "(../../docs/reference/environment-variables.md)",
    to: "(../../docs/reference/environment-variables.md#a-control-plane)",
    times: 1,
  },
  // Studio: telo's packages are read as source from `telo/`.
  {
    files: ["apps/studio/vite.config.ts", "apps/studio/vitest.config.ts"],
    from: /"\.\.\/\.\.\/(analyzer|templating|packages)\//g,
    to: '"../../telo/$1/',
  },
  // The sources taken from `telo/` resolve their dependencies from telo's
  // node_modules; what both sides hand each other must be one instance.
  {
    files: ["apps/studio/vite.config.ts", "apps/studio/vitest.config.ts"],
    from: "  resolve: {\n    alias: {\n",
    to:
      "  resolve: {\n" +
      "    // One instance of what telo's sources and Studio both use: theirs would\n" +
      "    // otherwise come from `telo/`'s own node_modules.\n" +
      "    dedupe: [\n" +
      '      "react",\n      "react-dom",\n      "@xyflow/react",\n      "lucide-react",\n      "yaml",\n' +
      '      "vscode-languageserver-protocol",\n' +
      "    ],\n" +
      "    alias: {\n",
    times: 1,
  },
  // The development server's checkout is telo's: the hub's `local` refs are
  // paths of it.
  {
    files: ["apps/studio/vite.config.ts"],
    from: 'checkoutFilesPlugin(path.resolve(__dirname, "../.."))',
    to: 'checkoutFilesPlugin(path.resolve(__dirname, "../../telo"))',
    times: 1,
  },
  {
    files: ["apps/studio/CLAUDE.md"],
    from: "**A development web build reads the checkout its dev server runs from, read-only, outside the workspace**",
    to: "**A development web build reads the Telo checkout `telo/`, read-only, outside the workspace**",
    times: 1,
  },
  {
    files: ["apps/studio/README.md"],
    from: "The dev server lets a browser workspace read the checkout it runs from,\nread-only.",
    to: "The dev server lets a browser workspace read the Telo checkout in `telo/`,\nread-only.",
    times: 1,
  },
  {
    files: ["apps/studio/CLAUDE.md"],
    from: "`pnpm run starters` serves",
    to: "`pnpm --dir telo run starters` serves",
    times: 1,
  },
  // The control plane's image builds Studio, whose telo packages are linked from the submodule:
  // telo's workspace is installed and built for them, then platform's.
  {
    files: ["apps/control-plane/Dockerfile"],
    from:
      "WORKDIR /telo\n" +
      "RUN corepack enable\n" +
      "COPY . .\n" +
      'RUN pnpm install --frozen-lockfile --filter "@telorun/studio..."\n' +
      'RUN pnpm --filter "@telorun/studio..." build\n',
    to:
      "WORKDIR /platform\n" +
      "RUN corepack enable\n" +
      "COPY . .\n" +
      "# The packages of telo's that Studio links, installed and built in telo's workspace by its own lockfile.\n" +
      "RUN set -eu; \\\n" +
      "    filters=\"$(node -p 'const s = require(\"./apps/studio/package.json\"); Object.entries({ ...s.dependencies, ...s.devDependencies }).filter(([, v]) => v.startsWith(\"link:../../telo/\")).map(([n]) => `--filter=${n}...`).join(\" \")')\"; \\\n" +
      "    cd telo; \\\n" +
      "    pnpm install --frozen-lockfile $filters; \\\n" +
      "    pnpm $filters run build\n" +
      "# Not the root's install scripts: they install the whole of telo and stage the authoring agent's primer.\n" +
      'RUN pnpm install --frozen-lockfile --ignore-scripts --filter "@telorun/studio"\n' +
      "RUN pnpm --filter @telorun/studio build\n",
    times: 1,
  },
  {
    files: ["apps/control-plane/Dockerfile"],
    from: "COPY --from=web /telo/apps/studio/dist",
    to: "COPY --from=web /platform/apps/studio/dist",
    times: 1,
  },
  // Studio's web image reads telo's packages from the submodule, as the control plane's `web` stage does.
  {
    files: ["apps/studio/Dockerfile"],
    from:
      "WORKDIR /telo\n\n" +
      "RUN corepack enable\n\n" +
      "COPY . .\n\n" +
      'RUN pnpm install --frozen-lockfile --filter "@telorun/studio..."\n',
    to:
      "WORKDIR /platform\n\n" +
      "RUN corepack enable\n\n" +
      "COPY . .\n\n" +
      "# The packages of telo's that Studio links, installed and built in telo's workspace by its own lockfile.\n" +
      "RUN set -eu; \\\n" +
      "    filters=\"$(node -p 'const s = require(\"./apps/studio/package.json\"); Object.entries({ ...s.dependencies, ...s.devDependencies }).filter(([, v]) => v.startsWith(\"link:../../telo/\")).map(([n]) => `--filter=${n}...`).join(\" \")')\"; \\\n" +
      "    cd telo; \\\n" +
      "    pnpm install --frozen-lockfile $filters; \\\n" +
      "    pnpm $filters run build\n" +
      "# Not the root's install scripts: they install the whole of telo and stage the authoring agent's primer.\n" +
      'RUN pnpm install --frozen-lockfile --ignore-scripts --filter "@telorun/studio"\n',
    times: 1,
  },
  {
    files: ["apps/studio/Dockerfile"],
    from: '# Studio\'s own build imports the built output of its workspace dependencies.\nRUN pnpm --filter "@telorun/studio..." build',
    to: "RUN pnpm --filter @telorun/studio build",
    times: 1,
  },
  {
    files: ["apps/studio/Dockerfile"],
    from: "COPY --from=build /telo/apps/studio/dist",
    to: "COPY --from=build /platform/apps/studio/dist",
    times: 1,
  },
  // The authoring agent's image builds from platform's root too, from its own directory.
  {
    files: ["apps/authoring-agent/Dockerfile"],
    from: "COPY --chown=node:node . ./telo-authoring-agent",
    to: "COPY --chown=node:node apps/authoring-agent ./telo-authoring-agent",
    times: 1,
  },
  {
    files: ["apps/authoring-agent/Dockerfile"],
    from: "# Runtime: inject",
    to:
      "# Build context: the repository root (`docker build -f apps/authoring-agent/Dockerfile .`), after\n" +
      "# `node scripts/stage-authoring-primer.mjs`.\n#\n# Runtime: inject",
    times: 1,
  },
  {
    files: ["apps/authoring-agent/Dockerfile.dockerignore"],
    from: "!**/*.yaml\n!chat/*.md",
    to: "!apps/authoring-agent/**/*.yaml\n!apps/authoring-agent/chat/*.md",
    times: 1,
  },
  // The images' source repository.
  {
    files: ["apps/studio/Dockerfile"],
    from: "\nEXPOSE 8080\n",
    to: '\nLABEL org.opencontainers.image.source="https://github.com/telorun/platform"\nEXPOSE 8080\n',
    times: 1,
  },
  {
    files: ["apps/authoring-agent/Dockerfile"],
    from: '\nCMD ["telo", "telo.yaml"]\n',
    to: '\nLABEL org.opencontainers.image.source="https://github.com/telorun/platform"\n\nCMD ["telo", "telo.yaml"]\n',
    times: 1,
  },
  {
    files: ["apps/agent/Dockerfile", "apps/control-plane/Dockerfile"],
    from: 'org.opencontainers.image.source="https://github.com/telorun/telo"',
    to: 'org.opencontainers.image.source="https://github.com/telorun/platform"',
    times: 1,
  },
  // The images' build contexts (`image-contexts.mjs` repoints what they admit).
  {
    files: ["apps/agent/Dockerfile.dockerignore", "apps/control-plane/Dockerfile.dockerignore"],
    from:
      "# Every other workspace member's manifest and target roots: cargo reads them, though it compiles only this\n" +
      "# program's closure.\n",
    to: "# The workspace's manifest and lockfile. What is under `telo/` is Telo's, read from the submodule.\n",
    times: 1,
  },
  {
    files: ["apps/control-plane/Dockerfile.dockerignore", "apps/studio/Dockerfile.dockerignore"],
    from: "# The root `prepare`, which every `pnpm install` runs, reads these.\n",
    to: "# Telo's root `prepare`, which its `pnpm install` runs, reads these.\n",
    times: 1,
  },
  // Studio's development stack is platform's own `docker-compose.yml`, beside telo's.
  {
    files: ["apps/studio/README.md"],
    from: "with both compose stacks up — this repository's (`docker compose up`) and the\nCloud one —",
    to:
      "with both compose stacks up — the platform's\n" +
      "(`PROXY_PORT=8060 docker compose up proxy studio`, the port the Cloud stack takes\n" +
      "the dev server from) and the Cloud one —",
    times: 1,
  },
  {
    files: ["apps/studio/README.md"],
    from: "everything else is this\nrepository's dev server,",
    to: "everything else is the\nplatform's dev server,",
    times: 1,
  },
  {
    files: ["apps/studio/README.md"],
    from:
      "checkout — `/telo/modules/console` with the compose stack, which mounts the\n" +
      "checkout at `/telo` —",
    to:
      "checkout — `/platform/telo/modules/console` with the compose stack, which mounts\n" +
      "the platform's checkout at `/platform` —",
    times: 1,
  },
  {
    files: ["apps/studio/README.md"],
    from: "that module. With the stack's hub as Studio's **Hub** setting\n(`http://telo.localhost:8060`),",
    to:
      "that module. With a hub that indexes that checkout as Studio's **Hub** setting\n" +
      "(Telo's development stack runs one at `http://telo.localhost:8060`),",
    times: 1,
  },
  {
    files: ["apps/studio/README.md"],
    from: "`docker compose up control-plane agent proxy studio` builds",
    to: "`docker compose up proxy studio control-plane studio-origin agent runtime` builds",
    times: 1,
  },
  {
    files: ["apps/studio/README.md"],
    from: "Sessions run this checkout's telo (`X+unreleased`): the `runtime` service\nbuilds its runtime image",
    to: "Sessions run the telo in `telo/` (`X+unreleased`): the `runtime` service\nbuilds its runtime image",
    times: 1,
  },
  {
    files: ["apps/studio/README.md"],
    from: "After a change to the checkout, `docker compose up runtime`.",
    to:
      "After `telo/` moves, `docker compose up runtime`.\n" +
      "The registry is published at `127.0.0.1:5070`.",
    times: 1,
  },
  {
    files: ["apps/studio/README.md"],
    from: /telo\.localhost:8060(?=`(?: \||, led|\n```)|\n```)/g,
    to: "telo.localhost:8070",
    times: 4,
  },
  {
    files: ["apps/studio/README.md"],
    from: "`10.213.0.1:8061`",
    to: "`10.214.0.1:8071`",
    times: 1,
  },
  {
    files: ["apps/studio/README.md"],
    from:
      "`10.213.0.0/24` is the stack's network, fixed so that the agent's listener and the\n" +
      "one address it trusts, the proxy, are known; after pulling a change that adds it,\n" +
      "`docker compose down` first so the network is made again. The control plane makes",
    to:
      "The proxy is published at port 8070, or at `PROXY_PORT`. `10.214.0.0/24` is the\n" +
      "stack's network, fixed so that the agent's listener and the one address it trusts,\n" +
      "the proxy, are known. The control plane makes",
    times: 1,
  },
  {
    files: ["apps/studio/README.md"],
    from: "`telo_control-plane-state`",
    to: "`platform_control-plane-state`",
    times: 1,
  },
  // Studio's tests read telo's modules and starters.
  {
    files: [
      "apps/studio/src/components/views/topology/entry-list-model.test.ts",
      "apps/studio/src/components/views/topology/step-body-edit.test.ts",
      "apps/studio/src/components/views/topology/step-list-model.test.ts",
    ],
    from: '"../../../../../..")',
    to: '"../../../../../../telo")',
    times: 1,
  },
  {
    files: ["apps/studio/src/run-step-schema.test.ts"],
    from: '"../../..")',
    to: '"../../../telo")',
    times: 1,
  },
  {
    files: ["apps/studio/src/language/__tests__/bundled-engine-diagnostics.test.ts"],
    from: 'new URL("../../../../../", import.meta.url)',
    to: 'new URL("../../../../../telo/", import.meta.url)',
    times: 1,
  },
  {
    files: [
      "apps/studio/src/components/views/topology/declared-names.test.tsx",
      "apps/studio/src/components/views/topology/module-graph-view/__tests__/todo-starter.ts",
      "apps/studio/src/components/views/topology/module-graph-view/inline-cards.test.ts",
      "apps/studio/src/components/views/topology/module-graph-view/row-inputs.test.ts",
      "apps/studio/src/components/views/topology/module-graph-view/starter-port-titles.test.ts",
    ],
    from: /(resolve(?:Path)?\(process\.cwd\(\), )"\.\.\/\.\."\)/g,
    to: '$1"../../telo")',
    times: 1,
  },
  {
    files: ["apps/studio/src/inline-extraction.test.ts"],
    from: '"../../starters/',
    to: '"../../telo/starters/',
    times: 1,
  },
  {
    files: ["apps/studio/src/http-server-forms.test.tsx"],
    from: '"../../../modules"',
    to: '"../../../telo/modules"',
    times: 1,
  },
  // Rust tests reaching telo's vectors, schemas, packages and release script by a
  // path built at run time.
  {
    files: ["apps/control-plane/tests/conformance.rs"],
    from: '"../../packages/deploy-protocol/nodejs"',
    to: '"../../telo/packages/deploy-protocol/nodejs"',
    times: 1,
  },
  {
    files: ["apps/control-plane/tests/conformance.rs"],
    from: "(pnpm --filter @telorun/deploy-protocol build)",
    to: "(pnpm --dir telo --filter @telorun/deploy-protocol build)",
    times: 1,
  },
  {
    files: ["apps/control-plane/tests/relay.rs"],
    from: "{}/../../packages/share-tunnel/",
    to: "{}/../../telo/packages/share-tunnel/",
    times: 1,
  },
  {
    files: ["apps/control-plane/tests/mirror.rs"],
    from: 'concat!(env!("CARGO_MANIFEST_DIR"), "/../..")',
    to: 'concat!(env!("CARGO_MANIFEST_DIR"), "/../../telo")',
    times: 1,
  },
  {
    files: ["packages/sessions/tests/front_refusals.rs", "packages/sessions/tests/workspace_vectors.rs"],
    from: '"../runner-protocol/vectors/',
    to: '"../../telo/packages/runner-protocol/vectors/',
    times: 1,
  },
  // The authoring agent's tests spawn the CLI from source: telo's.
  {
    files: [
      "apps/authoring-agent/chat/tests/asks-before-building.yaml",
      "apps/authoring-agent/chat/tests/checkpoint-removal.yaml",
      "apps/authoring-agent/chat/tests/telo-cli-tool.yaml",
      "apps/authoring-agent/chat/tests/text-edits.yaml",
      "apps/authoring-agent/chat/tests/tree-tools.yaml",
      "apps/authoring-agent/chat/tests/turn-checkpoints.yaml",
      "apps/authoring-agent/chat/tests/turn-revert.yaml",
      "apps/authoring-agent/chat/tests/turn-summary.yaml",
      "apps/authoring-agent/chat/tests/turn-tracing.yaml",
      "apps/authoring-agent/chat/tests/workspace-lease.yaml",
      "apps/authoring-agent/chat/tests/workspace-tools.yaml",
    ],
    from: /((?:\.\.?\/)+)cli\/nodejs\/bin\/telo\.ts/g,
    to: "$1telo/cli/nodejs/bin/telo.ts",
  },
  // Module imports are published refs (`publish-imports.mjs`); what is written
  // about them follows.
  {
    files: ["apps/authoring-agent/chat/telo.yaml"],
    from: "When a change\n# needs one from the checkout, the whole set moves to the checkout together.",
    to: "The set moves\n# together: a change needing an unreleased one waits for the telo release.",
    times: 1,
  },
  {
    files: ["apps/authoring-agent/test-suite-e2e.yaml"],
    from: "drive a real model against the live hub and import the standard library from\n    the checkout by relative path.",
    to: "drive a real model against the live hub.",
    times: 1,
  },
  {
    files: ["apps/authoring-agent/README.md"],
    from: /against the live hub, and imports the standard library from the checkout by\nrelative path\. [\s\S]*?two identities for one kind\./g,
    to:
      "against the live hub. It imports the standard library by published ref. `Mcp` and\n" +
      "`Run` (the application), `Mcp`, `AiMcp`, `Ai`, `Anthropic`, `Run`, `Stream` and\n" +
      "`HttpClient` (the chat library), and the same names in every test that imports the\n" +
      "chat library, all name one version, since a module loaded at two versions is two\n" +
      "identities for one kind.",
    times: 1,
  },
  {
    files: ["apps/authoring-agent/CLAUDE.md"],
    from: /all imported by relative path to the checkout's modules, [\s\S]*? reach them by relative path:/g,
    to:
      "all imported by published ref, in the application, the library and every test, at one version and pin, " +
      "so each module is one origin (`pnpm run upgrade:imports apps/authoring-agent` moves them). So do `Cache`, " +
      "`CacheMemory` and `RateLimit`, since the last two import `cache` too. `Run`, `Stream` and `HttpClient` are " +
      "there because the published `ai` and `anthropic` import them:",
    times: 1,
  },
  // The guide's claims about telo's own rules and unpublished modules.
  {
    files: ["apps/authoring-agent/CLAUDE.md"],
    from: " — including the MANDATORY rule that keeps the primer in step with Telo.",
    to: ".",
    times: 1,
  },
  {
    files: ["apps/authoring-agent/CLAUDE.md"],
    from: " (`App` from the checkout, since `needs:` is newer than the published `app`)",
    to: "",
    times: 1,
  },
  // Where the build runs from and which workflow runs what, here.
  {
    files: ["apps/authoring-agent/README.md"],
    from: "docker build -t telorun/authoring-agent apps/authoring-agent\n",
    to: "docker build -f apps/authoring-agent/Dockerfile -t telorun/authoring-agent .\n",
    times: 1,
  },
  {
    files: ["apps/authoring-agent/README.md"],
    from:
      "CI runs it as the `Authoring Agent E2E` workflow on every pull request\ntouching the agent or the checkout's `telo` (never a fork's, which holds no\nAPI key), and it can be started by hand against any branch.",
    to:
      "CI runs it as the `Linux: authoring agent end to end` job of `.github/workflows/test.yaml`\non every pull request (never a fork's, which holds no API key) and every push to `main`,\nand it can be started by hand against any branch.",
    times: 1,
  },
  {
    files: ["apps/studio/CLAUDE.md"],
    from:
      "`publish-docker.yml` builds the `studio-web` image and pushes its chart from those `docker` and `helm` rows of `telo release order`.",
    to:
      "`publish-images.yml` builds the `studio-web` image from the unit's `docker` row of `telo release order`, and `publish.yml` pushes its chart from the `helm` row.",
    times: 1,
  },
];

export const FORBIDDEN = [
  {
    pattern: /\bdocs\/(deploy\/(self-hosting|kubernetes|machines)|build\/studio)\b/,
    reason: "names a page that moved to platform's docs/; add a rule to scripts/import/rewrite-rules.mjs",
  },
  {
    pattern:
      /github\.com\/telorun\/telo\/(blob|tree)\/[^/\s]+\/(apps\/(agent|authoring-agent|control-plane|router|studio|studio-server)\b|packages\/(agent-protocol|process-containment|sessions)\b|docs\/(deploy\/(self-hosting|kubernetes|machines)|build\/studio))/,
    reason: "links into telo at something that moved to platform",
  },
  // What `dangling-paths.mjs` cannot see by resolving a path.
  {
    files: /\.ya?ml$/,
    pattern: /(\.\.\/)+telo\/modules\//,
    reason: "imports a module by path; platform manifests import published refs (scripts/import/publish-imports.mjs)",
  },
  {
    files: /\.ya?ml$/,
    pattern: /(?<![\w./-])\.\/cli\/nodejs\b/,
    reason: "runs a CLI outside telo/ from the working directory; add the file to the rule in scripts/import/rewrite-rules.mjs",
  },
  {
    files: /(^|\/)package\.json$/,
    pattern: /"(catalog|workspace):[^"]*"/,
    reason: "uses a pnpm protocol platform's workspace does not resolve",
  },
];

export function applyRewrites(tree, rules) {
  for (const { files, from, to, times } of rules) {
    for (const path of files) {
      const entry = tree.get(path);
      if (!entry || entry.symlink) {
        throw new ImportError(`A rewrite rule names '${path}', which the import holds no file at.`);
      }
      const text = entry.content.toString("utf8");
      const found = typeof from === "string" ? text.split(from).length - 1 : [...text.matchAll(from)].length;
      if (found === 0 || (times !== undefined && found !== times)) {
        throw new ImportError(
          `A rewrite rule no longer matches '${path}' (from telo's '${entry.source}'): ` +
            `${String(from)} was expected ${times ?? "at least 1"} time(s), found ${found}.`,
        );
      }
      entry.content = Buffer.from(text.replaceAll(from, to));
    }
  }
}

export function assertNothingForbidden(tree, rules) {
  for (const [path, entry] of tree) {
    if (entry.symlink || /(^|\/)CHANGELOG\.md$/.test(path) || entry.content.includes(0)) continue;
    const text = entry.content.toString("utf8");
    for (const { files, pattern, reason } of rules) {
      if (files && !files.test(path)) continue;
      const match = text.match(pattern);
      if (match) throw new ImportError(`'${path}' ${reason}: '${match[0]}'.`);
    }
  }
}
