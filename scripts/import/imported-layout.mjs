// What the import owns in platform: everything else is hand-written and never touched.

/** Copied as they are, to the same paths. */
export const DIRECTORIES = [
  "apps/agent",
  "apps/authoring-agent",
  "apps/control-plane",
  "apps/router",
  "apps/studio",
  "apps/studio-server",
  "packages/agent-protocol",
  "packages/process-containment",
  "packages/sessions",
];

/** The release units among them. The router, the session library and process containment are none. */
export const UNITS = [
  "apps/agent",
  "apps/authoring-agent",
  "apps/control-plane",
  "apps/studio",
  "apps/studio-server",
  "packages/agent-protocol",
];

/** telo path -> platform path, for pages and assets that move whole. */
export const MOVED_PAGES = new Map([
  ["docs/deploy/self-hosting.md", "docs/self-hosting.md"],
  ["docs/deploy/self-hosting.svg", "docs/self-hosting.svg"],
  ["docs/build/studio.md", "docs/studio.md"],
  ["docs/deploy/kubernetes.md", "docs/kubernetes.md"],
  ["docs/deploy/machines.md", "docs/machines.md"],
]);

/** The page composed from sections of a telo page that otherwise stays. */
export const EXTRACTED_PAGE = {
  source: "docs/reference/environment-variables.md",
  target: "docs/environment-variables.md",
  sections: ["## A control plane", "## An agent"],
  // Links are written as on telo's site and repointed like every other link.
  lead:
    "# Environment variables\n\n" +
    "The variables the control plane and the agent read from their own environment. What a Telo\n" +
    "application reads, and how its inputs are resolved, is in the\n" +
    "[environment variables reference](/reference/environment-variables).\n",
};

/** Owned as whole trees. */
export const OWNED_DIRECTORIES = [...DIRECTORIES, ".changes"];

/** Owned file by file. */
export const OWNED_FILES = [...MOVED_PAGES.values(), EXTRACTED_PAGE.target];
