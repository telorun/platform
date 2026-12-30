import { describe, expect, it } from "vitest";
import { example } from "../test-support/architecture-examples";
import { architectureMarks, filesToLookFor, type Marks } from "./architecture-marks";
import { readArchitecture, type Architecture } from "./read-architecture";

function read(text: string): Architecture {
  const result = readArchitecture(text);
  if (!result.ok) throw new Error(result.message);
  return result.architecture;
}

const states = (marks: Marks) =>
  Object.fromEntries([...marks].map(([key, held]) => [key, held.map((mark) => `${mark.state}: ${mark.detail}`)]));

const shop = read(`
contexts:
  Orders:
    manifest: orders.yaml
    imports: { Money: ../../libs/money }
    queries:
      total: { description: The total. }
    rules:
      totalIsExact: { statement: S., appliesTo: [total], otherwise: O., notMet: It rounds. }
      listedElsewhere: { statement: S., appliesTo: [total], otherwise: O., tests: [tests/sums.yaml] }
`);

describe("architectureMarks", () => {
  it("marks each name that leads nowhere in the file", () => {
    const architecture = read(example("invalid/architecture.desired.yaml"));
    const marks = architectureMarks({ architecture, directory: "/w", built: null, files: null });
    expect(states(marks)).toEqual({
      "contexts/Bookings/rules/slotLength": ["Missing: There is no action, question or kind “bookARoom”."],
      "contexts/Bookings/commands/cancelBooking": ["Missing: Booking has no state “reserved”."],
    });
  });

  it("marks what the workspace lacks, and a gap the file states", () => {
    const marks = architectureMarks({ architecture: shop, directory: "/w/apps/shop", files: new Set() });
    expect(states(marks)).toEqual({
      "contexts/Orders": ["Missing: There is no file orders.yaml."],
      "contexts/Orders/imports/Money": ["Missing: There is no module in ../../libs/money."],
      "contexts/Orders/rules/totalIsExact": [
        "Not met: It rounds.",
        "Not tested: No test file: tests/orders-total-is-exact.yaml.",
      ],
      "contexts/Orders/rules/listedElsewhere": [
        "Missing: There is no file tests/sums.yaml.",
        "Not tested: No test file: tests/orders-listed-elsewhere.yaml, tests/sums.yaml.",
      ],
    });
  });

  it("finds a rule's test by its name and a module by any of its files", () => {
    const files = new Set([
      "/w/apps/shop/orders.yaml",
      "/w/libs/money/architecture.desired.yaml",
      "/w/apps/shop/tests/orders-total-is-exact.yaml",
      "/w/apps/shop/tests/sums.yaml",
    ]);
    expect(filesToLookFor(shop, "/w/apps/shop")).toEqual(expect.arrayContaining([...files]));
    const marks = architectureMarks({ architecture: shop, directory: "/w/apps/shop", files });
    expect([...marks.keys()]).toEqual(["contexts/Orders/rules/totalIsExact"]);
  });

  it("marks as absent or untested in a target only what the built module holds too", () => {
    const built = read(
      "contexts:\n  Orders:\n    manifest: orders.yaml\n    rules:\n      totalIsExact: { statement: S. }\n",
    );
    const marks = architectureMarks({ architecture: shop, directory: "/w/apps/shop", built, files: new Set() });
    const marked = (state: string) =>
      [...marks].flatMap(([key, held]) => (held.some((mark) => mark.state === state) ? [key] : []));
    expect(marked("Missing")).toEqual(["contexts/Orders"]);
    expect(marked("Not tested")).toEqual(["contexts/Orders/rules/totalIsExact"]);
  });
});
