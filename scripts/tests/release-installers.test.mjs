import assert from "node:assert/strict";
import { test } from "node:test";
import { releaseUrlOf, renderInstaller } from "../release-installers.mjs";

const render = (text) => renderInstaller({ text, name: "studio.sh", prefix: "TELO_STUDIO", unit: "apps/studio", version: "0.2.0" });

test("an installer is rendered with the version and the release's address", () => {
  assert.equal(releaseUrlOf("apps/studio", "0.2.0"), "https://github.com/telorun/platform/releases/download/apps/studio@0.2.0");
  assert.equal(render("V='@TELO_STUDIO_VERSION@' U='@TELO_STUDIO_RELEASE_URL@'"), `V='0.2.0' U='${releaseUrlOf("apps/studio", "0.2.0")}'`);
});

test("an installer missing a word, or holding another release's, is refused", () => {
  assert.throws(() => render("nothing"), /holds no @TELO_STUDIO_VERSION@/);
  assert.throws(() => render("@TELO_STUDIO_VERSION@"), /holds no @TELO_STUDIO_RELEASE_URL@/);
  assert.throws(() => render("@TELO_STUDIO_VERSION@ @TELO_STUDIO_RELEASE_URL@ @TELO_STUDIO_SERVER_VERSION@"), /which no release renders/);
});
