import { IDBFactory } from "fake-indexeddb";

import { base64Url, jwkThumbprint } from "../../run/dpop-proof";
import type { ControlPlane } from "../discovery";
import { pkceChallenge } from "../pkce";
import { ControlPlaneSignIn, type PendingSignIn } from "../sign-in";
import { indexedDbSignInStore, type SignInStore } from "../sign-in-store";

/** A control plane's authorization server in memory, as the browser build
 *  meets it, and a page of Studio signing in to it. */

export const ADDRESS = "http://127.0.0.1:7600";
export const CONTROL_PLANE: ControlPlane = {
  address: ADDRESS,
  name: "This computer",
  runner: `${ADDRESS}/runner/v1/`,
  oauth: { issuer: ADDRESS, clientId: "studio", resource: ADDRESS },
  deploy: null,
};
const METADATA = {
  issuer: ADDRESS,
  authorization_endpoint: `${ADDRESS}/oauth/authorize`,
  token_endpoint: `${ADDRESS}/oauth/token`,
  revocation_endpoint: `${ADDRESS}/oauth/revoke`,
  code_challenge_methods_supported: ["S256"],
};

export function token(prefix: string, address: string, secret = "c2VjcmV0"): string {
  return prefix + base64Url(new TextEncoder().encode(JSON.stringify({ address, secret })));
}

function json(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
}

function landedAt(url: string): Response {
  const response = new Response("<html></html>", { status: 200, headers: { "content-type": "text/html" } });
  Object.defineProperty(response, "url", { value: url });
  return response;
}

interface Grant {
  account: string;
  jkt: string;
}

/** Metadata, authorizations that wait at the sign-in page, a sign-in page that
 *  takes the owner's code `tsc_good`, and the token and revocation endpoints.
 *  A refresh token works until revoked, with the key it is bound to. */
export function controlPlaneServer() {
  const forms: Array<Record<string, string>> = [];
  const requests: string[] = [];
  const waiting = new Map<string, URLSearchParams>();
  const codes = new Map<string, { asked: URLSearchParams; account: string }>();
  const grants = new Map<string, Grant>();
  let answered = 0;
  let made = 0;
  let revokes = true;

  const begin = (url: URL): string => {
    const id = `r-${waiting.size + 1}`;
    waiting.set(id, url.searchParams);
    return id;
  };
  /** The redirect back to Studio of an authorization answered for `account`. */
  const answer = (request: string, account: string): URL => {
    const asked = waiting.get(request)!;
    const code = `oac-${++answered}`;
    codes.set(code, { asked, account });
    const back = new URL(asked.get("redirect_uri")!);
    back.search = new URLSearchParams({ code, state: asked.get("state")!, iss: ADDRESS }).toString();
    return back;
  };

  const exchanged = async (form: Record<string, string>, jkt: string): Promise<Response> => {
    const invalid = (why: string) => json(400, { error: "invalid_grant", error_description: why });
    if (form.grant_type === "authorization_code") {
      const held = codes.get(form.code!);
      codes.delete(form.code!);
      if (!held || held.asked.get("code_challenge") !== (await pkceChallenge(form.code_verifier!))) {
        return invalid("The code is not valid.");
      }
      if (held.asked.get("dpop_jkt") !== jkt) return invalid("The code is another key's.");
      const refresh = made === 0 ? token("trt_", ADDRESS) : token("trt_", ADDRESS, `secret-${made}`);
      made++;
      grants.set(refresh, { account: held.account, jkt });
      return json(200, { access_token: "at-sign-in", token_type: "DPoP", expires_in: 300, refresh_token: refresh });
    }
    if (grants.get(form.refresh_token!)?.jkt !== jkt) return invalid("The refresh token is not valid.");
    return json(200, { access_token: `at-${form.resource}`, token_type: "DPoP", expires_in: 300 });
  };

  const fetchImpl: typeof fetch = async (input, init) => {
    const url = new URL(String(input));
    const method = init?.method ?? "GET";
    requests.push(`${method} ${url}`);
    if (url.pathname === "/.well-known/oauth-authorization-server") return json(200, METADATA);
    if (url.pathname === "/oauth/authorize") return landedAt(`${ADDRESS}/sign-in?request=${begin(url)}`);
    const form = Object.fromEntries(new URLSearchParams(String(init?.body ?? "")));
    forms.push(form);
    if (url.pathname === "/sign-in" && method === "POST") {
      const taken = waiting.has(form.request!) && form.code === "tsc_good";
      return landedAt(taken ? answer(form.request!, "owner").toString() : `${ADDRESS}/sign-in`);
    }
    if (url.pathname === "/oauth/token") {
      const [header] = new Headers(init?.headers).get("dpop")!.split(".");
      const { jwk } = JSON.parse(atob(header!.replace(/-/g, "+").replace(/_/g, "/")));
      return exchanged(form, await jwkThumbprint(jwk));
    }
    if (url.pathname === "/oauth/revoke") {
      if (!revokes) return json(503, { error: "overloaded", error_description: "Try again shortly." });
      grants.delete(form.token!);
      return new Response(null, { status: 200 });
    }
    throw new Error(`unexpected ${method} ${url}`);
  };

  return {
    fetch: fetchImpl,
    /** Every form received, and every request as `METHOD url`. */
    forms,
    requests,
    /** A person the browser took to `authorize` signs in there as `account`:
     *  what the redirect back to Studio carries. */
    signsIn: (authorize: string, account: string): URLSearchParams =>
      answer(begin(new URL(authorize)), account).searchParams,
    /** The accounts of the sign-ins that work. */
    signedIn: (): string[] => [...grants.values()].map((grant) => grant.account).sort(),
    accountOf: (refreshToken: string | null): string | null => grants.get(refreshToken ?? "")?.account ?? null,
    end: (refreshToken: string): void => void grants.delete(refreshToken),
    stopRevoking: (): void => void (revokes = false),
  };
}

/** A browser tab: what its pages keep, and where they sent it. */
export interface Tab {
  store: SignInStore;
  pending: PendingSignIn | null;
  navigated: string[];
}

export function newTab(factory: () => IDBFactory = () => new IDBFactory()): Tab {
  return { store: indexedDbSignInStore(factory), pending: null, navigated: [] };
}

/** One page load of Studio in `tab`. */
export function pageOf(tab: Tab, fetchImpl: typeof fetch, origin = ADDRESS): ControlPlaneSignIn {
  return new ControlPlaneSignIn(CONTROL_PLANE, tab.store, {
    fetch: fetchImpl,
    now: () => 1_700_000_000_000,
    origin,
    navigate: (url) => tab.navigated.push(url),
    pending: { read: () => tab.pending, write: (value) => (tab.pending = value) },
  });
}
