import type { OpenNeedOffering } from "@telorun/deploy-protocol";
import { describe, expect, it } from "vitest";

import { declaredNeeds, needRows, needStanding } from "../environment-needs";
import { offeringFits, type NeedRequest } from "../need-offerings";

const module = "oci://ghcr.io/telorun/postgres";

const entry = (path: string, type: { module: string; name: string }, more: Record<string, unknown> = {}) => ({
  path,
  type,
  version: null,
  features: [],
  optional: false,
  required: true,
  fields: { url: { required: true, sensitive: true } },
  ...more,
});

const offering: OpenNeedOffering = {
  name: "postgres",
  type: { module, name: "DatabaseAccess" },
  version: "18.7.0",
  features: ["pgvector"],
};

describe("the needs of an environment", () => {
  it("leaves out the types the host supplies itself", () => {
    const needs = declaredNeeds({
      needs: [entry("url", { module: "Telo", name: "PublicUrl" }), entry("db", { module, name: "DatabaseAccess" })],
    });
    expect(needs.map((need) => need.path)).toEqual(["db"]);
  });

  it("counts a required need missing unless an offering will supply it by itself", () => {
    const database = { module, name: "DatabaseAccess" };
    const needs = declaredNeeds({
      needs: [
        entry("fits", database, { version: ">=15.0.0", features: ["pgvector"] }),
        entry("newer", database, { version: ">=19.0.0" }),
        entry("featured", database, { features: ["postgis"] }),
        entry("local", { module: "./../postgres", name: "DatabaseAccess" }),
      ],
    });
    const offerings = [offering, { ...offering, name: "local", type: { module: "./../postgres", name: "DatabaseAccess" } }];
    const standing = needRows(needs, [], []).map((row) => [row.path, needStanding(row, offerings).missing]);
    expect(standing).toEqual([["fits", false], ["newer", true], ["featured", true], ["local", true]]);
  });

  it("takes a need type read from a local path by the name of an offering only when asked to by name", () => {
    const local: NeedRequest = { type: { module: "./../postgres", name: "DatabaseAccess" }, version: null, features: [] };
    const named = { ...offering, type: { module: "oci://elsewhere.example/postgres", name: "DatabaseAccess" } };
    expect(offeringFits(local, named, true)).toBe(true);
    expect(offeringFits(local, named, false)).toBe(false);
  });

  it("says the host supplies a required need only where the running deployment recorded no values for it", () => {
    const [row] = needRows(declaredNeeds({ needs: [entry("db", { module, name: "DatabaseAccess" })] }), [], []);
    expect(needStanding(row!, [], new Set())).toEqual({ words: "Supplied by the host", missing: false });
    // Values it recorded and that are unset since are what the next deployment would miss.
    expect(needStanding(row!, [], new Set(["db"]))).toEqual({ words: "Required, not set", missing: true });
    expect(needStanding(row!, [])).toEqual({ words: "Required, not set", missing: true });
  });
});
