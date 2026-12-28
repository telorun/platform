import type { NeedClaim } from "@telorun/deploy-protocol";
import { useEffect, useState } from "react";

import { pages } from "../../deploy/deploy-flow";
import { deployRefusalWords } from "../../deploy/deploy-refusals";
import type { EnvironmentView } from "../../deploy/use-deployments";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  AlertDialogTrigger,
} from "../ui/alert-dialog";
import { Button } from "../ui/button";

const needOf = (claim: NeedClaim): string => claim.need ?? claim.detachedFrom ?? "an unnamed need";

/** The environment's need claims, the detached ones until they are deleted; an admin deletes a detached one. */
export function NeedClaimsSection({ view }: { view: EnvironmentView }) {
  const { client } = view.controlPlane;
  const { environment, project } = view;
  const [items, setItems] = useState<NeedClaim[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [deletions, setDeletions] = useState(0);
  const admin = project.role === "admin";

  useEffect(() => {
    const control = new AbortController();
    const { signal } = control;
    pages(async (cursor) => (await client.call("listNeedClaims", { path: { environment: environment.id }, query: { limit: 100, cursor }, signal })).body).then(
      (claims) => {
        setItems(claims);
        setError(null);
      },
      (cause: unknown) => {
        if (!signal.aborted) setError(deployRefusalWords(cause));
      },
    );
    return () => control.abort();
  }, [client, environment, deletions]);

  const remove = async (claim: NeedClaim) => {
    setRefusal(null);
    try {
      await client.call("deleteNeedClaim", { path: { environment: environment.id, claim: claim.id } });
      setDeletions((n) => n + 1);
    } catch (cause) {
      setRefusal(deployRefusalWords(cause));
    }
  };

  const failures = [error, refusal].map(
    (message) => message && <p key={message} role="alert" className="whitespace-pre-wrap text-destructive">{message}</p>,
  );
  if (!items) {
    return <div className="mt-2 text-xs">{error ? failures : <p className="text-muted-foreground">Reading need claims…</p>}</div>;
  }
  return (
    <div className="mt-2 space-y-2 text-xs">
      {failures}
      {items.length === 0 && <p className="text-muted-foreground">No need claims here.</p>}
      {items.length > 0 && (
        <ul className="space-y-1" aria-label="Need claims">
          {items.map((claim) => (
            <li key={claim.id} className="flex flex-wrap items-center gap-x-2" aria-label={`Claim of ${needOf(claim)}`}>
              <span className="font-mono">{needOf(claim)}</span>
              <span>from {claim.offering}</span>
              <span className={claim.state === "failing" ? "text-destructive" : "text-muted-foreground"}>{claim.state}</span>
              {claim.need === null && <span className="text-muted-foreground">detached</span>}
              {claim.deletesAt && <span className="text-muted-foreground">deletes {new Date(claim.deletesAt).toLocaleString()}</span>}
              <span className="flex-1" />
              {admin && claim.need === null && claim.state !== "deleting" && (
                <AlertDialog>
                  <AlertDialogTrigger asChild>
                    <Button size="xs" variant="ghost" aria-label={`Delete the claim of ${needOf(claim)} from ${claim.offering}`}>
                      Delete
                    </Button>
                  </AlertDialogTrigger>
                  <AlertDialogContent>
                    <AlertDialogHeader>
                      <AlertDialogTitle>Delete what {claim.offering} holds?</AlertDialogTitle>
                      <AlertDialogDescription>
                        Everything offering {claim.offering} made for need {needOf(claim)} — its data and credentials — is deleted now.
                        There is no restore.
                      </AlertDialogDescription>
                    </AlertDialogHeader>
                    <AlertDialogFooter>
                      <AlertDialogCancel>Cancel</AlertDialogCancel>
                      <AlertDialogAction variant="destructive" onClick={() => void remove(claim)}>
                        Delete
                      </AlertDialogAction>
                    </AlertDialogFooter>
                  </AlertDialogContent>
                </AlertDialog>
              )}
              {claim.message && <p className="w-full whitespace-pre-wrap text-muted-foreground">{claim.message}</p>}
            </li>
          ))}
        </ul>
      )}
      {!admin && items.some((claim) => claim.need === null) && (
        <p className="text-muted-foreground">Deleting a claim needs the project role admin.</p>
      )}
    </div>
  );
}
