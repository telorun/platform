import { isTauri } from "@tauri-apps/api/core";
import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { toast } from "sonner";

import type { WorkspaceIdentity } from "../run/workspace-session";
import { runtimeConfigForThisPage } from "../runtime-config";
import { SESSION_KEYS } from "../storage-keys";
import type { ControlPlane } from "./discovery";
import { reportOnReturn, settleHandOver, type HandedOver, type SignInReport } from "./hand-over";
import { authorizationAnswerOf, findPageControlPlane, setPasswordTokenOf, signInCodeOf } from "./page-control-plane";
import { ControlPlaneSignIn, type PendingSignIn } from "./sign-in";
import { indexedDbSignInStore, type SignInStore } from "./sign-in-store";
import { useDesktopControlPlanes, type DesktopControlPlanes } from "./use-desktop-control-planes";
import { controlPlaneWorkspaceIdentity } from "./workspace-identity";

/** The browser build's control plane and the page's sign-in to it. */
export type PageControlPlaneState =
  | { status: "loading" }
  /** No page control plane: the desktop build (whose are `desktop`), or a page served by none. */
  | { status: "none" }
  /** `/config.json` names one Studio cannot use. */
  | { status: "failed"; message: string }
  | {
      status: "ready";
      controlPlane: ControlPlane;
      /** False while a sign-in the address handed over settles, whatever is held. */
      signedIn: boolean;
      /** Signing in is under way (a sign-in code is redeemed, or a code exchanged). */
      busy: boolean;
      /** Why the last sign-in or sign-out did not complete. */
      problem: string | null;
    };

export interface PageControlPlane {
  state: PageControlPlaneState;
  /** The sign-in as runner sessions use it; null while signed out. */
  identity: WorkspaceIdentity | null;
  signIn(): void;
  signOut(): void;
  /** The desktop shell's control planes; null on the browser build. */
  desktop: DesktopControlPlanes | null;
}

const Context = createContext<PageControlPlane>({
  state: { status: "none" },
  identity: null,
  signIn: () => undefined,
  signOut: () => undefined,
  desktop: null,
});

export function usePageControlPlane(): PageControlPlane {
  return useContext(Context);
}

function sessionPending(): { read(): PendingSignIn | null; write(value: PendingSignIn | null): void } {
  return {
    read() {
      const text = sessionStorage.getItem(SESSION_KEYS.controlPlaneSignIn);
      if (!text) return null;
      try {
        return JSON.parse(text) as PendingSignIn;
      } catch {
        return null;
      }
    },
    write(value) {
      if (value === null) sessionStorage.removeItem(SESSION_KEYS.controlPlaneSignIn);
      else sessionStorage.setItem(SESSION_KEYS.controlPlaneSignIn, JSON.stringify(value));
    },
  };
}

/** Takes what an address hands over out of it at once, so a reload or a
 *  shared link never carries it again. */
function takeFromAddress(): HandedOver {
  const code = signInCodeOf(window.location.hash);
  const setPassword = setPasswordTokenOf(code ? code.rest : window.location.hash);
  const answer = authorizationAnswerOf(window.location.search);
  if (code || setPassword || answer) {
    const search = answer ? answer.rest : window.location.search;
    const hash = (setPassword ?? code)?.rest ?? window.location.hash;
    window.history.replaceState(window.history.state, "", `${window.location.pathname}${search}${hash}`);
  }
  return { signInCode: code?.code ?? null, setPassword: setPassword?.token ?? null, answer: answer?.answer ?? null };
}

const message = (err: unknown) => (err instanceof Error ? err.message : String(err));

/**
 * Finds the page's control plane once, settles what the address hands over (an
 * authorization's answer, a sign-in code or a set-password link's token), and
 * holds the sign-in for the top bar and the editor's runner sessions. On the
 * desktop build the control planes are the shell's list instead.
 */
export function ControlPlaneProvider({ children }: { children: ReactNode }) {
  const [desktopBuild] = useState(() => isTauri());
  const desktop = useDesktopControlPlanes(desktopBuild);
  const [state, setState] = useState<PageControlPlaneState>({ status: "loading" });
  const [signIn, setSignIn] = useState<ControlPlaneSignIn | null>(null);
  const [store] = useState<SignInStore>(() => indexedDbSignInStore());

  useEffect(() => {
    let live = true;
    let stopListening = (): void => undefined;
    const desktop = isTauri();
    const handedOver = desktop ? { signInCode: null, setPassword: null, answer: null } : takeFromAddress();
    void (async () => {
      let controlPlane: ControlPlane | null;
      try {
        const config = await runtimeConfigForThisPage(desktop);
        controlPlane = desktop
          ? null
          : await findPageControlPlane({
              config,
              origin: window.location.origin,
              fetch: globalThis.fetch.bind(globalThis),
              ...(import.meta.env.DEV ? { developmentUrl: import.meta.env.VITE_TELO_CONTROL_PLANE_URL } : {}),
            });
      } catch (err) {
        if (live) setState({ status: "failed", message: message(err) });
        return;
      }
      if (!live) return;
      if (!controlPlane) {
        setState(
          handedOver.setPassword === null
            ? { status: "none" }
            : { status: "failed", message: "This Studio belongs to no server, so the set-password link sets nothing here." },
        );
        return;
      }
      const held = new ControlPlaneSignIn(controlPlane, store, {
        fetch: globalThis.fetch.bind(globalThis),
        now: Date.now,
        origin: window.location.origin,
        navigate: (url) => window.location.assign(url),
        pending: sessionPending(),
      });
      setSignIn(held);
      const failed = (err: unknown) => {
        if (live) setState({ status: "failed", message: message(err) });
      };
      const report = ({ notice, ...now }: SignInReport) => {
        if (!live) return;
        setState({ status: "ready", controlPlane, ...now });
        if (notice !== null) toast.success(notice);
      };
      stopListening = reportOnReturn(held, window, report);
      try {
        await settleHandOver(held, handedOver, report);
      } catch (err) {
        failed(err);
      }
      // Heard only once settled: what settling changes is reported by it alone.
      held.subscribe(() => {
        void held.isSignedIn().then((now) => {
          if (live) setState((prev) => (prev.status === "ready" ? { ...prev, signedIn: now } : prev));
        }, failed);
      });
    })();
    return () => {
      live = false;
      stopListening();
    };
  }, [store]);

  const signedIn = state.status === "ready" && state.signedIn;
  const identity = useMemo(
    () => (signIn && signedIn ? controlPlaneWorkspaceIdentity(signIn, store) : null),
    [signIn, signedIn, store],
  );

  const report = useCallback((err: unknown) => {
    setState((prev) => (prev.status === "ready" ? { ...prev, busy: false, problem: message(err) } : prev));
  }, []);
  const startSignIn = useCallback(() => {
    if (!signIn) return;
    setState((prev) => (prev.status === "ready" ? { ...prev, busy: true, problem: null } : prev));
    signIn.begin().catch(report);
  }, [signIn, report]);
  const signOut = useCallback(() => {
    if (!signIn) return;
    signIn.signOut().catch(report);
  }, [signIn, report]);

  const value = useMemo<PageControlPlane>(
    () => ({ state, identity, signIn: startSignIn, signOut, desktop }),
    [state, identity, startSignIn, signOut, desktop],
  );
  return <Context.Provider value={value}>{children}</Context.Provider>;
}
