#!/usr/bin/env node
// The tags an image publishes under, from its `docker` row among the units the release commit
// moved (`release-units.mjs`): `<destination>:<version>` and `<destination>:sha-<commit>`, plus
// `<destination>:latest` for a version no released one of the unit exceeds — forward only
// (`release-forward.mjs`), so re-running an old release moves nothing. A unit the release did not
// move gets no tags, and its image is not built.
//
// Usage: node scripts/image-tags.mjs --key <unit key> --sha <short sha> [--suffix <s>]
//        env MOVED_UNITS; writes `version` and `tags` as step outputs

import { pathToFileURL } from "node:url";
import { movesForward, unitTagsOf } from "./release-forward.mjs";
import { setOutput } from "./release-actions-output.mjs";

const rowOf = (units, key) => units.find((unit) => unit.key === key && unit.ecosystem === "docker");

/** `{ version, tags }` of the unit `key`'s image; `tags` empty when it did not move. */
export function imageTags({ units, key, sha, suffix = "", unitTags }) {
  const row = rowOf(units, key);
  if (!row) return { version: "", tags: [] };
  const tags = [`${row.name}:${row.version}${suffix}`, `${row.name}:sha-${sha}${suffix}`];
  if (movesForward({ unit: key, version: row.version, tags: unitTags })) tags.unshift(`${row.name}:latest${suffix}`);
  return { version: row.version, tags };
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  try {
    const args = process.argv.slice(2);
    const flag = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);
    const key = flag("--key");
    const sha = flag("--sha");
    if (!key || !sha) throw new Error("usage: image-tags.mjs --key <unit key> --sha <short sha> [--suffix <s>]");
    const { version, tags } = imageTags({ units: JSON.parse(process.env.MOVED_UNITS || "[]"), key, sha, suffix: flag("--suffix") ?? "", unitTags: unitTagsOf(key) });
    setOutput("version", version);
    setOutput("tags", tags.join(","));
    console.log(version ? `image-tags: ${key} ${version} -> ${tags.join(", ")}` : `image-tags: the release did not move ${key}.`);
  } catch (error) {
    console.error(`::error::image-tags: ${error instanceof Error ? error.message : String(error)}`);
    process.exit(1);
  }
}
