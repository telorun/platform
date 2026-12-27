/** A stubbed network of hubs and manifest caches, and the stored discovery
 *  document an earlier page would have left. */

import { vi } from "vitest";
import { LOCAL_PREFIXES } from "../storage-keys";

type Route = (init: RequestInit | undefined) => Response | Promise<Response>;

export const discoveryUrl = (hub: string) => `${hub}/.well-known/telo-hub`;

export const announcing = (...manifestCaches: unknown[]): Route => () =>
  new Response(JSON.stringify({ manifestCaches }));

export const answering = (body: string, status = 200): Route => () => new Response(body, { status });

export const unreachable: Route = () => Promise.reject(new TypeError("Failed to fetch"));

/** Never answers; rejects once the request's signal aborts, as `fetch` does. */
export const hanging: Route = (init) =>
  new Promise((_, reject) => {
    init?.signal?.addEventListener("abort", () => reject(init.signal!.reason));
  });

/** Stubs `fetch` with the routes by URL, a URL with none answering 404.
 *  Routes may be replaced while the test runs. */
export function stubNetwork(routes: Record<string, Route>) {
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const route = routes[String(input)] ?? answering("", 404);
    return route(init);
  });
  vi.stubGlobal("fetch", fetchMock);
  const asked = () => fetchMock.mock.calls.map(([input]) => String(input));
  return { fetchMock, routes, asked };
}

export function storeAnnouncement(hub: string, ...manifestCaches: string[]): void {
  window.localStorage.setItem(LOCAL_PREFIXES.hubDiscovery + hub, JSON.stringify({ manifestCaches }));
}
