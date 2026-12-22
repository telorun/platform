#!/usr/bin/env node
// Whether a commit of `main` is the merge of the release pull request: the only commit that
// releases. Any other push only opens or updates that pull request, because an import carries
// versions this repository never published.
//
// The answer is GitHub's own: the merged pull requests of the commit (`GET /commits/<sha>/pulls`),
// one of which must have this repository's `release-version/main` branch as its head, `main` as
// its base and the commit as its merge commit. A branch of that name in a fork is no release.
//
// Usage: GH_TOKEN=… GITHUB_REPOSITORY=owner/repo node scripts/release-pull-request.mjs --commit <sha>
//        writes `release` (true | false) and `pull-request` as step outputs

import { execFileSync } from "node:child_process";
import { setTimeout as sleep } from "node:timers/promises";
import { pathToFileURL } from "node:url";
import { setOutput } from "./release-actions-output.mjs";

export const RELEASE_BRANCH = "release-version/main";
const LEDGER = ".changes/ledger.yaml";
const RELEASE_SUBJECT = /^chore\(release\): version\b/;
/** How many times a commit that reads as the release's is asked again before it is refused, GitHub being slow to associate it. */
const ATTEMPTS = 5;
const WAIT_MS = 5000;

/** The pull request of `pulls` that merged `sha` as this repository's release, or undefined. */
export function releasePullRequestOf({ pulls, sha, repository }) {
  return pulls.find(
    (pull) =>
      pull.merged_at &&
      pull.merge_commit_sha === sha &&
      pull.base?.ref === "main" &&
      pull.head?.ref === RELEASE_BRANCH &&
      pull.head?.repo?.full_name === repository,
  );
}

/** Whether a commit's subject reads as the release pull request's, so its pull request must be found. */
export function readsAsRelease(subject) {
  return RELEASE_SUBJECT.test(subject);
}

/** Whether a commit's changed paths include the release ledger, as the merge of a release pull request's do. */
export function touchesLedger(changedPaths) {
  return changedPaths.includes(LEDGER);
}

/** `{ release, pullRequest }` of `sha`; `listPulls(sha)` answers the commit's pull requests. */
export async function classify({ sha, subject, repository, listPulls, attempts = ATTEMPTS, wait = sleep }) {
  for (let attempt = 1; ; attempt++) {
    const pull = releasePullRequestOf({ pulls: await listPulls(sha), sha, repository });
    if (pull) return { release: true, pullRequest: pull.number };
    if (!readsAsRelease(subject)) return { release: false, pullRequest: "" };
    if (attempt >= attempts) {
      throw new Error(`${sha} reads as the release pull request's merge ("${subject}") but GitHub names no merged ${RELEASE_BRANCH} pull request for it; re-run this run once it does.`);
    }
    await wait(WAIT_MS);
  }
}

async function listPullsOf({ repository, token }) {
  return async (sha) => {
    const answered = await fetch(`https://api.github.com/repos/${repository}/commits/${sha}/pulls?per_page=100`, {
      headers: { authorization: `Bearer ${token}`, accept: "application/vnd.github+json" },
    });
    if (!answered.ok) throw new Error(`Listing the pull requests of ${sha} failed: ${answered.status} ${await answered.text()}`);
    return answered.json();
  };
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  try {
    const at = process.argv.indexOf("--commit");
    const sha = at === -1 ? undefined : process.argv[at + 1];
    const { GH_TOKEN: token, GITHUB_REPOSITORY: repository } = process.env;
    if (!sha || !token || !repository) throw new Error("usage: release-pull-request.mjs --commit <sha> (env GH_TOKEN, GITHUB_REPOSITORY)");
    const subject = execFileSync("git", ["log", "-1", "--format=%s", sha], { encoding: "utf8" }).trim();
    const { release, pullRequest } = await classify({ sha, subject, repository, listPulls: await listPullsOf({ repository, token }) });
    console.log(
      release
        ? `release-pull-request: ${sha.slice(0, 12)} is the merge of release pull request #${pullRequest}; it releases.`
        : `release-pull-request: ${sha.slice(0, 12)} is not the merge of the release pull request; it only opens or updates it.`,
    );
    if (!release) {
      // A first-parent diff: a squash or merge commit that moved the ledger but was not recognised.
      let changed = [];
      try {
        changed = execFileSync("git", ["diff", "--name-only", `${sha}^1`, sha, "--", LEDGER], { encoding: "utf8" }).split("\n").filter(Boolean);
      } catch {
        // a commit with no parent moved nothing against one
      }
      if (touchesLedger(changed)) {
        console.log(`::notice title=Not recognised as the release::${sha.slice(0, 12)} changed ${LEDGER} but is not the merge of the release pull request, so nothing is released. If it is that merge, dispatch Publish with \`commit\` ${sha}.`);
      }
    }
    setOutput("release", release);
    setOutput("pull-request", pullRequest);
  } catch (error) {
    console.error(`::error::release-pull-request: ${error instanceof Error ? error.message : String(error)}`);
    process.exit(1);
  }
}
