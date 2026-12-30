// The cut of telo's authoring primer, and that the pinned page fits its map.
// Run: node --test scripts/tests/*.test.mjs

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";

import { primerMap } from "../authoring-primer-map.mjs";
import { TOPIC_BYTES, cutPrimer } from "../stage-authoring-primer.mjs";

const PAGE = `# Title

Intro.

## One

First.

\`\`\`yaml
# not a heading
\`\`\`

### Part of one

Inner.

## Two

Second.
`;
const MAP = {
  core: ["Two", "Title"],
  roles: { builder: ["Part of one"], reader: ["Part of one", "Two"] },
  topics: { one: { about: "the first", headings: ["One"] } },
};

describe("stage-authoring-primer", () => {
  it("gives each piece its sections whole, in the page's order", () => {
    assert.deepEqual(cutPrimer(PAGE, MAP), {
      core: "# Title\n\nIntro.\n\n## Two\n\nSecond.\n",
      roles: {
        builder: "### Part of one\n\nInner.\n",
        reader: "### Part of one\n\nInner.\n\n## Two\n\nSecond.\n",
      },
      topics: { one: { about: "the first", text: "## One\n\nFirst.\n\n```yaml\n# not a heading\n```\n" } },
    });
  });

  it("names every heading only the primer or only the map has", () => {
    assert.throws(() => cutPrimer(`${PAGE}\n## Three\n\nNew.\n`, { ...MAP, core: ["Title", "Two", "Four"] }), {
      message: 'the map places no heading "Three"\nthe primer has no heading "Four"',
    });
  });

  it("names a heading the primer has twice", () => {
    assert.throws(() => cutPrimer(`${PAGE}\n## Two\n`, MAP), { message: 'the primer has the heading "Two" twice' });
  });

  it("names a topic longer than a tool result, counted in bytes", () => {
    // The heading, its blank line and the last newline are 9 bytes, each `ż` two.
    const page = (letters) => PAGE.replace(/First\.[^]*?(?=### )/, `${"ż".repeat(letters)}x\n\n`);
    const fits = (TOPIC_BYTES - 10) / 2;
    assert.equal(Buffer.byteLength(cutPrimer(page(fits), MAP).topics.one.text), TOPIC_BYTES);
    assert.throws(() => cutPrimer(page(fits + 1), MAP), {
      message: `the topic "one" is ${TOPIC_BYTES + 2} bytes, more than the ${TOPIC_BYTES} of a tool result`,
    });
  });

  it("cuts the pinned primer", () => {
    const page = readFileSync(fileURLToPath(new URL("../../telo/docs/authoring-primer.md", import.meta.url)), "utf8");
    assert.ok(cutPrimer(page, primerMap).topics.console.text.startsWith("## Printing output"));
  });
});
