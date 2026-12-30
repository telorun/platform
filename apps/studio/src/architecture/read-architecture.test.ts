import { describe, expect, it } from "vitest";
import { example, exampleWorkspace } from "../test-support/architecture-examples";
import { LIST_NAMES, readArchitecture, type Architecture } from "./read-architecture";

function read(text: string): Architecture {
  const result = readArchitecture(text);
  if (!result.ok) throw new Error(result.message);
  return result.architecture;
}

const unreadOf = (architecture: Architecture) => [
  ...architecture.unread,
  ...architecture.contexts.flatMap((context) => [
    ...context.unread,
    ...LIST_NAMES.flatMap((list) => context.lists[list].flatMap((item) => item.unread)),
  ]),
];

describe("readArchitecture", () => {
  it.each(Object.entries(exampleWorkspace()))("reads the whole of %s", (_path, text) => {
    expect(unreadOf(read(text))).toEqual([]);
  });

  it("lists what it cannot read and keeps the rest", () => {
    const rules = read(example("invalid/architecture.desired.yaml")).contexts[1].lists.rules;
    expect(rules.find((rule) => rule.name === "noOverlap")?.unread).toEqual(["exmaples"]);
    expect(rules.find((rule) => rule.name === "unusedIsReleased")).toMatchObject({
      unread: ["severity"],
      appliesTo: ["checkIn", "releaseUnused"],
    });
  });

  it("keeps the items around one written in a wrong form", () => {
    const [context] = read(
      "contexts:\n  A:\n    commands:\n      broken: text\n      fine: { description: Works., uses: nothing }\n",
    ).contexts;
    expect(context.lists.commands).toMatchObject([
      { name: "broken", unread: ["broken"] },
      { name: "fine", description: "Works.", uses: [], unread: ["uses"] },
    ]);
  });

  it("names the place where the YAML does not parse", () => {
    expect(readArchitecture("name: A\ncontexts: {\n")).toMatchObject({ ok: false, line: 3, column: 1 });
  });
});
