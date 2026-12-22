// The telo.sh rules a release moves, found by the path they serve. Run: node --test scripts/tests/*.test.mjs

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { redirectChanges, servesPath } from "../telo-sh-redirects.mjs";

const rule = (id, expression, target, action = "redirect") => ({
  id,
  ref: id,
  action,
  expression,
  enabled: true,
  action_parameters: { from_value: { status_code: 302, target_url: { value: target } } },
});

describe("servesPath", () => {
  it("reads the path a rule serves, whatever it redirects to", () => {
    assert.ok(servesPath('(http.request.uri.path eq "/control-plane.sh")', "control-plane.sh"));
    assert.ok(servesPath('(http.host eq "telo.sh" and http.request.uri.path eq "/studio.ps1")', "studio.ps1"));
    assert.ok(servesPath('(http.request.full_uri eq "https://telo.sh/compose.yaml")', "compose.yaml"));
  });

  it("does not take a longer name for the path", () => {
    assert.ok(!servesPath('(http.request.uri.path eq "/not-compose.yaml")', "compose.yaml"));
    assert.ok(!servesPath('(http.request.uri.path eq "/studio.sh.asc")', "studio.sh"));
  });
});

describe("redirectChanges", () => {
  const ruleset = {
    result: {
      rules: [
        rule("a", '(http.request.uri.path eq "/control-plane.sh")', "https://github.com/telorun/telo/releases/download/apps/control-plane@0.7.0/control-plane.sh"),
        rule("b", '(http.request.uri.path eq "/compose.yaml")', "https://github.com/telorun/telo/releases/download/apps/control-plane@0.7.0/compose.yaml"),
        rule("c", '(http.request.uri.path eq "/studio.sh")', "https://example.com/x"),
      ],
    },
  };
  const urls = { "control-plane.sh": "https://github.com/telorun/platform/releases/download/apps/control-plane@0.8.0/control-plane.sh", "compose.yaml": "https://github.com/telorun/platform/releases/download/apps/control-plane@0.8.0/compose.yaml" };

  it("moves each rule to the new release, one change per file, even a rule still aimed at telo's release", () => {
    const changes = redirectChanges({ ruleset, urls, files: ["control-plane.sh", "compose.yaml"] });
    assert.deepEqual(changes.map(({ file, id }) => [file, id]), [["control-plane.sh", "a"], ["compose.yaml", "b"]]);
    assert.equal(changes[0].body.action_parameters.from_value.target_url.value, urls["control-plane.sh"]);
    assert.equal(changes[0].body.action_parameters.from_value.status_code, 302);
  });

  it("refuses no rule, two rules and a release without the file", () => {
    assert.throws(() => redirectChanges({ ruleset, urls: { "studio.ps1": "u" }, files: ["studio.ps1"] }), /found 0/);
    const doubled = { result: { rules: [...ruleset.result.rules, rule("d", '(http.request.uri.path eq "/studio.sh")', "https://example.com/y")] } };
    assert.throws(() => redirectChanges({ ruleset: doubled, urls: { "studio.sh": "u" }, files: ["studio.sh"] }), /found 2/);
    assert.throws(() => redirectChanges({ ruleset, urls: {}, files: ["studio.sh"] }), /has no studio\.sh/);
  });

  it("ignores a rule that does not redirect", () => {
    const other = { result: { rules: [rule("a", '(http.request.uri.path eq "/studio.sh")', "u", "rewrite")] } };
    assert.throws(() => redirectChanges({ ruleset: other, urls: { "studio.sh": "u" }, files: ["studio.sh"] }), /found 0/);
  });
});
