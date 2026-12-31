// @vitest-environment node
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { build } from "vite";
import { afterAll, beforeAll, expect, it } from "vitest";
import { bundledEnginePlugin } from "./vite-bundled-engine";
import { releaseTeloPlugin } from "./vite-release-telo";

const dir = mkdtempSync(join(tmpdir(), "telo-release-"));
const engineFile = join(dir, "language-server.mjs");

beforeAll(() => writeFileSync(join(dir, "main.js"), 'import name from "virtual:telo-bundled-engine"; console.log(name);'));
afterAll(() => rmSync(dir, { recursive: true, force: true }));

const builds = (engineVersion: string, release: boolean) => {
  writeFileSync(engineFile, `export const version = "${engineVersion}";`);
  return build({
    root: dir,
    configFile: false,
    logLevel: "silent",
    plugins: [bundledEnginePlugin({ engineFile }), releaseTeloPlugin({ release })],
    build: { write: false, rollupOptions: { input: join(dir, "main.js") } },
  });
};

it("refuses a release's build whose engine is unreleased, naming the file and the version", async () => {
  await expect(builds("0.151.1+unreleased", true)).rejects.toThrow(
    /engine\/language-server-[0-9a-f]+\.mjs \(0\.151\.1\+unreleased\)/,
  );
});

it("builds a release on a released engine", async () => {
  await expect(builds("0.151.1", true)).resolves.toBeDefined();
});

it("builds an unreleased engine outside a release", async () => {
  await expect(builds("0.151.1+unreleased", false)).resolves.toBeDefined();
});
