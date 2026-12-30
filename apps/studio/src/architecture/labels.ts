const WORD = /[A-Z]+(?=[A-Z][a-z]|_|$)|[A-Z]?[a-z]+\d*|[A-Z]+\d*|\d+/g;

function words(name: string): string[] {
  return name.match(WORD) ?? [name];
}

/** A name as a reader writes it: `RoomDay` reads "Room day". */
export function labelOf(name: string): string {
  const text = words(name)
    .map((word) => (word.length > 1 && word === word.toUpperCase() ? word : word.toLowerCase()))
    .join(" ");
  return text.charAt(0).toUpperCase() + text.slice(1);
}

export function kebabOf(name: string): string {
  return words(name)
    .map((word) => word.toLowerCase())
    .join("-");
}

/** Where a rule's test is looked for, beside its module's files. */
export function ruleTestPath(context: string, rule: string): string {
  return `tests/${kebabOf(context)}-${kebabOf(rule)}.yaml`;
}
