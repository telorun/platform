/** The manifest caches each hub announces: the last document a hub answered is
 *  kept in `localStorage`, read at once, and re-read in the background. */

import { HubClient } from "@telorun/language-host";
import { LOCAL_PREFIXES } from "./storage-keys";

const DISCOVERY_TIMEOUT_MS = 5_000;

type Answer = { caches: string[] } | { refusal: Error };

export class HubManifestCaches {
  /** What each hub answered in this page, which holds even where storage refuses it. */
  private readonly answered = new Map<string, string[]>();
  private readonly asking = new Map<string, Promise<Answer>>();
  private readonly asked = new Set<string>();

  /** Re-reads the hub's document in the background. */
  refresh(hub: string): void {
    void this.ask(hub).then((answer) => {
      // With a list stored, request() has already logged the failure.
      if ("refusal" in answer && !this.stored(hub)) console.warn(answer.refusal.message);
    });
  }

  /** The base URL of each cache the hub announces, in the order to ask them.
   *  Waits for the hub only when nothing is stored for it, and throws, naming
   *  the hub and the reason, when that leaves no cache to ask. */
  async of(hub: string): Promise<string[]> {
    if (!this.asked.has(hub)) this.refresh(hub);
    let caches = this.stored(hub);
    if (!caches) {
      const answer = await this.ask(hub);
      if ("refusal" in answer) throw answer.refusal;
      caches = answer.caches;
    }
    if (caches.length === 0) throw refusal(hub, "the hub announced an empty list");
    return caches.map((entry) => new URL(entry).href);
  }

  /** The request for the hub's document, shared while it is in flight. */
  private ask(hub: string): Promise<Answer> {
    let pending = this.asking.get(hub);
    if (!pending) {
      this.asked.add(hub);
      pending = this.request(hub).finally(() => this.asking.delete(hub));
      this.asking.set(hub, pending);
    }
    return pending;
  }

  private async request(hub: string): Promise<Answer> {
    const answer = await discover(hub);
    if ("caches" in answer) {
      this.keep(hub, answer.caches);
      return answer;
    }
    const { reason, cause } = answer;
    if (this.stored(hub)) {
      console.warn(
        `the hub at ${hub} could not be asked for its manifest caches, keeping the stored list: ${reason}`,
        cause,
      );
    }
    return { refusal: refusal(hub, reason, cause) };
  }

  private stored(hub: string): string[] | undefined {
    const answered = this.answered.get(hub);
    if (answered) return answered;
    const key = LOCAL_PREFIXES.hubDiscovery + hub;
    try {
      const raw = window.localStorage.getItem(key);
      if (raw === null) return undefined;
      const caches = (JSON.parse(raw) as { manifestCaches?: unknown } | null)?.manifestCaches;
      if (Array.isArray(caches) && caches.every(isHttpUrl)) return caches;
      console.warn(`Ignoring the document stored at ${key}: it names no list of manifest caches.`);
    } catch (error) {
      console.warn(`Ignoring the unreadable document stored at ${key}:`, error);
    }
    return undefined;
  }

  private keep(hub: string, caches: string[]): void {
    this.answered.set(hub, caches);
    const key = LOCAL_PREFIXES.hubDiscovery + hub;
    try {
      window.localStorage.setItem(key, JSON.stringify({ manifestCaches: caches }));
    } catch (error) {
      console.warn(`The hub's answer could not be stored at ${key}:`, error);
    }
  }
}

/** The one resolver the page's readers share. */
export const hubManifestCaches = new HubManifestCaches();

/** What the request met, from which a refused discovery is worded. */
interface Exchange {
  failure?: unknown;
  status?: number;
  body?: Promise<string | undefined>;
}

/** One `discover()` under a deadline covering its headers and its body. The hub
 *  client judges the document; the reason is worded here from what happened. */
async function discover(
  hub: string,
): Promise<{ caches: string[] } | { reason: string; cause: unknown }> {
  const deadline = new AbortController();
  const timer = setTimeout(() => deadline.abort(), DISCOVERY_TIMEOUT_MS);
  const exchange: Exchange = {};
  const client = new HubClient({
    url: () => hub,
    fetch: async (input, init) => {
      let response: Response;
      try {
        response = await fetch(input, { ...init, credentials: "omit", signal: deadline.signal });
      } catch (error) {
        exchange.failure = error;
        throw error;
      }
      exchange.status = response.status;
      // A body that cannot be read fails `discover()` itself, which reports it.
      if (response.ok) exchange.body = response.clone().text().catch(() => undefined);
      return response;
    },
  });
  try {
    return { caches: (await client.discover()).manifestCaches };
  } catch (cause) {
    return { reason: await reasonOf(exchange, deadline.signal, cause), cause };
  } finally {
    clearTimeout(timer);
  }
}

async function reasonOf(exchange: Exchange, signal: AbortSignal, cause: unknown): Promise<string> {
  if (signal.aborted) return "it did not answer within 5 s";
  if (exchange.failure !== undefined) return `it could not be reached: ${messageOf(exchange.failure)}`;
  const { status } = exchange;
  if (status !== undefined && (status < 200 || status >= 300)) {
    return `it answered ${status} for /.well-known/telo-hub`;
  }
  const body = await exchange.body;
  if (body === undefined) return messageOf(cause);
  let document: unknown;
  try {
    document = JSON.parse(body);
  } catch {
    return "it answered /.well-known/telo-hub with something that is not JSON";
  }
  const caches = (document as { manifestCaches?: unknown } | null)?.manifestCaches;
  if (!Array.isArray(caches)) return "its /.well-known/telo-hub document has no manifestCaches array";
  const bad = caches.findIndex((entry) => !isHttpUrl(entry));
  if (bad >= 0) {
    return `entry ${bad + 1} (${JSON.stringify(caches[bad])}) is not an absolute http or https URL`;
  }
  return messageOf(cause);
}

function refusal(hub: string, reason: string, cause?: unknown): Error {
  return new Error(
    `the hub at ${hub} announces no manifest cache: ${reason}`,
    cause === undefined ? undefined : { cause },
  );
}

function isHttpUrl(value: unknown): value is string {
  if (typeof value !== "string" || !URL.canParse(value)) return false;
  const { protocol } = new URL(value);
  return protocol === "http:" || protocol === "https:";
}

function messageOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
