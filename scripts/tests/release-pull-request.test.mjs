// Which commit of main releases. Run: node --test scripts/tests/*.test.mjs

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { classify, releasePullRequestOf, touchesLedger } from "../release-pull-request.mjs";

const SHA = "a".repeat(40);
const REPOSITORY = "telorun/platform";
const merged = (over = {}) => ({
  number: 7,
  merged_at: "2026-12-22T10:00:00Z",
  merge_commit_sha: SHA,
  base: { ref: "main" },
  head: { ref: "release-version/main", repo: { full_name: REPOSITORY } },
  ...over,
});

describe("releasePullRequestOf", () => {
  it("names the merged release pull request of the commit", () => {
    assert.equal(releasePullRequestOf({ pulls: [merged()], sha: SHA, repository: REPOSITORY })?.number, 7);
  });

  it("refuses a branch of that name in a fork, an unmerged one, another branch and another merge commit", () => {
    for (const over of [
      { head: { ref: "release-version/main", repo: { full_name: "someone/platform" } } },
      { merged_at: null },
      { head: { ref: "feat/x", repo: { full_name: REPOSITORY } } },
      { base: { ref: "release/1.0" } },
      { merge_commit_sha: "b".repeat(40) },
    ]) {
      assert.equal(releasePullRequestOf({ pulls: [merged(over)], sha: SHA, repository: REPOSITORY }), undefined, JSON.stringify(over));
    }
  });
});

describe("classify", () => {
  it("is a release for the merge of the release pull request", async () => {
    const answer = await classify({ sha: SHA, subject: "chore(release): version (#7)", repository: REPOSITORY, listPulls: async () => [merged()] });
    assert.deepEqual(answer, { release: true, pullRequest: 7 });
  });

  it("is no release for any other push, and asks once", async () => {
    let asked = 0;
    const answer = await classify({ sha: SHA, subject: "feat: x (#8)", repository: REPOSITORY, listPulls: async () => (asked++, []) });
    assert.deepEqual(answer, { release: false, pullRequest: "" });
    assert.equal(asked, 1);
  });

  it("asks again for a commit that reads as the release's, then refuses to guess", async () => {
    let asked = 0;
    await assert.rejects(
      classify({ sha: SHA, subject: "chore(release): version", repository: REPOSITORY, listPulls: async () => (asked++, []), attempts: 3, wait: async () => {} }),
      /names no merged release-version\/main pull request/,
    );
    assert.equal(asked, 3);
  });
});

describe("touchesLedger", () => {
  it("is true only when the release ledger is among the changed paths", () => {
    assert.equal(touchesLedger([".changes/ledger.yaml"]), true);
    assert.equal(touchesLedger(["apps/studio/package.json"]), false);
    assert.equal(touchesLedger([]), false);
  });
});
