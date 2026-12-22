// The documentation that moves from telo's site to platform's `docs/`, read where
// GitHub renders it: no frontmatter and nothing only the site understands.

import { ImportError } from "./import-error.mjs";
import { EXTRACTED_PAGE, MOVED_PAGES } from "./imported-layout.mjs";
import { headings, maskCode } from "./markdown.mjs";

function body(text, path) {
  const frontmatter = text.match(/^---\n[\s\S]*?\n---\n\n*/);
  if (!frontmatter) {
    throw new ImportError(`'${path}' no longer opens with the frontmatter the import strips.`);
  }
  return text.slice(frontmatter[0].length);
}

function assertNoSiteSyntax(text, path) {
  const site = maskCode(text).match(/^:::.*$|^import .* from .*$|^<[A-Z].*$|^#{1,6} .*\{#[^}]*\}\s*$/m);
  if (site) {
    throw new ImportError(`'${path}' uses syntax only the site renders: '${site[0].trim()}'.`);
  }
}

function extract(text, path) {
  const lines = text.split("\n");
  const all = headings(text);
  return EXTRACTED_PAGE.sections.map((title) => {
    const found = all.filter((h) => `${"#".repeat(h.level)} ${h.text}` === title);
    if (found.length !== 1) {
      throw new ImportError(`'${path}' holds '${title}' ${found.length} times; expected once.`);
    }
    const next = all.find((h) => h.line > found[0].line && h.level <= found[0].level);
    return lines
      .slice(found[0].line, next?.line ?? lines.length)
      .join("\n")
      .trimEnd();
  });
}

/** Adds the moved pages and their assets to the tree, links still telo's. */
export function addMovedPages(source, tree) {
  for (const [from, to] of MOVED_PAGES) {
    const entry = source.entry(from);
    if (from.endsWith(".md")) {
      const text = body(entry.content.toString("utf8"), from);
      assertNoSiteSyntax(text, from);
      entry.content = Buffer.from(text);
    }
    tree.set(to, { ...entry, source: from });
  }
  const { source: from, target, lead } = EXTRACTED_PAGE;
  const sections = extract(body(source.text(from), from), from);
  const text = `${[lead.trimEnd(), ...sections].join("\n\n")}\n`;
  assertNoSiteSyntax(text, from);
  tree.set(target, {
    content: Buffer.from(text),
    executable: false,
    symlink: false,
    source: from,
  });
}
