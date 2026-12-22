// The little of Markdown the import needs: where the links are, and what
// anchors a page offers. Code is never read as either.

/** The text with fenced blocks and code spans blanked, offsets and newlines kept. */
export function maskCode(text) {
  const lines = text.split("\n");
  let fence = null;
  const unfenced = lines.map((line) => {
    const marker = line.match(/^\s*(`{3,}|~{3,})(.*)$/);
    if (fence === null) {
      if (marker && !(marker[1][0] === "`" && marker[2].includes("`"))) {
        fence = marker[1];
        return " ".repeat(line.length);
      }
      return line;
    }
    if (marker && marker[1].startsWith(fence) && marker[2].trim() === "") fence = null;
    return " ".repeat(line.length);
  });
  // A code span may cross lines, never a blank one.
  return unfenced
    .join("\n")
    .split(/(\n[ \t]*\n)/)
    .map((block) =>
      block.replace(/(?<!`)(`+)(?!`)[\s\S]*?(?<!`)\1(?!`)/g, (span) => span.replace(/[^\n]/g, " ")),
    )
    .join("");
}

/** Replaces each link destination (inline, reference definition, html attribute) by
 *  what `rewrite` answers for it. */
export function rewriteLinks(text, rewrite) {
  const masked = maskCode(text);
  const patterns = [
    /\]\(\s*<?(?<destination>[^\s)>]+)/dg,
    /^ {0,3}\[[^\]\n]+\]:[ \t]*<?(?<destination>[^\s>]+)/dgm,
    /\b(?:href|src)=(["'])(?<destination>[^"'\n]+)\1/dg,
  ];
  const spans = patterns
    .flatMap((pattern) => [...masked.matchAll(pattern)].map((m) => m.indices.groups.destination))
    .sort((a, b) => a[0] - b[0]);
  let out = "";
  let done = 0;
  for (const [start, end] of spans) {
    out += text.slice(done, start) + rewrite(text.slice(start, end));
    done = end;
  }
  return out + text.slice(done);
}

/** The headings outside code, with the line each stands on. */
export function headings(text) {
  const masked = maskCode(text).split("\n");
  const found = [];
  text.split("\n").forEach((line, index) => {
    const heading = line.match(/^(#{1,6})\s+(.*?)\s*#*\s*$/);
    if (heading && masked[index].startsWith("#")) {
      found.push({ line: index, level: heading[1].length, text: heading[2] });
    }
  });
  return found;
}

/** The anchors GitHub gives a page's headings. */
export function anchorsOf(text) {
  const seen = new Map();
  const anchors = new Set();
  for (const heading of headings(text)) {
    const slug = heading.text
      .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
      .replace(/<[^>`]*>(?=(?:[^`]*`[^`]*`)*[^`]*$)/g, "")
      .toLowerCase()
      .replace(/[^\p{L}\p{M}\p{N}\p{Pc} -]/gu, "")
      .replace(/ /g, "-");
    const count = seen.get(slug) ?? 0;
    seen.set(slug, count + 1);
    anchors.add(count === 0 ? slug : `${slug}-${count}`);
  }
  return anchors;
}
