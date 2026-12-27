---
status: done
priority: medium
depends-on: []
packages: [apps/studio, docs]
refinement: ready
---

# Studio reads the manifest caches its hub announces

## Problem

A browser editor needs two addresses of one deployment: the hub API (`hubUrl`, default `https://telo.sh`) and the hub's static manifest cache (`manifestCacheUrl`, default `https://manifests.telo.sh`), the public bucket a browser reads `oci://` imports from because it cannot speak the OCI protocol. The hub is the only party that writes that bucket and knows what is in it, yet every client is told its address separately.

- **A self-hosted hub needs two settings in every user's Studio.** A user who sets `hubUrl` to their own hub and forgets `manifestCacheUrl` gets version lists from their hub and manifests from the public bucket: imports of their private modules fail to resolve.
- **Studio already has this bug.** The `manifestCacheUrl` setting is honored by the editor's manifest sources and the version-compatibility check, but the editor loader and the engine's remote reader each also build a manifest-cache source with the default as their fallback.

## Constraints

None.

## Surface

**Added**

- Studio `localStorage` key `telo-studio:hub-discovery:v1:<hub address>`: the last discovery document a hub answered.
- Studio refusal on an `oci://` read when no cache is known: "the hub at `<hub>` announces no manifest cache: <reason>" (no document, an empty list, a malformed document, or no answer within 5 s on a first visit).
- Studio refusal when every announced cache answers not-found for a ref: "`oci://<ref>` not found in any manifest cache announced by `<hub>`: `<cache>` (404), …"; a transport error or 5xx from a cache is that read's failure, naming the cache, with no fallthrough.

**Changed**

- Studio's version-compatibility check reads "not known" instead of "incompatible" when no base is known.

**Removed**

- Studio setting `manifestCacheUrl` (the field leaves the Settings window; a stored value is dropped on load).

## Vocabulary

None.

## Impact

- **Performance:** One background request per hub address per page load, bounded at 5 s, off the init path and answered from the browser's HTTP cache for 5 minutes. Only a first visit to a hub with no stored document waits for it (at most 5 s) before its first remote read, overlapping Studio's own boot.
- **Complexity:** In Studio one resolver (a stored document per hub, a re-read, a 5 s first-visit wait) plus one reader that all five consumers share; this replaces a setting, three stray defaults and the compatibility check's own cache walk.

## Solution

**Waits on:** a telo release carrying the telo half of this plan (`plans/2026-12-22-hub-announces-manifest-cache.md` in telorun/telo), pinned in `telo/`. That half adds the hub's `<hubUrl>/.well-known/telo-hub` route answering `{ "manifestCaches": [...] }`, the hub client's `discover()` in `@telorun/language-host`, and the analyzer's `ManifestCacheSource` taking a required, ordered list of bases with a 404/410 fallthrough and structured per-cache statuses on its not-found error.

**Release order.** The hub route ships and deploys before the Studio that requires it; the public hub sets `MANIFEST_CACHES` to `["https://manifests.telo.sh"]`.

**Studio asks the hub it is configured with, without waiting on it.** The one setting is `hubUrl`. Studio keeps the last document each hub address answered under the new `localStorage` key (shared by every workspace, as the engine catalog is) and carries no deployment address of its own beyond the default `hubUrl`. Reads use the stored document at once; on every page load and whenever `hubUrl` changes Studio re-reads the document in the background through `discover()` (5 s bound, no credential), the request issued before the first manifest load starts; any valid document replaces the stored one, `[]` included (so an operator can withdraw the caches), and applies to every later read; a 404, a malformed document or a transport failure keeps the stored one and is logged as a warning naming the hub and the reason. A list that changes, or arrives after a first-visit refusal, reaches reads made afterwards; a workspace already analysed picks it up at its next analysis or reload. `oci://` reads wait only for a hub with no stored document (the first visit to a hub), bounded at 5 s. A hub that answers no document, an empty list or a malformed one (`manifestCaches` missing, not an array, or an entry that is not an absolute `http:` / `https:` URL — the whole document is refused, naming the entry), with nothing stored, leaves no base: every `oci://` read fails naming the hub and the reason, and the compatibility check says "not known". The client applies no other address rule: the browser decides what it will fetch, so an entry it blocks or cannot reach (an `http:` cache from an `https:` page, `http://storage:9000`) fails that read naming the cache, and a plain-http self-hosted deployment (`http://studio.lan` with `http://192.168.1.5:9000/`) works as `manifestCacheUrl` did.

**One Studio reader feeds every consumer.** Studio holds one manifest-cache reader over the resolver: on each read it awaits the resolved list, asks one analyzer source per announced cache in list order, going on to the next only at the analyzer's not-found error, and raises the hub-naming refusals — "announces no manifest cache" (never remembered) and the not-found sentence, which takes each cache's status from the structured fields of the analyzer's not-found errors and stays that error class; any other failure of a cache is the read's failure and names that cache, which the released analyzer source cannot do for a transport failure when it walks several bases itself. An integrity refusal passes through unchanged. The editor's manifest sources, the editor loader, the engine's remote reader (whose remembered misses are keyed by ref and cache list, so a changed list is simply a different key), `canvas-image` and the version-compatibility check all read through it; the check no longer walks a list itself, so the fallthrough lives only in this reader (a module imported by a direct `https://` URL is read from its cached copy inside the same walk), and every failure it meets (not found in every cache, no cache known, a transport error, a 5xx) reads "not known" and is not kept.

**Docs and bookkeeping.** `docs/studio.md` drops the setting; `apps/studio/CLAUDE.md` (naming the one reader) states the new rule. A fragment of kind `Added` (`Changed` and `Removed` are refused under `maxBump: minor`) for `apps/studio`, run through `telo release add`.

## Decisions

- **The setting is optional, with only a declared-schema check on the hub and no address rule on the client.** A hub with no browser editor must boot; "announce nothing" is the empty list, one spelling. A client copy of the browser's mixed-content rule is stricter than the browser where it is wrong (a plain-http deployment), and skipping a failing entry would send a private hub's paths to a public cache the operator listed second.
- **Last-known-good only; no built-in document, no user-facing override.** The stored copy keeps reads independent of the hub's uptime after the first visit. A built-in copy of the public hub's list is a second source of truth that drifts when the public cache moves and breaks exactly the first-visit reads it serves; the one case it covers is a first visit during a telo.sh outage, when version lists and search are down anyway. An override would let the cache come from a different deployment than the hub asked for versions, the bug being removed.
- **Stale-while-revalidate, not wait-then-fall-back.** Waiting on every load serializes the first analysis behind the hub and defeats the bucket's own domain.
- **Any valid document replaces the stored copy; a failure keeps it.** Only a valid statement from the hub changes what it announced: replacing on `[]` lets an operator withdraw a cache, keeping on 404 stops a rolled-back hub or a misrouted proxy wiping every user's working list.
- **One Studio reader walks the list, over one analyzer source per cache.** The analyzer knows no hub and decides what counts as not found; the one place that knows the hub walks the caches and raises the refusals naming them, so five consumers cannot drift apart in their fallthrough and refusal rules, which is the stray-default bug being removed.
- **A changed list reaches later reads, not the workspace already analysed.** Pushing a re-analysis to every engine needs a resolver-to-session subscription, a per-list "a read failed" flag and a new host obligation in the editor protocol, to save a reload that already picks the new list up from the stored copy.

## Verify

- A Studio test with `hubUrl` `http://hub.test/prefix` asks exactly `http://hub.test/prefix/.well-known/telo-hub`, before the first manifest load starts.
- A Studio test against a mock hub announcing `[A, B]`: a ref only B holds resolves; a ref neither holds fails with the "not found in any manifest cache" sentence naming A and B; a 503 or transport failure from A fails the read naming A without asking B; a pinned ref with wrong bytes from B is refused.
- A document announcing `[http://192.168.1.5:9000/]` issues the read to that address; a document with a relative entry, an `ftp:` entry or no `manifestCaches` is refused whole, naming the hub and the entry or reason.
- The editor's manifest sources, the editor loader, the engine's remote reader, `canvas-image` and the compatibility check all fetch through the one reader under the announced list, and a grep finds no `ManifestCacheSource` built in Studio outside it; the compatibility check reads "not known" for not-found in every cache, an empty list, a transport error and a 5xx, and keeps none of them.
- With a stored document and a hub that answers after 4 s, the first remote read is issued before the answer arrives; with empty storage and an unreachable hub, an `oci://` import fails within 5 s with the "announces no manifest cache" sentence naming the hub.
- With a mocked fetch and `[A]` stored: `{"manifestCaches":[]}` replaces it and the next read fails with "announces no manifest cache: the hub announced an empty list"; a 404, a malformed body or an unreachable hub keeps `[A]`, reads still go to A, and one warning naming the hub is logged.
- With a mocked fetch, a hub that switches from `[A]` to `[B]`: reads made after the re-read go to B, and a ref A had missed is asked of B.
- `grep -r manifests.telo.sh` finds no hit in the Studio sources; the setting `manifestCacheUrl` is absent from Studio and a stored one is dropped on load.

## Examples

**Configuration — Before and After.**

Before, a self-hoster told every user two settings in Studio:

```
hubUrl:           https://hub.acme.dev
manifestCacheUrl: https://manifests.acme.dev
```

After, the operator sets the list once on the hub, and each user sets one setting:

```
hubUrl: https://hub.acme.dev
```

**Refused cases the user sees.**

In Studio, with nothing stored: a hub that does not answer within 5 s (the first-visit hard case), a hub that answers an empty list, and the older hub's 404:

```
the hub at https://hub.acme.dev announces no manifest cache: it did not answer within 5 s
the hub at https://hub.acme.dev announces no manifest cache: the hub announced an empty list
the hub at https://old-hub.acme.dev announces no manifest cache: it answered 404 for /.well-known/telo-hub
```

In Studio, a document with a bad entry:

```
the hub at https://hub.acme.dev announces no manifest cache: entry 1 ("manifests.acme.dev") is not an absolute http or https URL
```

In Studio, a ref no announced cache holds, and a cache that fails:

```
oci://ghcr.io/acme/missing@1.0.0 not found in any manifest cache announced by https://hub.acme.dev: https://manifests.acme.dev/ (404), https://manifests.telo.sh/ (404)
oci://ghcr.io/acme/billing@2.1.0 could not be read from https://manifests.acme.dev/: 503
```

Compatibility check with no cache known: the version column reads "not known", not "incompatible".

**The hard case.** `hub.acme.dev` is down on the next page load: Studio uses the stored document, every pinned `oci://` import keeps resolving from the caches it names, and the background re-read fails, is logged as a warning and keeps the stored document. A user's first visit to a hub that is down fails within 5 s with the "announces no manifest cache" sentence.
