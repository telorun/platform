#!/usr/bin/env node
// Cuts telo's `docs/authoring-primer.md` into the pieces the authoring agent's
// prompts are made of, and writes them into its chat library.
//
// The page in `telo/` is the only copy of the text; the library can embed a file
// of its own only, so it gets staged ones, which are gitignored:
//
//   chat/authoring-primer/core.md       what every builder's prompt holds
//   chat/authoring-primer/<role>.md     what that specialist's prompt holds beside it
//   chat/authoring-primer/topics.json   { <topic>: { about, text } }, read on demand
//
// `authoring-primer-map.mjs` says where each heading goes.
//
// Usage: node scripts/stage-authoring-primer.mjs

import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { primerMap } from "./authoring-primer-map.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const SOURCE = join(ROOT, "telo", "docs", "authoring-primer.md");
const LIBRARY = join(ROOT, "apps", "authoring-agent", "chat");

/** The most bytes one tool result passes to the model: `MAX_TOOL_RESULT_BYTES`' default. */
export const TOPIC_BYTES = 32768;

/** A page's sections, in order: each heading and its text up to the next one of any level.
 *  A `#` line inside a fenced block is text. */
function sectionsOf(page) {
  const sections = [];
  let fence = null;
  for (const line of page.split("\n")) {
    const mark = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(line);
    const heading = fence === null ? /^#{1,6} +(.*?) *$/.exec(line) : null;
    if (mark && fence === null) fence = mark[1];
    else if (mark && mark[1][0] === fence[0] && mark[1].length >= fence.length && mark[2].trim() === "") fence = null;
    if (heading) sections.push({ heading: heading[1], lines: [line] });
    else if (sections.length > 0) sections.at(-1).lines.push(line);
    else if (line.trim() !== "") throw new Error(`the primer has text before its first heading: "${line}"`);
  }
  return sections.map(({ heading, lines }) => ({ heading, text: `${lines.join("\n").trimEnd()}\n` }));
}

/**
 * The page cut by `map`: `{ core, roles: { <role>: text }, topics: { <topic>: { about, text } } }`,
 * each piece in the page's own order. Throws naming every heading only one of the two holds, a
 * heading the page has twice, and every topic longer than a tool result.
 */
export function cutPrimer(page, map) {
  const sections = sectionsOf(page);
  const held = sections.map(({ heading }) => heading);
  const placed = [
    ...map.core,
    ...Object.values(map.roles).flat(),
    ...Object.values(map.topics).flatMap(({ headings }) => headings),
  ];
  const piece = (headings) =>
    sections.filter(({ heading }) => headings.includes(heading)).map(({ text }) => text).join("\n");
  const topics = Object.fromEntries(
    Object.entries(map.topics).map(([topic, { about, headings }]) => [topic, { about, text: piece(headings) }]),
  );
  const problems = [
    ...held.filter((heading) => !placed.includes(heading)).map((h) => `the map places no heading "${h}"`),
    ...[...new Set(placed)].filter((heading) => !held.includes(heading)).map((h) => `the primer has no heading "${h}"`),
    ...held.filter((heading, at) => held.indexOf(heading) !== at).map((h) => `the primer has the heading "${h}" twice`),
    ...Object.entries(topics)
      .map(([topic, { text }]) => [topic, Buffer.byteLength(text)])
      .filter(([, bytes]) => bytes > TOPIC_BYTES)
      .map(([topic, bytes]) => `the topic "${topic}" is ${bytes} bytes, more than the ${TOPIC_BYTES} of a tool result`),
  ];
  if (problems.length > 0) throw new Error(problems.join("\n"));
  return {
    core: piece(map.core),
    roles: Object.fromEntries(Object.entries(map.roles).map(([role, headings]) => [role, piece(headings)])),
    topics,
  };
}

function main() {
  // An image build that admits no authoring agent into its context has nothing to
  // stage; one that does must admit the source too.
  if (!existsSync(LIBRARY)) return;
  if (!existsSync(SOURCE)) {
    console.error(
      `stage-authoring-primer: '${SOURCE}' does not exist. The authoring agent's prompts are cut ` +
        "from it — run 'git submodule update --init'; in a container build, the file " +
        "allowlist has to include 'telo/docs/authoring-primer.md'.",
    );
    process.exit(1);
  }
  let pieces;
  try {
    pieces = cutPrimer(readFileSync(SOURCE, "utf8"), primerMap);
  } catch (error) {
    console.error(
      `stage-authoring-primer: telo/docs/authoring-primer.md does not fit scripts/authoring-primer-map.mjs:\n${error.message}`,
    );
    process.exit(1);
  }
  const target = join(LIBRARY, "authoring-primer");
  rmSync(target, { recursive: true, force: true });
  // The page staged whole, which a checkout from before the cut still holds.
  rmSync(join(LIBRARY, "authoring-primer.md"), { force: true });
  mkdirSync(target);
  writeFileSync(join(target, "core.md"), pieces.core);
  for (const [role, text] of Object.entries(pieces.roles)) writeFileSync(join(target, `${role}.md`), text);
  writeFileSync(join(target, "topics.json"), `${JSON.stringify(pieces.topics, null, 2)}\n`);
  console.log("stage-authoring-primer: telo/docs/authoring-primer.md → apps/authoring-agent/chat/authoring-primer/");
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) main();
