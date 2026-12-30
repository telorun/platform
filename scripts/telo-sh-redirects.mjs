#!/usr/bin/env node
// The telo.sh addresses a release moves: `telo.sh/control-plane.sh` and `/compose.yaml` to the
// assets of the control plane's release, `/studio.sh` and `/studio.ps1` to Studio's, and
// `/studio-server.sh` and `/studio-server.ps1` to the Studio server's.
// They are Cloudflare dynamic redirect rules, each found by the path it serves (what its
// expression matches), so no rule id is stored and a rule still aimed at an older repository's
// release is found as well. Both rules of a unit are resolved before any is changed, and exactly one
// rule per path must match. They move only forward (`release-forward.mjs`) and only to a published
// release.
//
// Usage: CF_TOKEN=… CF_ZONE=… GH_TOKEN=… GITHUB_REPOSITORY=owner/repo
//          node scripts/telo-sh-redirects.mjs move --unit <apps/control-plane|apps/studio|apps/studio-server> --version <v>

import { pathToFileURL } from "node:url";
import { movesForward, unitTagsOf } from "./release-forward.mjs";

/** The files of each unit's release that telo.sh serves. */
export const REDIRECTED = {
  "apps/control-plane": ["control-plane.sh", "compose.yaml"],
  "apps/studio": ["studio.sh", "studio.ps1"],
  "apps/studio-server": ["studio-server.sh", "studio-server.ps1"],
};

const escape = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** Whether a rule's expression matches the request path `/<file>`. */
export function servesPath(expression, file) {
  const path = escape(`/${file}`);
  return new RegExp(`http\\.request\\.(?:uri\\.path|uri|full_uri)\\s+eq\\s+"(?:[^"]*?)${path}"`).test(expression ?? "");
}

/**
 * The rule changes moving each file of `files` to `urls[file]`: `[{ file, id, body }]`.
 * `ruleset` is the zone's dynamic redirect entrypoint as Cloudflare answers it.
 */
export function redirectChanges({ ruleset, urls, files }) {
  const rules = ruleset.result?.rules ?? [];
  return files.map((file) => {
    const matches = rules.filter((rule) => rule.action === "redirect" && servesPath(rule.expression, file));
    if (matches.length !== 1) throw new Error(`expected one redirect rule serving /${file}, found ${matches.length}.`);
    const [rule] = matches;
    if (!urls[file]) throw new Error(`the release has no ${file}.`);
    const { action, expression, action_parameters, description, enabled, ref } = rule;
    const body = Object.fromEntries(
      Object.entries({ action, expression, action_parameters, description, enabled, ref }).filter(([, value]) => value !== undefined),
    );
    body.action_parameters = {
      ...body.action_parameters,
      from_value: { ...body.action_parameters.from_value, target_url: { ...body.action_parameters.from_value.target_url, value: urls[file] } },
    };
    return { file, id: rule.id, body };
  });
}

/** The download address of each of `files` among the assets of the published release `tag`. */
export async function downloadUrls({ github, tag, files }) {
  let release;
  for (let page = 1; !release; page++) {
    const listed = await github(`/releases?per_page=100&page=${page}`);
    if (!listed.ok) throw new Error(`Listing releases failed: ${listed.status} ${await listed.text()}`);
    const releases = await listed.json();
    if (releases.length === 0) throw new Error(`there is no GitHub release ${tag}.`);
    release = releases.find((candidate) => candidate.tag_name === tag);
  }
  if (release.draft) throw new Error(`${tag} is still a draft; a redirect names only a published release.`);
  return Object.fromEntries(release.assets.filter((asset) => files.includes(asset.name)).map((asset) => [asset.name, asset.browser_download_url]));
}

async function move({ unit, version }) {
  const files = REDIRECTED[unit];
  if (!files) throw new Error(`${unit} has no telo.sh address; use ${Object.keys(REDIRECTED).join(" or ")}.`);
  const { CF_TOKEN: token, CF_ZONE: zone, GH_TOKEN: ghToken, GITHUB_REPOSITORY: repository } = process.env;
  if (!token || !zone) throw new Error("CLOUDFLARE_API_TOKEN and CLOUDFLARE_ZONE_ID are required.");
  if (!ghToken || !repository) throw new Error("GH_TOKEN and GITHUB_REPOSITORY are required.");
  if (!movesForward({ unit, version, tags: unitTagsOf(unit) })) {
    console.log(`telo-sh-redirects: ${unit}@${version} moves no redirect (a higher final is released).`);
    return;
  }
  const github = (path) =>
    fetch(`https://api.github.com/repos/${repository}${path}`, { headers: { authorization: `Bearer ${ghToken}`, accept: "application/vnd.github+json" } });
  const urls = await downloadUrls({ github, tag: `${unit}@${version}`, files });
  const api = `https://api.cloudflare.com/client/v4/zones/${zone}/rulesets`;
  const headers = { authorization: `Bearer ${token}`, "content-type": "application/json" };
  const answered = await fetch(`${api}/phases/http_request_dynamic_redirect/entrypoint`, { headers });
  if (!answered.ok) throw new Error(`Reading the redirect rules failed: ${answered.status} ${await answered.text()}`);
  const ruleset = await answered.json();
  for (const { file, id, body } of redirectChanges({ ruleset, urls, files })) {
    const patched = await fetch(`${api}/${ruleset.result.id}/rules/${id}`, { method: "PATCH", headers, body: JSON.stringify(body) });
    if (!patched.ok) throw new Error(`Moving telo.sh/${file} failed: ${patched.status} ${await patched.text()}`);
    console.log(`telo.sh/${file} -> ${urls[file]}`);
  }
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  const [command, ...args] = process.argv.slice(2);
  const flag = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);
  (async () => {
    if (command !== "move" || !flag("--unit") || !flag("--version")) throw new Error("usage: telo-sh-redirects.mjs move --unit <key> --version <v>");
    await move({ unit: flag("--unit"), version: flag("--version") });
  })().catch((error) => {
    console.error(`::error::telo-sh-redirects: ${error instanceof Error ? error.message : String(error)}`);
    process.exit(1);
  });
}
