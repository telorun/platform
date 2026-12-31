# Releasing

`platform` releases from `main`, with `telo release`, and owns its pipeline end to end. Pending fragments open a **release pull request**; **merging it is the only thing that releases**. Every release is final: there are no release branches, candidates, publication commits or cherry-picks. A change that needs a code fix after a release ships in the next release, which takes the next version.

`telo release` (the CLI from `telo/`) plans every release: it versions the crates, images, charts and modules of this repository as release units, each with one version and one changelog. Its marker is `telo-workspace.yaml`.

## The units

| Unit | Publishes |
|---|---|
| `apps/studio` | the image `ghcr.io/telorun/studio-web`, its chart, **the GitHub release `apps/studio@<version>`** (desktop installers and `studio-web.tar.gz`) and Studio's pages |
| `apps/control-plane` and `apps/agent` (group `control-plane`, one version) | the images `docker.io/telorun/control-plane` and `docker.io/telorun/telo-agent`, their charts, the signed release `ghcr.io/telorun/releases/control-plane:<version>` and **the GitHub release `apps/control-plane@<version>`** |
| `apps/studio-server` | **the GitHub release `apps/studio-server@<version>`**: its executables and installers |
| `apps/authoring-agent` | the image `docker.io/telorun/authoring-agent` and the module `oci://ghcr.io/telorun/authoring-agent` |
| `packages/agent-protocol` | a tag |
| `provisioners/cnpg` | the application `oci://ghcr.io/telorun/provisioners/cnpg` |

Each moved unit is tagged `<unit key>@<version>` (`apps/studio@0.50.0`). No crate is published to a registry. The router, the session library and process containment are no units: a change to one ships its fragment on `apps/agent`.

## Writing a change

```
pnpm run telo release add --unit apps/studio --kind Fixed --body "…"
pnpm run telo release status        # what would bump, from what to what, and why
pnpm run telo release check         # fails when no consistent plan can be formed
```

A body is one sentence naming what a user can now do; several changes follow one summing sentence as `- ` lines. `Changed` and `Removed` are refused (`maxBump: minor`): a breaking change is `Added`, and says what to write instead. Never edit a fragment or a version by hand.

## Cutting a release

1. A push to `main` runs `Publish` (`.github/workflows/publish.yml`). Its `release-pr` job runs `telo release apply` over the pending fragments and opens or rebuilds the pull request `chore(release): version` from `release-version/main`, pushed with the bot token so its checks start. With nothing planned no pull request is opened.
2. The pull request's checks are every pull request's (static checks and tests, image builds and scans, the charts end to end on kind), and `Release checks` (`release-checks.yml`), which builds with nothing pushed: `telo release check`, the control plane's executable and files with the signed payload listed from them, every Studio server executable, **Studio's four desktop builds and its web build**, and every moved unit's module as a dry run. Its result is the one check `Release PR results`.
3. Merge it, by squash. `Publish` recognises the merge by GitHub's record of it (a merged pull request from this repository's `release-version/main` into `main`, whose merge commit is the commit), never by a message. **Any other push publishes nothing.**
4. The merge's run, in order: it reads the moved units from `.changes/ledger.yaml` against the commit's parent and tags them; pushes the studio-web image, the authoring agent's image and every moved unit's module (the authoring agent, the provisioners); releases the control plane (images, files, signature, bundles, GitHub release), then the Studio server, then Studio, which starts once the Studio server's release it embeds is published; publishes the control plane's charts once its release succeeded and Studio's once its image exists, whatever failed elsewhere; and ends with `verify`, which fails the run unless every moved unit's release page holds exactly its assets and is published.

Every release build of Studio (the web image, the desktop builds, and the copies the Studio server and the control plane's image embed) sets `TELO_RELEASE_BUILD=1` before Telo's packages are built, so the engine Studio bundles says it is the pinned release; a build still holding `X+unreleased` fails.

The release images build from the published `telorun/node` of the pinned telo, and the control plane's bundles and the Studio server carry the pinned telo release, `telo/`'s own version, not the newest final one.

## What a release page holds

A release page holds exactly the assets below, and `scripts/release-assets.mjs` fails the run on anything else, at the files about to be attached and again at the release itself. A page is a draft until its files are attached and checked, and is never `latest`.

- **`apps/studio@<version>`**: `telo-studio_<version>_aarch64.dmg` (macOS arm64), `_x64.dmg` (macOS x64), `_x64_<locale>.msi` and `_x64-setup.exe` (Windows), `_amd64.AppImage` and `_amd64.deb` (Linux), `studio-web.tar.gz`, `checksums.txt` listing those seven, and `studio.sh` and `studio.ps1`. Nothing else: not another script, not an executable of the Studio server. The run **fails**, never skips, when the Studio unit is released and any of the ten is missing; re-running it heals. The desktop jobs upload `studio-desktop-<label>` artifacts and the release job downloads that pattern and the one `studio-web-tarball`, so no other artifact of the run can reach the page. Each installer embeds the released `telo-studio-server` of the same commit, taken from its release page after checking it against `checksums.txt`.
- **`apps/studio-server@<version>`**: `telo-studio-server-<version>-linux-{amd64,arm64}-{gnu,musl}`, `-darwin-{amd64,arm64}`, `-windows-{amd64,arm64}.exe`, `studio-server.sh`, `studio-server.ps1` and `checksums.txt`.
- **`apps/control-plane@<version>`**: `control-plane.sh`, `compose.yaml`, `docker.sh`, `install.sh`, `telo-control-plane`, `THIRD_PARTY_NOTICES`, `release.dsse.json`, `release-keys.dsse.json`, `checksums.txt`, `telo-agent-<version>-linux-{amd64,arm64}`, the pinned Caddy and lego archives and `telo-control-plane-<version>-linux-{amd64,arm64}.tar`.

The `telo.sh` addresses: `telo.sh/control-plane.sh` and `/compose.yaml` move to the control plane's release, `/studio-server.sh` and `/studio-server.ps1` to the Studio server's, `/studio.sh` and `/studio.ps1` to Studio's, forward only. Studio's move only when the Studio server's rules were not refused, since its scripts name that address. Each Cloudflare rule is found by the path it serves, so a rule still aimed at an older repository's release is found as well, and exactly one rule per path must match. Studio's pages (the web build, deployed to `telorun/studio`'s `gh-pages` for `studio.telo.run`) move forward only.

## Credentials

Every job that needs one runs only when it is held: `credentials` reads which are, prints a notice for each that is not, and the jobs behind it skip; a missing credential never fails a run. Nothing that publishes runs for a pull request.

| Held as | Used by |
|---|---|
| `TELO_BOT_TOKEN` (secret) | `release-pr` (the branch and the pull request), the unit tags; without it a merge releases nothing |
| `DOCKERHUB_USERNAME`, `DOCKERHUB_TOKEN` (secrets) | the control plane's and the agent's images, the control plane's bundles, the authoring agent's image |
| `PUBLISH_TO_GHCR` (variable, `true`) | the studio-web image, the modules, the charts and the control plane's release artifact, pushed with the run's token once the GHCR packages admit this repository |
| `TELO_RELEASE_SIGNING_KEY` (secret of the environment `release-signing`) | signing the control plane's release |
| `CLOUDFLARE_API_TOKEN`, `CLOUDFLARE_ZONE_ID` (secrets) | the `telo.sh` redirects |
| `STUDIO_PAGES_TOKEN` (secret) | Studio's pages |

The GitHub token needs no grant for the GitHub releases, the unit tags are pushed by the bot, and reading the pinned telo release from GHCR needs none.

## Signing

The control plane's release is signed (`packages/release-signature/README.md` in `telo/` is the specification): `release.dsse.json` names its images by digest and its files by SHA-256, and is attached beside `release-keys.dsse.json`, the keys file a root signed, which stays in `telo/` and is read from there. `platform` signs with its own open key in that file. The private half is `TELO_RELEASE_SIGNING_KEY` in this repository's **`release-signing` environment, which admits `main` alone**. `scripts/release-signing.mjs` refuses a key that is not an open entry of the keys file and verifies the envelope before anything is attached. A called workflow sees an environment secret only when its caller passes it by name; `publish.yml` passes it to the control plane's release, whose signing job supplies the environment.

`platform` keeps no record of what it signed. **Rotating the key**: generate the new key and replace the secret (nothing signs until the keys file lists it); gather the releases whose signature verifies under the old key, from this repository's GitHub releases; the offline root signs a higher version of `release-keys.dsse.json` in `telo` with the new key open and the old one closed over that list; a telo release carries it, and the pin moves. **After a compromise**, the same at once, but the list holds only the releases dated before the suspected time, plus a later one only after its payload is checked against the build that produced it; one that cannot be vouched for is left out, refused everywhere, and its content ships again under a new version.

## Moving the telo pin

`telo/` is pinned at a telo release commit, moved by hand in its own pull request that also upgrades the authoring agent's imports (`CLAUDE.md`). A release never moves it: the images, the bundles and the Studio server follow what `telo/` holds when the merge happens.

## Recovery

- **A job was given no runner** (GitHub short of macOS machines, mostly). The run is re-run by itself, up to 6 attempts (`rerun-unstarted.yml`); after that, re-run it as below.
- **A release run failed.** Re-run it from the Actions page, or dispatch `Publish` with the merge commit (`gh workflow run publish.yml -f commit=<sha>`): every step skips what is published (tags found in place, images pushed by digest and tagged again, `gh release upload --clobber`, charts and modules skipped when the registry holds the version). A run is healed only if the cause is not the code: one that needs a code change is never published, and the next release takes the next version.
- **`verify` named a stray or missing asset.** The page is left as it is; fix the cause and re-run. A stray file on a page is removed by hand (`gh release delete-asset`), never by the pipeline.
- **An image scan fails on the release pull request.** A Critical or High finding with a fix fails `Images`; the release run itself scans nothing, so do not merge over it. Fix the cause (a patched base, or one `.trivyignore.yaml` entry with a reason and an expiry) in a pull request against `main`, which rebuilds the release pull request.
- **A telo.sh rule was refused.** The redirect job needs exactly one rule per path; create or repair the rule, then re-run the job.

## Maintainer setup, by hand

- Required checks for `main`: `Test results` and `Release PR results`, plus the security checks.
- The ruleset lets the bot (`TELO_BOT_TOKEN`) create the tags `<unit key>@<version>` (a ref path with slashes; `*@*` covers them) and `release-version/main`. No merge commit is ever needed, so `main` may require linear history.
- The environment `release-signing`: deployment branches `main` alone, and the secret `TELO_RELEASE_SIGNING_KEY`, after the offline root has listed this repository's key.
- The GHCR packages `telorun/studio-web`, `telorun/authoring-agent`, `telorun/provisioners/cnpg`, `telorun/releases/control-plane` and `telorun/charts/*` admit this repository's Actions; the first push of a release artifact makes its package, which is then public, since a control plane and a CLI read it without a credential. The Docker Hub repositories `telorun/control-plane`, `telorun/telo-agent` and `telorun/authoring-agent` exist and the token can push to them.
- The Cloudflare dynamic redirect rules `/control-plane.sh`, `/compose.yaml`, `/studio.sh`, `/studio.ps1`, `/studio-server.sh` and `/studio-server.ps1` exist in the `telo.sh` zone.
- The runners `ubuntu-24.04-arm`, `windows-11-arm` and `macos-latest` are available to the repository.
