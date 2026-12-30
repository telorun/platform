// Rendering of the install scripts a release attaches: a template names `@<prefix>_VERSION@` and
// `@<prefix>_RELEASE_URL@`, and the release puts its version and the address of its files in their place.

/** Where the files of the release `unit@version` are, as an installer downloads them. */
export const releaseUrlOf = (unit, version, repository = "telorun/platform") => `https://github.com/${repository}/releases/download/${unit}@${version}`;

/** The installer `text`, called `name`, of the release `unit@version`, with both words of `prefix` in place. */
export function renderInstaller({ text, name, prefix, unit, version }) {
  const words = { [`@${prefix}_VERSION@`]: version, [`@${prefix}_RELEASE_URL@`]: releaseUrlOf(unit, version) };
  let rendered = text;
  for (const [word, value] of Object.entries(words)) {
    if (!text.includes(word)) throw new Error(`${name} holds no ${word} to render.`);
    rendered = rendered.replaceAll(word, value);
  }
  const left = /@TELO_[A-Z_]+@/.exec(rendered);
  if (left) throw new Error(`${name} holds ${left[0]}, which no release renders.`);
  return rendered;
}
