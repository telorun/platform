// `.changes/`: what `telo release` knows about the platform's units. Text is cut,
// never re-serialized, so entries and bodies stay byte for byte what telo holds.

import { ImportError } from "./import-error.mjs";
import { DIRECTORIES, UNITS } from "./imported-layout.mjs";

const LEDGER = ".changes/ledger.yaml";
const PENDING = ".changes/pending";

const isPlatformPath = (unit) =>
  DIRECTORIES.some((dir) => unit === dir || unit.startsWith(`${dir}/`));

function assertKnownUnit(unit, where) {
  if (isPlatformPath(unit) && !UNITS.includes(unit)) {
    throw new ImportError(
      `${where} names '${unit}', a unit under an imported directory that UNITS in ` +
        "scripts/import/imported-layout.mjs does not list. Add it there and to telo-workspace.yaml.",
    );
  }
}

function ledger(text) {
  const lines = text.replace(/\n$/, "").split("\n");
  const start = lines.indexOf("units:");
  if (start < 0 || lines.slice(0, start).some((line) => !line.startsWith("#"))) {
    throw new ImportError(`${LEDGER} is not a comment header followed by 'units:'.`);
  }
  const entries = new Map();
  let current;
  for (const line of lines.slice(start + 1)) {
    const key = line.match(/^ {2}([^\s"'#][^:]*):$/);
    if (key) {
      current = [line];
      entries.set(key[1], current);
    } else if (current && line.startsWith("    ")) {
      current.push(line);
    } else {
      throw new ImportError(`${LEDGER}: a line the import cannot read: '${line}'.`);
    }
  }
  for (const unit of entries.keys()) assertKnownUnit(unit, LEDGER);
  const missing = UNITS.filter((unit) => !entries.has(unit));
  if (missing.length > 0) {
    throw new ImportError(`${LEDGER} has no entry for ${missing.join(", ")}.`);
  }
  const kept = [...entries].filter(([unit]) => UNITS.includes(unit)).flatMap(([, block]) => block);
  return `${[...lines.slice(0, start + 1), ...kept].join("\n")}\n`;
}

/** The fragment naming the platform's units only, or null when it names none. */
function fragment(text, path) {
  const lines = text.split("\n");
  const start = lines.findIndex((line) => line === "units:" || line === "modules:");
  const unreadable = (detail) =>
    new ImportError(`${path}: the import cannot read this fragment (${detail}).`);
  if (start < 0) throw unreadable("no 'units:' block");
  const dropped = new Set();
  let named = 0;
  let index = start + 1;
  for (; index < lines.length && lines[index].startsWith(" "); index++) {
    const entry = lines[index].match(/^ {2}(["']?)([^\s"':]+)\1: (\w+)$/);
    if (!entry) throw unreadable(`line '${lines[index]}'`);
    const unit = entry[2].replace(/^\.\//, "").replace(/\/+$/, "");
    assertKnownUnit(unit, path);
    if (UNITS.includes(unit)) named++;
    else dropped.add(index);
  }
  if (index === start + 1) throw unreadable("an empty 'units:' block");
  return named === 0 ? null : lines.filter((_, i) => !dropped.has(i)).join("\n");
}

export function addReleaseData(source, tree) {
  const add = (path, text) =>
    tree.set(path, {
      content: Buffer.from(text),
      executable: false,
      symlink: false,
      source: path,
    });
  add(LEDGER, ledger(source.text(LEDGER)));
  // A source with no pending change holds no file here.
  for (const path of source.trackedMatching(/^\.changes\/pending\//)) {
    if (!path.endsWith(".yaml")) {
      throw new ImportError(`${path}: ${PENDING}/ holds a file that is no '.yaml' fragment.`);
    }
    const text = fragment(source.text(path), path);
    if (text !== null) add(path, text);
  }
}
