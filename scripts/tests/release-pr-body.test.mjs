// The release pull request's body stays under GitHub's limit. Run: node --test scripts/tests/*.test.mjs

import assert from "node:assert/strict";
import { test } from "node:test";
import { ACTION_HEADROOM, BODY_LIMIT, composeReleasePrBody, documentBudget } from "../release-pr-body.mjs";

test("a document of the budget's size makes a body with the action's headroom to spare", () => {
  const document = "x".repeat(documentBudget());
  assert.equal([...composeReleasePrBody({ document })].length, BODY_LIMIT - ACTION_HEADROOM);
});

test("the body says that merging releases", () => {
  assert.match(composeReleasePrBody({ document: "## Plan" }), /^Merging this releases the units below/);
});
