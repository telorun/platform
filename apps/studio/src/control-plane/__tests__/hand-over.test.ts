import { IDBFactory } from "fake-indexeddb";
import { describe, expect, it } from "vitest";

import { reportOnReturn, settleHandOver, type HandedOver, type SignInReport } from "../hand-over";
import type { ControlPlaneSignIn } from "../sign-in";
import { ADDRESS, controlPlaneServer, newTab, pageOf, token, type Tab } from "./fake-control-plane";

const INVITE = token("tin_", ADDRESS);
const SETTLING: SignInReport = { signedIn: false, busy: true, problem: null, notice: null };
const SIGNED_IN: SignInReport = { signedIn: true, busy: false, problem: null, notice: null };

async function settled(signIn: ControlPlaneSignIn, handedOver: Partial<HandedOver>): Promise<SignInReport[]> {
  const reports: SignInReport[] = [];
  await settleHandOver(signIn, { answer: null, setPassword: null, signInCode: null, ...handedOver }, (now) => reports.push(now));
  return reports;
}

type Server = ReturnType<typeof controlPlaneServer>;

/** A tab whose browser signed in as `account` before; its refresh token. */
async function signedInAs(server: Server, tab: Tab, account: string): Promise<string> {
  const page = pageOf(tab, server.fetch);
  await page.begin();
  await page.completeRedirect(server.signsIn(tab.navigated.pop()!, account));
  return (await tab.store.refreshToken(ADDRESS))!;
}

/** Studio opened by the set-password link, left for the control plane's page. */
async function leftWithLink(server: Server, tab: Tab, origin = ADDRESS): Promise<URL> {
  expect(await settled(pageOf(tab, server.fetch, origin), { setPassword: INVITE })).toEqual([SETTLING]);
  return new URL(tab.navigated.pop()!);
}

describe("a set-password link opened in Studio", () => {
  it.each([
    { held: "no sign-in", before: null, dead: false },
    { held: "a sign-in of the same account", before: "ana", dead: false },
    { held: "a sign-in of another account", before: "owner", dead: false },
    { held: "a sign-in that ended", before: "owner", dead: true },
  ])("signs in as the account the password was set for, in place of $held", async ({ before, dead }) => {
    const server = controlPlaneServer();
    const tab = newTab();
    const old = before === null ? null : await signedInAs(server, tab, before);
    if (dead) server.end(old!);

    const authorize = await leftWithLink(server, tab);
    expect(authorize.origin + authorize.pathname).toBe(`${ADDRESS}/oauth/authorize`);
    expect(authorize.searchParams.get("invite")).toBe(INVITE);

    const back = pageOf(tab, server.fetch);
    expect(await settled(back, { answer: server.signsIn(authorize.toString(), "ana") })).toEqual([SETTLING, SIGNED_IN]);
    expect(server.signedIn()).toEqual(["ana"]);
    expect(server.accountOf(await tab.store.refreshToken(ADDRESS))).toBe("ana");
    expect((await back.token("http://front.localhost:7700")).accessToken).toBe("at-http://front.localhost:7700");
  });

  it("comes back to the Studio that has a host of its own", async () => {
    const server = controlPlaneServer();
    const tab = newTab();
    const origin = "https://studio.example.org";
    const authorize = await leftWithLink(server, tab, origin);
    expect(authorize.searchParams.get("redirect_uri")).toBe(`${origin}/`);
    const reports = await settled(pageOf(tab, server.fetch, origin), { answer: server.signsIn(authorize.toString(), "ana") });
    expect(reports.at(-1)).toEqual(SIGNED_IN);
  });

  it("is sent nowhere when its token names another control plane", async () => {
    const server = controlPlaneServer();
    const tab = newTab();
    await signedInAs(server, tab, "owner");
    const asked = server.requests.length;

    const reports = await settled(pageOf(tab, server.fetch), { setPassword: token("tin_", "https://elsewhere.test") });

    expect(reports).toEqual([SETTLING, { ...SIGNED_IN, problem: expect.stringContaining("This computer") }]);
    expect(tab.navigated).toEqual([]);
    expect(server.requests.length).toBe(asked);
  });

  it("opens the control plane's own page when this browser lets Studio keep no sign-in", async () => {
    const server = controlPlaneServer();
    const tab = newTab((): IDBFactory => {
      throw new Error("storage is blocked");
    });
    expect(await settled(pageOf(tab, server.fetch), { setPassword: INVITE })).toEqual([SETTLING]);
    expect(tab.navigated).toEqual([`${ADDRESS}/sign-in?invite=${INVITE}`]);
  });
});

describe("a sign-in held while another is handed over", () => {
  it("is left alone by an answer whose state is none of this tab's", async () => {
    const server = controlPlaneServer();
    const tab = newTab();
    const old = await signedInAs(server, tab, "owner");
    const answer = server.signsIn((await leftWithLink(server, tab)).toString(), "ana");
    answer.set("state", "foreign");

    expect((await settled(pageOf(tab, server.fetch), { answer })).at(-1)).toEqual(SIGNED_IN);
    expect(await tab.store.refreshToken(ADDRESS)).toBe(old);
    expect(server.signedIn()).toEqual(["owner"]);
  });

  it("is kept, and still works, when the exchange fails", async () => {
    const server = controlPlaneServer();
    const tab = newTab();
    const old = await signedInAs(server, tab, "owner");
    const answer = server.signsIn((await leftWithLink(server, tab)).toString(), "ana");
    answer.set("code", "oac-spent");

    const page = pageOf(tab, server.fetch);
    expect((await settled(page, { answer })).at(-1)).toEqual({ ...SIGNED_IN, problem: "The code is not valid." });
    expect(await tab.store.refreshToken(ADDRESS)).toBe(old);
    expect((await page.token(ADDRESS)).accessToken).toBe(`at-${ADDRESS}`);
  });

  it("is replaced, and the user told, when the control plane does not end it", async () => {
    const server = controlPlaneServer();
    const tab = newTab();
    await signedInAs(server, tab, "owner");
    const answer = server.signsIn((await leftWithLink(server, tab)).toString(), "ana");
    server.stopRevoking();

    const reports = await settled(pageOf(tab, server.fetch), { answer });
    expect(reports.at(-1)).toEqual({ ...SIGNED_IN, problem: expect.stringContaining("Try again shortly.") });
    expect(server.accountOf(await tab.store.refreshToken(ADDRESS))).toBe("ana");
  });

  it("is replaced by a sign-in code's owner, and the user told; with none held nothing is said", async () => {
    const server = controlPlaneServer();
    const tab = newTab();
    await signedInAs(server, tab, "ana");
    expect(await settled(pageOf(tab, server.fetch), { signInCode: "tsc_good" })).toEqual([
      SETTLING,
      { ...SIGNED_IN, notice: "Signed in to This computer as its owner." },
    ]);
    expect(server.signedIn()).toEqual(["owner"]);

    const fresh = controlPlaneServer();
    expect((await settled(pageOf(newTab(), fresh.fetch), { signInCode: "tsc_good" })).at(-1)).toEqual(SIGNED_IN);
  });

  it("is replaced by a sign-in code in silence where it is the owner's by a code before, until another signs in", async () => {
    const server = controlPlaneServer();
    const tab = newTab();
    const code = async () => (await settled(pageOf(tab, server.fetch), { signInCode: "tsc_good" })).at(-1)!.notice;
    await code();
    expect(await code()).toBeNull();
    await signedInAs(server, tab, "ana");
    expect(await code()).toBe("Signed in to This computer as its owner.");
  });

  it("is reported again when the user comes back to the page a set-password link left", async () => {
    const server = controlPlaneServer();
    const tab = newTab();
    await signedInAs(server, tab, "owner");
    const [page, reports] = [new EventTarget(), [] as SignInReport[]];
    const back = (persisted: boolean) => page.dispatchEvent(Object.assign(new Event("pageshow"), { persisted }));
    const signIn = pageOf(tab, server.fetch);
    const stop = reportOnReturn(signIn, page, (now) => reports.push(now));
    await settleHandOver(signIn, { answer: null, setPassword: INVITE, signInCode: null }, (now) => reports.push(now));
    back(false);
    back(true);
    await expect.poll(() => reports).toEqual([SETTLING, SIGNED_IN]);
    stop();
  });

  it("is kept when a sign-in code is not taken", async () => {
    const server = controlPlaneServer();
    const tab = newTab();
    const old = await signedInAs(server, tab, "ana");
    const reports = await settled(pageOf(tab, server.fetch), { signInCode: "tsc_used" });
    expect(reports.at(-1)).toEqual({
      ...SIGNED_IN,
      problem:
        "This computer did not take the sign-in code: it is used or over. Sign in with your password, or print another where the server runs.",
    });
    expect(await tab.store.refreshToken(ADDRESS)).toBe(old);
  });
});
