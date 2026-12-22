// A manifest imports telo's modules by published ref: platform releases none of
// them, so a relative import into telo could not be published. Each relative
// import of `modules/<name>` becomes `oci://ghcr.io/telorun/<name>@<version>`
// pinned to what the registry serves, at the version the source tree states, so
// a run from a release commit yields that release's refs.
//
// The pin is telo's own (`Transport.manifestHash`, what `telo upgrade` writes),
// from the built CLI in platform's `telo/`: this step needs `pnpm install` done.

import { existsSync } from "node:fs";
import { join, posix } from "node:path";
import { pathToFileURL } from "node:url";

import { ImportError } from "./import-error.mjs";

const REGISTRY = "oci://ghcr.io/telorun";

/** A relative path into a `modules/<name>` directory, as an import value. */
const MODULE_PATH = /(?<=^|[\s{,[])(?:\.\.\/)+modules\/([a-z0-9-]+)(?:\/telo\.yaml)?(?=$|[\s,}\]])/gm;

function moduleVersion(source, name) {
  const manifest = source.text(`modules/${name}/telo.yaml`);
  const version = manifest
    .split(/^---$/m)[0]
    .match(/^metadata:\n(?:(?: .*)?\n)*? {2}version: *["']?([0-9A-Za-z.+-]+)["']? *$/m)?.[1];
  if (version === undefined) {
    throw new ImportError(`'modules/${name}/telo.yaml' states no metadata.version.`);
  }
  return version;
}

async function registryTransports(platform) {
  const kernel = join(platform, "telo/kernel/nodejs/dist/index.js");
  if (!existsSync(kernel)) {
    throw new ImportError(
      `'${kernel}' is not built, and it computes the integrity pins of published imports. ` +
        "Run 'pnpm install' first.",
    );
  }
  const { defaultTransportRegistry } = await import(pathToFileURL(kernel).href);
  return defaultTransportRegistry();
}

async function pinned(transports, name, version) {
  const ref = `${REGISTRY}/${name}@${version}`;
  try {
    return `${ref}#${await transports.forRef(ref).manifestHash(ref)}`;
  } catch (err) {
    throw new ImportError(
      `No pin for '${ref}' (the version telo's 'modules/${name}' states): ${err.message}`,
    );
  }
}

export async function publishImports(platform, source, tree) {
  const manifests = [];
  const names = new Set();
  for (const [path, entry] of tree) {
    if (entry.symlink || !/\.ya?ml$/.test(path)) continue;
    const text = entry.content.toString("utf8");
    const imports = [...text.matchAll(MODULE_PATH)];
    if (imports.length === 0) continue;
    for (const [reference, name] of imports) {
      const target = posix.join(posix.dirname(entry.source), reference).replace(/\/telo\.yaml$/, "");
      if (target !== `modules/${name}`) {
        throw new ImportError(`'${path}' imports '${reference}', which is not telo's 'modules/${name}'.`);
      }
      names.add(name);
    }
    manifests.push({ entry, text });
  }
  if (manifests.length === 0) return;

  const transports = await registryTransports(platform);
  const refs = new Map(
    await Promise.all(
      [...names].map(async (name) => [name, await pinned(transports, name, moduleVersion(source, name))]),
    ),
  );
  for (const { entry, text } of manifests) {
    entry.content = Buffer.from(text.replace(MODULE_PATH, (_, name) => refs.get(name)));
  }
}
