import { describe, expect, it, vi } from "vitest";

import { jwkThumbprint } from "../../run/dpop-proof";
import { pkceChallenge } from "../pkce";
import { SignInRequiredError } from "../sign-in";
import { ADDRESS, controlPlaneServer, newTab, pageOf, token } from "./fake-control-plane";

const REFRESH = token("trt_", ADDRESS);

function signInWith(fetchImpl: typeof fetch) {
  const tab = newTab();
  return { signIn: pageOf(tab, fetchImpl), store: tab.store, navigated: tab.navigated, pending: () => tab.pending };
}

describe("signing in to a control plane", () => {
  it("leaves for its authorization with PKCE S256, the page key's thumbprint and the control plane as resource, and redeems the code it answers", async () => {
    const server = controlPlaneServer();
    const { signIn, store, navigated, pending } = signInWith(server.fetch);

    await signIn.begin();
    const authorize = new URL(navigated[0]!);
    const kept = pending()!;
    expect(Object.fromEntries(authorize.searchParams)).toEqual({
      response_type: "code",
      client_id: "studio",
      redirect_uri: `${ADDRESS}/`,
      state: kept.state,
      code_challenge: await pkceChallenge(kept.verifier),
      code_challenge_method: "S256",
      resource: ADDRESS,
      dpop_jkt: await jwkThumbprint((await store.key(ADDRESS)).publicJwk),
    });

    // Another tab's answer, or none of ours, is left alone.
    expect(await signIn.completeRedirect(new URLSearchParams({ code: "c", state: "other" }))).toBeNull();
    expect(await signIn.completeRedirect(server.signsIn(navigated[0]!, "ana"))).toEqual({ replaced: null, problem: null });

    expect(server.forms.at(-1)).toEqual({
      grant_type: "authorization_code",
      code: "oac-1",
      redirect_uri: `${ADDRESS}/`,
      code_verifier: kept.verifier,
      resource: ADDRESS,
      client_id: "studio",
    });
    expect(await store.refreshToken(ADDRESS)).toBe(REFRESH);
    expect(pending()).toBeNull();
  });

  it("takes a sign-in code from the fragment hand-off with no click: the code is posted to the sign-in page the authorization waits at", async () => {
    const server = controlPlaneServer();
    const { signIn, store } = signInWith(server.fetch);

    await signIn.redeemSignInCode("tsc_good");

    expect(server.forms[0]).toEqual({ request: "r-1", code: "tsc_good" });
    expect(server.forms[1]).toMatchObject({ grant_type: "authorization_code", code: "oac-1" });
    expect(await signIn.isSignedIn()).toBe(true);
    expect(await store.refreshToken(ADDRESS)).toBe(REFRESH);

    const used = signInWith(controlPlaneServer().fetch);
    await expect(used.signIn.redeemSignInCode("tsc_used")).rejects.toThrow(/used or over/);
    expect(await used.signIn.isSignedIn()).toBe(false);
  });

  it("hands out the sign-in's own token once, then refreshes one audience at a time", async () => {
    const server = controlPlaneServer();
    const { signIn } = signInWith(server.fetch);
    await signIn.redeemSignInCode("tsc_good");

    expect((await signIn.token(ADDRESS)).accessToken).toBe("at-sign-in");
    expect((await signIn.token("http://k3x9q2.localhost:7700")).accessToken).toBe("at-http://k3x9q2.localhost:7700");
    expect(server.forms.at(-1)).toEqual({
      grant_type: "refresh_token",
      refresh_token: REFRESH,
      resource: "http://k3x9q2.localhost:7700",
      client_id: "studio",
    });
    expect((await signIn.token(ADDRESS)).accessToken).toBe(`at-${ADDRESS}`);
  });

  it("is signed out when the control plane refuses the refresh token, and never sends one naming another host", async () => {
    const server = controlPlaneServer();
    const { signIn, store } = signInWith(server.fetch);
    await store.key(ADDRESS);
    await store.setRefreshToken(ADDRESS, token("trt_", ADDRESS, "cmV2b2tlZA"));
    const changes = vi.fn();
    signIn.subscribe(changes);

    await expect(signIn.token(ADDRESS)).rejects.toThrow(/Your sign-in to This computer has ended/);
    expect(await signIn.isSignedIn()).toBe(false);
    expect(changes).toHaveBeenCalled();

    await store.setRefreshToken(ADDRESS, token("trt_", "https://elsewhere.test"));
    const asked = server.requests.length;
    await expect(signIn.token(ADDRESS)).rejects.toBeInstanceOf(SignInRequiredError);
    expect(server.requests.length).toBe(asked);
  });

  it("goes on with the sign-in another tab replaced its own with, where that one ended under it", async () => {
    const server = controlPlaneServer();
    const tab = newTab();
    await pageOf(tab, server.fetch).redeemSignInCode("tsc_good");
    const first = await tab.store.refreshToken(ADDRESS);
    const other = pageOf(tab, server.fetch);
    const signIn = pageOf(tab, async (input, init) => {
      // The other tab's sign-in completes while this one's refresh is on its way.
      if (String(input).endsWith("/oauth/token") && (await tab.store.refreshToken(ADDRESS)) === first) {
        await other.redeemSignInCode("tsc_good");
      }
      return server.fetch(input, init);
    });

    expect((await signIn.token(ADDRESS)).accessToken).toBe(`at-${ADDRESS}`);
    expect(server.accountOf(await tab.store.refreshToken(ADDRESS))).toBe("owner");
  });

  it("signs out by revoking the refresh token and forgetting it with the key", async () => {
    const server = controlPlaneServer();
    const { signIn, store } = signInWith(server.fetch);
    await signIn.redeemSignInCode("tsc_good");
    const key = await store.key(ADDRESS);

    await signIn.signOut();

    expect(server.forms.at(-1)).toEqual({ token: REFRESH, client_id: "studio" });
    expect(await signIn.isSignedIn()).toBe(false);
    expect((await store.key(ADDRESS)).publicJwk).not.toEqual(key.publicJwk);
  });
});
