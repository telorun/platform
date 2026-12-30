import { describe, expect, it } from "vitest";
import { example } from "../test-support/architecture-examples";
import { compareArchitectures } from "./compare-architecture";
import { readArchitecture, type Architecture } from "./read-architecture";

function read(text: string): Architecture {
  const result = readArchitecture(text);
  if (!result.ok) throw new Error(result.message);
  return result.architecture;
}

const module = (queries: string, rules: string) =>
  read(`contexts:\n  A:\n    queries:\n${queries}    rules:\n${rules}`);

describe("compareArchitectures", () => {
  it("follows a rename, in the item and in what names it", () => {
    const { differences } = compareArchitectures(
      read(example("workspace/libs/vat/architecture.desired.yaml")),
      read(example("workspace/libs/vat/architecture.yaml")),
    );
    expect(Object.fromEntries(differences)).toEqual({
      "contexts/Vat/queries/priceWithTax": { state: "renamed", from: "addTax", members: ["description"] },
      // `appliesTo` names the query by its new name, so it does not differ.
      "contexts/Vat/rules/rateIsKnown": {
        state: "renamed",
        from: "knownCountriesOnly",
        members: ["statement", "otherwise", "examples"],
      },
    });
  });

  it("tells added, removed and changed apart, and keeps what is removed to be drawn", () => {
    const { differences, merged } = compareArchitectures(
      module("      kept: { description: New words. }\n      added: { description: B. }\n", "      {}\n"),
      module(
        "      kept: { description: Old words. }\n      gone: { description: C. }\n",
        "      held: { statement: S., appliesTo: [gone], otherwise: O., notMet: Broken. }\n",
      ),
    );
    expect(Object.fromEntries(differences)).toEqual({
      "contexts/A/queries/kept": { state: "changed", members: ["description"] },
      "contexts/A/queries/added": { state: "added", members: [] },
      "contexts/A/queries/gone": { state: "removed", members: [] },
      "contexts/A/rules/held": { state: "removed", members: [] },
    });
    expect(merged.contexts[0].lists.queries.map((query) => query.name)).toEqual(["kept", "added", "gone"]);
  });

  it("finds no difference between a file and itself once a rename was built", () => {
    for (const text of [
      "contexts:\n  A:\n    aggregates:\n      Order:\n        entities:\n          Part: { renamedFrom: Line }\n",
      "contexts:\n  A:\n    queries:\n      priceWithTax: { description: A., renamedFrom: addTax }\n      addTax: { description: B. }\n",
    ]) {
      expect(Object.fromEntries(compareArchitectures(read(text), read(text)).differences)).toEqual({});
    }
  });

  it("ignores a renamedFrom whose old name is gone", () => {
    const target = module("      now: { description: A., renamedFrom: before }\n", "      {}\n");
    const current = module("      now: { description: A. }\n", "      {}\n");
    expect(compareArchitectures(target, current).differences.size).toBe(0);
  });
});
