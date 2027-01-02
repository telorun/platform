import type { ControlPlaneSignIn } from "./sign-in";

/** What the page's address handed over, each null where it held none. */
export interface HandedOver {
  /** An authorization's answer, in the query. */
  answer: URLSearchParams | null;
  /** A set-password link's token, in the fragment. */
  setPassword: string | null;
  /** A sign-in code, in the fragment. */
  signInCode: string | null;
}

/** The page's sign-in while what was handed over settles, and once it has. */
export interface SignInReport {
  signedIn: boolean;
  busy: boolean;
  /** Why it did not complete. */
  problem: string | null;
  /** What the user is told of a sign-in that took another's place. */
  notice: string | null;
}

/**
 * Settles what the address handed over, then reports the sign-in the page
 * holds. Until then it is reported signed out, so nothing binds to a sign-in
 * that is about to be replaced. A set-password link leaves the page, and
 * reports nothing more.
 */
export async function settleHandOver(
  signIn: ControlPlaneSignIn,
  handedOver: HandedOver,
  report: (now: SignInReport) => void,
): Promise<void> {
  const { answer, setPassword, signInCode } = handedOver;
  let problem: string | null = null;
  let notice: string | null = null;
  if (answer || setPassword !== null || signInCode !== null) {
    report({ signedIn: false, busy: true, problem: null, notice: null });
    try {
      if (answer) {
        problem = (await signIn.completeRedirect(answer))?.problem ?? null;
      } else if (setPassword !== null) {
        await signIn.beginSetPassword(setPassword);
        return;
      } else if (signInCode !== null) {
        const completed = await signIn.redeemSignInCode(signInCode);
        problem = completed.problem;
        // The owner's own at every start of the server on this computer: nothing changed for them.
        if (completed.replaced && !completed.replaced.owner) notice = `Signed in to ${signIn.controlPlane.name} as its owner.`;
      }
    } catch (err) {
      problem = err instanceof Error ? err.message : String(err);
    }
  }
  report({ signedIn: await signIn.isSignedIn(), busy: false, problem, notice });
}

/**
 * Reports the held sign-in again when the user comes back to a page the
 * browser kept as it was while it left to sign in. Answers how to stop.
 */
export function reportOnReturn(signIn: ControlPlaneSignIn, page: EventTarget, report: (now: SignInReport) => void): () => void {
  const returned = (event: Event) => {
    if (!(event as PageTransitionEvent).persisted) return;
    signIn.isSignedIn().then(
      (signedIn) => report({ signedIn, busy: false, problem: null, notice: null }),
      (err: unknown) => report({ signedIn: false, busy: false, problem: err instanceof Error ? err.message : String(err), notice: null }),
    );
  };
  page.addEventListener("pageshow", returned);
  return () => page.removeEventListener("pageshow", returned);
}
