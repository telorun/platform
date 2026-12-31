import type { Plugin } from "vite";

const UNRELEASED = /\d+\.\d+\.\d+(?:-rc\.\d+)?\+unreleased/;

/**
 * Refuses a release's build (`TELO_RELEASE_BUILD=1`) holding a telo that says it
 * is `X+unreleased`: every run of it would ask for a telo no released control
 * plane has. The variable must be set when Telo's packages are built, too.
 */
export function releaseTeloPlugin(options: { release?: boolean } = {}): Plugin {
  const release = options.release ?? process.env.TELO_RELEASE_BUILD === "1";
  return {
    name: "telo-release-identity",
    apply: "build",
    generateBundle: {
      order: "post",
      handler(_, bundle) {
        if (!release) return;
        const found = Object.values(bundle).flatMap((output) => {
          const text = output.type === "chunk" ? output.code : Buffer.from(output.source).toString("utf8");
          const identity = UNRELEASED.exec(text)?.[0];
          return identity ? [`${output.fileName} (${identity})`] : [];
        });
        if (found.length > 0) {
          this.error(
            `TELO_RELEASE_BUILD=1, and this build holds an unreleased telo: ${found.join(", ")}. Build Telo's packages with TELO_RELEASE_BUILD=1 too.`,
          );
        }
      },
    },
  };
}
