import { fullHost, fullHostWorld, type FullHostOptions } from "../../../../../../telo/packages/deploy-protocol/nodejs/tests/full-host";
import type { DeployControlPlane } from "../../../deploy/control-planes";
import { DeployClient } from "../../../deploy/deploy-client";

export const DATABASE = { module: "oci://ghcr.io/telorun/postgres", name: "DatabaseAccess" };

export interface DeployHostOptions {
  name?: string;
  features?: readonly string[];
  /** The version types the client takes the host to accept. */
  versionTypes?: readonly string[];
  handlers?: FullHostOptions["handlers"];
}

/** The protocol's in-memory host with one project and its stage, behind the client Studio calls it through. */
export function deployHost({ name = "Acme", features, versionTypes = [], handlers }: DeployHostOptions = {}) {
  const address = `https://${name.toLowerCase()}.test`;
  const host = fullHost(address, features, { handlers });
  const client = new DeployClient(
    { address, name, api: { url: `${address}/deploy/v1`, features: [...(features ?? ["apps.create", "needs", "needOfferings", "needClaims"])], versionTypes: [...versionTypes] } },
    { headers: async () => ({ authorization: `Bearer ${host.token}` }) },
    // jsdom's AbortSignal is not the one Node's Request takes.
    async (url, init) => host.handle(new Request(url, { ...init, signal: null })),
  );
  const controlPlane: DeployControlPlane = { address, name, client };
  const project = host.addProject("api");
  const stage = host.addStage(project, "production", { kind: "target", targetId: host.newId("target"), namespace: null, name: "eu-1", provider: null });
  /** An app of the project's and its environment; one that provisions answers as PostgreSQL does. */
  const app = (slug: string, provisions = false) => {
    const made = host.addApp(project, slug, { type: "workspace", name: slug, path: null });
    const environment = host.environmentOf(made.id, stage.id)!;
    if (provisions) fullHostWorld(host).provision(environment.id, { type: DATABASE, version: "18.7.0" });
    return { app: made, environment };
  };
  const register = async (offering: string, environmentId: string) =>
    (await client.call("createNeedOffering", { body: { name: offering, environmentId } })).body;
  const offerings = async () => (await client.call("listNeedOfferings", { query: { limit: 100 } })).body.items;
  return { host, client, controlPlane, project, stage, app, register, offerings };
}
