// Every relative link of an imported Markdown file (and every site link of a moved
// page) is resolved in telo and written for where its file and its target now
// are. A link that reaches nothing fails the import. Changelogs are history.

import { posix } from "node:path";

import { ImportError } from "./import-error.mjs";
import { EXTRACTED_PAGE, MOVED_PAGES } from "./imported-layout.mjs";
import { anchorsOf, rewriteLinks } from "./markdown.mjs";

const TELO_URL = "https://github.com/telorun/telo";

/** The routes telo's site gives pages that carry no `slug:` of their own
 *  (`parseFrontMatter` in its Docusaurus config): those the moved pages link to. */
const CONFIGURED_SLUGS = [
  { path: /^cli\/README\.md$/, slug: () => "/learn/telo-cli" },
  { path: /^docs\/guides\/(.+)\.md$/, slug: (match) => `/learn/${match[1]}` },
];

/** slug -> the telo files the site renders there. */
function siteSlugs(source) {
  const slugs = new Map();
  for (const path of source.trackedMatching(/^(?!.*CHANGELOG\.md$).*\.mdx?$/)) {
    const frontmatter = source.text(path).match(/^---\n([\s\S]*?)\n---\n/);
    let slug = frontmatter?.[1].match(/^slug:\s*(\S+)\s*$/m)?.[1];
    for (const rule of CONFIGURED_SLUGS) {
      const match = slug === undefined && path.match(rule.path);
      if (match) slug = rule.slug(match);
    }
    if (slug !== undefined) slugs.set(slug, [...(slugs.get(slug) ?? []), path]);
  }
  return slugs;
}

export function repointLinks(source, tree) {
  const slugs = siteSlugs(source);
  const extracted = tree.get(EXTRACTED_PAGE.target);
  const extractedAnchors = anchorsOf(extracted.content.toString("utf8"));
  // Where a telo file (or one of the extracted sections) now is in platform.
  const movedTo = (path, anchor) => {
    if (path === EXTRACTED_PAGE.source) {
      return anchor && extractedAnchors.has(anchor) ? EXTRACTED_PAGE.target : undefined;
    }
    return MOVED_PAGES.get(path) ?? (tree.get(path)?.source === path ? path : undefined);
  };
  const inPlatform = (path) =>
    tree.has(path) || [...tree.keys()].some((file) => file.startsWith(`${path}/`));
  // The anchors of platform's pages are read before any link is repointed:
  // repointing changes destinations only, never a heading.
  const platformText = (path) => tree.get(path).content.toString("utf8");

  for (const [file, entry] of tree) {
    if (entry.symlink || !/\.mdx?$/.test(file) || posix.basename(file) === "CHANGELOG.md") continue;
    const isGuide = posix.basename(file) === "CLAUDE.md";
    const movedPage = entry.source !== file || file === EXTRACTED_PAGE.target;

    const repoint = (destination) => {
      if (/^[a-z][a-z0-9+.-]*:|^\/\//i.test(destination)) return destination;
      const refuse = (why) => {
        throw new ImportError(
          `Dangling link '${destination}' in '${file}' (from telo's '${entry.source}'): ${why}`,
        );
      };
      const hash = destination.indexOf("#");
      const path = hash < 0 ? destination : destination.slice(0, hash);
      const anchor = hash < 0 ? "" : destination.slice(hash + 1);
      const suffix = hash < 0 ? "" : `#${anchor}`;

      if (path === "") {
        if (!anchorsOf(platformText(file)).has(anchor)) refuse("the page has no such heading.");
        return destination;
      }

      let target;
      if (path.startsWith("/")) {
        const pages = slugs.get(path.replace(/(?<=.)\/$/, "")) ?? [];
        if (pages.length !== 1) refuse(`${pages.length} telo pages claim the slug '${path}'.`);
        target = pages[0];
      } else {
        target = posix.join(posix.dirname(entry.source), path).replace(/\/$/, "");
        if (target.startsWith("../")) refuse("it leaves the checkout.");
      }

      const moved = movedTo(target, anchor);
      const relativeTo = (to) => posix.relative(posix.dirname(file), to) || ".";
      if (moved !== undefined || inPlatform(target)) {
        const to = moved ?? target;
        if (anchor && /\.mdx?$/.test(to) && !anchorsOf(platformText(to)).has(anchor)) {
          refuse(`'${to}' has no heading '#${anchor}'.`);
        }
        // Untouched when neither end moved.
        if (!movedPage && to === target && !path.startsWith("/")) return destination;
        const relative = relativeTo(to);
        const dotted = path.startsWith("./") && !relative.startsWith(".") ? `./${relative}` : relative;
        return `${dotted}${suffix}`;
      }

      const kind = source.kind(target);
      if (!kind) refuse(`telo holds nothing at '${target}'.`);
      if (anchor) {
        if (/\.mdx?$/.test(target)) {
          if (!anchorsOf(source.text(target)).has(anchor)) {
            refuse(`telo's '${target}' has no heading '#${anchor}'.`);
          }
        } else if (!/^L\d+(-L\d+)?$/.test(anchor)) {
          refuse(`'${target}' offers no anchor '#${anchor}'.`);
        }
      }
      if (isGuide) return `${relativeTo(`telo/${target}`)}${suffix}`;
      return `${TELO_URL}/${kind === "file" ? "blob" : "tree"}/main/${target}${suffix}`;
    };

    const text = platformText(file);
    const repointed = rewriteLinks(text, repoint);
    if (repointed !== text) entry.content = Buffer.from(repointed);
  }
}
