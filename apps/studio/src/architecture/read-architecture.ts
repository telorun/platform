import { LineCounter, parseDocument } from "yaml";
import { isRecord } from "../lib/utils";

/**
 * The text of an architecture file as a model Studio draws. Studio does not check
 * the format — the authoring agent does: it reads what it can, lists what it
 * cannot under `unread`, and fails only where the YAML does not parse.
 */

export const LIST_NAMES = [
  "aggregates",
  "entities",
  "valueObjects",
  "commands",
  "queries",
  "events",
  "stores",
  "screens",
  "kinds",
  "rules",
] as const;

export type ListName = (typeof LIST_NAMES)[number];

export interface Sentence {
  name: string;
  sentence: string;
}

export interface Field {
  name: string;
  sentence?: string;
  /** Names of model items, where the field holds or points at them. */
  references?: string[];
  /** Whether it holds several of them. */
  many?: boolean;
}

export interface StateChange {
  item: string;
  from: string[];
  to: string[];
}

export interface ArchitectureItem {
  name: string;
  description?: string;
  statement?: string;
  otherwise?: string;
  notMet?: string;
  schedule?: string;
  kind?: string;
  extends?: string;
  codeReason?: string;
  renamedFrom?: string;
  avoid: string[];
  states: string[];
  actors: string[];
  reactsTo: string[];
  publishes: string[];
  uses: string[];
  keeps: string[];
  appliesTo: string[];
  tests: string[];
  fields: Field[];
  examples: Sentence[];
  changes: StateChange[];
  /** Those that live only inside an aggregate. */
  entities: ArchitectureItem[];
  /** The members as the file writes them. */
  members: Record<string, unknown>;
  /** Members that are not drawn: unknown, or of a form Studio cannot read. */
  unread: string[];
}

export interface ArchitectureContext {
  name: string;
  description?: string;
  manifest?: string;
  imports: Sentence[];
  lists: Record<ListName, ArchitectureItem[]>;
  members: Record<string, unknown>;
  unread: string[];
}

export interface Architecture {
  type?: "application" | "library";
  name?: string;
  description?: string;
  actors: Sentence[];
  externalSystems: Sentence[];
  /** Other applications of the workspace: name and directory. */
  applications: Sentence[];
  contexts: ArchitectureContext[];
  members: Record<string, unknown>;
  unread: string[];
}

export type ArchitectureRead =
  | { ok: true; architecture: Architecture }
  | { ok: false; message: string; line: number; column: number };

/** An item whose members are all absent. */
export function emptyItem(name: string): ArchitectureItem {
  return {
    name,
    avoid: [],
    states: [],
    actors: [],
    reactsTo: [],
    publishes: [],
    uses: [],
    keeps: [],
    appliesTo: [],
    tests: [],
    fields: [],
    examples: [],
    changes: [],
    entities: [],
    members: {},
    unread: [],
  };
}

const TEXT_MEMBERS = [
  "description",
  "statement",
  "otherwise",
  "notMet",
  "schedule",
  "kind",
  "extends",
  "codeReason",
  "renamedFrom",
] as const;

const NAME_MEMBERS = [
  "avoid",
  "states",
  "actors",
  "reactsTo",
  "publishes",
  "uses",
  "keeps",
  "appliesTo",
  "tests",
] as const;

type Member =
  | (typeof TEXT_MEMBERS)[number]
  | (typeof NAME_MEMBERS)[number]
  | "fields"
  | "examples"
  | "changes"
  | "entities";

const ENTITY: readonly Member[] = ["description", "fields", "avoid", "states", "renamedFrom"];

const MEMBERS: Record<ListName, readonly Member[]> = {
  aggregates: [...ENTITY, "entities"],
  entities: ENTITY,
  valueObjects: ["description", "fields", "avoid", "renamedFrom"],
  commands: ["description", "actors", "reactsTo", "schedule", "changes", "publishes", "uses", "renamedFrom"],
  queries: ["description", "actors", "uses", "renamedFrom"],
  events: ["description", "fields", "renamedFrom"],
  stores: ["kind", "keeps", "description", "renamedFrom"],
  screens: ["description", "actors", "uses", "renamedFrom"],
  kinds: ["description", "extends", "fields", "codeReason", "renamedFrom"],
  rules: ["statement", "appliesTo", "otherwise", "examples", "tests", "notMet", "renamedFrom"],
};

/** One item's name, qualified or not, as a field writes it. */
const ITEM_NAME = /^([A-Z][A-Za-z0-9_]*\.){0,2}[A-Z][A-Za-z0-9_]*$/;

function isScalarValue(value: unknown): value is string | number | boolean {
  return typeof value === "string" || typeof value === "number" || typeof value === "boolean";
}

function text(value: unknown, member: string, unread: string[]): string | undefined {
  if (value === undefined) return undefined;
  if (typeof value !== "string") unread.push(member);
  return isScalarValue(value) ? String(value) : undefined;
}

function names(value: unknown, member: string, unread: string[]): string[] {
  if (value === undefined) return [];
  if (!Array.isArray(value)) {
    unread.push(member);
    return [];
  }
  const found = value.filter((entry): entry is string => typeof entry === "string");
  if (found.length !== value.length) unread.push(member);
  return found;
}

function entries(value: unknown, member: string, unread: string[]): [string, unknown][] {
  if (value === undefined) return [];
  if (!isRecord(value)) {
    unread.push(member);
    return [];
  }
  return Object.entries(value);
}

function sentences(value: unknown, member: string, unread: string[]): Sentence[] {
  return entries(value, member, unread).map(([name, sentence]) => {
    if (typeof sentence !== "string") unread.push(`${member}.${name}`);
    return { name, sentence: isScalarValue(sentence) ? String(sentence) : "" };
  });
}

function fields(value: unknown, unread: string[]): Field[] {
  return entries(value, "fields", unread).map(([name, written]) => {
    if (Array.isArray(written)) return { name, many: true, references: names(written, `fields.${name}`, unread) };
    if (typeof written !== "string") {
      unread.push(`fields.${name}`);
      return { name };
    }
    return ITEM_NAME.test(written) ? { name, references: [written] } : { name, sentence: written };
  });
}

function changes(value: unknown, unread: string[]): StateChange[] {
  return entries(value, "changes", unread).map(([item, written]) => {
    const path = `changes.${item}`;
    const moves = new Map(entries(written, path, unread));
    for (const member of moves.keys()) if (member !== "from" && member !== "to") unread.push(`${path}.${member}`);
    return {
      item,
      from: names(moves.get("from"), `${path}.from`, unread),
      to: names(moves.get("to"), `${path}.to`, unread),
    };
  });
}

function readItem(name: string, written: unknown, allowed: readonly Member[]): ArchitectureItem {
  const item = emptyItem(name);
  if (!isRecord(written)) {
    if (written !== null) item.unread.push(name);
    return item;
  }
  item.members = written;
  const { unread } = item;
  for (const member of Object.keys(written)) {
    if (!(allowed as readonly string[]).includes(member)) unread.push(member);
  }
  const at = (member: Member) => (allowed.includes(member) ? written[member] : undefined);
  for (const member of TEXT_MEMBERS) item[member] = text(at(member), member, unread);
  for (const member of NAME_MEMBERS) item[member] = names(at(member), member, unread);
  item.fields = fields(at("fields"), unread);
  item.examples = sentences(at("examples"), "examples", unread);
  item.changes = changes(at("changes"), unread);
  item.entities = entries(at("entities"), "entities", unread).map(([inner, value]) => readItem(inner, value, ENTITY));
  return item;
}

const CONTEXT_MEMBERS: ReadonlySet<string> = new Set(["description", "manifest", "imports", ...LIST_NAMES]);

function readContext(name: string, written: unknown): ArchitectureContext {
  const members = isRecord(written) ? written : {};
  const unread: string[] = isRecord(written) ? [] : [name];
  unread.push(...Object.keys(members).filter((member) => !CONTEXT_MEMBERS.has(member)));
  return {
    name,
    description: text(members.description, "description", unread),
    manifest: text(members.manifest, "manifest", unread),
    imports: sentences(members.imports, "imports", unread),
    lists: Object.fromEntries(
      LIST_NAMES.map((list) => [
        list,
        entries(members[list], list, unread).map(([item, value]) => readItem(item, value, MEMBERS[list])),
      ]),
    ) as Record<ListName, ArchitectureItem[]>,
    members,
    unread,
  };
}

const FILE_MEMBERS: ReadonlySet<string> = new Set([
  "formatVersion",
  "type",
  "name",
  "description",
  "actors",
  "externalSystems",
  "applications",
  "contexts",
]);

function modelOf(document: unknown): Architecture {
  const members = isRecord(document) ? document : {};
  const unread: string[] = isRecord(document) || document === null ? [] : ["the whole file"];
  unread.push(...Object.keys(members).filter((member) => !FILE_MEMBERS.has(member)));
  const { type, formatVersion } = members;
  if (formatVersion !== undefined && formatVersion !== 1) unread.push("formatVersion");
  if (type !== undefined && type !== "application" && type !== "library") unread.push("type");
  return {
    type: type === "application" || type === "library" ? type : undefined,
    name: text(members.name, "name", unread),
    description: text(members.description, "description", unread),
    actors: sentences(members.actors, "actors", unread),
    externalSystems: sentences(members.externalSystems, "externalSystems", unread),
    applications: sentences(members.applications, "applications", unread),
    contexts: entries(members.contexts, "contexts", unread).map(([name, value]) => readContext(name, value)),
    members,
    unread,
  };
}

export function readArchitecture(source: string): ArchitectureRead {
  const lineCounter = new LineCounter();
  const failure = (message: string, offset: number): ArchitectureRead => {
    const { line, col } = lineCounter.linePos(offset);
    return { ok: false, message, line: Math.max(line, 1), column: Math.max(col, 1) };
  };
  const document = parseDocument(source, { lineCounter, prettyErrors: false });
  const [error] = document.errors;
  if (error) return failure(error.message, error.pos[0]);
  let value: unknown;
  try {
    value = document.toJS();
  } catch (thrown) {
    // An alias that names no anchor, or expands past the library's bound.
    return failure(thrown instanceof Error ? thrown.message : String(thrown), 0);
  }
  return { ok: true, architecture: modelOf(value) };
}
