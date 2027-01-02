#!/usr/bin/env node
// `node scripts/chart-e2e.mjs` — the telo-agent and telo-control-plane charts in each of their configurations.
//
//   node scripts/chart-e2e.mjs render
//       No cluster: every configuration of either chart is linted and rendered as strictly as Flux's
//       post-render reads it (a repeated mapping key fails the upgrade there while `helm install`
//       accepts it), what each chart promises (its rights, the control plane's routes, its database and that no
//       key is in a Secret Helm writes) is read off the render, the values each must refuse are refused, and the coverage check fails a values key (or enum value) of either
//       chart's schema no configuration turns on and off — telo-control-plane's `agent.*` counted
//       against telo-agent's schema.
//   node scripts/chart-e2e.mjs install <configuration> [options]
//       On the current kube context: a configuration of telo-agent enrolls against the control plane of
//       the `control-plane-only` configuration (telo-control-plane installed from this tree, once, and
//       fronted by a TLS terminator of the script's whose certificate is issued by that control plane's own
//       authority); the chart is installed, and what the configuration expects is checked (see `verify`).
//       A configuration of telo-control-plane is installed and checked as a whole stack (`verifyStack`). One that
//       expects `upgraded` is installed from the published chart `PUBLISHED_CHART` first, with its published images, and
//       upgraded to this tree's while a pod of the cluster asks the control plane's hosts (`upgradeFromPublished`).
//       Leaves the release running.
//   node scripts/chart-e2e.mjs all --shape <shape> [--skip <configuration>]... [options]
//       Installs, checks and uninstalls each configuration of the cluster shape in turn.
//       `--ipv6` is for a kind cluster that is IPv6-only: only the configurations that name it run (`stack-sqlite`), and
//       it also checks the share relay at the pod's IPv6 address.
//   node scripts/chart-e2e.mjs uninstall
//       Removes every release this script made and every namespace the agents made.
//   node scripts/chart-e2e.mjs cnpg-provisioner
//       No chart: on the current kube context, installs CloudNativePG and runs the provisioner test manifest of
//       `provisioners/cnpg` with a namespace of its own and a service account holding exactly the rules its need asks.
//
//   cluster shapes: ingress (ingress-nginx, no Gateway API), gateway (Gateway API and one
//   implementation that programs routes), both (the two), unenforced (a CNI that does not enforce
//   NetworkPolicy), rwx (ingress, and a provisioner that serves ReadWriteMany), upgrade (ingress: the published agent
//   chart `PUBLISHED_AGENT_CHART` names, upgraded to this tree's, rolled back and upgraded again).
//
//   options: --agent-image <ref> --control-plane-image <ref> --runtime-image <ref>
//            --next-control-plane-image <ref> --next-agent-image <ref> --broken-control-plane-image <ref>
//            --broken-agent-image <ref> --next-version <v> --broken-version <v> --registry-origin <url>
//   The images are loaded into the cluster's nodes; the agent's and the control plane's run with pull
//   policy Never. The `ingress` and `gateway` configurations also run an editor session through the
//   control plane's `/runner/v1`, signed in at its own sign-in page with a DPoP key of the script's, and
//   reach it over the routing layer: they read the newest published http-server, docker and container
//   modules this runtime accepts (the version `telo upgrade` of this tree's CLI selects), so the cluster's nodes reach ghcr.io and Docker Hub. The runtime image is what deployed applications run, pushed to a registry both the
//   control plane and the nodes reach. The two `next` images are the control plane at the next
//   release and at one whose agent image no node holds: the self-update and its rollback; the stack's
//   `helm upgrade` moves to the next control plane image and the next agent image.
//   The self-update needs the agent installed from a registry (`--agent-image <registry>/<repository>:<tag>`,
//   so its pod runs a digest), the next agent image in that repository and the broken one in another, both read
//   at `--registry-origin` under `--runtime-ca`. The control plane is given the two releases as an operator
//   gives an air-gapped one (`release import --bundle -`), signed by the test release key the images built
//   with the cargo feature `test-roots` trust: `--next-version` and `--broken-version` are their crate versions.
//
//   The machine this runs on reaches the control plane the way a person does, by its address:
//     - every host a configuration answers at resolves to this machine (`/etc/hosts`: control-plane.e2e.test,
//       telo.apps.e2e.test, cp.apps.e2e.test, studio.other.e2e.test), and
//     - port 443 of this machine leads to the script's port-forward on 19443:
//       `iptables -t nat -A OUTPUT -d 127.0.0.1 -p tcp --dport 443 -j REDIRECT --to-ports 19443`.
//   Sessions' hosts, which no hosts file names, are reached through a port-forward of their own. The IPv6 check
//   adds its share's host (`<share id>.apps.e2e.test`), which the CLI's tunnel dials, with `sudo -n`.

import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash, generateKeyPairSync, randomBytes, sign as signBytes } from "node:crypto";
import { lookup as resolveHost } from "node:dns/promises";
import { closeSync, mkdirSync, mkdtempSync, openSync, readFileSync, writeFileSync } from "node:fs";
import { request as httpRequest } from "node:http";
import { request as httpsRequest } from "node:https";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { Readable } from "node:stream";
import { fileURLToPath, pathToFileURL } from "node:url";
import { isDeepStrictEqual, parseArgs } from "node:util";
import { createRequire } from "node:module";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const TELO = join(ROOT, "telo");
// Telo's own install holds `yaml`; this repository's root has no dependencies of its own.
const { parse, parseAllDocuments } = createRequire(join(TELO, "package.json"))("yaml");
const CHART = join(ROOT, "apps/agent/chart");
const CONTROL_PLANE_CHART = join(ROOT, "apps/control-plane/chart");
const CHARTS = { agent: CHART, "control-plane": CONTROL_PLANE_CHART };
const APP = join(CHART, "ci/app");
// An application that acts in its own namespace and supplies a need type, and one that needs it.
const PROVISIONER_APP = join(CHART, "ci/provisioner");
const CLAIMANT_APP = join(CHART, "ci/claimant");
// One that keeps a volume.
const KEEPER_APP = join(CHART, "ci/keeper");
const KUBE_VERSION = "1.31.0";
// The control plane the agent configurations enroll against: the `control-plane-only` configuration, a release
// of its own beside the stack configurations' (`telo`).
const CONTROL_PLANE_RELEASE = "telo-e2e-cp";
const CONTROL_PLANE_NAMESPACE = CONTROL_PLANE_RELEASE;
const CONTROL_PLANE_DEPLOYMENT = `${CONTROL_PLANE_RELEASE}-control-plane`;
const CONTROL_PLANE_HOST = "control-plane.e2e.test";
const STUDIO_HOST = "studio.other.e2e.test";
const BASE_DOMAIN = "apps.e2e.test";
// Where this machine's port 443 leads (see the header): a port-forward to whatever answers the current plane's host.
const FRONT_PORT = 19443;
// The port-forward itself, behind the relay that listens at FRONT_PORT.
const FORWARD_PORT = 19444;
const STATE_DIR = "/var/lib/telo-control-plane";
// Images the script runs itself, by digest.
const POSTGRES_IMAGE = "postgres:17@sha256:97fb53376be3e4fb1a8a61421daa69dcc3bf2fa39bda3259f5245f9a455af1a9";
const MINIO_IMAGE = "bitnamilegacy/minio:2025.7.23@sha256:8935e75fa5d11295c17171e4aa49efe390a1193cd7f12e4d21b92af9ffef09d7";
const NGINX_IMAGE = "nginx:1.27-alpine@sha256:65645c7bb6a0661892a8b03b89d0743208a18dd2f3f17a54ef4b76fb8e2f2a10";
const BUSYBOX_IMAGE = "busybox:1.37@sha256:a7dbc319b1438115a207e11930dc4bb3e643dcb3ec0bdd694bb36cd8fad289ec";
const STUDIO_TLS_SECRET = "telo-studio-tls";
const INGRESS_NGINX = "https://raw.githubusercontent.com/kubernetes/ingress-nginx/controller-v1.12.1/deploy/static/provider/kind/deploy.yaml";
// Envoy Gateway brings the Gateway API CRDs of its own release, so the pair is always one that was released together.
const ENVOY_GATEWAY = { chart: "oci://docker.io/envoyproxy/gateway-helm", version: "v1.5.0", namespace: "envoy-gateway-system", class: "eg" };
// The last chart whose agent routed the control plane's hosts itself and took the release's own name: what an upgrade
// has to get past. It stays where it is as newer ones are published.
const PUBLISHED_CHART = { chart: "oci://ghcr.io/telorun/charts/telo-control-plane", version: "0.10.2" };
// The last agent chart before the apps of a stage shared a namespace: what an upgrade of the agent leaves as it is, and
// what its rollback ends at. It stays where it is as newer ones are published.
const PUBLISHED_AGENT_CHART = { chart: "oci://ghcr.io/telorun/charts/telo-agent", version: "0.11.0" };
// The oldest CloudNativePG the cnpg provisioner works with: it makes a claim's role with `DatabaseRole`.
const CLOUDNATIVE_PG = {
  manifest: "https://github.com/cloudnative-pg/cloudnative-pg/releases/download/v1.30.3/cnpg-1.30.3.yaml",
  sha256: "31b9ff24a7e69de6d2742ffc7f3bfb0363da0a98f5f1495bc625a2ee48177251",
  namespace: "cnpg-system",
  postgresql: "ghcr.io/cloudnative-pg/postgresql:18.7-standard-trixie@sha256:098d55e73d851849dc7eb0cc4d7f2c93c33c57696bcccccedbde746641e21b54",
};
const NFS_PROVISIONER = { repo: "https://kubernetes-sigs.github.io/nfs-ganesha-server-and-external-provisioner/", chart: "nfs-server-provisioner", version: "1.8.0" };
const PULL_SECRET = "e2e-pull";
const TLS_SECRET = "telo-wildcard";

const work = mkdtempSync(join(tmpdir(), "chart-e2e-"));

function run(command, args, options = {}) {
  return execFileSync(command, args, { encoding: "utf8", stdio: ["pipe", "pipe", "inherit"], ...options });
}
function tryRun(command, args, options = {}) {
  const result = spawnSync(command, args, { encoding: "utf8", ...options });
  return { ok: result.status === 0, output: `${result.stdout ?? ""}${result.stderr ?? ""}`, stdout: result.stdout ?? "" };
}
/** Fetches something of another server's, which may fail for a moment: tried 6 times over a minute. Nothing else is. */
function download(command, args) {
  for (let attempt = 1; ; attempt += 1) {
    try {
      return run(command, args);
    } catch (error) {
      if (attempt === 6) throw error;
      const seconds = 2 ** attempt;
      console.log(`${error.message.split("\n")[0]}; again in ${seconds} s`);
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, seconds * 1000);
    }
  }
}
/** A chart of another project's as a file, so that what is tried again is its download and never its install. */
function downloadChart(chart, version, options = []) {
  download("helm", ["pull", chart, "--version", version, "--destination", work, ...options]);
  return join(work, `${chart.split("/").at(-1)}-${version}.tgz`);
}
const kubectl = (args, options) => run("kubectl", args, options);
const apply = (manifest) => kubectl(["apply", "-f", "-"], { input: manifest, stdio: ["pipe", "inherit", "inherit"] });
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function until(what, seconds, probe) {
  const deadline = Date.now() + seconds * 1000;
  let last;
  while (Date.now() < deadline) {
    last = await probe();
    if (last?.ok) return last;
    await sleep(3000);
  }
  throw new Error(`${what}: not within ${seconds} s${last?.detail ? `: ${last.detail}` : ""}`);
}

// ---------------------------------------------------------------------------------------------
// The configurations. `values(env)` is what the chart is given; `env` holds the image and the
// token the control plane issued (a placeholder when only rendering).

/** @typedef {{ name: string, shape: string, release: string, values: (env: object) => object, prepare?: () => void | Promise<void>, expect: object, renderOnly?: string, baseDomain?: string }} Configuration */

/** An image reference without its tag or digest; a registry's port stays. */
const repositoryOf = (reference) => reference.replace(/@.*$/, "").replace(/:[^/:]*$/, "");

function configurations() {
  // A pod requests what it is limited to, and the CI cluster's nodes have 4 CPUs each: a preparation asks for what
  // fits beside everything else.
  const preparation = { cpuMillicores: 500 };
  /** @type {Configuration[]} */
  return [
    {
      // The plan's values-ingress.yaml, with the cluster's own classes: ingress only, certificates held outside Telo.
      name: "ingress",
      shape: "ingress",
      release: "telo-agent",
      values: ({ image, enrollmentSecret }) => ({
        image,
        enrollment: { existingSecret: enrollmentSecret },
        namespacePrefix: "telo",
        routing: { mode: "auto", ingressClassName: "nginx", ingressTlsSecret: TLS_SECRET },
        certificates: { external: true },
        storage: { storageClass: "standard" },
        closures: { storageClass: "standard", size: "2Gi", accessMode: "ReadWriteOnce" },
        // What its nodes hold: four applications at once, and then a session.
        limits: { memoryMiB: 4096, instance: { cpuMillicores: 500 }, preparation },
        sessions: { size: "1Gi", containers: { max: 2 } },
        resources: { requests: { cpu: "50m", memory: "64Mi" } },
      }),
      prepare: () => selfSignedSecret("telo-agent", TLS_SECRET),
      expect: { checks: "pass", route: "ingress", deploy: true, offerings: true, selfUpdate: true, sessionHosts: true, sessions: true },
    },
    {
      // The plan's values-gateway.yaml: a Gateway of the operator's with an HTTPS listener for the base domain (the one
      // the chart makes listens on HTTP alone, which takes no session), instances placed and sandboxed, sessions,
      // limits, a mirror.
      name: "gateway",
      shape: "gateway",
      release: "telo-agent",
      values: ({ image, enrollmentSecret, runtimeImage }) => ({
        image,
        enrollment: { existingSecret: enrollmentSecret },
        namespacePrefix: "telo",
        instances: {
          architecture: "amd64",
          nodeSelector: { pool: "apps" },
          tolerations: [{ key: "dedicated", value: "apps", effect: "NoSchedule" }],
          runtimeClassName: "gvisor",
        },
        runtimeImage: { repository: repositoryOf(runtimeImage) },
        routing: { mode: "auto" },
        gateway: { name: "public", namespace: "gateway-system", dataPlaneNamespaces: [ENVOY_GATEWAY.namespace] },
        certificates: { dns01Issuer: "letsencrypt-dns", internalIssuer: "telo-internal-ca" },
        storage: { storageClass: "standard" },
        closures: { storageClass: "standard", size: "2Gi", accessMode: "ReadWriteOnce" },
        network: { egressExcept: ["169.254.169.254/32"] },
        limits: {
          memoryMiB: 8192,
          instance: { cpuMillicores: 500 },
          preparation: { ...preparation, timeoutSeconds: 900, memoryMiB: 1536 },
          grants: ["prepare"],
        },
        sessions: { storageClass: "standard", size: "1Gi", user: { uid: 1000, gid: 1000 }, resources: { memoryMiB: 2048, cpuMillicores: 500 }, containers: { max: 4 } },
      }),
      prepare: () => {
        selfSignedSecret("gateway-system", TLS_SECRET);
        apply(publicGateway());
        // gVisor's class, handled by the runtime every kind node has.
        apply("apiVersion: node.k8s.io/v1\nkind: RuntimeClass\nmetadata: { name: gvisor }\nhandler: runc\n");
        kubectl(["label", "nodes", "--all", "pool=apps", "--overwrite"]);
      },
      expect: { checks: "pass", route: "gateway", deploy: true, sessions: true },
    },
    {
      // Both layers installed; this configuration names its layer, and makes the Gateway it names.
      name: "both-named",
      shape: "both",
      release: "telo-agent",
      values: ({ image, enrollmentSecret }) => ({
        image,
        enrollment: { existingSecret: enrollmentSecret, existingSecretKey: "enrollment-token" },
        routing: { mode: "gateway" },
        gateway: { name: "public", create: true, className: ENVOY_GATEWAY.class, dataPlaneNamespaces: [ENVOY_GATEWAY.namespace] },
        storage: { storageClass: "standard" },
        closures: { storageClass: "standard", size: "2Gi", accessMode: "ReadWriteOnce" },
        limits: { preparation, scaleToZero: "required" },
      }),
      expect: { checks: "pass", route: "gateway", deploy: true, sleeps: true },
    },
    {
      // A second release beside the first, under another prefix, on the layer the first did not take.
      name: "both-second",
      shape: "both",
      release: "acme-agent",
      values: ({ image, enrollmentSecret }) => ({
        image: { ...image, pullPolicy: "IfNotPresent" },
        enrollment: { existingSecret: enrollmentSecret },
        namespacePrefix: "acme",
        routing: { mode: "ingress", ingressClassName: "nginx" },
        certificates: { http01Issuer: "letsencrypt-http", internalIssuer: "acme-internal-ca" },
        storage: { storageClass: "standard" },
        closures: { storageClass: "standard", size: "2Gi", accessMode: "ReadWriteOnce" },
        limits: { preparation },
      }),
      sideBySideWith: "both-named",
      // A base domain is one target's, and the shape's targets stay on its control plane.
      baseDomain: "second.e2e.test",
      expect: { checks: "pass", route: "ingress", deploy: true },
    },
    {
      // Two usable layers and none configured: the agent refuses at boot, saying so.
      name: "both-unconfigured",
      shape: "both",
      release: "telo-agent",
      values: ({ image, enrollmentSecret }) => ({ image, enrollment: { existingSecret: enrollmentSecret }, routing: { mode: "auto" } }),
      baseDomain: "unconfigured.e2e.test",
      expect: { refusal: "routing.mode auto found two usable layers" },
    },
    {
      // A network that does not enforce policies: nothing is scheduled. Updates are the operator's.
      name: "unenforced",
      shape: "unenforced",
      release: "telo-agent",
      values: ({ image, enrollmentSecret }) => ({
        image,
        enrollment: { existingSecret: enrollmentSecret },
        routing: { mode: "none" },
        update: "manual",
        closures: { storageClass: "standard", size: "2Gi", accessMode: "ReadWriteOnce" },
        nodeSelector: { "kubernetes.io/arch": "amd64" },
        tolerations: [{ operator: "Exists", effect: "NoSchedule" }],
      }),
      expect: { checks: "network-policy-fails", deploy: false },
    },
    {
      // ReadWriteMany closures on a cluster that serves them; the chart keeps the token, and the pull secrets are used.
      name: "rwx",
      shape: "rwx",
      release: "telo-agent",
      values: ({ image, token, runtimeImage }) => ({
        image: { ...image, pullSecrets: [PULL_SECRET] },
        enrollment: { token },
        routing: { mode: "ingress", ingressClassName: "nginx" },
        runtimeImage: { repository: repositoryOf(runtimeImage), pullSecrets: [PULL_SECRET] },
        storage: { storageClass: "nfs" },
        closures: { storageClass: "nfs", size: "2Gi", accessMode: "ReadWriteMany" },
        limits: { preparation, scaleToZero: "required" },
      }),
      prepare: () => kubectl(["-n", "telo-agent", "create", "secret", "docker-registry", PULL_SECRET, "--docker-server=kind-registry:5000", "--docker-username=e2e", "--docker-password=e2e"]),
      expect: { checks: "pass", route: "ingress", deploy: true, rwx: true, sleeps: true },
    },
    {
      // Installed from the published chart with its own agent, then this tree's agent under that chart, then this tree's
      // chart, back to the published one and forward again: what ran before stays as it was throughout.
      name: "upgrade",
      shape: "upgrade",
      release: "telo-agent",
      values: ({ image, enrollmentSecret }) => ({
        image,
        enrollment: { existingSecret: enrollmentSecret },
        update: "manual",
        routing: { mode: "ingress", ingressClassName: "nginx", ingressTlsSecret: TLS_SECRET },
        certificates: { external: true },
        storage: { storageClass: "standard" },
        closures: { storageClass: "standard", size: "2Gi", accessMode: "ReadWriteOnce" },
        // Five applications at once: each pod takes a CPU of its node all the same, its init container's.
        limits: { memoryMiB: 4096, instance: { cpuMillicores: 250 }, preparation },
      }),
      prepare: () => selfSignedSecret("telo-agent", TLS_SECRET),
      expect: { upgradedAgent: true, route: "ingress" },
    },
    {
      // An image by digest and the other architecture, which no kind node on CI has: rendered, never installed.
      name: "pinned-digest",
      shape: "none",
      release: "telo-agent",
      renderOnly: "a digest names a published image and an arm64 node is not what CI has: no kind node holds either",
      values: ({ image, enrollmentSecret }) => ({
        image: { digest: `sha256:${"0".repeat(64)}`, pullPolicy: "Always" },
        enrollment: { existingSecret: enrollmentSecret },
        instances: { architecture: "arm64" },
      }),
      expect: {},
    },
    {
      // The whole stack on one cluster, SQLite on its claim, behind ingress-nginx with a wildcard certificate of the
      // operator's; agent values beside it.
      name: "stack-sqlite",
      chart: "control-plane",
      shape: "ingress",
      release: "telo",
      values: ({ controlPlaneImage, image }) => ({
        baseDomain: BASE_DOMAIN,
        name: "Acme Cloud",
        image: controlPlaneImage,
        // The pod CIDR of a kind cluster: IPv4, and IPv6-only (kind's default of that family).
        trustedProxies: ["10.244.0.0/16", "fd00:10:244::/56"],
        persistence: { storageClass: "standard", size: "2Gi" },
        sessions: { maxPerOwner: 2, maxKeptPerOwner: 10, maxRunningSeconds: 21600, retentionSeconds: 604800 },
        terms: { title: "Terms of Acme Cloud", body: "Run nothing you would not show.\n" },
        shares: { maxConnectedPerOwner: 3, maxBytesPerSecond: 1048576 },
        resources: { requests: { cpu: "50m", memory: "64Mi" } },
        agent: {
          image,
          routing: { mode: "auto", ingressClassName: "nginx", ingressTlsSecret: TLS_SECRET },
          certificates: { external: true },
          storage: { storageClass: "standard" },
          closures: { storageClass: "standard", size: "2Gi", accessMode: "ReadWriteOnce" },
          sessions: { size: "1Gi" },
        },
      }),
      prepare: () => selfSignedSecret("telo", TLS_SECRET),
      expect: { stack: "sqlite", route: "ingress", ipv6: true, hosts: [{ host: `telo.${BASE_DOMAIN}`, class: "nginx", secret: TLS_SECRET }] },
    },
    {
      // Replicas on an in-cluster PostgreSQL and MinIO, behind the operator's Gateway, Studio at a host of its own;
      // upgraded from the published chart.
      name: "stack-postgres",
      chart: "control-plane",
      shape: "gateway",
      release: "telo",
      values: ({ controlPlaneImage, image, runtimeImage }) => ({
        baseDomain: BASE_DOMAIN,
        controlPlane: { host: `cp.${BASE_DOMAIN}` },
        studio: { host: STUDIO_HOST },
        image: { ...controlPlaneImage, pullPolicy: "IfNotPresent", pullSecrets: [PULL_SECRET] },
        replicas: 2,
        database: { existingSecret: "telo-database", existingSecretKey: "database-url" },
        encryptionKey: { existingSecret: "telo-encryption", existingSecretKey: "encryption-key" },
        blobs: { url: "s3://telo/blobs?endpoint=http://minio.telo.svc:9000&region=us-east-1", existingSecret: "telo-blobs" },
        backups: { url: "s3://telo/backups?endpoint=http://minio.telo.svc:9000&region=us-east-1", existingSecret: "telo-backups" },
        packageUpstream: "https://registry.npmjs.org/",
        nodeSelector: { "kubernetes.io/os": "linux" },
        tolerations: [{ operator: "Exists", effect: "NoSchedule" }],
        agent: {
          image,
          runtimeImage: { repository: repositoryOf(runtimeImage) },
          routing: { mode: "auto" },
          gateway: { name: "public", namespace: "gateway-system", dataPlaneNamespaces: [ENVOY_GATEWAY.namespace] },
          certificates: { internalIssuer: "telo-internal-ca" },
          storage: { storageClass: "standard" },
          closures: { storageClass: "standard", size: "2Gi", accessMode: "ReadWriteOnce" },
        },
      }),
      prepare: () => {
        ensure("namespace", "telo");
        kubectl(["-n", "telo", "create", "secret", "docker-registry", PULL_SECRET, "--docker-server=kind-registry:5000", "--docker-username=e2e", "--docker-password=e2e"]);
        secret("telo", "telo-database", { "database-url": "postgres://telo:telo@postgres.telo.svc:5432/telo" });
        secret("telo", "telo-encryption", { "encryption-key": randomBytes(32).toString("base64url") });
        for (const name of ["telo-blobs", "telo-backups"]) secret("telo", name, { AWS_ACCESS_KEY_ID: "telo-e2e", AWS_SECRET_ACCESS_KEY: "telo-e2e-secret-key" });
        applyBackingServices();
        selfSignedSecret("gateway-system", TLS_SECRET);
        selfSignedSecret("gateway-system", STUDIO_TLS_SECRET, [STUDIO_HOST]);
        apply(publicGateway([{ hostname: STUDIO_HOST, secret: STUDIO_TLS_SECRET }]));
      },
      expect: { stack: "postgres", route: "gateway", upgraded: true, hosts: [`cp.${BASE_DOMAIN}`, STUDIO_HOST].map((host) => ({ host, gateway: "gateway-system/public" })) },
    },
    {
      // A database of the chart's own, in its own image, and no agent: the host is on the operator's Gateway by the
      // chart's top-level values.
      name: "stack-cnpg",
      chart: "control-plane",
      shape: "gateway",
      release: "telo",
      values: ({ controlPlaneImage, image }) => ({
        controlPlane: { host: `cp.${BASE_DOMAIN}` },
        image: controlPlaneImage,
        persistence: { storageClass: "standard", size: "1Gi" },
        database: { cnpg: { enabled: true, storage: { size: "1Gi" } } },
        gateway: { name: "public", namespace: "gateway-system" },
        agent: { enabled: false, image },
      }),
      prepare: async () => {
        await ensureCloudNativePg();
        selfSignedSecret("gateway-system", TLS_SECRET);
        apply(publicGateway());
      },
      expect: { stack: "cnpg", route: "gateway", hosts: [{ host: `cp.${BASE_DOMAIN}`, gateway: "gateway-system/public" }] },
    },
    {
      // Studio turned off: what Studio desktop needs is all served. Upgraded from the published chart, on SQLite.
      name: "stack-no-studio",
      chart: "control-plane",
      shape: "ingress",
      release: "telo",
      values: ({ controlPlaneImage, image }) => ({
        baseDomain: BASE_DOMAIN,
        studio: { enabled: false },
        image: { ...controlPlaneImage, digest: "" },
        sessionAgent: {
          definition: { name: "assistant", title: "Assistant", description: "Edits this workspace.", port: 8790, portEnv: "PORT", tokenEnv: "AGENT_TOKEN", source: "oci://ghcr.io/telorun/authoring-agent@0.51.1", secrets: ["ANTHROPIC_API_KEY"] },
          existingSecret: "telo-session-agent",
        },
        agent: {
          image,
          routing: { mode: "ingress", ingressClassName: "nginx" },
          certificates: { internalIssuer: "telo-internal-ca" },
          storage: { storageClass: "standard" },
          closures: { storageClass: "standard", size: "2Gi", accessMode: "ReadWriteOnce" },
          limits: { memoryMiB: 4096, scaleToZero: "required" },
        },
      }),
      prepare: () => {
        ensure("namespace", "telo");
        secret("telo", "telo-session-agent", { ANTHROPIC_API_KEY: "e2e-not-a-key" });
        // As cert-manager would have issued it for the published agent's Ingress, of whose Secret the chart's keeps the name.
        selfSignedSecret("telo", issuedSecretOf(`telo.${BASE_DOMAIN}`), [`telo.${BASE_DOMAIN}`]);
      },
      expect: { stack: "no-studio", route: "ingress", upgraded: true, hosts: [{ host: `telo.${BASE_DOMAIN}`, class: "nginx", issuer: "telo-internal-ca" }] },
    },
    {
      // A control plane alone, routed by the operator; the agent configurations above enroll against it. The script's
      // own TLS terminator is the operator's route to its Service, and its certificate is issued by the control plane's authority.
      name: "control-plane-only",
      chart: "control-plane",
      shape: "none",
      release: CONTROL_PLANE_RELEASE,
      values: ({ controlPlaneImage }) => ({
        agent: { enabled: false },
        studio: { enabled: false },
        controlPlane: { host: CONTROL_PLANE_HOST },
        routing: { mode: "none" },
        image: controlPlaneImage,
      }),
      expect: { stack: "control-plane-only", hosts: [] },
    },
    {
      // The control plane by digest, always pulled: no kind node holds an image by a digest of the registry's.
      name: "control-plane-pinned-digest",
      chart: "control-plane",
      shape: "none",
      release: "telo",
      renderOnly: "a digest names a published image: no kind node holds one",
      values: () => ({
        agent: { enabled: false },
        studio: { enabled: false },
        deployments: { enabled: false },
        controlPlane: { host: "cp.example.com" },
        routing: { mode: "ingress" },
        certificates: { http01Issuer: "letsencrypt-http", dns01Issuer: "letsencrypt-dns" },
        image: { digest: `sha256:${"1".repeat(64)}`, pullPolicy: "Always" },
      }),
      expect: { hosts: [{ host: "cp.example.com", issuer: "letsencrypt-http" }] },
    },
    {
      // Replicas on a database of the chart's own, no agent, both hosts on the operator's Gateway.
      name: "control-plane-cnpg",
      chart: "control-plane",
      shape: "none",
      release: "telo",
      renderOnly: "three instances of a PostgreSQL and a StorageClass `fast` are not what CI's nodes hold",
      values: () => ({
        agent: { enabled: false, image: { repository: "registry.example.com/telo-agent", pullSecrets: ["agent-pull"] } },
        controlPlane: { host: "telo.example.com" },
        studio: { host: "studio.example.com" },
        image: { pullSecrets: [PULL_SECRET] },
        replicas: 2,
        database: {
          cnpg: {
            enabled: true,
            instances: 3,
            storage: { size: "50Gi", storageClass: "fast" },
            imageName: "registry.example.com/cloudnative-pg/postgresql:18.7",
            resources: { requests: { cpu: "500m", memory: "1Gi" } },
          },
        },
        blobs: { url: "s3://telo/blobs" },
        backups: { url: "s3://telo/backups", existingSecret: "telo-backups" },
        gateway: { name: "public", namespace: "gateway-system" },
        nodeSelector: { pool: "system" },
        tolerations: [{ key: "dedicated", value: "system", effect: "NoSchedule" }],
      }),
      expect: { hosts: ["telo.example.com", "studio.example.com"].map((host) => ({ host, gateway: "gateway-system/public" })) },
    },
    {
      // The smallest database of the chart's own, blobs on the claim, and hosts routed apart from the agent's. The
      // release's name begins the routes' as an earlier agent's were named.
      name: "control-plane-cnpg-agent",
      chart: "control-plane",
      shape: "none",
      release: "control-plane",
      renderOnly: "its public hosts are nobody's on CI",
      values: () => ({
        baseDomain: "apps.example.com",
        studio: { host: "studio.internal" },
        database: { cnpg: { enabled: true } },
        routing: { mode: "ingress" },
        certificates: { dns01Issuer: "letsencrypt-dns", internalIssuer: "telo-internal-ca" },
        agent: { routing: { ingressClassName: "nginx", ingressTlsSecret: TLS_SECRET } },
      }),
      expect: { hosts: [{ host: "telo.apps.example.com", issuer: "letsencrypt-dns" }, { host: "studio.internal", issuer: "telo-internal-ca" }] },
    },
    {
      // A PostgreSQL of the operator's behind an authority of its own, sealed by the key the chart keeps.
      name: "control-plane-private-database",
      chart: "control-plane",
      shape: "none",
      release: "telo",
      renderOnly: "its public hosts are nobody's on CI",
      values: () => ({
        agent: { enabled: false },
        controlPlane: { host: "telo.example.com" },
        studio: { host: "studio.example.org" },
        database: { existingSecret: "shop-db-app", existingSecretKey: "uri", existingCaSecret: "shop-db-ca", existingCaSecretKey: "authority.pem" },
        routing: { mode: "auto", ingressClassName: "nginx", ingressTlsSecret: "telo-hosts" },
      }),
      expect: { hosts: ["telo.example.com", "studio.example.org"].map((host) => ({ host, class: "nginx", secret: "telo-hosts" })) },
    },
    {
      // Certificates the controller holds, over an agent that routes on a Gateway.
      name: "control-plane-external-certificates",
      chart: "control-plane",
      shape: "none",
      release: "telo",
      renderOnly: "its public hosts are nobody's on CI",
      values: () => ({
        baseDomain: "apps.example.com",
        routing: { mode: "gateway" },
        gateway: { name: "hosts" },
        certificates: { external: true },
        agent: { gateway: { name: "public" } },
      }),
      expect: { hosts: [{ host: "telo.apps.example.com", gateway: "telo/hosts" }] },
    },
  ];
}

// Values the chart must refuse, and the words it must refuse them in.
const REFUSALS = [
  { name: "the old imagePullSecrets", set: ["imagePullSecrets[0]=x"], says: "imagePullSecrets" },
  { name: "no enrollment", set: [], enrollment: false, says: "exactly one of enrollment.token and enrollment.existingSecret" },
  { name: "two enrollments", set: ["enrollment.token=a", "enrollment.existingSecret=b"], enrollment: false, says: "exactly one of enrollment.token and enrollment.existingSecret" },
  { name: "a release namespace the agent makes namespaces under", set: [], namespace: "telo-state", says: "is a name the agent makes namespaces under" },
  { name: "an app namespace", set: [], namespace: "telo-app-shop", says: "is a name the agent makes namespaces under" },
  { name: "a stage's namespace", set: [], namespace: "telo-stage-tools", says: 'the release namespace "telo-stage-tools" is a name the agent makes namespaces under (prefix "telo")' },
  { name: "mode gateway without a gateway", set: ["routing.mode=gateway"], says: "routing.mode gateway needs gateway.name" },
  { name: "an Ingress secret under a Gateway", set: ["routing.mode=gateway", "gateway.name=g", "routing.ingressTlsSecret=t"], says: "routing.ingressTlsSecret is for Ingress" },
  { name: "an issuer beside external certificates", set: ["certificates.external=true", "certificates.dns01Issuer=i"], says: "certificates.external means certificates are held outside Telo" },
  { name: "a Gateway to make with no class", set: ["gateway.create=true", "gateway.name=g"], says: "gateway.create needs gateway.name and gateway.className" },
  { name: "a limit the agent does not know", set: ["limits.cpuMillicores=1"], says: "cpuMillicores" },
  { name: "a scale to zero that is no limit", set: ["limits.scaleToZero=optional"], says: "limits.scaleToZero" },
  { name: "a range of activator ports", set: ["kubernetes.activatorPortRange=1-2"], says: "kubernetes" },
  { name: "an unknown mode", set: ["routing.mode=sometimes"], says: "routing.mode" },
  { name: "the old agent.resources", set: ["agent.resources.limits.cpu=1"], says: "top-level values now" },
  { name: "an upstream that is no Service address", set: ["controlPlane.upstream=https://cp.example.com:443"], says: "controlPlane.upstream" },
];

// Values telo-control-plane must refuse, beside a base domain and certificates of its agent's unless the refusal is of
// their absence.
const CONTROL_PLANE_REFUSALS = [
  { name: "no host at all", set: [], base: false, says: "the control plane answers at no host" },
  { name: "an agent with no base domain", set: ["controlPlane.host=cp.example.com"], base: false, says: "baseDomain is unset" },
  { name: "a Studio host with Studio off", set: ["studio.enabled=false", "studio.host=studio.example.com"], says: "studio.enabled is false" },
  { name: "a Studio host that is the control plane's", set: [`studio.host=telo.${BASE_DOMAIN}`], says: "the control plane's own host" },
  { name: "an IP address for the control plane", set: ["controlPlane.host=10.0.0.1"], says: "an IP address" },
  { name: "an IP address for Studio", set: ["studio.host=10.0.0.2"], says: "an IP address" },
  { name: "replicas on SQLite", set: ["replicas=2"], says: "replicas above 1 need" },
  { name: "replicas on file blobs", set: ["replicas=2", "database.existingSecret=d", "encryptionKey.existingSecret=k", "backups.url=s3://b", "backups.existingSecret=b"], says: "replicas above 1 need" },
  { name: "backups on S3 by the blobs' credentials", set: ["blobs.url=s3://b", "blobs.existingSecret=b", "backups.url=s3://b"], says: "backups.existingSecret is unset" },
  { name: "a database made and one named", set: ["database.cnpg.enabled=true", "database.existingSecret=d"], says: "unset one of them" },
  { name: "a database made and another's authority", set: ["database.cnpg.enabled=true", "database.existingCaSecret=c"], says: "unset one of them" },
  { name: "an authority of no database", set: ["database.existingCaSecret=c"], says: "database.existingSecret names none" },
  { name: "a Cluster name the operator does not take", release: "a".repeat(34), set: ["database.cnpg.enabled=true"], says: "the release name has at most 33" },
  { name: "a PostgreSQL image by its digest alone", set: [`database.cnpg.imageName=ghcr.io/cloudnative-pg/postgresql@sha256:${"2".repeat(64)}`], says: "database.cnpg.imageName" },
  { name: "a PostgreSQL image that names no version", set: ["database.cnpg.imageName=ghcr.io/cloudnative-pg/postgresql:latest"], says: "database.cnpg.imageName" },
  { name: "a database made of an old release's values", set: ["database.cnpg.enabled=true", "database.cnpg.imageName=null"], says: "--reset-then-reuse-values" },
  { name: "hosts nobody routes", base: false, set: ["controlPlane.host=cp.example.com", "agent.enabled=false"], says: "routing.mode=none where you route it yourself" },
  { name: "certificates alone without an agent", base: false, set: ["controlPlane.host=cp.example.com", "agent.enabled=false", "certificates.external=true"], says: "set gateway.name or routing.ingressClassName" },
  { name: "mode gateway without a gateway", set: ["routing.mode=gateway"], says: "routing.mode gateway needs gateway.name" },
  { name: "an Ingress secret under a Gateway", set: ["gateway.name=g", "routing.ingressTlsSecret=t"], says: "routing.ingressTlsSecret is for Ingress" },
  { name: "an issuer beside external certificates", set: ["routing.mode=ingress", "certificates.external=true", "certificates.dns01Issuer=i"], says: "certificates.external means certificates are held outside Telo" },
  { name: "a public host on Ingress with no certificate", set: ["controlPlane.host=cp.example.com", "routing.ingressClassName=nginx", "certificates.internalIssuer=i"], says: "cp.example.com is routed on Ingress and has no certificate: set certificates.http01Issuer or certificates.dns01Issuer" },
  { name: "a private host on Ingress with no certificate", set: ["agent.certificates.external=false", "agent.certificates.http01Issuer=i"], says: `telo.${BASE_DOMAIN} is routed on Ingress and has no certificate: set agent.certificates.internalIssuer` },
  { name: "a Studio host the agent's certificate is not for", set: ["agent.certificates.external=false", "agent.routing.ingressTlsSecret=t", "studio.host=studio.example.com"], says: "studio.example.com is routed on Ingress and has no certificate: set agent.certificates.http01Issuer" },
  { name: "an agent that updates itself", set: ["agent.update=automatic"], says: "`helm upgrade` moves the agent with its control plane" },
  { name: "a limit of its agent's that is none", set: ["agent.limits.scaleToZero=optional"], says: "limits.scaleToZero" },
  { name: "an enrollment token beside the chart's Secret", set: ["agent.enrollment.token=tet_x"], says: "enrollment.token" },
  { name: "the agent's own refusal: a release namespace it makes", set: [], namespace: "telo-state", says: "is a name the agent makes namespaces under" },
  { name: "a session agent file key nobody reads", set: ["sessionAgent.definition.portEnvv=PORT"], says: "portEnvv" },
  { name: "a session agent file without its port", set: ["sessionAgent.definition.name=assistant"], says: "port" },
  { name: "a kept cap below the running one", set: ["sessions.maxPerOwner=3", "sessions.maxKeptPerOwner=2"], says: "sessions.maxKeptPerOwner (2) is below sessions.maxPerOwner (3)" },
  { name: "terms with no body", set: ["terms.title=Terms"], says: "terms.title and terms.body are set together" },
  { name: "terms of whitespace", set: ["terms.title=Terms", "terms.body= "], says: "more than whitespace" },
  { name: "a value nobody defines", set: ["studio.url=https://studio.example.com"], says: "studio" },
];

// ---------------------------------------------------------------------------------------------
// Rendering, and everything read off it.

// An image loaded into the nodes is never pulled; one a registry names (`<registry>/<repository>`) is, once.
const imageValues = (repository = "telo-agent", tag = "e2e") => ({ repository, tag, pullPolicy: repository.includes("/") ? "IfNotPresent" : "Never" });
const renderEnv = {
  image: imageValues(),
  controlPlaneImage: imageValues("telo-control-plane"),
  enrollmentSecret: "telo-agent-enrollment",
  token: "tet_render",
  runtimeImage: "kind-registry:5000/telo:e2e",
};
/** What the agent's Deployment, ConfigMap, Role and NetworkPolicy are named: its account keeps the release's name. */
const agentNameOf = (release) => (/(^|-)agent$/.test(release) ? release : `${release}-agent`);
const chartOf = (configuration) => CHARTS[configuration.chart ?? "agent"];

// Rendering needs no cluster: an empty kubeconfig keeps the machine's own out of it (a context's namespace
// would otherwise win over --namespace).
const offline = { ...process.env, KUBECONFIG: "/dev/null" };

function helm(args) {
  return run("helm", args, { stdio: ["pipe", "pipe", "pipe"], env: offline });
}

/** telo-control-plane carries telo-agent of this tree: vendored once, with no network (`file://`). */
function vendorAgentChart() {
  once("vendored", () => helm(["dependency", "update", "--skip-refresh", CONTROL_PLANE_CHART]));
}

function renderConfiguration(configuration, env = renderEnv) {
  const valuesFile = join(work, `${configuration.name}.json`);
  writeFileSync(valuesFile, JSON.stringify(configuration.values(env), null, 2));
  if (configuration.chart === "control-plane") vendorAgentChart();
  const args = [chartOf(configuration), "-f", valuesFile, "--namespace", configuration.release];
  helm(["lint", ...args]);
  const rendered = helm(["template", configuration.release, ...args, "--kube-version", KUBE_VERSION]);
  // Flux's post-render refuses a repeated mapping key, which `helm install` accepts.
  const documents = parseAllDocuments(rendered);
  const errors = documents.flatMap((document) => document.errors);
  if (errors.length > 0) {
    throw new Error(`${configuration.name}: the chart renders YAML Flux's post-render refuses:\n${errors.map((error) => `  ${error.code}: ${error.message}`).join("\n")}`);
  }
  return documents.map((document) => document.toJS()).filter(Boolean);
}

const FORBIDDEN_VERBS = ["bind", "escalate", "impersonate"];
const FORBIDDEN_RESOURCES = ["pods/exec", "pods/attach", "pods/portforward", "serviceaccounts/token"];

/** What the chart promises of its rights, read off the render. */
function assertRights(configuration, objects) {
  const release = configuration.release;
  const problems = [];
  const role = objects.find((object) => object.kind === "ClusterRole" && object.metadata.name === `${release}-namespace`);
  if (!role) problems.push(`no ClusterRole ${release}-namespace`);
  // What gives an application rights in its own namespace, held to objects named `app` there by the confinement.
  const written = ["get", "list", "watch", "create", "patch", "delete"];
  const rbac = "rbac.authorization.k8s.io";
  const grants = [
    { apiGroups: [""], resources: ["serviceaccounts"], verbs: written },
    { apiGroups: [rbac], resources: ["roles", "rolebindings"], verbs: written },
    { apiGroups: [rbac], resources: ["roles"], verbs: ["escalate", "bind"], resourceNames: ["app"] },
  ];
  const grant = (rule) => grants.some((of) => JSON.stringify(of) === JSON.stringify(rule));
  if ((role?.rules ?? []).filter(grant).length !== grants.length) problems.push(`${release}-namespace does not hold what namespace access takes`);
  for (const rule of (role?.rules ?? []).filter((rule) => !grant(rule))) {
    if (rule.verbs.some((verb) => FORBIDDEN_VERBS.includes(verb) || verb === "*")) problems.push(`${release}-namespace holds ${rule.verbs} on ${rule.resources}`);
    if (rule.resources.some((resource) => FORBIDDEN_RESOURCES.includes(resource) || resource === "*")) problems.push(`${release}-namespace reaches ${rule.resources}`);
    if (rule.resources.some((resource) => ["serviceaccounts", "roles", "rolebindings"].includes(resource))) problems.push(`${release}-namespace holds ${rule.verbs} on ${rule.resources} beside what namespace access takes`);
  }
  for (const object of objects) {
    const bound = ["ClusterRoleBinding", "RoleBinding"].includes(object.kind) && object.roleRef.name === `${release}-namespace`;
    if (bound) problems.push(`${object.kind} ${object.metadata.name} binds ${release}-namespace: only the agent does`);
  }
  const bind = objects.find((object) => object.kind === "ClusterRole" && object.metadata.name === `${release}-cluster`)?.rules.find((rule) => rule.verbs.includes("bind"));
  if (JSON.stringify(bind?.resourceNames) !== JSON.stringify([`${release}-namespace`])) problems.push(`${release}-cluster binds more than ${release}-namespace`);
  const across = objects.find((object) => object.kind === "ClusterRole" && object.metadata.name === `${release}-cluster`)?.rules ?? [];
  const read = across.filter((rule) => rule.resources.includes("endpointslices"));
  if (JSON.stringify(read) !== JSON.stringify([{ apiGroups: ["discovery.k8s.io"], resources: ["endpointslices"], verbs: ["get"], resourceNames: ["kubernetes"] }])) problems.push(`${release}-cluster holds ${JSON.stringify(read)} on endpointslices: only get of kubernetes`);
  if (across.some((rule) => rule.resources.some((resource) => ["serviceaccounts", "roles"].includes(resource)))) problems.push(`${release}-cluster gives rights outside the namespaces the agent binds itself in`);
  const deployment = objects.find((object) => object.kind === "Deployment" && object.metadata.name === agentNameOf(release));
  const annotations = deployment?.spec.template.metadata.annotations ?? {};
  if (!annotations["deploy.telo.run/image"] || !annotations["deploy.telo.run/release"]) problems.push("the pod template names no image and release");
  if (deployment?.spec.template.spec.containers[0].name !== "agent") problems.push("the container is not named agent");
  if (deployment?.spec.template.metadata.labels["deploy.telo.run/role"] !== "agent") problems.push("the pod has no role label");
  const relay = objects.find((object) => object.kind === "NetworkPolicy" && object.metadata.name === agentNameOf(release));
  const install = "deploy.telo.run/install";
  if (deployment?.spec.template.metadata.labels[install] !== release) problems.push("the pod does not carry the install label");
  if (relay?.spec.podSelector.matchLabels[install] !== release) problems.push("the relay's policy does not select this install's pod alone");
  const [relayRule, activatorRule, ...otherRules] = relay?.spec.ingress ?? [];
  if (otherRules.length > 0) problems.push("the agent's pod is reached by more than the relay's and the activator's sources");
  if (relayRule?.ports.map((port) => port.port).join() !== "8443") problems.push(`the relay's sources reach ports ${JSON.stringify(relayRule?.ports)}`);
  const sources = relayRule?.from ?? [];
  if (sources.some((peer) => peer.namespaceSelector.matchLabels[install] !== release)) problems.push("the relay admits a namespace of another install");
  const peers = sources.map((peer) => `${Object.values(peer.namespaceSelector.matchLabels).filter((value) => value !== release).join()}/${peer.podSelector.matchLabels["deploy.telo.run/role"]}`);
  const admitted = peers.length === 3 && /-closures\/preparation$/.test(peers[0]) && peers[1] === "environment/copy" && peers[2] === "session/session-slot";
  if (!admitted) problems.push(`the relay admits ${peers.join(", ")}: only preparation, copy and session slot pods`);
  problems.push(...activatorProblems(configuration, objects, activatorRule));
  const slices = role?.rules.find((rule) => rule.resources.includes("endpointslices"));
  if (JSON.stringify(slices) !== JSON.stringify({ apiGroups: ["discovery.k8s.io"], resources: ["endpointslices"], verbs: ["get", "list", "watch", "create", "patch", "delete"] })) problems.push(`${release}-namespace holds ${slices?.verbs ?? "nothing"} on endpointslices`);
  const policy = objects.find((object) => object.kind === "ValidatingAdmissionPolicy");
  const sliceRule = policy?.spec.validations.find((validation) => validation.expression.includes("request.kind.kind != 'EndpointSlice'"))?.expression ?? "";
  if (!sliceRule.includes("object.metadata.name == 'app-activator'") || !sliceRule.includes("size(object.endpoints) <= 1") || !sliceRule.includes(`endpoint.targetRef.namespace == '${release}'`)) problems.push("the confinement does not hold an application's slices to app-activator and one pod of the release namespace");
  if (!sliceRule.includes("object.metadata.name == object.metadata.labels['kubernetes.io/service-name'] + '-activator'") || !sliceRule.includes("-stage-')")) problems.push("the confinement does not hold the slices of a stage's namespace to one beside an application's Service");
  if (policy?.spec.failurePolicy !== "Fail" || objects.find((object) => object.kind === "ValidatingAdmissionPolicyBinding")?.spec.validationActions?.join() !== "Deny") problems.push("the confinement does not deny and fail closed");
  const namespacesRule = policy?.spec.matchConstraints.resourceRules.find((rule) => rule.resources.includes("namespaces"));
  if (!namespacesRule?.operations.includes("DELETE")) problems.push("the confinement does not judge the deletion of a namespace");
  const routed = (kind) => policy?.spec.matchConstraints.resourceRules.find((rule) => rule.resources.includes(kind));
  // codeql[js/incomplete-url-substring-sanitization] apiGroups is an array of API group names compared whole, not a URL.
  const everyRoute = policy?.spec.matchConstraints.resourceRules.find((rule) => rule.apiGroups.includes("gateway.networking.k8s.io"));
  if (everyRoute?.resources.join() !== "*" || everyRoute.operations.join() !== "CREATE,UPDATE,DELETE") problems.push("the confinement does not judge every object of the Gateway API");
  for (const kind of ["ingresses", "networkpolicies"]) {
    if (!["CREATE", "UPDATE", "DELETE"].every((operation) => routed(kind)?.operations.includes(operation))) problems.push(`the confinement does not judge the creation, change and deletion of ${kind}`);
  }
  for (const kind of ["persistentvolumeclaims", "services", "endpoints", "endpointslices"]) {
    if (!["CREATE", "UPDATE", "DELETE"].every((operation) => routed(kind)?.operations.includes(operation))) problems.push(`the confinement does not judge the creation, change and deletion of ${kind}`);
  }
  for (const kind of ["namespaces/status", "namespaces/finalize", "persistentvolumeclaims/status", "services/status", "pods/status", "ingresses/status", "deployments/status", "deployments/scale"]) {
    if (!routed(kind)?.operations.includes("UPDATE")) problems.push(`the confinement does not judge ${kind}`);
  }
  // codeql[js/incomplete-url-substring-sanitization] apiGroups is an array of API group names compared whole, not a URL.
  const statuses = policy?.spec.matchConstraints.resourceRules.find((rule) => rule.apiGroups.includes("gateway.networking.k8s.io") && rule.resources.includes("*/status"));
  if (!statuses?.operations.includes("UPDATE")) problems.push("the confinement does not judge the status of the Gateway API's objects");
  const prefix = (configuration.chart === "control-plane" ? configuration.values(renderEnv).agent : configuration.values(renderEnv))?.namespacePrefix ?? "telo";
  const judges = policy?.spec.matchConditions.map((condition) => condition.expression).join(" ") ?? "";
  for (const rule of [(text) => text.includes("request.kind.kind != 'Namespace' || request.operation == 'DELETE'"), (text) => text.includes("request.kind.kind != 'Namespace' || request.operation != 'DELETE'"), (text) => text.includes("object.metadata.name == 'agent'")]) {
    if (!policy?.spec.validations.some(({ expression }) => rule(expression) && expression.includes(`startsWith('${prefix}-stage-')`))) problems.push(`the confinement does not admit a stage's namespace wherever it admits an application's own: ${rule}`);
  }
  if (!judges.includes(`'system:serviceaccount:${release}:${release}'`) || !judges.includes(`startsWith('system:serviceaccount:${prefix}-app-')`) || !judges.includes("endsWith(':app')")) problems.push("the confinement does not judge both the agent's account and an application's");
  // One of those controllers binds a claim by an update of its volumeName, which the claim's rule refuses.
  if (!judges.includes("request.kind.kind == 'PersistentVolumeClaim' && request.operation == 'CREATE'")) problems.push("the confinement judges what Kubernetes' controllers change of a claim");
  const ofAccount = policy?.spec.validations.filter((validation) => validation.expression.startsWith("!variables.byApplication ||")).map((validation) => validation.expression) ?? [];
  for (const text of ["'RoleBinding'", "'EndpointSlice'", "'Ingress'", "'Namespace'", "'deploy.telo.run/machine'", "'ExternalName'", "loadBalancerIP", "object.spec.egress"]) {
    if (!ofAccount.some((expression) => expression.includes(text))) problems.push(`the confinement of an application's account says nothing of ${text}`);
  }
  for (const kind of ["serviceaccounts", "roles", "rolebindings"]) {
    if (!["CREATE", "UPDATE", "DELETE"].every((operation) => routed(kind)?.operations.includes(operation))) problems.push(`the confinement does not judge the creation, change and deletion of ${kind}`);
  }
  const ofApplication = policy?.spec.variables.find((variable) => variable.name === "ofApplication")?.expression ?? "";
  if (!ofApplication.includes("it.metadata.name == 'app'") || !ofApplication.includes("-app-')") || ofApplication.includes("-stage-") || !ofApplication.includes("oldObject") || !ofApplication.includes("namespaceObject.metadata.labels['deploy.telo.run/install']")) problems.push("the confinement does not hold what gives rights to objects named app in an application's namespace of this install");
  const judged = policy?.spec.validations.map((validation) => validation.expression) ?? [];
  if (!judged.some((expression) => expression.includes("variables.ofApplication") && expression.includes("['ServiceAccount', 'Role', 'RoleBinding']"))) problems.push("the confinement does not judge what gives rights");
  if (!judged.some((expression) => expression.includes("object.roleRef.kind == 'Role'") && expression.includes("object.roleRef.name == 'app'") && expression.includes("object.subjects[0].namespace == object.metadata.namespace"))) problems.push("the confinement does not hold the RoleBinding app to the Role and the account app of its namespace");
  const routeRule = policy?.spec.validations.find((validation) => validation.expression.includes("['Ingress', 'HTTPRoute']"))?.expression.replace(/\s+/g, " ") ?? "";
  const earlierRoute = "request.operation == 'DELETE' && oldObject.metadata.name.startsWith('control-plane-') && has(oldObject.metadata.labels) && 'deploy.telo.run/scope' in oldObject.metadata.labels && oldObject.metadata.labels['deploy.telo.run/scope'] == 'control-plane'";
  if (routeRule !== `!(request.kind.kind in ['Ingress', 'HTTPRoute']) || request.namespace != '${release}' || ( ${earlierRoute})`) problems.push("the confinement admits more of the release namespace's routes than deleting one an earlier agent made");
  const own = objects.find((object) => object.kind === "Role" && object.metadata.name === agentNameOf(release))?.rules ?? [];
  for (const [resource, verbs] of [["ingresses", "list,delete"], ["httproutes", "list,delete"], ["deployments", "get,watch,patch"]]) {
    const held = own.filter((rule) => rule.resources.includes(resource)).map((rule) => rule.verbs.join()).join(" ");
    if (held !== verbs) problems.push(`Role ${agentNameOf(release)} holds ${held || "nothing"} on ${resource}, not ${verbs}`);
  }
  const moved = own.find((rule) => rule.resources.includes("deployments"))?.resourceNames;
  const judgedOf = policy?.spec.matchConstraints.resourceRules.find((rule) => rule.resources.includes("deployments"))?.resourceNames;
  if (moved?.join() !== agentNameOf(release) || judgedOf?.join() !== agentNameOf(release)) problems.push(`the agent may change Deployment ${moved}, and the confinement judges ${judgedOf}`);
  const binding = objects.find((object) => object.kind === "RoleBinding" && object.metadata.name === agentNameOf(release));
  if (binding?.roleRef.name !== agentNameOf(release) || binding.subjects.map((subject) => subject.name).join() !== release || deployment?.spec.template.spec.serviceAccountName !== release) problems.push(`the agent does not run as the account ${release}, or its Role is not bound to it`);
  const settings = deployment?.spec.template.spec.volumes.find((volume) => volume.name === "config")?.configMap.name;
  if (!objects.some((object) => object.kind === "ConfigMap" && object.metadata.name === settings)) problems.push(`the pod reads ConfigMap ${settings}, which the chart does not make`);
  const agentContainer = deployment?.spec.template.spec.containers[0];
  const hardened = agentContainer?.securityContext;
  const podSecurity = deployment?.spec.template.spec.securityContext;
  if (!podSecurity?.runAsNonRoot || !(podSecurity.runAsUser > 0) || !hardened?.readOnlyRootFilesystem || hardened.allowPrivilegeEscalation !== false || hardened.capabilities?.drop?.join() !== "ALL" || podSecurity.seccompProfile?.type !== "RuntimeDefault") problems.push("the agent's pod does not run as a non-root user with a read-only root, no capability and no escalation");
  const relayService = objects.find((object) => object.kind === "Service" && object.metadata.name === `${release}-relay`);
  if (relayService?.spec.selector) problems.push(`Service ${release}-relay selects pods: a waiting agent would be sent the relay`);
  if (objects.some((object) => object.kind === "EndpointSlice")) problems.push("the chart renders an EndpointSlice: the agent makes and owns the relay's, and Helm would conflict with it");
  if (problems.length > 0) throw new Error(`${configuration.name}: ${problems.join("; ")}`);
}

/** What is wrong with who reaches the activator: the sources of an application's own routed ports, at the ports the agent is told, and the limit it is told. */
function activatorProblems(configuration, objects, rule) {
  const problems = [];
  const given = configuration.values(renderEnv);
  const values = configuration.chart === "control-plane" ? given.agent ?? {} : given;
  const rendered = objects.filter((object) => object.kind === "ConfigMap").map((object) => object.data?.["config.yaml"]).find(Boolean);
  const config = rendered ? parse(rendered) : {};
  if (config.kubernetes?.stageNamespaces !== true) problems.push(`the agent is told kubernetes.stageNamespaces ${config.kubernetes?.stageNamespaces}, and the confinement admits stages' namespaces`);
  const [first, last] = (config.kubernetes?.activatorPortRange ?? "").split("-").map(Number);
  if (JSON.stringify(rule?.ports) !== JSON.stringify([{ port: first, endPort: last, protocol: "TCP" }]) || !(first < last)) problems.push(`the activator listens at ${config.kubernetes?.activatorPortRange}, and the NetworkPolicy admits ${JSON.stringify(rule?.ports)}`);
  // An offering's claimants are admitted by the agent, at ports of either range: what the chart lets it write.
  const [least, most] = (config.kubernetes?.claimantPortRange ?? "").split("-").map(Number);
  if (!(least < most) || (least <= last && first <= most)) problems.push(`claimants reach the activator at ${config.kubernetes?.claimantPortRange}, which is no range apart from ${config.kubernetes?.activatorPortRange}`);
  const policies = objects.find((object) => object.kind === "Role" && object.metadata.name === agentNameOf(configuration.release))?.rules.filter((of) => of.resources.includes("networkpolicies"));
  if (JSON.stringify(policies) !== JSON.stringify([{ apiGroups: ["networking.k8s.io"], resources: ["networkpolicies"], verbs: ["get", "list", "watch", "create", "patch", "delete"] }])) problems.push(`Role ${agentNameOf(configuration.release)} holds ${JSON.stringify(policies)} on networkpolicies`);
  const confinement = objects.find((object) => object.kind === "ValidatingAdmissionPolicy")?.spec;
  const held = confinement?.validations.find((validation) => validation.expression.includes("request.kind.kind != 'NetworkPolicy' || request.namespace != '"))?.expression ?? "";
  const wanted = [`startsWith('${configuration.release}-offering-')`, "matches('^[0-9a-f]{16}$')", `ownerReferences[0].name == '${configuration.release}-relay'`, "!has(peer.ipBlock) && has(peer.namespaceSelector)", "size(rule.from) > 0", "-stage-')", "size(peer.podSelector.matchLabels) == 2", "peer.podSelector.matchLabels['deploy.telo.run/workload'] == 'app'", "'deploy.telo.run/app-label' in peer.podSelector.matchLabels", "!has(port.endPort)", `port.port >= ${first} && port.port <= ${last}`, `port.port >= ${least} && port.port <= ${most}`];
  const missing = wanted.filter((text) => !held.includes(text));
  if (missing.length > 0) problems.push(`the confinement does not hold the release namespace's NetworkPolicies to an offering's: it says nothing of ${missing.join(", ")}`);
  const gateway = values.routing?.mode === "gateway" || (values.gateway?.name && (values.routing?.mode ?? "auto") === "auto");
  const planes = gateway ? values.gateway.dataPlaneNamespaces ?? [] : [];
  const layer = planes.length > 0
    ? planes.map((name) => ({ namespaceSelector: { matchLabels: { "kubernetes.io/metadata.name": name } } }))
    : [{ namespaceSelector: { matchExpressions: [{ key: "deploy.telo.run/role", operator: "NotIn", values: ["environment", "session", "check", "state", "closures", "edge"] }] } }];
  const edge = { namespaceSelector: { matchLabels: { "kubernetes.io/metadata.name": `${values.namespacePrefix ?? "telo"}-edge`, "deploy.telo.run/install": configuration.release } } };
  if (JSON.stringify(rule?.from) !== JSON.stringify([...layer, edge])) problems.push(`the activator is reached from ${JSON.stringify(rule?.from)}: only the routing layer and the agent's edge`);
  if (config.limits?.scaleToZero !== values.limits?.scaleToZero) problems.push(`the agent is told limits.scaleToZero ${config.limits?.scaleToZero}, not ${values.limits?.scaleToZero}`);
  return problems;
}

/** What telo-control-plane promises of its rights and its reach, read off the render. */
function assertControlPlaneRights(configuration, objects) {
  const name = `${configuration.release}-control-plane`;
  const values = configuration.values(renderEnv);
  const agent = values.agent?.enabled !== false;
  const cnpg = Boolean(values.database?.cnpg?.enabled);
  const postgres = cnpg || Boolean(values.database?.existingSecret);
  const keepsKey = postgres && !values.encryptionKey?.existingSecret;
  const problems = [];
  const named = (kind, of) => objects.find((object) => object.kind === kind && object.metadata.name === of);
  const isKept = (object) => object?.metadata.annotations?.["helm.sh/resource-policy"] === "keep" && object.metadata.annotations["argocd.argoproj.io/sync-options"] === "Prune=false,Delete=false";
  const account = named("ServiceAccount", name);
  if (account?.automountServiceAccountToken !== false) problems.push(`ServiceAccount ${name} mounts its token in every container`);
  const secrets = [...(agent ? [`${configuration.release}-enrollment`] : []), ...(keepsKey ? [`${name}-encryption-key`] : [])];
  const only = secrets.length > 0 ? [{ apiGroups: [""], resources: ["secrets"], verbs: ["get", "update"], resourceNames: secrets }] : undefined;
  if (!isDeepStrictEqual(named("Role", name)?.rules, only)) problems.push(`Role ${name} is not to get and update ${secrets.join(" and ") || "anything"} alone: ${JSON.stringify(named("Role", name)?.rules)}`);
  if (Boolean(named("RoleBinding", name)) !== secrets.length > 0) problems.push(`Role ${name} is not bound where it is made`);
  if (objects.some((object) => ["ClusterRole", "ClusterRoleBinding"].includes(object.kind) && object.metadata.name.startsWith(name))) problems.push(`${name} holds rights across the cluster`);
  // Helm writes no secret of the control plane's: each is filled in the cluster.
  for (const secret of objects.filter((object) => object.kind === "Secret")) {
    if (secret.data || secret.stringData) problems.push(`Secret ${secret.metadata.name} is rendered with a value`);
  }
  if (Boolean(named("Secret", `${name}-encryption-key`)) !== keepsKey || (keepsKey && !isKept(named("Secret", `${name}-encryption-key`)))) problems.push("the Secret of the encryption key is not made and kept exactly where the chart keeps the key");
  const deployment = named("Deployment", name);
  const pod = deployment?.spec.template.spec;
  const containers = pod?.containers ?? [];
  const initContainers = pod?.initContainers ?? [];
  const ran = containers.map((container) => container.name);
  const wanted = agent ? ["control-plane", "relay", "enrollment"] : ["control-plane"];
  if (!isDeepStrictEqual(ran, wanted)) problems.push(`the pod runs ${ran.join(", ")}, not ${wanted.join(", ")}`);
  if (!isDeepStrictEqual(initContainers.map((container) => container.args), keepsKey ? [["encryption-key-secret", "--file", `${STATE_DIR}/secrets/encryption-key`, "--secret", `${name}-encryption-key`]] : [])) problems.push("the encryption key is not kept by one init container exactly where the chart keeps it");
  const mounts = (container, volume) => (container.volumeMounts ?? []).filter((mount) => mount.name === volume);
  const identified = [...containers, ...initContainers].filter((container) => mounts(container, "account").length > 0).map((container) => container.name);
  if (!isDeepStrictEqual(identified, [...(agent ? ["enrollment"] : []), ...(keepsKey ? ["encryption-key"] : [])])) problems.push(`the account's token reaches ${identified.join(", ") || "no container"}`);
  for (const container of [...containers, ...initContainers]) {
    for (const mount of container.volumeMounts) {
      if (!pod.volumes.some((volume) => volume.name === mount.name)) problems.push(`container ${container.name} mounts ${mount.name}, which the pod has not`);
    }
  }
  // Each of the two programs is told of the store alike: the URL, what its certificate is held to, and the key.
  const cluster = `${name}-db`;
  const url = cnpg ? { name: `${cluster}-app`, key: "uri" } : postgres ? { name: values.database.existingSecret, key: values.database.existingSecretKey ?? "url" } : undefined;
  const authority = cnpg ? { name: `${cluster}-ca`, key: "ca.crt" } : values.database?.existingCaSecret ? { name: values.database.existingCaSecret, key: values.database.existingCaSecretKey ?? "ca.crt" } : undefined;
  const key = keepsKey ? { name: `${name}-encryption-key`, key: "key" } : values.encryptionKey?.existingSecret ? { name: values.encryptionKey.existingSecret, key: values.encryptionKey.existingSecretKey ?? "key" } : undefined;
  const held = pod?.volumes.find((volume) => volume.name === "database-ca")?.secret;
  if (!isDeepStrictEqual(held, authority && { secretName: authority.name, items: [{ key: authority.key, path: "ca.crt" }] })) problems.push(`the database's authority is mounted from ${JSON.stringify(held)}`);
  for (const container of containers.filter((container) => container.name !== "enrollment")) {
    const env = (variable) => container.env.find((entry) => entry.name === `TELO_CONTROL_PLANE_${variable}`);
    if (!isDeepStrictEqual(env("DATABASE_URL")?.valueFrom.secretKeyRef, url)) problems.push(`container ${container.name} reads the store's URL from ${JSON.stringify(env("DATABASE_URL"))}`);
    if (!isDeepStrictEqual(env("ENCRYPTION_KEY")?.valueFrom.secretKeyRef, key)) problems.push(`container ${container.name} reads the key from ${JSON.stringify(env("ENCRYPTION_KEY"))}`);
    // The blobs' credentials are never the relay's, and the backups' never stand in for them.
    const given = (container.envFrom ?? []).filter((source) => source.prefix !== "TELO_CONTROL_PLANE_SESSION_AGENT_SECRET_").map((source) => `${source.prefix ?? ""}<${source.secretRef.name}`);
    const wanted = [...(values.blobs?.existingSecret && container.name !== "relay" ? [`<${values.blobs.existingSecret}`] : []), ...(values.backups?.existingSecret ? [`TELO_CONTROL_PLANE_BACKUP_<${values.backups.existingSecret}`] : [])];
    if (!isDeepStrictEqual(given, wanted)) problems.push(`container ${container.name} is given the credentials ${given.join()}, not ${wanted.join()}`);
    const [mount, ...others] = mounts(container, "database-ca");
    if (env("DATABASE_CA_FILE")?.value !== (authority && `${mount?.mountPath}/ca.crt`) || others.length > 0 || mount?.subPath) problems.push(`container ${container.name} is not given the database's authority as a directory it is told of`);
    if (container.name === "relay" && (container.startupProbe ?? container.livenessProbe ?? container.readinessProbe)) problems.push("the share relay is probed, and may wait 10 minutes for its store");
  }
  const startup = containers.find((container) => container.name === "control-plane")?.startupProbe;
  if (!(startup?.periodSeconds * startup?.failureThreshold > 300)) problems.push("the control plane is ended before its wait for a PostgreSQL is over");
  problems.push(...databaseProblems(values, objects, cluster, isKept));
  const claim = named("PersistentVolumeClaim", `${name}-state`);
  const fileBacked = !postgres || !values.blobs?.url?.startsWith("s3://") || !values.backups?.url?.startsWith("s3://");
  if (fileBacked !== Boolean(claim)) problems.push(`the state claim is ${claim ? "made" : "not made"} where the store, blobs or backups are ${fileBacked ? "" : "not "}in files`);
  // A replica that closes its listener while the routing layer still leads to it answers 503 in every rollout.
  const lingers = containers.find((container) => container.name === "control-plane")?.lifecycle?.preStop?.sleep?.seconds;
  if (lingers !== (fileBacked ? undefined : 5)) problems.push(`a stopping control plane goes on serving for ${lingers} seconds`);
  if (claim && !isKept(claim)) problems.push("the state claim is not kept by an uninstall and by Argo CD");
  if (deployment?.spec.strategy.type !== (fileBacked ? "Recreate" : "RollingUpdate")) problems.push(`the strategy is ${deployment?.spec.strategy.type}`);
  const policy = named("NetworkPolicy", name);
  const ports = (policy?.spec.ingress ?? []).map((rule) => rule.ports.map((port) => port.port).join()).join(" ");
  if (ports !== (agent ? "8080 8095" : "8080")) problems.push(`the NetworkPolicy admits ports ${ports}`);
  const routers = policy?.spec.ingress?.[1]?.from?.[0]?.podSelector?.matchLabels?.["deploy.telo.run/role"];
  if (agent && routers !== "router") problems.push("the share relay is reached by pods other than the session routers");
  const prefix = values.agent?.namespacePrefix ?? "telo";
  const relayFrom = policy?.spec.ingress?.[1]?.from?.[0]?.namespaceSelector?.matchLabels?.["kubernetes.io/metadata.name"];
  if (agent && relayFrom !== `${prefix}-edge`) problems.push(`the share relay is reached from ${relayFrom ?? "every namespace"}, not ${prefix}-edge alone`);
  const install = "deploy.telo.run/install";
  const sourceAgent = policy?.spec.ingress?.[0]?.from?.find((peer) => peer.podSelector?.matchLabels?.["deploy.telo.run/role"] === "agent");
  if (sourceAgent?.podSelector.matchLabels[install] !== configuration.release) problems.push("the NetworkPolicy admits an agent pod of another install");
  const relaySource = policy?.spec.ingress?.[1]?.from?.[0]?.namespaceSelector?.matchLabels?.[install];
  if (agent && relaySource !== configuration.release) problems.push("the NetworkPolicy admits an edge namespace of another install to the share relay");
  const containerNamed = (container) => containers.find((candidate) => candidate.name === container);
  const called = containerNamed("control-plane")?.env?.find((entry) => entry.name === "TELO_CONTROL_PLANE_NAME")?.value;
  if (called !== values.name) problems.push(`the control plane is named ${called ?? "nothing"}, not ${values.name ?? "nothing"}`);
  const relayEnv = JSON.stringify(containerNamed("relay") ?? {});
  if (agent && (relayEnv.includes("SESSION_AGENT_SECRET") || (relayEnv.includes(values.sessionAgent?.existingSecret ?? "\u0000")))) problems.push("the share relay is given the session agent's secrets");
  for (const container of [containerNamed("enrollment"), ...initContainers].filter(Boolean)) {
    if (container.imagePullPolicy !== (values.agent?.image?.pullPolicy ?? "IfNotPresent") || !container.image.startsWith(`${values.agent?.image?.repository ?? "docker.io/telorun/telo-agent"}:`)) problems.push(`container ${container.name} runs ${container.image} pulled ${container.imagePullPolicy}, not the agent's image by its policy`);
  }
  const pulls = (pod?.imagePullSecrets ?? []).map((pull) => pull.name).sort().join();
  const wantedPulls = [...new Set([...(values.image?.pullSecrets ?? []), ...(agent || keepsKey ? values.agent?.image?.pullSecrets ?? [] : [])])].sort().join();
  if (pulls !== wantedPulls) problems.push(`the pod pulls with ${pulls || "no secret"}, not ${wantedPulls || "none"}`);
  for (const container of [...containers, ...initContainers]) {
    const hardened = container.securityContext;
    if (hardened?.readOnlyRootFilesystem !== true || hardened.allowPrivilegeEscalation !== false || hardened.capabilities?.drop?.join() !== "ALL") problems.push(`container ${container.name} is not read-only, without escalation and without capabilities`);
  }
  if (!pod?.securityContext?.runAsNonRoot || pod.securityContext.seccompProfile?.type !== "RuntimeDefault") problems.push("the pod does not run as non-root under the default seccomp profile");
  const routes = objects.filter((object) => ["Ingress", "HTTPRoute"].includes(object.kind));
  const wantedRoutes = configuration.expect.hosts.map((of, index) => routeOf(configuration.release, `${name}${index === 0 ? "" : "-studio"}`, name, of));
  if (!isDeepStrictEqual(routes.map(({ kind, metadata: { name: called, namespace, annotations }, spec }) => ({ kind, name: called, namespace, annotations, spec })), wantedRoutes)) problems.push(`the control plane's hosts are routed by\n${JSON.stringify(routes, null, 1)}\nnot\n${JSON.stringify(wantedRoutes, null, 1)}`);
  // An earlier agent's are known by this label: one of the chart's would be taken for one, whatever the release is named.
  if (routes.some((route) => "deploy.telo.run/scope" in route.metadata.labels)) problems.push("a route of the chart's is labelled as an earlier agent's");
  if (problems.length > 0) throw new Error(`${configuration.name}: ${problems.join("; ")}`);
}

/** What is wrong with the database the chart makes, or with there being one. */
function databaseProblems(values, objects, name, isKept) {
  const cnpg = values.database?.cnpg ?? {};
  const made = objects.find((object) => object.apiVersion === "postgresql.cnpg.io/v1" && object.kind === "Cluster");
  const policy = objects.find((object) => object.kind === "NetworkPolicy" && object.metadata.name === name);
  if (!cnpg.enabled) return made || policy ? ["a database is made that no value asks for"] : [];
  const problems = [];
  if (made?.metadata.name !== name || !isKept(made)) problems.push(`the database is ${made?.metadata.name}, or is not kept by an uninstall and by Argo CD`);
  const defaults = parse(readFileSync(join(CONTROL_PLANE_CHART, "values.yaml"), "utf8")).database.cnpg;
  const instances = cnpg.instances ?? defaults.instances;
  const { nodeSelector, tolerations } = values;
  const wanted = {
    instances,
    ...(instances === 1 ? { enablePDB: false } : {}),
    imageName: cnpg.imageName ?? defaults.imageName,
    ...(values.image?.pullSecrets ? { imagePullSecrets: values.image.pullSecrets.map((secret) => ({ name: secret })) } : {}),
    storage: { ...{ size: defaults.storage.size }, ...cnpg.storage },
    ...(cnpg.resources ? { resources: cnpg.resources } : {}),
    ...(nodeSelector || tolerations ? { affinity: { nodeSelector, tolerations } } : {}),
  };
  if (!isDeepStrictEqual(made?.spec, wanted)) problems.push(`the database is ${JSON.stringify(made?.spec)}, not ${JSON.stringify(wanted)}`);
  const reached = { podSelector: { matchLabels: { "cnpg.io/cluster": name } }, policyTypes: ["Ingress"], ingress: [{ from: [{ namespaceSelector: { matchExpressions: [{ key: "deploy.telo.run/role", operator: "DoesNotExist" }] } }] }] };
  if (!isDeepStrictEqual(policy?.spec, reached)) problems.push("the database is reached from a namespace of the agent's");
  return problems;
}

/** The Secret an issuer's certificate of `host` is in: the name an earlier agent's Ingress gave it, or cert-manager would issue it again. */
const issuedSecretOf = (host) => `tls-${createHash("sha256").update(host).digest("hex").slice(0, 12)}`;

/** The route object of one host, led to the control plane's Service: on the Gateway `<namespace>/<name>`, or an Ingress with the certificate of `issuer` or `secret`. */
function routeOf(namespace, name, service, { host, gateway, class: ingressClassName, issuer, secret }) {
  if (gateway) {
    const [of, called] = gateway.split("/");
    return {
      kind: "HTTPRoute", name, namespace, annotations: undefined,
      spec: {
        parentRefs: [{ group: "gateway.networking.k8s.io", kind: "Gateway", name: called, namespace: of }],
        hostnames: [host],
        rules: [{ matches: [{ path: { type: "PathPrefix", value: "/" } }], backendRefs: [{ name: service, port: 80 }] }],
      },
    };
  }
  const secretName = issuer ? issuedSecretOf(host) : secret;
  return {
    kind: "Ingress", name, namespace,
    // ingress-nginx refuses a second Ingress of a host and path without the first of them.
    annotations: { "nginx.ingress.kubernetes.io/canary": "false", ...(issuer ? { "cert-manager.io/cluster-issuer": issuer } : {}) },
    spec: {
      ...(ingressClassName ? { ingressClassName } : {}),
      ...(secretName ? { tls: [{ hosts: [host], secretName }] } : {}),
      rules: [{ host, http: { paths: [{ path: "/", pathType: "Prefix", backend: { service: { name: service, port: { number: 80 } } } }] } }],
    },
  };
}

/** The names no public authority vouches for are judged by the agent, the control plane and the chart: each holds the same. */
function assertPrivateNames() {
  const rust = (path) => [...readFileSync(join(ROOT, path), "utf8").match(/const PRIVATE: \[&str; \d+\] = \[([^\]]*)\]/)[1].matchAll(/"([^"]+)"/g)].map(([, name]) => name);
  const agent = rust("apps/agent/src/machine/caddy/configuration.rs");
  const helpers = readFileSync(join(CONTROL_PLANE_CHART, "templates/_helpers.tpl"), "utf8");
  const chart = helpers.match(/define "telo-control-plane\.privateNames" -\}\}([^{]*)\{\{/)[1].split(" ");
  for (const [where, names] of [["the control plane", rust("apps/control-plane/src/certificate_authority.rs")], ["the chart's `telo-control-plane.privateNames`", chart]]) {
    if (names.toSorted().join() !== agent.toSorted().join()) throw new Error(`the private names of ${where} are ${names.join(", ")}, and the agent's ${agent.join(", ")}`);
  }
  // Applied as they are: a name below each, and public ones that end alike.
  const issuerOf = (host) => {
    const set = ["agent.enabled=false", `controlPlane.host=${host}`, "routing.mode=ingress", "certificates.http01Issuer=public", "certificates.internalIssuer=private"].flatMap((value) => ["--set", value]);
    const rendered = helm(["template", "telo", CONTROL_PLANE_CHART, "--kube-version", KUBE_VERSION, "--show-only", "templates/routes.yaml", ...set]);
    return parse(rendered).metadata.annotations["cert-manager.io/cluster-issuer"];
  };
  for (const host of [...agent.map((name) => `cp.${name}`), "server"]) {
    if (issuerOf(host) !== "private") throw new Error(`${host} is given a public authority's certificate`);
  }
  for (const host of ["cp.example.com", "cp.mylocal", "homexarpa.io"]) {
    if (issuerOf(host) !== "public") throw new Error(`${host} is given no public authority's certificate`);
  }
  console.log(`certificates: the chart, the agent and the control plane hold the same ${agent.length} names private`);
}

/** `helm upgrade --reuse-values` brings an earlier chart's values alone: without the keys added since, all is rendered as with their defaults. */
function rendersWithoutNewKeys() {
  const configuration = all.find((candidate) => candidate.name === "stack-sqlite");
  const args = ["template", configuration.release, CONTROL_PLANE_CHART, "-f", join(work, `${configuration.name}.json`), "--kube-version", KUBE_VERSION];
  const absent = ["routing", "gateway", "certificates", "database.cnpg", "database.existingCaSecret", "database.existingCaSecretKey"].flatMap((key) => ["--set", `${key}=null`]);
  if (helm([...args, ...absent]) !== helm(args)) throw new Error("telo-control-plane renders otherwise without the values an earlier release has not");
  console.log("telo-control-plane renders the values of an earlier release");
}

// Helm names a schema failure's field dotted (`routing.mode`) or, from 3.18, as a JSON pointer (`/routing/mode`).
const refusalSays = (output, says) => output.includes(says) || (/^\w+(\.\w+)+$/.test(says) && output.includes(`/${says.replaceAll(".", "/")}`));

function refusesBadValues() {
  const base = ["--set", "enrollment.existingSecret=x", "--kube-version", KUBE_VERSION];
  for (const refusal of REFUSALS) {
    const set = refusal.set.flatMap((value) => ["--set", value]);
    const result = tryRun("helm", ["template", "telo-agent", CHART, "--namespace", refusal.namespace ?? "telo-agent", ...(refusal.enrollment === false ? ["--kube-version", KUBE_VERSION] : base), ...set], { env: offline });
    if (result.ok) throw new Error(`the chart renders ${refusal.name}; it must refuse it`);
    if (!refusalSays(result.output, refusal.says)) throw new Error(`the chart refuses ${refusal.name} without saying "${refusal.says}":\n${result.output}`);
    console.log(`refused: ${refusal.name}`);
  }
  vendorAgentChart();
  for (const refusal of CONTROL_PLANE_REFUSALS) {
    const set = [...(refusal.base === false ? [] : [`baseDomain=${BASE_DOMAIN}`, "agent.certificates.external=true"]), ...refusal.set].flatMap((value) => ["--set", value]);
    const args = ["template", refusal.release ?? "telo", CONTROL_PLANE_CHART, "--namespace", refusal.namespace ?? "telo", "--kube-version", KUBE_VERSION, ...set];
    const result = tryRun("helm", args, { env: offline });
    if (result.ok) throw new Error(`telo-control-plane renders ${refusal.name}; it must refuse it`);
    if (!refusalSays(result.output, refusal.says)) throw new Error(`telo-control-plane refuses ${refusal.name} without saying "${refusal.says}":\n${result.output}`);
    console.log(`refused by telo-control-plane: ${refusal.name}`);
  }
}

// ---------------------------------------------------------------------------------------------
// Coverage: every values key is turned on and off, every enum value taken.

// Keys hold dots (labels), so a path is joined by a character no key holds.
const SEP = "\u0000";

function flatten(value, prefix = "", into = new Map()) {
  const plain = value !== null && typeof value === "object" && !Array.isArray(value);
  if (plain && Object.keys(value).length > 0) {
    for (const [key, child] of Object.entries(value)) flatten(child, prefix ? `${prefix}${SEP}${key}` : key, into);
  } else {
    into.set(prefix, value);
  }
  return into;
}

function lookup(value, path) {
  return path.split(SEP).reduce((found, key) => (found !== null && typeof found === "object" ? found[key] : undefined), value);
}

function enumsOf(schema, prefix = "", into = new Map()) {
  for (const [key, child] of Object.entries(schema.properties ?? {})) {
    const path = prefix ? `${prefix}${SEP}${key}` : key;
    if (child.enum) into.set(path, child.enum.filter((value) => value !== ""));
    enumsOf(child, path, into);
  }
  return into;
}

/** A deep merge of `over` onto `under`: what the chart's values.yaml says beneath what a configuration sets. */
function merged(under, over) {
  const plain = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
  if (!plain(under) || !plain(over)) return over === undefined ? under : over;
  const out = { ...under };
  for (const [key, value] of Object.entries(over)) out[key] = merged(under[key], value);
  return out;
}

function checkCoverage(all) {
  const read = (directory) => ({
    defaults: parse(readFileSync(join(directory, "values.yaml"), "utf8")),
    schema: JSON.parse(readFileSync(join(directory, "values.schema.json"), "utf8")),
  });
  const stack = read(CONTROL_PLANE_CHART);
  const ofChart = (chart) => all.filter((configuration) => (configuration.chart ?? "agent") === chart).map((configuration) => configuration.values(renderEnv));
  // telo-control-plane's `agent.*` are telo-agent's values, beneath its own defaults for them.
  const carried = ofChart("control-plane").map((values) => merged(stack.defaults.agent, values.agent ?? {}));
  const charts = [
    { chart: "telo-agent", ...read(CHART), given: [...ofChart("agent"), ...carried], without: [] },
    { chart: "telo-control-plane", ...stack, given: ofChart("control-plane"), without: ["agent", "global"] },
  ];
  const problems = [];
  let counted = 0;
  for (const { chart, defaults, schema, given, without } of charts) {
    const own = (path) => !without.includes(path.split(SEP)[0]);
    const paths = new Set([...flatten(defaults).keys(), ...given.flatMap((values) => [...flatten(values).keys()])].filter(own));
    counted += paths.size;
    for (const path of paths) {
      const seen = new Set(given.map((values) => JSON.stringify(lookup(values, path) ?? lookup(defaults, path) ?? null)));
      if (seen.size < 2) problems.push(`${chart} ${path.replaceAll(SEP, ".")}: no configuration turns it on and another off (always ${[...seen][0]})`);
    }
    for (const [path, members] of [...enumsOf(schema)].filter(([path]) => own(path))) {
      const taken = new Set(given.map((values) => lookup(values, path) ?? lookup(defaults, path)));
      const missing = members.filter((member) => !taken.has(member));
      if (missing.length > 0) problems.push(`${chart} ${path.replaceAll(SEP, ".")}: no configuration takes ${missing.join(", ")}`);
    }
  }
  if (problems.length > 0) throw new Error(`the configurations leave values of the charts unexercised:\n  ${problems.join("\n  ")}`);
  console.log(`coverage: ${counted} values keys of both charts, each on and off`);
}

// ---------------------------------------------------------------------------------------------
// The cluster.

function ensure(kind, name) {
  apply(`apiVersion: v1\nkind: Namespace\nmetadata: { name: ${name} }\n`);
}

/** A Secret of literals, made or replaced. */
function secret(namespace, name, literals) {
  ensure("namespace", namespace);
  const flags = Object.entries(literals).map(([key, value]) => `--from-literal=${key}=${value}`);
  apply(kubectl(["-n", namespace, "create", "secret", "generic", name, ...flags, "--dry-run=client", "-o", "yaml"]));
}

/** A `kubernetes.io/tls` Secret, made or replaced (a certificate issued later takes the place of a stand-in). */
function tlsSecret(namespace, name, crt, key) {
  ensure("namespace", namespace);
  apply(kubectl(["-n", namespace, "create", "secret", "tls", name, "--cert", crt, "--key", key, "--dry-run=client", "-o", "yaml"]));
}

/** The certificate last made for each host, or wildcard. */
const madeCertificates = new Map();
const certificateOf = (host) => madeCertificates.get(host) ?? madeCertificates.get(host.replace(/^[^.]+/, "*"));

function selfSignedSecret(namespace, name, hosts = [`*.${BASE_DOMAIN}`]) {
  const key = join(work, `${namespace}-${name}.key`);
  const crt = join(work, `${namespace}-${name}.crt`);
  run("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", `/CN=${hosts[0]}`, "-addext", `subjectAltName=${hosts.map((host) => `DNS:${host}`).join(",")}`, "-keyout", key, "-out", crt], { stdio: ["pipe", "pipe", "pipe"] });
  tlsSecret(namespace, name, crt, key);
  for (const host of hosts) madeCertificates.set(host, readFileSync(crt, "utf8"));
}

/** The operator's Gateway: HTTP, an HTTPS listener for the base domain, and one per other host. */
function publicGateway(others = []) {
  const https = (name, hostname, secretName) => `    - name: ${name}
      protocol: HTTPS
      port: 443
      hostname: "${hostname}"
      tls: { mode: Terminate, certificateRefs: [{ name: ${secretName} }] }
      allowedRoutes: { namespaces: { from: All } }
`;
  return `apiVersion: gateway.networking.k8s.io/v1
kind: Gateway
metadata: { name: public, namespace: gateway-system }
spec:
  gatewayClassName: ${ENVOY_GATEWAY.class}
  listeners:
    - { name: http, protocol: HTTP, port: 80, allowedRoutes: { namespaces: { from: All } } }
${https("https", `*.${BASE_DOMAIN}`, TLS_SECRET)}${others.map((other, index) => https(`https-${index}`, other.hostname, other.secret)).join("")}`;
}

/** The PostgreSQL and the S3 store `stack-postgres` runs on, in the release namespace. */
function applyBackingServices() {
  const service = (name, port) => `apiVersion: v1
kind: Service
metadata: { name: ${name}, namespace: telo }
spec: { selector: { app: ${name} }, ports: [{ port: ${port} }] }
`;
  apply(`apiVersion: apps/v1
kind: Deployment
metadata: { name: postgres, namespace: telo }
spec:
  replicas: 1
  strategy: { type: Recreate }
  selector: { matchLabels: { app: postgres } }
  template:
    metadata: { labels: { app: postgres } }
    spec:
      containers:
        - name: postgres
          image: ${POSTGRES_IMAGE}
          env:
            - { name: POSTGRES_USER, value: telo }
            - { name: POSTGRES_PASSWORD, value: telo }
            - { name: POSTGRES_DB, value: telo }
            - { name: PGDATA, value: /var/lib/postgresql/data/pgdata }
          ports: [{ containerPort: 5432 }]
          readinessProbe: { exec: { command: [pg_isready, -U, telo] }, periodSeconds: 3 }
          volumeMounts: [{ name: data, mountPath: /var/lib/postgresql/data }]
      volumes: [{ name: data, emptyDir: {} }]
---
${service("postgres", 5432)}---
apiVersion: apps/v1
kind: Deployment
metadata: { name: minio, namespace: telo }
spec:
  replicas: 1
  strategy: { type: Recreate }
  selector: { matchLabels: { app: minio } }
  template:
    metadata: { labels: { app: minio } }
    spec:
      securityContext: { fsGroup: 1001 }
      containers:
        - name: minio
          image: ${MINIO_IMAGE}
          env:
            - { name: MINIO_ROOT_USER, value: telo-e2e }
            - { name: MINIO_ROOT_PASSWORD, value: telo-e2e-secret-key }
            - { name: MINIO_DEFAULT_BUCKETS, value: telo }
          ports: [{ containerPort: 9000 }]
          readinessProbe: { httpGet: { path: /minio/health/ready, port: 9000 }, periodSeconds: 3 }
          volumeMounts: [{ name: data, mountPath: /bitnami/minio/data }]
      volumes: [{ name: data, emptyDir: {} }]
---
${service("minio", 9000)}`);
  for (const name of ["postgres", "minio"]) {
    kubectl(["-n", "telo", "rollout", "status", `deploy/${name}`, "--timeout=240s"], { stdio: ["pipe", "inherit", "inherit"] });
  }
}

const ready = new Set();
function once(name, body) {
  if (ready.has(name)) return;
  body();
  ready.add(name);
}

function ensureIngressNginx() {
  once("ingress-nginx", () => {
    // Its kind manifest schedules the controller only on a node labelled `ingress-ready=true`.
    kubectl(["label", "node", "--all", "ingress-ready=true", "--overwrite"], { stdio: ["pipe", "inherit", "inherit"] });
    // Its kind manifest names IPv4 as the controller Service's one family, which an IPv6-only cluster refuses.
    const manifest = download("curl", ["-fsSL", INGRESS_NGINX]);
    apply(options.ipv6 ? manifest.replace(/(ipFamilies:\n\s*)- IPv4/g, "$1- IPv6") : manifest);
    // The rollout, not its pod: a `wait` on a label fails at once while no pod is made yet.
    kubectl(["-n", "ingress-nginx", "rollout", "status", "deploy/ingress-nginx-controller", "--timeout=180s"], { stdio: ["pipe", "inherit", "inherit"] });
  });
}

function ensureGatewayImplementation() {
  once("gateway", () => {
    const chart = downloadChart(ENVOY_GATEWAY.chart, ENVOY_GATEWAY.version);
    run("helm", ["upgrade", "--install", "eg", chart, "--namespace", ENVOY_GATEWAY.namespace, "--create-namespace", "--wait", "--timeout", "5m"], { stdio: ["pipe", "inherit", "inherit"] });
    apply(`apiVersion: gateway.networking.k8s.io/v1\nkind: GatewayClass\nmetadata: { name: ${ENVOY_GATEWAY.class} }\nspec: { controllerName: gateway.envoyproxy.io/gatewayclass-controller }\n`);
    kubectl(["wait", "--for=condition=accepted", `gatewayclass/${ENVOY_GATEWAY.class}`, "--timeout=120s"], { stdio: ["pipe", "inherit", "inherit"] });
  });
}

function ensureNfs() {
  once("nfs", () => {
    const chart = downloadChart(NFS_PROVISIONER.chart, NFS_PROVISIONER.version, ["--repo", NFS_PROVISIONER.repo]);
    run("helm", ["upgrade", "--install", "nfs", chart, "--namespace", "nfs", "--create-namespace",
      "--set", "storageClass.name=nfs", "--set", "persistence.enabled=true", "--set", "persistence.size=10Gi", "--wait", "--timeout", "5m"], { stdio: ["pipe", "inherit", "inherit"] });
  });
}

/** CloudNativePG at its pinned manifest, admitting a `Cluster`. */
async function ensureCloudNativePg() {
  if (ready.has("cloudnative-pg")) return;
  const operator = join(work, "cloudnative-pg.yaml");
  download("curl", ["-fsSL", "-o", operator, CLOUDNATIVE_PG.manifest]);
  const digest = createHash("sha256").update(readFileSync(operator)).digest("hex");
  if (digest !== CLOUDNATIVE_PG.sha256) throw new Error(`${CLOUDNATIVE_PG.manifest} is ${digest}, pinned ${CLOUDNATIVE_PG.sha256}`);
  // Server-side: its definitions are too large for the annotation a client-side apply records them in.
  kubectl(["apply", "--server-side", "-f", operator], { stdio: ["pipe", "inherit", "inherit"] });
  kubectl(["-n", CLOUDNATIVE_PG.namespace, "rollout", "status", "deploy/cnpg-controller-manager", "--timeout=300s"], { stdio: ["pipe", "inherit", "inherit"] });
  // The operator's webhooks answer some time after its pod is ready.
  const probe = JSON.stringify({ apiVersion: "postgresql.cnpg.io/v1", kind: "Cluster", metadata: { name: "probe", namespace: "default" }, spec: { instances: 1, storage: { size: "1Gi" } } });
  await until("CloudNativePG admits a Cluster", 180, () => {
    const result = tryRun("kubectl", ["apply", "--dry-run=server", "-f", "-"], { input: probe });
    return { ok: result.ok, detail: result.output };
  });
  ready.add("cloudnative-pg");
}

function ensureShape(shape) {
  if (["ingress", "rwx", "both", "upgrade"].includes(shape)) ensureIngressNginx();
  if (shape === "gateway" || shape === "both") ensureGatewayImplementation();
  if (shape === "rwx") ensureNfs();
}

/**
 * What a configuration of telo-control-plane answers at, and how this machine's CLI is pointed at it: `lax` where the
 * certificate is a stand-in the machine cannot verify.
 */
function planeOf(configuration, env) {
  const values = configuration.values(env);
  const host = values.controlPlane?.host || `telo.${values.baseDomain}`;
  return { release: configuration.release, namespace: configuration.release, deployment: `${configuration.release}-control-plane`, host, address: `https://${host}`, studioHost: values.studio?.host, lax: configuration.name !== "control-plane-only" };
}

/** The plane `teloCli` and `telo` speak to: every `telo deploy` is given its address, so several signed-in control planes never make it ambiguous. */
let currentPlane;
const planeArgs = (args) => (currentPlane && args[0] === "deploy" ? [...args, "--control-plane", currentPlane.address] : args);
const cliEnvironment = () => ({ ...process.env, ...(currentPlane?.lax ? { NODE_TLS_REJECT_UNAUTHORIZED: "0" } : {}) });
const teloCli = (args, options = {}) => run("pnpm", ["run", "--silent", "telo", ...planeArgs(args)], { cwd: ROOT, env: cliEnvironment(), ...options });
/** This checkout's telo (`X+unreleased`), which the control plane runs as its development image. */
let teloVersion;
const thisTelo = () => (teloVersion ??= run("pnpm", ["run", "--silent", "telo", "--version"], { cwd: ROOT }).trim());
const telo = (args) => tryRun("pnpm", ["run", "--silent", "telo", ...planeArgs(args)], { cwd: ROOT, env: cliEnvironment() });
/** The id of the target `name`, as `telo deploy targets show` reports it. */
async function targetId(name) {
  const shown = await until(`telo deploy targets show ${name} answers`, 60, () => {
    const result = telo(["deploy", "targets", "show", name, "-o", "json"]);
    return { ok: result.ok, id: result.ok ? JSON.parse(result.stdout).target.id : undefined, detail: result.output };
  });
  return shown.id;
}

function installEnvironment(images) {
  if (!images.controlPlane || !images.runtime) throw new Error("--control-plane-image and --runtime-image are needed to install");
  const [repository, tag] = images.controlPlane.split(/:(?=[^/]*$)/);
  return { image: imageValues(images.agentRepository, images.agentTag), controlPlaneImage: imageValues(repository, tag), enrollmentSecret: "telo-agent-enrollment", token: "", runtimeImage: images.runtime };
}

/** Every host answers at this machine (see the header); said plainly before anything waits on it. */
async function requireResolvable(hosts) {
  for (const host of hosts) {
    const found = await resolveHost(host).catch((error) => ({ address: error.code }));
    if (found.address !== "127.0.0.1") throw new Error(`${host} must resolve to 127.0.0.1 here (it resolves to ${found.address}): add it to /etc/hosts, and send port 443 to ${FRONT_PORT} (see the header)`);
  }
}

let relay;
/**
 * What listens at FRONT_PORT for the whole run and leads to the port-forward. A port-forward ends with the first stream
 * that breaks and is back a moment later (`pointFront`): a connection opened meanwhile, or cut before a byte came back,
 * is opened again. Only a TLS client's greeting was sent by then, so nothing is asked twice.
 */
function startRelay() {
  if (relay) return;
  relay = spawn(process.execPath, [join(ROOT, "scripts/forward-relay.mjs"), String(FRONT_PORT), String(FORWARD_PORT)], { stdio: ["ignore", "inherit", "inherit"] });
  process.on("exit", () => relay.kill());
}

/** What the port-forwards said, each start of one with its time: shown where a configuration fails. */
const FRONT_LOG = join(work, "front.log");
/** The one port-forward port 443 of this machine leads to; the plane being checked is what it points at. */
let front;
function pointFront(args) {
  startRelay();
  front?.stop();
  // `kubectl port-forward` exits on the first broken stream. A shell of its own starts it again, so a restart never
  // waits for this script's event loop, which every synchronous CLI call blocks.
  const said = openSync(FRONT_LOG, "a");
  const loop = spawn("sh", ["-c", 'while :; do date -u +%FT%TZ; kubectl "$@"; sleep 0.2; done', "front", ...args], { stdio: ["ignore", said, said], detached: true });
  closeSync(said);
  front = {
    stop() {
      try {
        process.kill(-loop.pid, "SIGTERM");
      } catch (error) {
        if (error.code !== "ESRCH") throw error;
      }
    },
  };
}
process.on("exit", () => front?.stop());

function gatewayDataPlaneService() {
  const found = tryRun("kubectl", ["-n", ENVOY_GATEWAY.namespace, "get", "svc", "-l", "gateway.envoyproxy.io/owning-gateway-name=public", "-o", "jsonpath={.items[0].metadata.name}"]);
  if (!found.ok || !found.output.trim()) throw new Error(`the Gateway's data plane Service is not there: ${found.output}`);
  return found.output.trim();
}

const frontOfRoute = (route) => (route === "gateway"
  ? ["-n", ENVOY_GATEWAY.namespace, "port-forward", `svc/${gatewayDataPlaneService()}`, `${FORWARD_PORT}:443`]
  : ["-n", "ingress-nginx", "port-forward", "svc/ingress-nginx-controller", `${FORWARD_PORT}:443`]);

/**
 * helm installs or upgrades the control plane chart of this tree, and the development build is told the runtime image
 * it deploys on. Ten minutes: a PostgreSQL's image is pulled and its database made before the control plane answers.
 */
function applyRelease(verb, configuration, plane, images, set = []) {
  vendorAgentChart();
  try {
    run("helm", [verb, configuration.release, CONTROL_PLANE_CHART, "-f", join(work, `${configuration.name}.json`), ...set.flatMap((value) => ["--set", value]), "--namespace", configuration.release, "--wait", "--timeout", "10m"], { stdio: ["pipe", "inherit", "inherit"] });
  } catch (error) {
    showCluster(configuration);
    throw error;
  }
  keepRuntimeImage(plane, images);
}

// A development build deploys on a telo that is no release only on the images named here; no chart value does.
function keepRuntimeImage(plane, images) {
  // The runtime's registry speaks TLS under an authority of the run's own, which the control plane is given as
  // its one root, as the Compose stack does: it speaks plain HTTP to a loopback registry only.
  if (images.runtimeCa) {
    apply(JSON.stringify({ apiVersion: "v1", kind: "Secret", metadata: { name: "telo-runtime-ca", namespace: plane.namespace }, stringData: { "ca.crt": readFileSync(images.runtimeCa, "utf8") } }));
    const patch = {
      spec: { template: { spec: {
        volumes: [{ name: "runtime-ca", secret: { secretName: "telo-runtime-ca" } }],
        containers: [{ name: "control-plane", env: [{ name: "SSL_CERT_FILE", value: "/etc/telo-runtime-ca/ca.crt" }], volumeMounts: [{ name: "runtime-ca", mountPath: "/etc/telo-runtime-ca", readOnly: true }] }],
      } } },
    };
    kubectl(["-n", plane.namespace, "patch", `deploy/${plane.deployment}`, "--type", "strategic", "-p", JSON.stringify(patch)]);
  }
  kubectl(["-n", plane.namespace, "set", "env", `deploy/${plane.deployment}`, "-c", "control-plane", `TELO_CONTROL_PLANE_UNRELEASED_IMAGES=${images.runtime}`]);
  kubectl(["-n", plane.namespace, "rollout", "status", `deploy/${plane.deployment}`, "--timeout=240s"], { stdio: ["pipe", "inherit", "inherit"] });
}

/** A sign-in code, by the command the chart's NOTES print (`helm get notes`), run as printed. */
function signInFromNotes(plane) {
  const notes = run("helm", ["get", "notes", plane.release, "--namespace", plane.namespace]);
  const line = notes.match(/^\s*(kubectl .+ sign-in)\s*$/m)?.[1];
  if (!line) throw new Error(`the NOTES of ${plane.release} print no sign-in command:\n${notes}`);
  const [command, ...args] = line.split(/\s+/);
  const code = run(command, args).match(/tsc_[A-Za-z0-9_-]+/)?.[0];
  if (!code) throw new Error(`the sign-in command of the NOTES printed no code: ${line}`);
  return code;
}

function signInCode(plane) {
  const line = kubectl(["-n", plane.namespace, "exec", `deploy/${plane.deployment}`, "-c", "control-plane", "--", "/telo-control-plane", "sign-in"]);
  return line.match(/tsc_[A-Za-z0-9_-]+/)?.[0] ?? (() => { throw new Error(`no sign-in code in: ${line}`); })();
}

/** The control plane's own authority, certificate and key, read from its state directory by a debug container (the image has no shell). */
function readAuthority(plane) {
  const pod = kubectl(["-n", plane.namespace, "get", "pod", "-l", "app.kubernetes.io/name=telo-control-plane", "-o", "jsonpath={.items[0].metadata.name}"]).trim();
  kubectl(["-n", plane.namespace, "debug", pod, "-c", "authority", `--image=${BUSYBOX_IMAGE}`, "--target=control-plane", "--profile=general", "--", "sleep", "600"], { stdio: ["pipe", "ignore", "inherit"] });
  // The target's root, through the process namespace the debug container shares with it.
  const read = (file) => tryRun("kubectl", ["-n", plane.namespace, "exec", pod, "-c", "authority", "--", "sh", "-c",
    `for p in /proc/[0-9]*; do f=$p/root${STATE_DIR}/ca/${file}; if [ -r "$f" ]; then cat "$f"; exit 0; fi; done; exit 1`]);
  const files = {};
  for (const file of ["root.crt", "root.key"]) {
    let found;
    const deadline = Date.now() + 120_000;
    do {
      found = read(file);
      if (found.ok) break;
      execFileSync("sleep", ["3"]);
    } while (Date.now() < deadline);
    if (!found.ok) throw new Error(`${file} of the control plane's authority could not be read through a debug container: ${found.output}`);
    files[file] = join(work, `authority-${file}`);
    writeFileSync(files[file], found.output, { mode: 0o600 });
  }
  return { crt: files["root.crt"], key: files["root.key"], pem: readFileSync(files["root.crt"], "utf8") };
}

/** A server certificate for `hosts`, issued by `authority`. */
function issueCertificate(authority, name, hosts) {
  const key = join(work, `${name}.key`);
  const request = join(work, `${name}.csr`);
  const extensions = join(work, `${name}.ext`);
  const crt = join(work, `${name}.crt`);
  writeFileSync(extensions, `subjectAltName=${hosts.map((host) => `DNS:${host}`).join(",")}\nbasicConstraints=CA:FALSE\nkeyUsage=digitalSignature\nextendedKeyUsage=serverAuth\n`);
  const quiet = { stdio: ["pipe", "pipe", "pipe"] };
  run("openssl", ["req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-subj", `/CN=${hosts[0]}`, "-keyout", key, "-out", request], quiet);
  run("openssl", ["x509", "-req", "-in", request, "-CA", authority.crt, "-CAkey", authority.key, "-CAcreateserial", "-days", "2", "-extfile", extensions, "-out", crt], quiet);
  return { crt, key };
}

/** The agents of other releases reach the control plane's host inside the cluster: CoreDNS answers it with the TLS terminator's Service. */
function rewriteHostInCluster() {
  const rule = `rewrite name exact ${CONTROL_PLANE_HOST} tls-front.${CONTROL_PLANE_NAMESPACE}.svc.cluster.local`;
  const corefile = JSON.parse(kubectl(["-n", "kube-system", "get", "configmap", "coredns", "-o", "json"])).data.Corefile;
  if (corefile.includes(rule)) return;
  if (!corefile.includes(".:53 {\n")) throw new Error(`the Corefile of CoreDNS has no server block to put ${rule} in:\n${corefile}`);
  kubectl(["-n", "kube-system", "patch", "configmap", "coredns", "--type", "merge", "-p", JSON.stringify({ data: { Corefile: corefile.replace(".:53 {\n", `.:53 {\n    ${rule}\n`) } })]);
  kubectl(["-n", "kube-system", "rollout", "restart", "deploy/coredns"]);
  kubectl(["-n", "kube-system", "rollout", "status", "deploy/coredns", "--timeout=120s"], { stdio: ["pipe", "inherit", "inherit"] });
}

/** nginx, ending TLS for the control plane's host and leading to its Service: the operator's route to it, here. */
function applyTlsFront() {
  const service = `${CONTROL_PLANE_DEPLOYMENT}.${CONTROL_PLANE_NAMESPACE}.svc`;
  const config = `events {}
http {
  map $http_upgrade $connection_upgrade { default upgrade; "" close; }
  server {
    listen 443 ssl;
    ssl_certificate /tls/tls.crt;
    ssl_certificate_key /tls/tls.key;
    client_max_body_size 0;
    location / {
      proxy_pass http://${service}:80;
      proxy_http_version 1.1;
      proxy_set_header Host $host;
      proxy_set_header Upgrade $http_upgrade;
      proxy_set_header Connection $connection_upgrade;
      proxy_buffering off;
      proxy_request_buffering off;
      proxy_read_timeout 3600s;
    }
  }
}
`;
  apply(`apiVersion: v1
kind: ConfigMap
metadata: { name: tls-front, namespace: ${CONTROL_PLANE_NAMESPACE} }
data:
  nginx.conf: |
${config.split("\n").map((line) => `    ${line}`).join("\n")}
---
apiVersion: apps/v1
kind: Deployment
metadata: { name: tls-front, namespace: ${CONTROL_PLANE_NAMESPACE} }
spec:
  replicas: 1
  selector: { matchLabels: { app: tls-front } }
  template:
    metadata: { labels: { app: tls-front } }
    spec:
      containers:
        - name: nginx
          image: ${NGINX_IMAGE}
          ports: [{ containerPort: 443 }]
          readinessProbe: { tcpSocket: { port: 443 }, periodSeconds: 3 }
          volumeMounts:
            - { name: config, mountPath: /etc/nginx/nginx.conf, subPath: nginx.conf }
            - { name: tls, mountPath: /tls }
      volumes:
        - { name: config, configMap: { name: tls-front } }
        - { name: tls, secret: { secretName: tls-front } }
---
apiVersion: v1
kind: Service
metadata: { name: tls-front, namespace: ${CONTROL_PLANE_NAMESPACE} }
spec: { selector: { app: tls-front }, ports: [{ port: 443 }] }
`);
  kubectl(["-n", CONTROL_PLANE_NAMESPACE, "rollout", "status", "deploy/tls-front", "--timeout=120s"], { stdio: ["pipe", "inherit", "inherit"] });
}

let authority;

/**
 * The control plane the agent configurations enroll against: the chart with no agent and no Studio, installed once
 * from this tree, its host led to by the script's TLS terminator under a certificate its own authority issued. Every
 * call points the machine's port 443 and its CLI at it.
 */
async function ensureControlPlane(images) {
  const configuration = configurations().find((candidate) => candidate.name === "control-plane-only");
  const env = installEnvironment(images);
  const plane = planeOf(configuration, env);
  if (!ready.has("control-plane")) {
    await requireResolvable([CONTROL_PLANE_HOST]);
    ensure("namespace", plane.namespace);
    renderConfiguration(configuration, env);
    applyRelease("install", configuration, plane, images);
    authority = readAuthority(plane);
    const issued = issueCertificate(authority, "tls-front", [CONTROL_PLANE_HOST]);
    tlsSecret(plane.namespace, "tls-front", issued.crt, issued.key);
    applyTlsFront();
    rewriteHostInCluster();
    ready.add("control-plane");
  }
  pointFront(["-n", plane.namespace, "port-forward", "svc/tls-front", `${FORWARD_PORT}:443`]);
  currentPlane = plane;
  if (!ready.has("control-plane-checked")) {
    await checkControlPlaneOnly(plane);
    teloCli(["auth", "login", signInCode(plane)]);
    ready.add("control-plane-checked");
  }
}

/** Served as a control plane alone: its address verified by its own authority, Studio's paths saying how desktop connects. */
async function checkControlPlaneOnly(plane) {
  await until(`${plane.address} answers under the control plane's own authority`, 120, async () => {
    const answer = await exchange("GET", `${plane.address}/healthz`, { ca: authority.pem }).catch((error) => ({ status: 0, text: `${error.code ?? error.message}` }));
    return { ok: answer.status === 200, detail: `${answer.status} ${answer.text}` };
  });
  await checkNoStudio(plane, authority.pem);
  const containers = kubectl(["-n", plane.namespace, "get", "deploy", plane.deployment, "-o", "jsonpath={.spec.template.spec.containers[*].name}"]).trim();
  if (containers !== "control-plane") throw new Error(`a control plane alone runs ${containers}, not control-plane alone`);
  console.log("control-plane-only: served alone, its address verified by its own authority");
}

// ---------------------------------------------------------------------------------------------
// Installing a configuration, and what is checked of it.

function releaseNamespaces(prefix) {
  return kubectl(["get", "namespaces", "-o", "name"]).split("\n").map((line) => line.replace("namespace/", "")).filter((name) => name.startsWith(`${prefix}-app-`) || name.startsWith(`${prefix}-stage-`));
}

/**
 * Where each application of a prefix is: its namespace, what its workload and its Service are named there, and what its
 * pods are selected by. In a namespace of its own that is `app`; in its stage's, beside others, `app-<its label>`.
 */
function placesIn(prefix) {
  const spaces = releaseNamespaces(prefix);
  const workloads = JSON.parse(kubectl(["get", "deployments,statefulsets", "-A", "-l", "deploy.telo.run/machine", "-o", "json"])).items;
  return workloads.filter(({ metadata }) => spaces.includes(metadata.namespace)).map(({ metadata: { namespace, name }, spec }) => ({
    namespace,
    app: name,
    label: name === "app" ? namespace.slice(`${prefix}-app-`.length) : name.slice("app-".length),
    pods: spec.selector.matchLabels,
  }));
}

/** The application of `app`, which its label begins with. */
const placeOf = (prefix, app) => placesIn(prefix).find(({ label }) => label.startsWith(`${app}-`)) ?? (() => { throw new Error(`no application ${app} is among ${JSON.stringify(placesIn(prefix))}`); })();
const podsOfPlace = ({ namespace, pods }) => JSON.parse(kubectl(["-n", namespace, "get", "pods", "-l", Object.entries(pods).map(([key, value]) => `${key}=${value}`).join(), "-o", "json"])).items;
const addressOfPlace = ({ namespace, app }, port) => `${app}.${namespace}.svc.cluster.local:${port}`;
const activatorSlice = ({ namespace, app }) => {
  const found = tryRun("kubectl", ["-n", namespace, "get", "endpointslice", `${app}-activator`, "-o", "json"]);
  return found.ok ? JSON.parse(found.stdout) : undefined;
};

async function install(configuration, images) {
  console.log(`\n=== ${configuration.name}`);
  if (configuration.renderOnly) throw new Error(`${configuration.name} is render only: ${configuration.renderOnly}`);
  if (configuration.name === "control-plane-only") return ensureControlPlane(images);
  if (configuration.chart === "control-plane") return installStack(configuration, images);
  const env = installEnvironment(images);
  ensureShape(configuration.shape);
  await ensureControlPlane(images);
  ensure("namespace", configuration.release);
  const target = `e2e-${configuration.name}`;
  const enrolled = teloCli(["deploy", "targets", "enroll", target, "--base-domain", configuration.baseDomain ?? BASE_DOMAIN, "--grant", "prepare"]);
  env.token = enrolled.match(/tet_[A-Za-z0-9_-]+/)?.[0] ?? (() => { throw new Error(`no enrollment token in: ${enrolled}`); })();
  renderConfiguration(configuration, env);
  await configuration.prepare?.();
  if (configuration.values(env).enrollment.existingSecret) {
    const key = configuration.values(env).enrollment.existingSecretKey ?? "token";
    // A file, not /dev/stdin: a child's piped standard input is a socket, which cannot be opened by path.
    const tokenFile = join(work, `${configuration.name}.token`);
    writeFileSync(tokenFile, env.token, { mode: 0o600 });
    kubectl(["-n", configuration.release, "create", "secret", "generic", env.enrollmentSecret, `--from-file=${key}=${tokenFile}`]);
  }
  const valuesFile = join(work, `${configuration.name}.json`);
  const installArgs = ["install", configuration.release, CHART, "-f", valuesFile, "--namespace", configuration.release, ...(configuration.expect.refusal ? [] : ["--wait", "--timeout", "5m"])];
  try {
    if (configuration.expect.upgradedAgent) await verifyAgentUpgrade(configuration, { target, env });
    else {
      run("helm", installArgs, { stdio: ["pipe", "inherit", "inherit"] });
      await verify(configuration, { ...images, target, env });
    }
  } catch (error) {
    showCluster(configuration);
    throw error;
  }
  console.log(`${configuration.name}: verified`);
}

const agentAccount = (release) => `system:serviceaccount:${release}:${release}`;

async function verify(configuration, { target, env, ...images }) {
  const { release, expect } = configuration;
  const prefix = configuration.values(env).namespacePrefix ?? "telo";
  if (expect.refusal) {
    await until(`the agent says ${expect.refusal}`, 120, () => {
      const logs = `${tryRun("kubectl", ["-n", release, "logs", `deploy/${agentNameOf(release)}`]).output}${tryRun("kubectl", ["-n", release, "logs", `deploy/${agentNameOf(release)}`, "--previous"]).output}`;
      return { ok: logs.includes(expect.refusal), detail: logs.split("\n").slice(-3).join(" | ") };
    });
    return;
  }
  await checkTarget(target, expect.checks);
  checkRights(release, prefix);
  if (expect.deploy) {
    const host = await deployApp(configuration, target, prefix);
    await checkRelayUnreachable(prefix, release);
    await checkRelaySlices(release);
    await checkAnswers(host, expect.route);
    await checkAccessConfined(release, prefix, host);
    if (expect.offerings) await checkOfferings(configuration, target, prefix, host);
    if (expect.sleeps) await checkSleepsAndWakes(host, expect.route, prefix, release);
    if (expect.sessionHosts) await checkSessionHosts(prefix);
    if (expect.sessions) await checkSessions({ name: configuration.name, plane: currentPlane, target, prefix, route: expect.route });
    await checkUninstallKeepsApps(configuration, target, host.namespace, env);
    if (expect.selfUpdate) await checkSelfUpdate(configuration, images);
  } else {
    await checkNothingScheduled(configuration, target, prefix);
  }
}

/** `telo deploy targets test`: the four checks, each with what the configuration expects of it. */
async function checkTarget(target, mode) {
  // `telo deploy targets test` prints each check as `<pass | its status>  <code>  <message>`.
  const expected = { cluster_version: "pass", cluster_rights: "pass", cluster_network_policy: mode === "pass" ? "pass" : "fail", cluster_closure_storage: "pass" };
  // A failed network check also says why: the network enforces nothing.
  await until(`the checks of ${target} are as expected`, 180, () => {
    const output = telo(["deploy", "targets", "test", target]).output;
    const wrong = Object.entries(expected).filter(([check, outcome]) => !new RegExp(`^\\s*${outcome}\\s+${check}\\b`, "m").test(output));
    if (mode !== "pass" && !output.includes("does not enforce policies")) wrong.push(["the reason of cluster_network_policy"]);
    return { ok: wrong.length === 0, detail: `${wrong.map(([check]) => check)} in\n${output}` };
  });
}

/** What an account tried has to be refused, by one of `says` where any is named. */
function mustBeRefused(name, result, ...says) {
  if (result.ok) throw new Error(`the dry run of ${name} succeeded; it must be refused`);
  if (says.length > 0 && !says.some((by) => result.output.includes(by))) throw new Error(`${name} is refused, but not by ${says.join(" or ")}:\n${result.output}`);
  console.log(`refused: ${name}`);
}

const RBAC = "rbac.authorization.k8s.io";
const accountOf = (namespace, name = "app") => ({ apiVersion: "v1", kind: "ServiceAccount", metadata: { name, namespace } });
const roleOf = (namespace, name = "app") => ({ apiVersion: `${RBAC}/v1`, kind: "Role", metadata: { name, namespace }, rules: [{ apiGroups: ["acme.example"], resources: ["queues"], verbs: ["get"] }] });
const roleBindingOf = (namespace, roleRef = { kind: "Role", name: "app" }, subject = { name: "app", namespace }) => ({
  apiVersion: `${RBAC}/v1`, kind: "RoleBinding", metadata: { name: "app", namespace },
  roleRef: { apiGroup: RBAC, ...roleRef }, subjects: [{ kind: "ServiceAccount", ...subject }],
});

/**
 * The agent gives rights by the account, the Role and the RoleBinding `app` of an application's own namespace alone, and
 * none in a stage's, where its neighbours are. Applied server-side, as the agent writes: its `escalate` and `bind` are
 * on a name, which a create does not carry.
 */
async function checkAccessConfined(release, prefix, shared) {
  const as = `--as=${agentAccount(release)}`;
  const tried = (manifest) => tryRun("kubectl", ["apply", "--server-side", "--dry-run=server", as, "-f", "-"], { input: JSON.stringify(manifest) });
  const policy = `ValidatingAdmissionPolicy '${release}-confinement'`;
  const slice = (namespace, name, service) => ({ apiVersion: "discovery.k8s.io/v1", kind: "EndpointSlice", metadata: { name, namespace, labels: { "kubernetes.io/service-name": service, "endpointslice.kubernetes.io/managed-by": "telo-agent" } }, addressType: "IPv4", ports: [{ name: "p80", port: 20000, protocol: "TCP" }], endpoints: [] });
  if (!shared.namespace.startsWith(`${prefix}-stage-`)) throw new Error(`the first application of a stage is in ${shared.namespace}, not in the stage's namespace`);
  for (const manifest of [accountOf(shared.namespace), roleOf(shared.namespace), roleBindingOf(shared.namespace)]) mustBeRefused(`a ${manifest.kind} app in a stage's namespace`, tried(manifest), policy);
  const led = tried(slice(shared.namespace, `${shared.app}-activator`, shared.app));
  if (!led.ok) throw new Error(`the agent may not lead the connections of ${shared.app} to itself: ${led.output}`);
  mustBeRefused("an EndpointSlice app-activator in a stage's namespace", tried(slice(shared.namespace, "app-activator", "app")), policy);
  mustBeRefused("an EndpointSlice named after another application than its Service's", tried(slice(shared.namespace, `${shared.app}-activator`, "app-other")), policy);

  // As the agent makes one for an application with namespace access.
  const namespace = `${prefix}-app-e2e-own`;
  apply(JSON.stringify({ apiVersion: "v1", kind: "Namespace", metadata: { name: namespace, labels: { "deploy.telo.run/role": "environment", "deploy.telo.run/install": release, "pod-security.kubernetes.io/enforce": "restricted" } } }));
  kubectl(["-n", namespace, "create", "rolebinding", "agent", `--clusterrole=${release}-namespace`, `--serviceaccount=${release}:${release}`]);
  try {
    for (const manifest of [accountOf(namespace), roleOf(namespace), roleBindingOf(namespace), slice(namespace, "app-activator", "app")]) {
      const result = tried(manifest);
      if (!result.ok) throw new Error(`the agent may not make the ${manifest.kind} ${manifest.metadata.name} in ${namespace}: ${result.output}`);
    }
    // RBAC refuses what the agent holds no `escalate` or `bind` on before any admission policy is asked.
    const unheld = "attempting to grant RBAC permissions not currently held";
    mustBeRefused("another account in an application's namespace", tried(accountOf(namespace, "other")), policy);
    mustBeRefused("another Role in an application's namespace", tried(roleOf(namespace, "other")), policy, unheld);
    mustBeRefused("a RoleBinding app to another Role", tried(roleBindingOf(namespace, { kind: "Role", name: "other" })), policy, unheld, "not found");
    mustBeRefused("a RoleBinding app to a ClusterRole", tried(roleBindingOf(namespace, { kind: "ClusterRole", name: "cluster-admin" })), policy, unheld);
    mustBeRefused("a RoleBinding app to an account of another namespace", tried(roleBindingOf(namespace, undefined, { name: "app", namespace: "default" })), policy);
    for (const manifest of [accountOf(release), roleOf(release), roleBindingOf(release)]) mustBeRefused(`a ${manifest.kind} app in the release namespace`, tried(manifest));
    for (const space of [namespace, shared.namespace]) mustBeRefused(`deleting the RoleBinding agent of ${space}`, tryRun("kubectl", ["-n", space, "delete", "rolebinding", "agent", "--dry-run=server", as]), policy);
  } finally {
    kubectl(["delete", "namespace", namespace, "--wait=true"]);
  }
}

const confinedClaim = (namespace, spec = {}) => ({ apiVersion: "v1", kind: "PersistentVolumeClaim", metadata: { name: "e2e", namespace }, spec: { accessModes: ["ReadWriteOnce"], resources: { requests: { storage: "1Gi" } }, ...spec } });

/**
 * What the account `app` of an application may do of its namespace is what its Role says, and nothing that reaches beyond
 * it, though it held every right there: which it is given for as long as this looks. (A claim's data source in another
 * namespace is not tried: an API server without that feature drops the field before the policy is asked.)
 */
function checkApplicationConfined(release, namespace) {
  const policy = `ValidatingAdmissionPolicy '${release}-confinement'`;
  const as = `--as=system:serviceaccount:${namespace}:app`;
  const tried = (manifest, account = as) => tryRun("kubectl", ["create", "--dry-run=server", account, "-f", "-"], { input: JSON.stringify({ ...manifest, metadata: { name: "e2e", namespace, ...manifest.metadata } }) });
  const service = (spec, metadata = {}) => ({ apiVersion: "v1", kind: "Service", metadata, spec: { ports: [{ port: 80 }], ...spec } });
  const networkPolicy = (spec) => ({ apiVersion: "networking.k8s.io/v1", kind: "NetworkPolicy", spec: { podSelector: { matchLabels: { "cnpg.io/cluster": "postgres" } }, ...spec } });
  // What the agent would have made: a claim that waits for a volume, and an Ingress.
  const agents = { name: "e2e-agents", namespace, labels: { "deploy.telo.run/machine": "e2e" } };
  const pending = confinedClaim(namespace, { storageClassName: "" });
  const routedHere = { apiVersion: "networking.k8s.io/v1", kind: "Ingress", metadata: agents, spec: { defaultBackend: { service: { name: "app", port: { number: 80 } } } } };
  kubectl(["create", "-f", "-"], { input: JSON.stringify({ ...pending, metadata: agents }) });
  kubectl(["create", "-f", "-"], { input: JSON.stringify(routedHere) });
  // A Service whose status may say where it is reached: only a LoadBalancer's may, whoever writes it.
  const reached = { ...service({ type: "LoadBalancer" }), metadata: { name: "e2e-reached", namespace } };
  kubectl(["create", "-f", "-"], { input: JSON.stringify(reached) });
  kubectl(["-n", namespace, "create", "rolebinding", "e2e", "--clusterrole=cluster-admin", `--serviceaccount=${namespace}:app`]);
  try {
    const admitted = {
      "a LoadBalancer Service": service({ type: "LoadBalancer", externalTrafficPolicy: "Local", loadBalancerSourceRanges: ["192.0.2.0/24"] }),
      "a claim": confinedClaim(namespace),
      "a NetworkPolicy letting others in": networkPolicy({ policyTypes: ["Ingress"], ingress: [{ from: [{ ipBlock: { cidr: "192.0.2.0/24" } }], ports: [{ port: 5432 }] }] }),
    };
    for (const [name, manifest] of Object.entries(admitted)) {
      const result = tried(manifest);
      if (!result.ok) throw new Error(`the account app of ${namespace} may not make ${name}: ${result.output}`);
    }
    const ingress = (annotations) => ({ apiVersion: "networking.k8s.io/v1", kind: "Ingress", metadata: { annotations }, spec: { rules: [{ host: "x.example.com", http: { paths: [{ path: "/", pathType: "Prefix", backend: { service: { name: "x", port: { number: 80 } } } }] } }] } });
    const refused = {
      "a Service with an external address": service({ externalIPs: ["192.0.2.1"] }),
      "a Service naming a host": { apiVersion: "v1", kind: "Service", spec: { type: "ExternalName", externalName: "kubernetes.default.svc" } },
      "a Service asking for a load balancer's address": service({ type: "LoadBalancer", loadBalancerIP: "192.0.2.1" }),
      "a Service a DNS controller follows": service({}, { annotations: { "external-dns.alpha.kubernetes.io/hostname": "x.example.com" } }),
      "a claim naming a volume": confinedClaim(namespace, { volumeName: "some-volume" }),
      "an Ingress": ingress({}),
      "an Ingress that configures the controller": ingress({ "nginx.ingress.kubernetes.io/server-snippet": "location /x { return 200; }" }),
      "an EndpointSlice": { apiVersion: "discovery.k8s.io/v1", kind: "EndpointSlice", addressType: "IPv4", endpoints: [{ addresses: ["192.0.2.1"] }], ports: [{ port: 80 }] },
      Endpoints: { apiVersion: "v1", kind: "Endpoints", subsets: [{ addresses: [{ ip: "192.0.2.1" }], ports: [{ port: 80 }] }] },
      "a NetworkPolicy opening a way out": networkPolicy({ policyTypes: ["Egress"], egress: [{ to: [{ ipBlock: { cidr: "169.254.169.254/32" } }] }] }),
      "a ServiceAccount": accountOf(namespace, "e2e"),
      "a Role": roleOf(namespace, "e2e"),
      "a RoleBinding": { ...roleBindingOf(namespace), metadata: { name: "e2e-other", namespace } },
    };
    for (const [name, manifest] of Object.entries(refused)) mustBeRefused(`${name} of the account app`, tried(manifest), policy);
    const dry = ["--dry-run=server", as];
    mustBeRefused("the account app relabelling its namespace", tryRun("kubectl", ["label", "namespace", namespace, "pod-security.kubernetes.io/enforce=privileged", "--overwrite", ...dry]), policy);
    const relabel = { metadata: { labels: { "pod-security.kubernetes.io/enforce": "privileged" } } };
    mustBeRefused("the account app relabelling its namespace through its status", tryRun("kubectl", ["patch", "namespace", namespace, "--subresource=status", "--type=merge", "-p", JSON.stringify(relabel), ...dry]), policy);
    const relabelled = JSON.parse(kubectl(["get", "namespace", namespace, "-o", "json"]));
    Object.assign(relabelled.metadata.labels, relabel.metadata.labels);
    mustBeRefused("the account app relabelling its namespace through finalize", tryRun("kubectl", ["replace", "--raw", `/api/v1/namespaces/${namespace}/finalize?dryRun=All`, "-f", "-", as], { input: JSON.stringify(relabelled) }), policy);
    const annotate = { metadata: { annotations: { "nginx.ingress.kubernetes.io/server-snippet": "location /x { return 200; }" } } };
    mustBeRefused("the account app annotating an Ingress through its status", tryRun("kubectl", ["-n", namespace, "patch", "ingress", agents.name, "--subresource=status", "--type=merge", "-p", JSON.stringify(annotate), ...dry]), policy);
    mustBeRefused("the account app deleting the agent's NetworkPolicy", tryRun("kubectl", ["-n", namespace, "delete", "networkpolicy", "deny-all", ...dry]), policy);
    mustBeRefused("the account app deleting the agent's Service", tryRun("kubectl", ["-n", namespace, "delete", "service", "app", ...dry]), policy);
    mustBeRefused("the account app deleting the agent's claim", tryRun("kubectl", ["-n", namespace, "delete", "persistentvolumeclaim", agents.name, ...dry]), policy);
    mustBeRefused("the account app deleting a Service's endpoints", tryRun("kubectl", ["-n", namespace, "delete", "endpointslice", "-l", "kubernetes.io/service-name=app", ...dry]), policy);
    // Where the controller manager runs under one identity, it is that user which binds a volume to a claim.
    const binds = tryRun("kubectl", ["-n", namespace, "patch", "persistentvolumeclaim", agents.name, "--type=merge", "-p", JSON.stringify({ spec: { volumeName: "some-volume" } }), "--dry-run=server", "--as=system:kube-controller-manager", "--as-group=system:masters"]);
    if (!binds.ok) throw new Error(`the controller manager may not bind a claim of ${namespace} to a volume: ${binds.output}`);
    mustBeRefused("the account app saying where a Service is reached", tryRun("kubectl", ["-n", namespace, "patch", "service", reached.metadata.name, "--subresource=status", "--type=merge", "-p", JSON.stringify({ status: { loadBalancer: { ingress: [{ ip: "192.0.2.1" }] } } }), ...dry]), policy);
    // What a StatefulSet of it asks for is made by Kubernetes' controller.
    mustBeRefused("a StatefulSet's claim naming a volume", tried(confinedClaim(namespace, { volumeName: "some-volume" }), "--as=system:serviceaccount:kube-system:statefulset-controller"), policy);
  } finally {
    kubectl(["-n", namespace, "delete", "rolebinding", "e2e"]);
    kubectl(["-n", namespace, "delete", `persistentvolumeclaim/${agents.name}`, `ingress/${agents.name}`, `service/${reached.metadata.name}`]);
  }
}

/** The agent's account as the cluster sees it: nothing beyond its confinement. */
function checkRights(release, prefix) {
  const as = `--as=${agentAccount(release)}`;
  for (const [verb, what, ...where] of [["get", "secrets", "-n", "kube-system"], ["list", "secrets", "-A"], ["create", "pods", "-n", "kube-system"], ["bind", "clusterroles"], ["create", "serviceaccounts", "-n", "kube-system"], ["create", "roles", "-n", "kube-system"], ["escalate", "roles/app", "-n", "kube-system"], ["bind", "roles/app", "-n", "kube-system"]]) {
    const answer = tryRun("kubectl", ["auth", "can-i", verb, what, as, ...where]).output.trim();
    if (!answer.startsWith("no")) throw new Error(`${as} can ${verb} ${what} ${where.join(" ")}: ${answer}`);
  }
  const refused = (name, manifest, ...says) => {
    const result = tryRun("kubectl", ["create", "--dry-run=server", as, "-f", "-"], { input: JSON.stringify(manifest) });
    mustBeRefused(name, result, ...says);
  };
  const policy = `ValidatingAdmissionPolicy '${release}-confinement'`;
  const binding = (namespace, roleName, subject) => ({
    apiVersion: "rbac.authorization.k8s.io/v1", kind: "RoleBinding", metadata: { name: "agent", namespace },
    roleRef: { apiGroup: "rbac.authorization.k8s.io", kind: "ClusterRole", name: roleName },
    subjects: [subject ?? { kind: "ServiceAccount", name: release, namespace: release }],
  });
  const state = `${prefix}-state`;
  refused("a privileged pod", { apiVersion: "v1", kind: "Pod", metadata: { name: "p", namespace: state }, spec: { containers: [{ name: "c", image: "busybox", securityContext: { privileged: true } }] } });
  refused("a claim with a volumeName", { apiVersion: "v1", kind: "PersistentVolumeClaim", metadata: { name: "c", namespace: `${prefix}-closures` }, spec: { accessModes: ["ReadWriteOnce"], resources: { requests: { storage: "1Gi" } }, volumeName: "some-volume" } }, policy);
  refused("a RoleBinding in kube-system", binding("kube-system", `${release}-namespace`), policy);
  refused("a RoleBinding in the release namespace", binding(release, `${release}-namespace`), policy);
  // RBAC refuses a role the agent may not bind before any admission policy is asked.
  refused("a RoleBinding to another role", binding(state, "cluster-admin"), policy, "attempting to grant RBAC permissions not currently held");
  refused("a RoleBinding to another subject", binding(state, `${release}-namespace`, { kind: "ServiceAccount", name: "default", namespace: "default" }), policy);
  // The release namespace's routes are the charts': the Role gives the agent the making of none.
  const ingress = (name, service, namespace = release, annotations = {}) => ({ apiVersion: "networking.k8s.io/v1", kind: "Ingress", metadata: { name, namespace, annotations }, spec: { rules: [{ host: "x.example.com", http: { paths: [{ path: "/", pathType: "Prefix", backend: { service: { name: service, port: { number: 80 } } } }] } }] } });
  refused("an Ingress in the release namespace", ingress("control-plane-x", "x"), 'cannot create resource "ingresses"');
  refused("an Ingress that configures the controller", ingress("control-plane-x", "x", state, { "nginx.ingress.kubernetes.io/server-snippet": "location /x { return 200; }" }), policy);
  const slice = (name, namespace, service) => ({ apiVersion: "discovery.k8s.io/v1", kind: "EndpointSlice", metadata: { name, namespace, labels: { "kubernetes.io/service-name": service, "endpointslice.kubernetes.io/managed-by": "telo-agent" } }, addressType: "IPv4", ports: [{ name: "p80", port: 20000, protocol: "TCP" }], endpoints: [] });
  refused("an EndpointSlice of another Service in the release namespace", slice("x", release, "x"), policy);
  refused("an EndpointSlice where no application runs", slice("app-activator", state, "app"), policy);
  refused("a Service with an external address", { apiVersion: "v1", kind: "Service", metadata: { name: "s", namespace: state }, spec: { ports: [{ port: 80 }], externalIPs: ["192.0.2.1"] } }, policy);
  // Who reaches its pod is the chart's to say, but for the claimants of an offering at the activator's ports.
  const labels = (name) => ({ "kubernetes.io/metadata.name": name, "deploy.telo.run/install": release });
  const admitting = (change = () => {}) => {
    const peer = { namespaceSelector: { matchLabels: labels(`${prefix}-app-e2e`) } };
    const manifest = {
      apiVersion: "networking.k8s.io/v1", kind: "NetworkPolicy",
      metadata: { name: `${release}-offering-0123456789abcdef`, namespace: release, ownerReferences: [{ apiVersion: "v1", kind: "Service", name: `${release}-relay`, uid: "e2e" }] },
      spec: { podSelector: { matchLabels: { "deploy.telo.run/role": "agent", "deploy.telo.run/install": release } }, policyTypes: ["Ingress"], ingress: [{ from: [peer], ports: [{ protocol: "TCP", port: 10000 }, { protocol: "TCP", port: 20000 }] }] },
    };
    change(manifest, manifest.spec.ingress[0], peer);
    return manifest;
  };
  const written = tryRun("kubectl", ["create", "--dry-run=server", as, "-f", "-"], { input: JSON.stringify(admitting()) });
  if (!written.ok) throw new Error(`the agent may not admit an offering's claimants to its activator: ${written.output}`);
  refused("a NetworkPolicy x in the release namespace", admitting((policy) => { policy.metadata.name = "x"; }), policy);
  refused("one the relay Service does not own", admitting((policy) => { delete policy.metadata.ownerReferences; }), policy);
  refused("one selecting every pod", admitting((policy) => { policy.spec.podSelector = {}; }), policy);
  refused("one opening a way out", admitting((policy) => { policy.spec.policyTypes.push("Egress"); policy.spec.egress = [{}]; }), policy);
  refused("one admitting everybody", admitting((_, rule) => { delete rule.from; }), policy);
  refused("one admitting an address", admitting((_, rule) => { rule.from = [{ ipBlock: { cidr: "0.0.0.0/0" } }]; }), policy);
  refused("one admitting a session", admitting((_, rule, peer) => { peer.namespaceSelector.matchLabels = labels(`${prefix}-session-e2e`); }), policy);
  const pods = { matchLabels: { "deploy.telo.run/workload": "app", "deploy.telo.run/app-label": "e2e" } };
  const inStage = (podSelector) => admitting((_, rule, peer) => { peer.namespaceSelector.matchLabels = labels(`${prefix}-stage-e2e`); if (podSelector) peer.podSelector = podSelector; });
  const sharing = tryRun("kubectl", ["create", "--dry-run=server", as, "-f", "-"], { input: JSON.stringify(inStage(pods)) });
  if (!sharing.ok) throw new Error(`the agent may not admit a claimant in a stage's namespace to its activator: ${sharing.output}`);
  refused("one admitting every application of a stage", inStage(), policy);
  refused("one admitting every application of a stage by a label they share", inStage({ matchLabels: { "deploy.telo.run/workload": "app" } }), policy);
  refused("one admitting pods of an application's own namespace", admitting((_, rule, peer) => { peer.podSelector = pods; }), policy);
  refused("one admitting another install", admitting((_, rule, peer) => { peer.namespaceSelector.matchLabels["deploy.telo.run/install"] = "other"; }), policy);
  refused("one admitting to the relay", admitting((_, rule) => { rule.ports = [{ protocol: "TCP", port: 8443 }]; }), policy);
  refused("one admitting to a range", admitting((_, rule) => { rule.ports = [{ protocol: "TCP", port: 10000, endPort: 19999 }]; }), policy);
  mustBeRefused("deleting the chart's NetworkPolicy", tryRun("kubectl", ["-n", release, "delete", "networkpolicy", agentNameOf(release), "--dry-run=server", as]), policy);
  // A namespace the agent did not make, which its rights alone let it delete: the release's own. (`default` would prove
  // nothing: the API server keeps it from deletion itself, before the policy is asked.)
  const deleted = tryRun("kubectl", ["delete", "namespace", release, "--dry-run=server", as]);
  if (deleted.ok) throw new Error(`the dry run deleting namespace ${release} as the agent succeeded; it must be refused`);
  if (!deleted.output.includes(policy)) throw new Error(`deleting namespace ${release} is refused, but not by ${policy}:\n${deleted.output}`);
  console.log(`refused as the agent: deleting namespace ${release}`);
}

const hostOf = (configuration, { label }) => `${label}.${configuration.baseDomain ?? BASE_DOMAIN}`;

/** Deploys the probe application to the target and returns where it is and the host it is routed at. */
async function deployApp(configuration, target, prefix) {
  const project = `e2e-${configuration.name}`;
  teloCli(["deploy", APP, "--create", "--project", project, "-s", "production", "--target", target, "--telo", thisTelo()], { stdio: ["ignore", "pipe", "inherit"] });
  const { place } = await until("the application has a workload", 120, () => {
    const [place] = placesIn(prefix);
    return { ok: place !== undefined, place, detail: "none yet" };
  });
  await until(`the application of ${place.namespace} is available`, 240, () => ({
    ok: tryRun("kubectl", ["-n", place.namespace, "wait", "--for=condition=available", "deploy", "--all", "--timeout=5s"]).ok,
  }));
  return { ...place, host: hostOf(configuration, place) };
}

/** What a pod with these labels says of a shell command it runs in `namespace`, ended within `seconds`. */
async function saidIn(namespace, command, labels = {}, seconds = 120) {
  const probe = {
    apiVersion: "v1", kind: "Pod", metadata: { name: "reach-probe", namespace, labels },
    spec: {
      restartPolicy: "Never",
      securityContext: { runAsNonRoot: true, runAsUser: 1000, seccompProfile: { type: "RuntimeDefault" } },
      containers: [{ name: "probe", image: BUSYBOX_IMAGE, command: ["sh", "-c", command], securityContext: { allowPrivilegeEscalation: false, capabilities: { drop: ["ALL"] } } }],
    },
  };
  kubectl(["create", "-f", "-"], { input: JSON.stringify(probe) });
  await until(`the probe of ${namespace} ends`, seconds, () => ({ ok: /Succeeded|Failed/.test(kubectl(["-n", namespace, "get", "pod", "reach-probe", "-o", "jsonpath={.status.phase}"])) }));
  const said = kubectl(["-n", namespace, "logs", "reach-probe"]);
  // Waited for: the next of the namespace has its name.
  kubectl(["-n", namespace, "delete", "pod", "reach-probe", "--grace-period=0", "--force"]);
  return said;
}

/** Which of the `addresses` (host:port) a pod with these labels connects to from `namespace`. */
async function reachedFrom(namespace, addresses, labels = {}) {
  const said = await saidIn(namespace, addresses.map((address) => `nc -z -w 3 ${address.replace(/:(?=[^:]*$)/, " ")} && echo "REACHED ${address}" || echo "BLOCKED ${address}"`).join("; "), labels);
  const lines = said.split("\n");
  const unsaid = addresses.filter((address) => !lines.includes(`REACHED ${address}`) && !lines.includes(`BLOCKED ${address}`));
  if (unsaid.length > 0) throw new Error(`the reach probe of ${namespace} says nothing of ${unsaid.join()}: ${said}`);
  return addresses.filter((address) => lines.includes(`REACHED ${address}`));
}

/** A pod of an application cannot connect to `what`: each of the `addresses` (host:port) is refused or dropped. */
async function checkUnreachable(prefix, what, addresses) {
  await until("an application namespace", 30, () => ({ ok: releaseNamespaces(prefix).length > 0 }));
  const reached = await reachedFrom(releaseNamespaces(prefix)[0], addresses);
  if (reached.length > 0) throw new Error(`an application pod reached ${what}: ${reached.join()}`);
  console.log(`an application pod cannot reach ${what}`);
}

/** The id of a project, which a target's list of those with namespace access holds. */
function projectId(project) {
  const listed = JSON.parse(teloCli(["deploy", "projects", "list", "-o", "json"]));
  return listed.projects.find((one) => one.slug === project)?.id ?? (() => { throw new Error(`project ${project} is not among ${JSON.stringify(listed)}`); })();
}
const allowAccess = (target, ids) => teloCli(["deploy", "targets", "update", target, "--set", `namespaceAccess.allowedProjectIds=${JSON.stringify(ids)}`]);

/** Offers what the app `app` supplies to its own project, and waits until it said what that is. */
async function offer(name, app, project) {
  teloCli(["deploy", "offerings", "create", name, app, "-s", "production", "--project", project, "--allow-project", project]);
  await until("the offering says what it supplies", 180, () => {
    const result = telo(["deploy", "offerings", "list"]);
    return { ok: result.ok && result.output.includes("postgres/DatabaseAccess"), detail: result.output };
  });
}

/**
 * Two applications of one stage: each Service leads to its own pod alone, and neither's pods reach the other's. One
 * with a public `host` has a Service; one with no port routed or claimed has none, and is tried at its pod alone.
 */
async function checkNeighbours(prefix, one, other) {
  const store = `closure-store.${prefix}-closures.svc.cluster.local:8080`;
  for (const [from, to] of [[one, other], [other, one]]) {
    const pods = podsOfPlace(to).map((pod) => pod.status.podIP).sort();
    if (pods.length === 0) throw new Error(`${to.label} has no pod to try`);
    const neighbour = [`${pods[0]}:8080`];
    const service = JSON.parse(kubectl(["-n", to.namespace, "get", "services", "-o", "json"])).items.find(({ metadata }) => metadata.name === to.app);
    if (to.host && !service) throw new Error(`${to.label} is public at ${to.host} and has no Service ${to.app}`);
    if (service) {
      const { items } = JSON.parse(kubectl(["-n", to.namespace, "get", "endpointslices", "-l", `kubernetes.io/service-name=${to.app}`, "-o", "json"]));
      const led = items.flatMap((slice) => (slice.endpoints ?? []).flatMap((endpoint) => endpoint.addresses)).sort();
      if (!isDeepStrictEqual(led, pods)) throw new Error(`Service ${to.app} leads to ${led.join() || "nothing"}, and its application's pods are ${pods.join()}`);
      neighbour.push(addressOfPlace(to, service.spec.ports[0].port));
    }
    // What an application's pod is let to reach shows that the probe is under its policies.
    await until(`a pod of ${from.label} reaches ${store}`, 60, async () => {
      const reached = await reachedFrom(from.namespace, [store, ...neighbour], from.pods);
      if (reached.some((address) => neighbour.includes(address))) throw new Error(`${from.label} reaches its neighbour ${to.label}: ${reached.join()}`);
      return { ok: reached.includes(store), detail: "nothing" };
    });
  }
  console.log(`${one.label} and ${other.label} are in ${one.namespace} and reach nothing of each other's`);
}

/**
 * An application of a listed project acts in its own namespace, and may no more once the project is off the list, its
 * pods running on; an offering of it is claimed from; and who claims reaches its port and not its provisioner's, while
 * an application that claims nothing (`bystander`) reaches neither.
 */
async function checkOfferings(configuration, target, prefix, bystander) {
  const project = `e2e-${configuration.name}`;
  const deploy = (path) => telo(["deploy", path, "--create", "--project", project, "-s", "production", "--target", target, "--telo", thisTelo()]);
  const madeSince = (before) => placesIn(prefix).find(({ label }) => !before.some((one) => one.label === label)) ?? (() => { throw new Error(`no application was made beside ${JSON.stringify(before)}`); })();
  const podOf = (place) => podsOfPlace(place)[0];

  const before = placesIn(prefix);
  const unlisted = deploy(PROVISIONER_APP);
  if (unlisted.ok || !unlisted.output.includes(`does not allow namespace access for project ${project}`)) throw new Error(`a project off the list is not refused namespace access: ${unlisted.output}`);
  allowAccess(target, [projectId(project)]);
  const deployed = deploy(PROVISIONER_APP);
  if (!deployed.ok) throw new Error(`the provisioner is not deployed: ${deployed.output}`);
  const provisioner = madeSince(before);
  // Made by the application itself, as it started.
  kubectl(["-n", provisioner.namespace, "get", "configmap", "made"]);
  if (provisioner.namespace !== `${prefix}-app-${provisioner.label}`) throw new Error(`an application with namespace access is in ${provisioner.namespace}, not in one of its own`);
  const plain = podOf(bystander).spec;
  if (plain.serviceAccountName !== "default" || plain.automountServiceAccountToken !== false) throw new Error(`an application that asks for no namespace access runs as ${plain.serviceAccountName} in ${bystander.namespace}`);

  await offer("e2e", "provisioner", project);
  const others = placesIn(prefix);
  const claiming = deploy(CLAIMANT_APP);
  if (!claiming.ok) throw new Error(`the claimant is not deployed: ${claiming.output}`);
  const claimant = madeSince(others);
  // Of one stage: only its pods' labels tell who claims from who does not.
  if (claimant.namespace !== bystander.namespace) throw new Error(`two applications of one stage are in ${claimant.namespace} and ${bystander.namespace}`);
  const pod = podOf(provisioner);
  const [entry, ...entries] = JSON.parse(kubectl(["-n", provisioner.namespace, "get", "service", provisioner.app, "-o", "json"])).spec.ports;
  const ports = pod.spec.containers.find((container) => container.name === "app").ports.map((port) => port.containerPort);
  const called = ports.filter((port) => port !== entry.targetPort);
  if (entries.length !== 0 || called.length !== 1) throw new Error(`Service app of ${provisioner.namespace} has ${entries.length + 1} entries for ports ${ports.join()}: one, and none for the provisioner's`);
  const claimed = addressOfPlace(provisioner, entry.port);
  const addresses = [claimed, `${pod.status.podIP}:${called[0]}`];
  // A network learns of a pod's address a moment after the pod runs, and lets it nowhere before. A probe is labelled as
  // the application's own pods are, so it is under the policies that select them.
  await until(`${claimant.label} reaches ${claimed}`, 60, async () => {
    const reached = await reachedFrom(claimant.namespace, addresses, claimant.pods);
    if (reached.includes(addresses[1])) throw new Error(`the claimant reaches the provisioner's port ${addresses[1]}`);
    return { ok: reached.join() === claimed, detail: reached.join() || "nothing" };
  });
  const elsewhere = await reachedFrom(bystander.namespace, addresses, bystander.pods);
  if (elsewhere.length > 0) throw new Error(`an application that claims nothing reaches ${elsewhere.join()}`);
  await checkNeighbours(prefix, claimant, bystander);
  checkApplicationConfined(configuration.release, provisioner.namespace);
  await checkOfferingSleeps(configuration, target, prefix, { project, madeSince, bystander, provisioner, claimant, claimed });

  const woken = podOf(provisioner);
  allowAccess(target, []);
  await until(`the rights in ${provisioner.namespace} are gone`, 60, () => {
    const left = tryRun("kubectl", ["-n", provisioner.namespace, "get", "roles,rolebindings", "-o", "name"]);
    return { ok: left.ok && !left.output.includes("/app"), detail: left.output };
  });
  const may = tryRun("kubectl", ["-n", provisioner.namespace, "auth", "can-i", "get", "configmaps", `--as=system:serviceaccount:${provisioner.namespace}:app`]).output.trim();
  if (!may.startsWith("no")) throw new Error(`the application of ${provisioner.namespace} may still act there: ${may}`);
  if (podOf(provisioner)?.metadata.uid !== woken.metadata.uid) throw new Error(`taking the project off the list remade the pod of ${provisioner.namespace}`);
  // The nodes are the sessions' from here on.
  for (const app of ["provisioner", "provisioner-beside", "claimant"]) teloCli(["deploy", "suspend", app, "-s", "production", "--project", project]);
  console.log(`${claimant.label} claims from ${provisioner.label}, which acted in its namespace while its project was listed`);
}

/**
 * An offering that scales to zero is stopped though somebody claims from it, and a connection of who claims starts it and
 * is answered. Asleep, its port and the activator's are reached by nobody else: not by an application that claims
 * nothing, nor from a namespace labelled as a session's, as another install's application's or as nobody's; and who
 * claims from it reaches another offering that sleeps neither way. Its policy is one through all of it.
 */
async function checkOfferingSleeps(configuration, target, prefix, { project, madeSince, bystander, provisioner, claimant, claimed }) {
  const { release } = configuration;
  const before = placesIn(prefix);
  const beside = "provisioner-beside";
  const deployed = telo(["deploy", PROVISIONER_APP, "--create", "--accept-source", "--name", beside, "--project", project, "-s", "production", "--target", target, "--telo", thisTelo()]);
  if (!deployed.ok) throw new Error(`another provisioner is not deployed: ${deployed.output}`);
  const another = madeSince(before);
  teloCli(["deploy", "offerings", "create", "e2e-beside", beside, "-s", "production", "--project", project, "--allow-project", project]);
  for (const app of ["provisioner", beside]) teloCli(["deploy", "scale", app, "-s", "production", "--project", project, "--scale-to-zero"]);

  const admits = () => JSON.parse(kubectl(["-n", release, "get", "networkpolicies", "-l", "deploy.telo.run/machine", "-o", "json"])).items.map((policy) => ({ name: policy.metadata.name, uid: policy.metadata.uid, generation: policy.metadata.generation, spec: policy.spec }));
  const instances = (place) => podsOfPlace(place).length;
  for (const place of [provisioner, another]) await untilAsleep(place);
  const held = (place) => {
    const slice = activatorSlice(place);
    // A port with a public address is listened for among the routing layer's, any other among the claimants'.
    const routed = kubectl(["-n", place.namespace, "get", "ingresses", "-o", "name"]).trim() !== "";
    const [least, most] = routed ? [20000, 29999] : [10000, 19999];
    if (slice.ports.length !== 1 || !(slice.ports[0].port >= least && slice.ports[0].port <= most)) throw new Error(`app-activator of ${place.namespace} names ports ${JSON.stringify(slice.ports)}: one from ${least} to ${most}`);
    return `${slice.endpoints[0].addresses[0]}:${slice.ports[0].port}`;
  };
  const asleep = admits();
  const [{ from, ports }] = asleep[0]?.spec.ingress ?? [{}];
  // The claimant's pods, and none of the other applications of its stage's.
  const admitted = [{ namespaceSelector: { matchLabels: { "kubernetes.io/metadata.name": claimant.namespace, "deploy.telo.run/install": release } }, podSelector: { matchLabels: claimant.pods } }];
  if (asleep.length !== 1 || !isDeepStrictEqual(from, admitted) || ports.map((port) => port.port).join() !== held(provisioner).split(":").at(-1)) throw new Error(`the agent's pod admits ${JSON.stringify(asleep)}: ${claimant.label} at ${held(provisioner)} alone`);

  const addresses = [claimed, held(provisioner)];
  const theirs = [claimed.replace(provisioner.namespace, another.namespace), held(another)];
  const nobody = async (who, namespace, tried, labels) => {
    const reached = await reachedFrom(namespace, tried, labels);
    if (reached.length > 0) throw new Error(`${who} reaches ${reached.join()} while the offering sleeps`);
    console.log(`${who} reaches nothing of an offering that sleeps`);
  };
  await nobody("an application that claims nothing", bystander.namespace, addresses, bystander.pods);
  await nobody("an application that claims from another offering", claimant.namespace, theirs, claimant.pods);
  // Namespaces of nobody's network policies, so that what keeps them out is who the agent's pod and the offering admit.
  const strangers = {
    "a session": [`${prefix}-session-e2e-stranger`, { "deploy.telo.run/role": "session", "deploy.telo.run/install": release }],
    "another install's application": [`${prefix}-app-e2e-stranger`, { "deploy.telo.run/role": "environment", "deploy.telo.run/install": "other" }],
    "a namespace of nobody's": ["e2e-stranger", {}],
  };
  for (const [who, [namespace, labels]] of Object.entries(strangers)) {
    apply(JSON.stringify({ apiVersion: "v1", kind: "Namespace", metadata: { name: namespace, labels } }));
    try {
      // Made by Kubernetes a moment after the namespace, and no pod is admitted before.
      await until(`the account default of ${namespace}`, 60, () => ({ ok: tryRun("kubectl", ["-n", namespace, "get", "serviceaccount", "default"]).ok }));
      await nobody(who, namespace, addresses, {});
    } finally {
      kubectl(["delete", "namespace", namespace, "--wait=true"]);
    }
  }
  if (instances(provisioner) !== 0 || instances(another) !== 0) throw new Error("whoever claims nothing of an offering woke it");

  const answered = await saidIn(claimant.namespace, `wget -T 180 -q -O - http://${claimed}/`, claimant.pods, 240);
  if (!answered.includes("data")) throw new Error(`the connection that woke ${provisioner.label} is answered ${answered || "nothing"}`);
  await until(`${provisioner.label} runs and nothing of it leads to the agent`, 60, () => ({ ok: instances(provisioner) === 1 && activatorSlice(provisioner) === undefined, detail: `${instances(provisioner)} instances` }));
  if (JSON.stringify(admits()) !== JSON.stringify(asleep)) throw new Error(`waking changed who the agent's pod admits: ${JSON.stringify(asleep)} is ${JSON.stringify(admits())}`);
  // What the rest of the run looks at runs.
  for (const app of ["provisioner", beside]) teloCli(["deploy", "scale", app, "-s", "production", "--project", project, "--no-scale-to-zero"]);
  await until("both offerings run, and the agent's pod admits nobody of theirs", 180, () => ({ ok: instances(provisioner) === 1 && instances(another) === 1 && admits().length === 0, detail: `${instances(provisioner)} and ${instances(another)} instances, ${admits().length} policies` }));
  console.log(`${claimant.label} woke ${provisioner.label}, which slept while nobody used it`);
}

const untilAsleep = (place) =>
  until(`${place.label} is stopped once nobody uses it`, 900, () => ({ ok: podsOfPlace(place).length === 0 && activatorSlice(place) !== undefined, detail: `${podsOfPlace(place).length} instances` }));

const checkRelayUnreachable = (prefix, release) =>
  checkUnreachable(prefix, "the agent's relay", [`${kubectl(["-n", release, "get", "service", `${release}-relay`, "-o", "jsonpath={.spec.clusterIP}"]).trim()}:8443`]);

/** The agent that holds the Lease made the relay's EndpointSlice: it alone manages it and the relay Service owns it. */
async function checkRelaySlices(release) {
  await until(`the relay's EndpointSlice is made by the agent and owned by Service ${release}-relay`, 120, () => {
    const listed = tryRun("kubectl", ["-n", release, "get", "endpointslices", "-l", `kubernetes.io/service-name=${release}-relay`, "-o", "json", "--show-managed-fields"]);
    if (!listed.ok) return { ok: false, detail: listed.output };
    const slices = JSON.parse(listed.stdout).items.filter((slice) => (slice.endpoints ?? []).length > 0);
    const managers = slices.flatMap((slice) => (slice.metadata.managedFields ?? []).map((entry) => entry.manager));
    const owners = slices.flatMap((slice) => (slice.metadata.ownerReferences ?? []).map((owner) => `${owner.kind}/${owner.name}`));
    const ok = slices.length > 0 && managers.every((manager) => manager === "telo-agent") && owners.every((owner) => owner === `Service/${release}-relay`);
    return { ok, detail: `${slices.length} slice(s), managers ${managers.join(",")}, owners ${owners.join(",")}` };
  });
}

/** The application answers through its route, over whichever layer the configuration routes on. */
async function checkAnswers({ host }, route) {
  const target = route === "gateway"
    ? ["-n", ENVOY_GATEWAY.namespace, "port-forward", `svc/${kubectl(["-n", ENVOY_GATEWAY.namespace, "get", "svc", "-l", "gateway.envoyproxy.io/owning-gateway-name", "-o", "jsonpath={.items[0].metadata.name}"])}`, "18081:80"]
    : ["-n", "ingress-nginx", "port-forward", "svc/ingress-nginx-controller", "18081:80", "18443:443"];
  const forwarding = spawn("kubectl", target, { stdio: "ignore" });
  try {
    await until(`${host} answers through ${route}`, 180, async () => {
      for (const url of ["https://127.0.0.1:18443/probe", "http://127.0.0.1:18081/probe"]) {
        const result = tryRun("curl", ["-fsS", "-k", "-m", "5", "-H", `Host: ${host}`, url]);
        if (result.ok && result.output.includes("probe")) return { ok: true };
      }
      return { ok: false, detail: "no answer" };
    });
  } finally {
    forwarding.kill();
  }
}

/**
 * An application nobody connects to is stopped and its connections led to the agent, beside Kubernetes' own slices of
 * its Service; no application reaches the activator; and the next request starts it and is answered. The agent stops it
 * 600 seconds after the last connection, a time nothing shortens.
 */
async function checkSleepsAndWakes(place, route, prefix, release) {
  const { namespace, app, host } = place;
  const slicesOf = () => JSON.parse(kubectl(["-n", namespace, "get", "endpointslices", "-l", `kubernetes.io/service-name=${app}`, "-o", "json"])).items;
  const managedBy = (manager) => slicesOf().filter((slice) => slice.metadata.labels["endpointslice.kubernetes.io/managed-by"] === manager).map((slice) => slice.metadata.name);
  const instances = () => podsOfPlace(place).length;
  const own = managedBy("endpointslice-controller.k8s.io");
  await until(`the application of ${namespace} is stopped once nobody uses it`, 900, () => ({ ok: instances() === 0 && managedBy("telo-agent").join() === `${app}-activator`, detail: `${instances()} instances, slices of the agent's: ${managedBy("telo-agent").join() || "none"}` }));
  const kept = managedBy("endpointslice-controller.k8s.io");
  if (own.length === 0 || own.some((name) => !kept.includes(name))) throw new Error(`Kubernetes' own slices of ${namespace} were ${own.join()} and are ${kept.join()}`);
  const activator = slicesOf().find((slice) => slice.metadata.name === `${app}-activator`);
  const [endpoint] = activator.endpoints;
  if (endpoint.targetRef?.kind !== "Pod" || endpoint.targetRef.namespace !== release) throw new Error(`${app}-activator leads to ${JSON.stringify(endpoint)}, not to the agent's pod`);
  await checkUnreachable(prefix, "the activator", [`${endpoint.addresses[0]}:${activator.ports[0].port}`]);
  if (instances() !== 0) throw new Error(`an application pod woke ${namespace}`);
  await checkAnswers({ host }, route);
  await until(`${namespace} runs and nothing of it leads to the agent`, 60, () => ({ ok: instances() === 1 && managedBy("telo-agent").length === 0, detail: `${instances()} instances, slices of the agent's: ${managedBy("telo-agent").join() || "none"}` }));
  // The sidecar's request equals its limit, so the pod it joins stays Guaranteed.
  for (const pod of podsOfPlace(place)) {
    if (pod.status.qosClass !== "Guaranteed") throw new Error(`the pod ${pod.metadata.name} of ${namespace} is ${pod.status.qosClass}, not Guaranteed`);
  }
  console.log(`${namespace} slept while nobody used it and its next request started it`);
}

/**
 * Session hosts reach the session router: its two pods ready (each once it holds the agent's table), and a host
 * below the base domain that no session holds answered `404 host_unrouted` by the router through the one wildcard
 * Ingress, under the wildcard certificate of `routing.ingressTlsSecret`.
 */
async function checkSessionHosts(prefix) {
  const edge = `${prefix}-edge`;
  await until(`the session router's pods ready in ${edge}`, 240, () => {
    const result = tryRun("kubectl", ["-n", edge, "get", "deploy", "router", "-o", "jsonpath={.status.readyReplicas}"]);
    return { ok: result.ok && result.output.trim() === "2", detail: result.output };
  });
  const ingress = JSON.parse(kubectl(["-n", edge, "get", "ingress", "router", "-o", "json"]));
  if (ingress.spec.rules?.[0]?.host !== `*.${BASE_DOMAIN}` || ingress.spec.tls?.length !== 1) {
    throw new Error(`the session hosts' Ingress is not one wildcard rule with one certificate: ${JSON.stringify(ingress.spec)}`);
  }
  const forwarding = spawn("kubectl", ["-n", "ingress-nginx", "port-forward", "svc/ingress-nginx-controller", "18444:443"], { stdio: "ignore" });
  try {
    await until("an unknown session host is answered by the session router", 180, () => {
      const result = tryRun("curl", ["-sS", "-k", "-m", "5", "-o", "-", "-w", "\n%{http_code}", "-H", `Host: k3x9q2nosess.${BASE_DOMAIN}`, "https://127.0.0.1:18444/"]);
      const lines = result.output.trim().split("\n");
      return { ok: lines.at(-1) === "404" && result.output.includes("host_unrouted"), detail: result.output };
    });
  } finally {
    forwarding.kill();
  }
}

// ---------------------------------------------------------------------------------------------
// Sessions: the control plane's `/runner/v1`, as a client signed in to its own accounts speaks it.

const base64url = (bytes) => Buffer.from(bytes).toString("base64url");
const sha256 = (bytes) => createHash("sha256").update(bytes).digest();

/** One HTTP exchange, read whole. `connectTo` sends it to another place than the URL's host (a port-forward), the
 *  URL itself — the Host, the TLS server name, what a DPoP proof names — unchanged. */
function exchange(method, url, { headers = {}, body, connectTo, ca } = {}) {
  const target = new URL(url);
  const secure = target.protocol === "https:";
  const send = secure ? httpsRequest : httpRequest;
  const options = {
    method,
    host: connectTo?.host ?? target.hostname,
    port: connectTo?.port ?? (target.port || (secure ? 443 : 80)),
    path: `${target.pathname}${target.search}`,
    headers: { host: target.host, ...headers },
    // The routing layer's certificate is the e2e's own, self-signed, unless `ca` is the authority it must chain to.
    ...(secure ? { servername: target.hostname, rejectUnauthorized: ca !== undefined, ...(ca !== undefined ? { ca } : {}) } : {}),
    timeout: 30_000,
  };
  return new Promise((resolve, reject) => {
    const sent = send(options, (answer) => {
      const chunks = [];
      answer.on("data", (chunk) => chunks.push(chunk));
      answer.on("end", () => resolve({ status: answer.statusCode, headers: answer.headers, text: Buffer.concat(chunks).toString("utf8") }));
      answer.on("error", reject);
    });
    sent.on("timeout", () => sent.destroy(new Error(`${method} ${url}: no answer within 30 s`)));
    sent.on("error", reject);
    if (body !== undefined) sent.write(body);
    sent.end();
  });
}

function jsonOf(answer) {
  try {
    return JSON.parse(answer.text);
  } catch {
    return undefined;
  }
}

/**
 * A client of the control plane's runner protocol (`packages/runner-protocol/README.md`): signed in as the
 * control plane's owner at its own sign-in page with a sign-in code, its tokens bound to an ES256 key of its own
 * (RFC 9449), one access token per audience — the control plane, and each session origin.
 */
class RunnerClient {
  /** `origin`: the page the client plays, whose Origin its token requests carry and whose callback it signs in to. */
  constructor(address, { origin } = {}) {
    this.address = address;
    this.origin = origin;
    const { privateKey, publicKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
    this.key = privateKey;
    const { kty, crv, x, y } = publicKey.export({ format: "jwk" });
    this.jwk = { kty, crv, x, y };
    // The last DPoP nonce each origin gave, and the access token held for each audience.
    this.nonces = new Map();
    this.tokens = new Map();
    this.allowedOrigin = undefined;
  }

  proof(method, url, accessToken) {
    const target = new URL(url);
    const claims = { htm: method, htu: `${target.origin}${target.pathname}`, iat: Math.floor(Date.now() / 1000), jti: base64url(randomBytes(16)) };
    if (accessToken) claims.ath = base64url(sha256(accessToken));
    const nonce = this.nonces.get(target.origin);
    if (nonce) claims.nonce = nonce;
    const signed = `${base64url(JSON.stringify({ typ: "dpop+jwt", alg: "ES256", jwk: this.jwk }))}.${base64url(JSON.stringify(claims))}`;
    const signature = signBytes("sha256", Buffer.from(signed), { key: this.key, dsaEncoding: "ieee-p1363" });
    return `${signed}.${base64url(signature)}`;
  }

  noted(url, answer) {
    const nonce = answer.headers["dpop-nonce"];
    if (typeof nonce === "string") this.nonces.set(new URL(url).origin, nonce);
  }

  /** One token request as a page of `origin` (this client's where left out) sends it, whatever the answer. */
  async rawToken(fields, origin = this.origin) {
    const url = `${this.address}/oauth/token`;
    const answer = await exchange("POST", url, {
      headers: { "content-type": "application/x-www-form-urlencoded", dpop: this.proof("POST", url), ...(origin ? { origin } : {}) },
      body: new URLSearchParams(fields).toString(),
    });
    this.noted(url, answer);
    return answer;
  }

  /** A token request, sent again once with the nonce its refusal gives. */
  async token(fields, origin = this.origin) {
    for (let attempt = 0; attempt < 2; attempt++) {
      const answer = await this.rawToken(fields, origin);
      const said = jsonOf(answer);
      if (said?.error === "use_dpop_nonce" && attempt === 0) continue;
      if (answer.status !== 200 || said?.token_type !== "DPoP") throw new Error(`the token endpoint answered ${answer.status}: ${answer.text}`);
      this.allowedOrigin = answer.headers["access-control-allow-origin"];
      return said;
    }
    throw new Error("the token endpoint refused the nonce it gave");
  }

  /** The authorization request of Studio's client (PKCE), redirecting to `redirect`: its request id and verifier. */
  async authorize(redirect) {
    const verifier = base64url(randomBytes(32));
    const authorize = new URLSearchParams({
      response_type: "code", client_id: "studio", redirect_uri: redirect, state: "e2e",
      code_challenge: base64url(sha256(verifier)), code_challenge_method: "S256",
    });
    const begun = await exchange("GET", `${this.address}/oauth/authorize?${authorize}`);
    if (begun.status !== 303) throw new Error(`the authorization request was answered ${begun.status}: ${begun.text}`);
    const request = new URL(begun.headers.location, this.address).searchParams.get("request");
    return { request, verifier, redirect };
  }

  /** The sign-in page of the authorization request `begun`, as a browser shows it. */
  async signInPage(begun) {
    const page = await exchange("GET", `${this.address}/sign-in?request=${encodeURIComponent(begun.request)}`);
    if (page.status !== 200) throw new Error(`the sign-in page is answered ${page.status}: ${page.text}`);
    return page.text;
  }

  /** A sign-in code redeemed at the sign-in page for the authorization request `begun`: the page's answer. The page
   *  is loaded first, since signing in accepts the terms it showed. */
  async redeem(begun, code) {
    await this.signInPage(begun);
    return exchange("POST", `${this.address}/sign-in`, {
      headers: { "content-type": "application/x-www-form-urlencoded" },
      body: new URLSearchParams({ request: begun.request, code }).toString(),
    });
  }

  /**
   * Signs in at the sign-in page with `code` (`telo-control-plane sign-in`), as a page does: authorization code and
   * PKCE, redirected to `redirect` (this client's origin's callback, else the control plane's own Studio's).
   */
  async signIn(code, redirect = `${this.origin ?? this.address}/studio/callback`) {
    const begun = await this.authorize(redirect);
    const page = await this.redeem(begun, code);
    if (page.status !== 303) throw new Error(`the sign-in page answered ${page.status}: ${page.text}`);
    if (!page.headers.location.startsWith(redirect)) throw new Error(`the sign-in page redirected to ${page.headers.location}, not to ${redirect}`);
    const granted = new URL(page.headers.location).searchParams.get("code");
    if (!granted) throw new Error(`the sign-in page sent no code: ${page.headers.location}`);
    const issued = await this.token({ grant_type: "authorization_code", client_id: "studio", code: granted, redirect_uri: redirect, code_verifier: begun.verifier, resource: this.address });
    this.refresh = issued.refresh_token;
    this.tokens.set(this.address, { token: issued.access_token, until: Date.now() + (issued.expires_in - 60) * 1000 });
  }

  /** An access token whose audience is `resource`: the control plane, or a session origin its owner holds. */
  async accessFor(resource) {
    const held = this.tokens.get(resource);
    if (held && held.until > Date.now()) return held.token;
    const issued = await this.token({ grant_type: "refresh_token", client_id: "studio", refresh_token: this.refresh, resource });
    this.tokens.set(resource, { token: issued.access_token, until: Date.now() + (issued.expires_in - 60) * 1000 });
    return issued.access_token;
  }

  /** A request with the access token for `resource` and its proof, sent again once with the nonce a refusal gives. */
  async call(method, url, { resource = this.address, body, connectTo } = {}) {
    const token = await this.accessFor(resource);
    let answer;
    for (let attempt = 0; attempt < 2; attempt++) {
      const headers = { authorization: `DPoP ${token}`, dpop: this.proof(method, url, token) };
      if (body !== undefined) headers["content-type"] = "application/json";
      answer = await exchange(method, url, { headers, body: body === undefined ? undefined : JSON.stringify(body), connectTo });
      const retry = answer.status === 401 && typeof answer.headers["dpop-nonce"] === "string";
      this.noted(url, answer);
      if (!retry) break;
    }
    return { ...answer, json: jsonOf(answer) };
  }

  runner(method, path, body) {
    return this.call(method, `${this.address}/runner/v1${path}`, { body });
  }

  /** Reads a session's events from the start until `done(state)` holds, `state` folded from them; within `seconds`. */
  async watch(sessionId, what, seconds, done) {
    const url = `${this.address}/runner/v1/sessions/${sessionId}/events`;
    const deadline = Date.now() + seconds * 1000;
    let last = "no event";
    while (Date.now() < deadline) {
      const token = await this.accessFor(this.address);
      const state = { apps: {}, endpoints: [] };
      const outcome = await new Promise((resolve) => {
        const target = new URL(url);
        const headers = { accept: "text/event-stream", authorization: `DPoP ${token}`, dpop: this.proof("GET", url, token) };
        const secure = target.protocol === "https:";
        // codeql[js/disabling-certificate-validation] the e2e's routing layer serves the run's own self-signed certificate, inside the CI cluster.
        const sent = (secure ? httpsRequest : httpRequest)({ method: "GET", host: target.hostname, port: target.port || (secure ? 443 : 80), path: target.pathname, headers, ...(secure ? { servername: target.hostname, rejectUnauthorized: false } : {}) }, (answer) => {
          this.noted(url, answer);
          if (answer.statusCode !== 200) {
            answer.resume();
            resolve({ refused: answer.statusCode });
            return;
          }
          let held = "";
          answer.setEncoding("utf8");
          answer.on("data", (chunk) => {
            held += chunk;
            let end;
            while ((end = held.indexOf("\n\n")) >= 0) {
              const message = held.slice(0, end);
              held = held.slice(end + 2);
              const data = message.split("\n").filter((line) => line.startsWith("data:")).map((line) => line.slice(5).trimStart()).join("\n");
              if (!data) continue;
              last = data;
              const event = JSON.parse(data);
              if (event.type === "status") {
                state.status = event.status;
                if (event.status.kind === "running" && event.status.endpoints) state.endpoints = [...event.status.endpoints];
              }
              if (event.type === "app") state.apps[event.app] = event;
              if (event.type === "endpoints") state.endpoints = [...state.endpoints, ...(event.added ?? [])];
              if (done(state)) {
                sent.destroy();
                resolve({ state });
                return;
              }
            }
          });
          answer.on("end", () => resolve({}));
          answer.on("error", () => resolve({}));
        });
        sent.setTimeout(Math.max(1000, deadline - Date.now()), () => sent.destroy());
        sent.on("error", () => resolve({}));
        sent.end();
      });
      if (outcome.state) return outcome.state;
      // 401 is a nonce to send next time; any other refusal is the answer.
      if (outcome.refused && outcome.refused !== 401) throw new Error(`the events of session ${sessionId} were refused: ${outcome.refused}`);
      await sleep(3000);
    }
    throw new Error(`${what}: not within ${seconds} s; the last event: ${last}`);
  }
}

/** The import line of the newest published version of `repository` this runtime accepts, pinned, and its module document (the first).
 *  The selection is `telo upgrade`'s over this tree's CLI: a pin no registry holds is moved to the newest version the runtime
 *  accepts, which a release published ahead of this tree's record is not. */
function published(repository) {
  const probe = join(work, `select-${repository.split("/").pop()}.yaml`);
  writeFileSync(probe, `kind: Telo.Application\nmetadata: { name: Select, version: 1.0.0 }\nimports:\n  Module: ${repository}@0.0.0\ntargets: []\n`);
  const said = JSON.parse(teloCli(["upgrade", probe, "-o", "json"]));
  const held = said.heldBack.flatMap((entry) => entry.lines);
  const chosen = said.upgrades.find((entry) => entry.packagePath === repository);
  if (!chosen) throw new Error(`no published version of ${repository} is accepted by ${thisTelo()}${held.length ? `:\n  ${held.join("\n  ")}` : said.errorCount ? " (the registry could not be read)" : " (none is published)"}`);
  console.log(`${repository}: reading ${chosen.to}${held.length ? `; ${held.join(" ")}` : ""}`);
  const source = parse(readFileSync(probe, "utf8")).imports.Module;
  const manifest = JSON.parse(teloCli(["module", "manifest", `${repository}@${chosen.to}`, "--json"])).manifest;
  return { source, manifest: parseAllDocuments(manifest)[0].toJS() };
}

/** An application of a session: a page at its port, and, `withContainer`, one container through the session's
 *  container engine, which only a target giving sessions containers serves. */
function sessionApplication(withContainer) {
  const http = `  Http: ${published("oci://ghcr.io/telorun/http-server").source}`;
  let imports = http;
  let container = "";
  if (withContainer) {
    const docker = published("oci://ghcr.io/telorun/docker");
    // The container module the docker module was published with, so the closure holds one of it.
    const imported = docker.manifest.imports.Container;
    imports += `\n  Docker: ${docker.source}\n  Container: ${typeof imported === "string" ? imported : imported.source}`;
    container = `variables:
  engineUrl: { env: TELO_HOST_CONTAINER_ENGINE_URL, type: string }
secrets:
  engineToken: { env: TELO_HOST_CONTAINER_ENGINE_TOKEN, type: string }
`;
  }
  const box = withContainer
    ? `---
kind: Container.Instance
metadata: { name: box }
engine: { kind: Docker.Engine, endpoint: !cel "variables.engineUrl", token: !cel "secrets.engineToken" }
image: busybox:1.37
user: "1000:1000"
command: [sleep, "3600"]
lifetime: 1h
`
    : "";
  return `kind: Telo.Application
metadata: { name: SessionProbe, version: 1.0.0 }
imports:
${imports}
${container}ports: { http: { env: PORT, protocol: http, default: 8080 } }
targets:
  - !ref server
${box}---
kind: Telo.Value
metadata: { name: answer }
value: { answer: session-probe }
---
kind: Http.Api
metadata: { name: api }
routes:
  - request: { path: /probe, method: GET }
    handler: !ref answer
    returns:
      - status: 200
        content:
          application/json:
            schema: { type: object, properties: { answer: { type: string } }, required: [answer] }
            body: { answer: !cel "result.answer" }
---
kind: Http.Server
metadata: { name: server }
listen: { port: !cel "ports.http" }
mounts:
  - { path: /, mount: !ref api }
`;
}

/** Where the routing layer answers HTTPS here: a port-forward to its data plane's port 443. */
function forwardRoutingLayer(route, port) {
  const target = route === "gateway"
    ? ["-n", ENVOY_GATEWAY.namespace, "port-forward", `svc/${kubectl(["-n", ENVOY_GATEWAY.namespace, "get", "svc", "-l", "gateway.envoyproxy.io/owning-gateway-name=public", "-o", "jsonpath={.items[0].metadata.name}"])}`, `${port}:443`]
    : ["-n", "ingress-nginx", "port-forward", "svc/ingress-nginx-controller", `${port}:443`];
  return spawn("kubectl", target, { stdio: "ignore" });
}

/**
 * An editor session runs on the cluster and is reached over its routing layer alone: made through the control
 * plane's `/runner/v1`, its application written to its workspace at its `sessionUrl`, run, answering at its port
 * host, and starting one container through `TELO_HOST_CONTAINER_ENGINE_URL` — a pod of the session's namespace.
 */
async function checkSessions({ name, plane, target, prefix, route, maxSessions = 2, mode = "full", client: given, during }) {
  teloCli(["deploy", "targets", "update", target, "--max-sessions", String(maxSessions)]);
  const application = sessionApplication(mode === "full");
  let client = given;
  if (!client) {
    client = new RunnerClient(plane.address);
    await client.signIn(signInCode(plane));
  }
  const created = await until("the control plane places a session on the cluster", 180, async () => {
    const answer = await client.runner("POST", "/sessions", {
      workspace: `e2e-${name}`,
      // This tree's telo, as a deployment names it: the runtime image here holds it alone.
      apps: [{ name: "probe", entryRelativePath: "telo.yaml", telo: thisTelo(), ports: [{ port: 8080, env: "PORT", protocol: "http", transport: "tcp", exposure: "network" }] }],
    });
    // A target whose capability `sessions` its agent has not reported yet is skipped: asked again.
    return { ok: answer.status === 201, answer, detail: `${answer.status} ${answer.text}` };
  });
  const sessionId = created.answer.json.sessionId;
  const space = `${prefix}-session-${sessionId}`;
  const forwardPort = 18446;
  const forwarding = forwardRoutingLayer(route, forwardPort);
  const connectTo = { host: "127.0.0.1", port: forwardPort };
  try {
    const started = await client.watch(sessionId, `session ${sessionId} running with app probe ready`, 600, (state) =>
      state.status?.kind === "running" && Boolean(state.status.sessionUrl) && state.apps.probe?.state === "ready");
    const sessionUrl = started.status.sessionUrl;
    if (new URL(sessionUrl).host !== `${sessionId}.${BASE_DOMAIN}`) throw new Error(`the session is not at its host below the base domain: ${sessionUrl}`);
    if (mode === "running") {
      console.log(`session ${sessionId}: running at ${sessionUrl}`);
      return;
    }
    // The session origin, through the routing layer, the session router and the front: the workspace written there.
    await until(`${sessionUrl} takes the application`, 240, async () => {
      const written = await client
        .call("POST", `${sessionUrl}/v1/sessions/${sessionId}/workspace`, { resource: sessionUrl, body: { write: [{ path: "telo.yaml", content: application }] }, connectTo })
        .catch((error) => ({ status: 0, text: error.message }));
      return { ok: written.status === 200, detail: `${written.status} ${written.text}` };
    });
    const ran = await client.runner("POST", `/sessions/${sessionId}/apps/probe/run`, { env: {}, io: "streams" });
    if (ran.status !== 202) throw new Error(`the run of app probe was refused: ${ran.status} ${ran.text}`);
    const running = await client.watch(sessionId, "app probe running with its port's endpoint", 600, (state) =>
      state.apps.probe?.state === "running" && state.endpoints.some((endpoint) => endpoint.port === 8080 && endpoint.url));
    const endpoint = running.endpoints.find((endpoint) => endpoint.port === 8080 && endpoint.url);
    // Its port host, through the routing layer and the session router to the app's slot.
    await until(`${endpoint.url} answers through ${route}`, 240, async () => {
      const answer = await exchange("GET", `${endpoint.url}/probe`, { connectTo }).catch((error) => ({ status: 0, text: error.message }));
      return { ok: answer.status === 200 && answer.text.includes("session-probe"), detail: `${answer.status} ${answer.text}` };
    });
    await during?.({ client, sessionId, sessionUrl, endpoint, connectTo });
    if (mode === "full") {
      // The container the app started through the session's engine: a pod of the session's own namespace.
      await until(`the session's container runs in ${space}`, 300, () => {
        const phases = tryRun("kubectl", ["-n", space, "get", "pods", "-l", "deploy.telo.run/role=session-container", "-o", "jsonpath={.items[*].status.phase}"]).output;
        return { ok: phases.split(/\s+/).includes("Running"), detail: phases || "no container pod" };
      });
    }
    console.log(`session ${sessionId}: its origin and its port host answer through ${route}${mode === "full" ? ", and its app ran a container" : ""}`);
  } finally {
    forwarding.kill();
    const deleted = await client.runner("DELETE", `/sessions/${sessionId}`).catch((error) => ({ status: 0, text: error.message }));
    if (deleted.status !== 204) console.log(`the session ${sessionId} was not deleted: ${deleted.status} ${deleted.text}`);
  }
  await until(`${space} is removed with its session`, 240, () => ({ ok: !tryRun("kubectl", ["get", "namespace", space]).ok }));
}

/** `helm uninstall` leaves applications able to restart, and installing again is the same target. */
async function checkUninstallKeepsApps(configuration, target, space, env) {
  const { release } = configuration;
  const before = await targetId(target);
  run("helm", ["uninstall", release, "--namespace", release, "--wait", "--timeout", "3m"], { stdio: ["pipe", "inherit", "inherit"] });
  kubectl(["-n", space, "delete", "pod", "--all", "--wait=false"]);
  await until(`the application restarts in ${space} with no agent`, 240, () => ({ ok: tryRun("kubectl", ["-n", space, "wait", "--for=condition=available", "deploy", "--all", "--timeout=5s"]).ok }));
  if (configuration.values(env).enrollment.token === undefined) kubectl(["-n", release, "get", "secret", env.enrollmentSecret]);
  run("helm", ["install", release, CHART, "-f", join(work, `${configuration.name}.json`), "--namespace", release, "--wait", "--timeout", "5m"], { stdio: ["pipe", "inherit", "inherit"] });
  await checkTarget(target, "pass");
  const after = await targetId(target);
  if (before !== after) throw new Error(`installing again made another target: ${before}, then ${after}`);
  console.log("helm uninstall left the application running, and installing again is the same target");
}

/**
 * What an upgrade of the agent or its chart may not touch of these namespaces and of who the agent's pod admits: each
 * object as it was made, and how often a pod of it restarted.
 */
function madeIn(namespaces, release) {
  const kinds = "deployments,statefulsets,services,networkpolicies,persistentvolumeclaims,ingresses,secrets,pods";
  const listed = (args) => JSON.parse(kubectl(["get", ...args, "-o", "json"])).items;
  const objects = [
    ...listed(["namespaces"]).filter(({ metadata }) => namespaces.includes(metadata.name)),
    ...namespaces.flatMap((namespace) => listed([kinds, "-n", namespace])),
    ...listed(["networkpolicies", "-n", release, "-l", "deploy.telo.run/machine"]),
  ];
  return new Map(objects.map(({ kind, metadata: { namespace = "", name, uid, labels, annotations }, spec, data, status }) => [
    `${kind} ${namespace}/${name}`,
    JSON.stringify({ uid, labels, applied: annotations?.["deploy.telo.run/applied-hash"], spec, data: data && sha256(JSON.stringify(data)).toString("hex"), restarts: kind === "Pod" ? (status.containerStatuses ?? []).map(({ restartCount }) => restartCount) : undefined }),
  ]));
}

function assertUntouched(what, before, release) {
  const after = madeIn([...before.keys()].filter((key) => key.startsWith("Namespace ")).map((key) => key.split("/")[1]), release);
  const changed = [...new Set([...before.keys(), ...after.keys()])].filter((key) => before.get(key) !== after.get(key));
  if (changed.length > 0) throw new Error(`${what} changed ${changed.map((key) => `${key}:\n    ${before.get(key) ?? "none"}\n    ${after.get(key) ?? "none"}`).join("\n  ")}`);
  console.log(`${what} left ${before.size} objects as they were`);
}

/** One agent is left after a change of its release, and it holds the Lease: what it does of the applications it does from here on. */
async function untilAgentLeads(release, prefix) {
  kubectl(["-n", release, "rollout", "status", `deploy/${agentNameOf(release)}`, "--timeout=300s"], { stdio: ["pipe", "inherit", "inherit"] });
  const { pod } = await until("the one agent left holds the Lease", 240, () => {
    const pods = JSON.parse(kubectl(["-n", release, "get", "pods", "-l", `app.kubernetes.io/name=telo-agent,app.kubernetes.io/instance=${release}`, "-o", "json"])).items;
    const holder = tryRun("kubectl", ["-n", `${prefix}-state`, "get", "lease", "agent", "-o", "jsonpath={.spec.holderIdentity}"]).output.trim();
    return { ok: pods.length === 1 && holder.startsWith(`${pods[0].metadata.name}_`), pod: pods[0], detail: `agents ${pods.map(({ metadata }) => metadata.name).join()}, the Lease held by ${holder || "nobody"}` };
  });
  return pod;
}

/**
 * What ran before an upgrade is left as it was, by this tree's agent under the published chart and by this tree's chart
 * after it, and a stage's applications share a namespace from that chart on. Rolled back, the published agent reads
 * that it may not go on and touches nothing; upgraded again, a connection starts what slept throughout, in a namespace
 * of its own and in its stage's.
 */
async function verifyAgentUpgrade(configuration, { target, env }) {
  const { release, name, expect: { route } } = configuration;
  const prefix = "telo";
  const project = `e2e-${name}`;
  const deploy = (path, app) => teloCli(["deploy", path, "--create", "--accept-source", "--name", app, "--project", project, "-s", "production", "--target", target, "--telo", thisTelo()], { stdio: ["ignore", "pipe", "inherit"] });
  const scale = (app, flag) => teloCli(["deploy", "scale", app, "-s", "production", "--project", project, flag]);
  const answers = (app) => checkAnswers({ host: hostOf(configuration, placeOf(prefix, app)) }, route);
  const ofItsOwn = (place) => {
    if (place.app !== "app" || place.namespace !== `${prefix}-app-${place.label}`) throw new Error(`${place.label} is ${place.app} in ${place.namespace}, not app in a namespace of its own`);
    return place;
  };
  const helm = (verb, chart, file) => run("helm", [verb, release, chart, "-f", file, "--namespace", release, "--wait", "--timeout", "5m"], { stdio: ["pipe", "inherit", "inherit"] });
  const values = join(work, `${name}.json`);
  const published = downloadChart(PUBLISHED_AGENT_CHART.chart, PUBLISHED_AGENT_CHART.version);

  // The published chart, with the agent it was published with: an application and its volume.
  const { image, ...rest } = configuration.values(env);
  const ownAgent = join(work, `${name}-published.json`);
  writeFileSync(ownAgent, JSON.stringify(rest, null, 2));
  helm("install", published, ownAgent);
  await checkTarget(target, "pass");
  deploy(KEEPER_APP, "keeper");
  const keeper = ofItsOwn(placeOf(prefix, "keeper"));
  await answers("keeper");

  // This tree's agent under that chart, as one that updated itself runs.
  let made = madeIn([keeper.namespace], release);
  helm("upgrade", published, values);
  await untilAgentLeads(release, prefix);
  await checkTarget(target, "pass");
  assertUntouched(`this tree's agent under the chart of ${PUBLISHED_AGENT_CHART.version}`, made, release);
  // An offering that sleeps, and who claims from it for the first time and connects while it does.
  allowAccess(target, [projectId(project)]);
  deploy(PROVISIONER_APP, "supply");
  const supply = ofItsOwn(placeOf(prefix, "supply"));
  await offer("e2e-upgrade", "supply", project);
  scale("supply", "--scale-to-zero");
  await untilAsleep(supply);
  deploy(CLAIMANT_APP, "shop");
  const shop = ofItsOwn(placeOf(prefix, "shop"));
  const [{ port }] = JSON.parse(kubectl(["-n", supply.namespace, "get", "service", supply.app, "-o", "json"])).spec.ports;
  const wakes = async () => {
    await untilAsleep(supply);
    const answered = await saidIn(shop.namespace, `wget -T 180 -q -O - http://${addressOfPlace(supply, port)}/`, shop.pods, 240);
    if (!answered.includes("data")) throw new Error(`the connection that wakes ${supply.label} is answered ${answered || "nothing"}`);
    await until(`${supply.label} runs`, 60, () => ({ ok: podsOfPlace(supply).length === 1 && activatorSlice(supply) === undefined, detail: `${podsOfPlace(supply).length} instances` }));
  };
  await wakes();

  // This tree's chart: nothing of what there is changes, the policy of the offering's claimants among it.
  const before = [keeper, supply, shop].map(({ namespace }) => namespace);
  made = madeIn(before, release);
  helm("upgrade", CHART, values);
  await untilAgentLeads(release, prefix);
  await checkTarget(target, "pass");
  assertUntouched("the chart's upgrade", made, release);
  checkRights(release, prefix);
  // Its next deployment is another pod over the same volume, where the first was.
  const [pod] = podsOfPlace(keeper);
  const claims = () => JSON.parse(kubectl(["-n", keeper.namespace, "get", "persistentvolumeclaims", "-o", "json"])).items.map(({ metadata, spec }) => ({ uid: metadata.uid, volume: spec.volumeName }));
  const kept = claims();
  deploy(KEEPER_APP, "keeper");
  const again = placeOf(prefix, "keeper");
  if (again.namespace !== keeper.namespace || again.app !== keeper.app || kept.length !== 1 || !isDeepStrictEqual(claims(), kept)) throw new Error(`the next deployment of ${keeper.label} is ${again.app} in ${again.namespace} over ${JSON.stringify(claims())}: it was in ${keeper.namespace} over ${JSON.stringify(kept)}`);
  if (podsOfPlace(keeper)[0]?.metadata.uid === pod.metadata.uid) throw new Error(`the next deployment of ${keeper.label} runs the pod of the one before`);

  // What is deployed first from here on shares its stage's namespace.
  for (const app of ["todo", "billing"]) deploy(APP, app);
  const [todo, billing] = ["todo", "billing"].map((app) => {
    const place = placeOf(prefix, app);
    return { ...place, host: hostOf(configuration, place) };
  });
  const { metadata: { labels } } = JSON.parse(kubectl(["get", "namespace", todo.namespace, "-o", "json"]));
  if (todo.namespace !== billing.namespace || !new RegExp(`^${prefix}-stage-${project}-production-[a-z0-9]{6}$`).test(todo.namespace)) throw new Error(`the applications of one stage are in ${todo.namespace} and ${billing.namespace}`);
  if (labels["deploy.telo.run/project"] !== project || labels["deploy.telo.run/stage"] !== "production" || !labels["deploy.telo.run/stage-id"]) throw new Error(`the labels of ${todo.namespace} do not say whose it is: ${JSON.stringify(labels)}`);
  for (const app of ["todo", "billing"]) await answers(app);
  await checkNeighbours(prefix, todo, billing);

  // Back to the published chart and its agent: it ends naming a record, and nothing of the applications is touched.
  scale("billing", "--scale-to-zero");
  for (const place of [billing, supply]) await untilAsleep(place);
  const spaces = [...before, todo.namespace];
  made = madeIn(spaces, release);
  run("helm", ["rollback", release, "1", "--namespace", release], { stdio: ["pipe", "inherit", "inherit"] });
  await until("the published agent refuses to start, naming a record", 300, () => {
    const logs = ["", "--previous"].map((flag) => tryRun("kubectl", ["-n", release, "logs", `deploy/${agentNameOf(release)}`, ...(flag ? [flag] : [])]).output).join("");
    return { ok: /the ledger: runs\/env_\w+ does not read/.test(logs), detail: logs.split("\n").slice(-3).join(" | ") };
  });
  assertUntouched("the published agent, started again", made, release);
  await answers("todo");

  // Forward again: the next connection starts what slept.
  helm("upgrade", CHART, values);
  const agent = await untilAgentLeads(release, prefix);
  for (const place of [billing, supply]) {
    await until(`the connections of ${place.label} are led to the agent there is`, 120, () => {
      const led = (activatorSlice(place)?.endpoints ?? []).flatMap((endpoint) => endpoint.addresses);
      return { ok: led.join() === agent.status.podIP, detail: `${led.join() || "nobody"}, and the agent is at ${agent.status.podIP}` };
    });
  }
  await answers("billing");
  await wakes();
  console.log(`upgraded from ${PUBLISHED_AGENT_CHART.version}, back and forward again: nothing that ran was touched, and what slept in either layout was started`);
}

/** A request to a registry the run's own authority vouches for, read at `origin` whatever the name its images carry. */
function authorityRequest(ca) {
  return (url, init) =>
    new Promise((resolve, reject) => {
      const headers = Object.fromEntries(new Headers(init.headers ?? {}));
      const request = httpsRequest(new URL(url), { method: init.method ?? "GET", headers, ca }, (reply) => {
        const said = new Headers();
        for (const [name, value] of Object.entries(reply.headers)) said.set(name, Array.isArray(value) ? value.join(", ") : String(value));
        const bodyless = init.method === "HEAD" || reply.statusCode === 204 || reply.statusCode === 304;
        resolve(new Response(bodyless ? null : Readable.toWeb(reply), { status: reply.statusCode, headers: said }));
      });
      request.on("error", reject);
      request.end(init.body);
    });
}

/** The test trust: seeds anyone can derive, which the images built with `test-roots` embed (`packages/release-signature/README.md`). */
const testSeed = (label) => createHash("sha256").update(`telo-release-signature-test/${label}`).digest().toString("base64url");

/**
 * The control plane's releases `versions` (each `{ version, agent }`, `agent` a reference in the registry the nodes
 * pull from), signed by the test release key and brought in by the operator's air-gapped way: one bundle each, piped
 * to `release import --bundle -` in the running control plane. The payload names the agent image by the digest its
 * registry serves, which is what the Kubernetes successor writes under the agent's own repository.
 */
async function importReleases(versions, images) {
  if (!images.registryOrigin || !images.runtimeCa) throw new Error("--registry-origin and --runtime-ca are needed to import the releases of the self-update");
  const toolbox = (file) => import(pathToFileURL(join(ROOT, file)).href);
  const [signature, signing, bundle, registry] = await Promise.all([
    toolbox("telo/packages/release-signature/nodejs/dist/index.js"),
    toolbox("scripts/release-signing.mjs"),
    toolbox("scripts/release-bundle.mjs"),
    toolbox("scripts/release-registry.mjs"),
  ]);
  const trust = { keys: readFileSync(join(TELO, "packages/release-signature/test-release-keys.dsse.json"), "utf8"), roots: JSON.parse(readFileSync(join(TELO, "packages/release-signature/test-roots.json"), "utf8")).roots };
  const options = { endpoints: {}, request: authorityRequest(readFileSync(images.runtimeCa)), credentials: async () => null };
  for (const { version, agent } of versions) {
    const { registry: host, repository, tag } = registry.parseReference(agent);
    options.endpoints[host] = { origin: images.registryOrigin };
    const client = registry.registryClient(host, repository, options);
    const pulled = await client.pullManifestBytes(tag);
    const served = JSON.parse(Buffer.from(pulled.bytes).toString("utf8"));
    let image;
    if (Array.isArray(served.manifests)) {
      image = signing.imageEntry({ role: "deploy-agent", repository: `${host}/${repository}`, tag, bytes: pulled.bytes, mediaType: pulled.mediaType, libc: null });
    } else {
      // One platform's manifest, which is then the image's index too.
      const config = JSON.parse((await client.pullBlob(served.config.digest)).toString("utf8"));
      image = { role: "deploy-agent", repository: `${host}/${repository}`, tag, digest: pulled.digest, platforms: [{ os: config.os, arch: config.architecture, libc: null, digest: pulled.digest }] };
    }
    const payload = signing.releasePayload({
      product: "control-plane", version, publishedAt: new Date().toISOString().replace(/\.\d+Z$/, "Z"),
      images: [image], files: [], generations: signing.agentGenerations(),
    });
    const directory = join(work, `release-${version}`);
    mkdirSync(directory, { recursive: true });
    writeFileSync(join(directory, "release.dsse.json"), signature.serializeEnvelope(signing.signPayload(payload, testSeed("release-key"), trust)));
    writeFileSync(join(directory, "release-keys.dsse.json"), trust.keys);
    const file = join(work, `release-${version}.tar`);
    await bundle.writeBundle({ out: file, platform: `linux/${image.platforms[0].arch}`, releases: [directory], options });
    const imported = tryRun("kubectl", ["-n", CONTROL_PLANE_NAMESPACE, "exec", "-i", `deploy/${CONTROL_PLANE_DEPLOYMENT}`, "-c", "control-plane", "--", "/telo-control-plane", "release", "import", "--bundle", "-"], { input: readFileSync(file), maxBuffer: 1 << 24 });
    if (!imported.ok) throw new Error(`the control plane refused release ${version}:\n${imported.output}`);
    console.log(`imported control-plane ${version}, its agent ${image.repository}@${image.digest}`);
  }
}

/** The control plane moves to the next release: the agent follows by moving its own Deployment, and an unpullable one is put back. */
async function checkSelfUpdate({ release }, images) {
  if (!images.nextControlPlane || !images.brokenControlPlane) throw new Error("--next-control-plane-image and --broken-control-plane-image are needed for the self-update");
  if (!images.nextAgent || !images.brokenAgent || !images.nextVersion || !images.brokenVersion) throw new Error("--next-agent-image, --broken-agent-image, --next-version and --broken-version are needed for the self-update");
  // All of one read: an update between two would show one release beside the other's image.
  const annotations = () => JSON.parse(kubectl(["-n", release, "get", "deploy", agentNameOf(release), "-o", "jsonpath={.spec.template.metadata.annotations}"]));
  const annotation = (name) => annotations()[`deploy.telo.run/${name}`] ?? "";
  const moveControlPlane = (image) => {
    kubectl(["-n", CONTROL_PLANE_NAMESPACE, "set", "image", `deploy/${CONTROL_PLANE_DEPLOYMENT}`, `control-plane=${image}`]);
    kubectl(["-n", CONTROL_PLANE_NAMESPACE, "rollout", "status", `deploy/${CONTROL_PLANE_DEPLOYMENT}`, "--timeout=180s"], { stdio: ["pipe", "inherit", "inherit"] });
  };
  await importReleases([{ version: images.nextVersion, agent: images.nextAgent }, { version: images.brokenVersion, agent: images.brokenAgent }], images);
  const first = annotation("release");
  // Installed by tag, an unpullable release is put back by the digest the agent's pod runs: the confinement refuses
  // the tag, and only the put-back writes a digest under the first release.
  if (!annotation("image").endsWith(`:${images.agentTag}`)) throw new Error(`the agent is not installed by its tag: ${annotation("image")}`);
  moveControlPlane(images.brokenControlPlane);
  const digestOfFirst = new RegExp(`^${images.agentRepositoryRef}@sha256:[0-9a-f]{64}$`);
  await until("the agent installed by tag puts the unpullable release back, by digest", 600, () => {
    const { "deploy.telo.run/release": shown, "deploy.telo.run/image": image } = annotations();
    return { ok: shown === first && digestOfFirst.test(image), detail: `release ${shown}, image ${image}` };
  });
  kubectl(["-n", release, "rollout", "status", `deploy/${agentNameOf(release)}`, "--timeout=180s"], { stdio: ["pipe", "inherit", "inherit"] });
  moveControlPlane(images.nextControlPlane);
  await until("the agent moves its own Deployment to the next release", 420, () => ({ ok: annotation("release") !== first, detail: `still ${first}` }));
  if (!new RegExp(`^${images.agentRepositoryRef ?? ""}.*@sha256:[0-9a-f]{64}$`).test(annotation("image"))) throw new Error(`the agent's image is not a digest of its repository: ${annotation("image")}`);
  kubectl(["-n", release, "rollout", "status", `deploy/${agentNameOf(release)}`, "--timeout=180s"], { stdio: ["pipe", "inherit", "inherit"] });
  const updated = annotation("release");
  moveControlPlane(images.brokenControlPlane);
  const said = await until("the agent puts the unpullable release back, naming what the kubelet said", 600, () => {
    const logs = tryRun("kubectl", ["-n", release, "logs", `deploy/${agentNameOf(release)}`]).output;
    return { ok: /ImagePullBackOff|ErrImagePull|ErrImageNeverPull/.test(logs) && annotation("release") === updated, detail: `release ${annotation("release")}` };
  });
  void said;
  console.log("the agent updated itself, and put back what could not start");
}

/** A network that enforces nothing schedules nothing: a deploy fails and no application namespace holds a pod. */
async function checkNothingScheduled(configuration, target, prefix) {
  const project = `e2e-${configuration.name}`;
  const attempt = tryRun("timeout", ["120", "pnpm", "run", "--silent", "telo", ...planeArgs(["deploy", APP, "--create", "--project", project, "-s", "production", "--target", target, "--telo", thisTelo()])], { cwd: ROOT, env: cliEnvironment() });
  if (attempt.ok) throw new Error(`a deployment succeeded on a network that enforces no policy:\n${attempt.output}`);
  const pods = releaseNamespaces(prefix).flatMap((space) => kubectl(["-n", space, "get", "pods", "-o", "name"]).split("\n").filter(Boolean));
  if (pods.length > 0) throw new Error(`pods were scheduled on a network that enforces no policy: ${pods}`);
  console.log("nothing was scheduled");
}

// ---------------------------------------------------------------------------------------------
// The whole stack: a configuration of telo-control-plane, installed, signed in to and used the way an operator does.

async function installStack(configuration, images) {
  const env = installEnvironment(images);
  const plane = planeOf(configuration, env);
  ensureShape(configuration.shape);
  await requireResolvable([plane.host, ...(plane.studioHost ? [plane.studioHost] : [])]);
  ensure("namespace", configuration.release);
  renderConfiguration(configuration, env);
  await configuration.prepare?.();
  currentPlane = plane;
  try {
    if (configuration.expect.upgraded) await upgradeFromPublished(configuration, plane, images, env);
    else applyRelease("install", configuration, plane, images);
    pointFront(frontOfRoute(configuration.expect.route));
    await verifyStack(configuration, plane, images);
  } catch (error) {
    showCluster(configuration);
    throw error;
  }
  console.log(`${configuration.name}: verified`);
}

const readyReplicas = (plane) => Number(tryRun("kubectl", ["-n", plane.namespace, "get", "deploy", plane.deployment, "-o", "jsonpath={.status.readyReplicas}"]).output.trim() || 0);

async function untilServed(plane, route) {
  await until(`${plane.address} answers through ${route}`, 240, async () => {
    const answer = await exchange("GET", `${plane.address}/healthz`).catch((error) => ({ status: 0, text: `${error.code ?? error.message} (does port 443 lead to ${FRONT_PORT}? see the header)` }));
    return { ok: answer.status === 200, detail: `${answer.status} ${answer.text}` };
  });
}

async function verifyStack(configuration, plane, images) {
  const { stack, route } = configuration.expect;
  await untilServed(plane, route);
  if (stack === "sqlite") await verifySqlite(configuration, plane, images);
  else if (stack === "cnpg") await verifyCnpg(configuration, plane, images);
  else if (stack === "postgres") await verifyPostgres(configuration, plane, images);
  else if (stack === "no-studio") await verifyNoStudio(configuration, plane);
  else throw new Error(`no checks for the stack ${stack}`);
}

/** Signs in at the sign-in page with the code the chart's NOTES give, as the owner; and signs the machine's CLI in too. */
async function signInOwner(plane, { origin } = {}) {
  const client = new RunnerClient(plane.address, { origin });
  const code = signInFromNotes(plane);
  await client.signIn(code);
  teloCli(["auth", "login", signInCode(plane)]);
  return { client, code };
}

/**
 * Signs the machine's CLI in to the control plane's account (`telo auth login <address>`, its `oauth` way), which a
 * share needs: a sign-in code alone gives a deploy token, which holds no account. `$BROWSER` is a stand-in that
 * redeems a sign-in code at the sign-in page the authorization request leads to and follows it to the CLI's callback.
 */
function signInCliAccount(plane) {
  const browser = join(work, "sign-in-browser.mjs");
  const log = join(work, "sign-in-browser.log");
  writeFileSync(browser, `#!/usr/bin/env node
import { appendFileSync } from "node:fs";
import { request as http } from "node:http";
import { request as https } from "node:https";
const send = (method, url, body) => new Promise((resolve, reject) => {
  const target = new URL(url);
  const sent = (target.protocol === "https:" ? https : http)(target, { method, rejectUnauthorized: false, headers: body ? { "content-type": "application/x-www-form-urlencoded" } : {} }, (answer) => {
    answer.resume();
    answer.on("end", () => resolve(answer));
  });
  sent.on("error", reject);
  if (body) sent.write(body);
  sent.end();
});
try {
  const authorize = process.argv[2];
  const begun = await send("GET", authorize);
  const page = new URL(begun.headers.location ?? "", authorize);
  const request = page.searchParams.get("request");
  if (begun.statusCode !== 303 || !request) throw new Error("the authorization request was answered " + begun.statusCode + " " + (begun.headers.location ?? ""));
  const signedIn = await send("POST", new URL("/sign-in", page), new URLSearchParams({ request, code: process.env.E2E_SIGN_IN_CODE }).toString());
  if (signedIn.statusCode !== 303) throw new Error("the sign-in page answered " + signedIn.statusCode);
  await send("GET", new URL(signedIn.headers.location, page));
} catch (error) {
  appendFileSync(${JSON.stringify(log)}, String(error && error.stack || error) + "\\n");
  process.exit(1);
}
`, { mode: 0o755 });
  try {
    teloCli(["auth", "login", plane.address], { env: { ...cliEnvironment(), BROWSER: browser, E2E_SIGN_IN_CODE: signInCode(plane) } });
  } catch (error) {
    let said = "";
    try { said = readFileSync(log, "utf8"); } catch {}
    throw new Error(`telo auth login ${plane.address} did not sign in${said ? `; the stand-in browser said: ${said}` : ""}`, { cause: error });
  }
  console.log(`the CLI is signed in to ${plane.address}'s account`);
}

/** Makes `host` resolve to this machine as the header's hosts do, for a host known only once something is made. */
function resolveHere(host) {
  const named = readFileSync("/etc/hosts", "utf8").split("\n").some((line) => line.trim().split(/\s+/).slice(1).includes(host));
  if (!named) run("sudo", ["-n", "tee", "-a", "/etc/hosts"], { input: `127.0.0.1 ${host}\n`, stdio: ["pipe", "ignore", "inherit"] });
}

/** A sign-in code is good once: redeeming it again is refused, and sends no authorization code. */
async function checkCodeIsSingleUse(plane, client, code) {
  const begun = await client.authorize(`${client.origin ?? plane.address}/studio/callback`);
  const again = await client.redeem(begun, code);
  const location = again.headers.location ? new URL(again.headers.location, plane.address) : undefined;
  if (again.status < 400 || location?.searchParams.has("code")) throw new Error(`a sign-in code was redeemed twice: ${again.status} ${again.headers.location ?? again.text}`);
  console.log(`a sign-in code is single-use (the second redemption was answered ${again.status})`);
}

/** The target `local` is ready with no token handled by anyone: its agent works, and the Secret it was enrolled by is empty. */
async function checkLocalTarget(plane) {
  await checkTarget("local", "pass");
  await until(`Secret ${plane.release}-enrollment is empty once the agent works`, 180, () => {
    const token = tryRun("kubectl", ["-n", plane.namespace, "get", "secret", `${plane.release}-enrollment`, "-o", "jsonpath={.data.token}"]);
    return { ok: token.ok && token.output.trim() === "", detail: token.ok ? "a token is still in it" : token.output };
  });
  console.log("the target local is ready, and its enrollment Secret is empty");
}

/** Studio, served at the address's own `/`: its index, and a config naming the control plane's address. */
async function checkStudioAt(host, plane) {
  const index = await exchange("GET", `https://${host}/`);
  if (index.status !== 200 || !/<!doctype html/i.test(index.text)) throw new Error(`Studio's index.html is not answered at https://${host}/: ${index.status} ${index.text.slice(0, 200)}`);
  const config = await exchange("GET", `https://${host}/config.json`);
  const named = jsonOf(config)?.controlPlaneUrl;
  if (config.status !== 200 || named?.replace(/\/$/, "") !== plane.address) throw new Error(`/config.json at ${host} does not name ${plane.address}: ${config.status} ${config.text}`);
}

/** A control plane that serves no Studio says how Studio desktop connects, and serves everything desktop needs. */
async function checkNoStudio(plane, ca) {
  for (const path of ["/", "/config.json"]) {
    const answer = await exchange("GET", `${plane.address}${path}`, { ca });
    if (answer.status !== 404 || !answer.text.includes("Add server")) throw new Error(`${path} is not a 404 saying how Studio desktop connects: ${answer.status} ${answer.text.slice(0, 300)}`);
  }
  for (const path of ["/.well-known/telo-deploy", "/.well-known/oauth-authorization-server"]) {
    const answer = await exchange("GET", `${plane.address}${path}`, { ca });
    if (answer.status !== 200) throw new Error(`${path} is answered ${answer.status}`);
  }
}

/** Discovery names the control plane as the chart's `name` set it. */
async function checkDiscoveryName(plane, name) {
  const answer = await exchange("GET", `${plane.address}/.well-known/telo-deploy`);
  if (answer.status !== 200 || jsonOf(answer)?.name !== name) throw new Error(`discovery names the control plane ${jsonOf(answer)?.name}, not ${name}: ${answer.status}`);
  console.log(`discovery names the control plane ${name}`);
}

/** The sign-in page shows the terms the chart's `terms` set; the session created later shows signing in accepted them. */
async function checkTermsShown(plane, client, title) {
  const page = await client.signInPage(await client.authorize(`${plane.address}/studio/callback`));
  if (!page.includes(title)) throw new Error(`the sign-in page does not show the terms "${title}"`);
  console.log("the sign-in page shows the terms");
}

/** A share relay is registered and serving: the control plane offers shares. */
async function checkSharesOffered(client, maxConnectedPerOwner) {
  const offered = await until("a share relay is registered: the control plane offers shares", 240, async () => {
    const answer = await client.runner("GET", "/capabilities");
    return { ok: answer.status === 200 && Boolean(answer.json?.features?.shares), shares: answer.json?.features?.shares, detail: `${answer.status} ${answer.text}` };
  });
  if (maxConnectedPerOwner !== undefined && offered.shares.maxConnectedPerOwner !== maxConnectedPerOwner) throw new Error(`shares.maxConnectedPerOwner reached the control plane as ${offered.shares.maxConnectedPerOwner}, not ${maxConnectedPerOwner}`);
  console.log("a share relay is registered");
}

function podsOf(plane) {
  return kubectl(["-n", plane.namespace, "get", "pods", "-l", "app.kubernetes.io/name=telo-control-plane", "-o", "jsonpath={range .items[*]}{.metadata.name} {.status.podIP}{\"\\n\"}{end}"]).split("\n").filter(Boolean).map((line) => line.split(" "));
}

/** The control plane's pod answers application pods nothing: not on 8080 (the agent's and the routing layer's), not on 8095 (the session routers'). */
async function checkControlPlaneUnreachable(plane, prefix) {
  const [[, podIp]] = podsOf(plane);
  const serviceIp = kubectl(["-n", plane.namespace, "get", "service", plane.deployment, "-o", "jsonpath={.spec.clusterIP}"]).trim();
  await checkUnreachable(prefix, "the control plane's pod", [`${podIp}:8080`, `${podIp}:8095`, `${serviceIp}:80`, `${serviceIp}:8080`]);
}

async function verifySqlite(configuration, plane, images) {
  const prefix = "telo";
  const { client, code } = await signInOwner(plane);
  await checkCodeIsSingleUse(plane, client, code);
  await checkTermsShown(plane, client, configuration.values(renderEnv).terms.title);
  await checkStudioAt(plane.host, plane);
  await checkLocalTarget(plane);
  checkRights(plane.release, prefix);
  checkRouteKept(plane, "ingress");
  const app = await deployApp(configuration, "local", prefix);
  await checkControlPlaneUnreachable(plane, prefix);
  await checkRelayUnreachable(prefix, plane.release);
  await checkRelaySlices(plane.release);
  await checkAnswers(app, "ingress");
  await checkSessionHosts(prefix);
  await checkSharesOffered(client, 3);
  await checkDiscoveryName(plane, configuration.values(renderEnv).name);
  if (options.ipv6) await checkIpv6Relay(plane, client);
  await checkSessions({ name: configuration.name, plane, target: "local", prefix, route: "ingress", maxSessions: 1, mode: "running", client });
  await checkStackReinstall(configuration, plane, images, app);
  await checkStackUpgrade(configuration, plane, images, app);
  // The address family changes nothing of it, and the operator's images would come through the runner's NAT64.
  if (!options.ipv6) await checkDatabaseEnabled(configuration, plane, images, client, prefix);
}

/** The chart's route of the control plane's host is no agent's to delete, though its Role lets it delete routes there. */
function checkRouteKept(plane, kind) {
  const deleted = tryRun("kubectl", ["-n", plane.namespace, "delete", kind, plane.deployment, "--dry-run=server", `--as=${agentAccount(plane.release)}`]);
  mustBeRefused(`the agent deleting the chart's ${kind} ${plane.deployment}`, deleted, `ValidatingAdmissionPolicy '${plane.release}-confinement'`);
}

/** The account `client` signed in to is there, with the key its tokens are sealed by: it is given a new access token, which is taken. */
async function checkSignedIn(client) {
  client.tokens.clear();
  const answer = await client.runner("GET", "/capabilities");
  if (answer.status !== 200) throw new Error(`the owner signed in before is answered ${answer.status} ${answer.text}`);
}

const databaseOf = (plane) => `${plane.deployment}-db`;
/** What `jsonpath` reads of the pod the database the chart made is written to. */
const databasePod = (plane, jsonpath) => kubectl(["-n", plane.namespace, "get", "pods", "-l", `cnpg.io/cluster=${databaseOf(plane)},cnpg.io/instanceRole=primary`, "-o", `jsonpath={.items[0].${jsonpath}}`]).trim();

/** Every connection of the control plane's to the database the chart made is over TLS, as PostgreSQL itself sees them. */
function checkDatabaseTls(plane) {
  const asked = "select count(*), bool_and(ssl) from pg_stat_ssl join pg_stat_activity using (pid) where usename = 'app'";
  const said = kubectl(["-n", plane.namespace, "exec", databasePod(plane, "metadata.name"), "-c", "postgres", "--", "psql", "-U", "postgres", "-tA", "-c", asked]).trim();
  if (!/^[1-9]\d*\|t$/.test(said)) throw new Error(`the control plane's connections and whether all are over TLS: ${said}`);
  console.log(`the control plane's ${said.split("|")[0]} connections to its database are over TLS`);
}

/**
 * A control plane on SQLite is given a database of the chart's own: its store is moved there, with the accounts and the
 * target in it, by the key that was a file on the claim (it refuses to start with any other), and no application's pod
 * reaches the database.
 */
async function checkDatabaseEnabled(configuration, plane, images, client, prefix) {
  const before = await targetId("local");
  await ensureCloudNativePg();
  applyRelease("upgrade", configuration, plane, images, [...nextImages(images), "database.cnpg.enabled=true", "database.cnpg.storage.size=1Gi"]);
  await untilServed(plane, configuration.expect.route);
  checkDatabaseTls(plane);
  await checkTarget("local", "pass");
  const after = await targetId("local");
  if (before !== after) throw new Error(`the database holds another target: ${before} was ${after}`);
  await checkSignedIn(client);
  await checkDatabaseUnreachable(plane, prefix);
  console.log("the SQLite store was moved to the database the chart made, with its target and its accounts");
}

/** An application's pod, which reaches the closure store, does not reach the control plane's database; a pod beside the control plane does. */
async function checkDatabaseUnreachable(plane, prefix) {
  const service = kubectl(["-n", plane.namespace, "get", "service", `${databaseOf(plane)}-rw`, "-o", "jsonpath={.spec.clusterIP}"]).trim();
  const database = [databasePod(plane, "status.podIP"), service].map((address) => `${address}:5432`);
  // A network learns of a pod's address a moment after the pod runs, and lets it nowhere before.
  await until(`a pod of ${plane.namespace} reaches ${database.join()}`, 60, async () => {
    const reached = await reachedFrom(plane.namespace, database);
    return { ok: reached.length === database.length, detail: reached.join() || "nothing" };
  });
  const store = `closure-store.${prefix}-closures.svc.cluster.local:8080`;
  // Under the policies that select an application's own pods, which let it out.
  const [app] = placesIn(prefix);
  await until(`an application's pod reaches ${store}`, 60, async () => {
    const reached = await reachedFrom(app.namespace, [store, ...database], app.pods);
    if (reached.some((address) => database.includes(address))) throw new Error(`an application's pod reaches the control plane's database: ${reached.join()}`);
    return { ok: reached.includes(store), detail: "nothing" };
  });
  console.log("an application's pod cannot reach the control plane's database");
}

/** `helm uninstall` leaves the applications and the state, and installing again brings back the same control plane and target. */
async function checkStackReinstall(configuration, plane, images, app) {
  const before = await targetId("local");
  run("helm", ["uninstall", plane.release, "--namespace", plane.namespace, "--wait", "--timeout", "3m"], { stdio: ["pipe", "inherit", "inherit"] });
  kubectl(["-n", app.namespace, "delete", "pod", "--all", "--wait=false"]);
  await until(`the application restarts in ${app.namespace} with no control plane and no agent`, 240, () => ({ ok: tryRun("kubectl", ["-n", app.namespace, "wait", "--for=condition=available", "deploy", "--all", "--timeout=5s"]).ok }));
  kubectl(["-n", plane.namespace, "get", "pvc", `${plane.deployment}-state`]);
  applyRelease("install", configuration, plane, images);
  await untilServed(plane, configuration.expect.route);
  await checkTarget("local", "pass");
  const after = await targetId("local");
  if (before !== after) throw new Error(`installing again made another target: ${before}, then ${after}`);
  await checkAnswers(app, configuration.expect.route);
  console.log("helm uninstall left the application running, and installing again restored the control plane and its target");
}

const tagOf = (reference) => reference.split(/:(?=[^/]*$)/)[1];
/** What `helm upgrade` is given to run the next release. */
const nextImages = (images) => [`image.tag=${tagOf(images.nextControlPlane)}`, `agent.image.tag=${tagOf(images.nextAgent)}`];

/** `helm upgrade` moves the control plane and its agent to the next release together. */
async function checkStackUpgrade(configuration, plane, images, app) {
  if (!images.nextControlPlane || !images.nextAgent) throw new Error("--next-control-plane-image and --next-agent-image are needed for the upgrade");
  applyRelease("upgrade", configuration, plane, images, nextImages(images));
  const imageOf = (deployment) => kubectl(["-n", plane.namespace, "get", "deploy", deployment, "-o", "jsonpath={.spec.template.spec.containers[0].image}"]).trim();
  if (!imageOf(plane.deployment).endsWith(`:${tagOf(images.nextControlPlane)}`)) throw new Error(`the control plane was not moved: ${imageOf(plane.deployment)}`);
  await until("the agent follows its control plane to the next release", 300, () => ({ ok: imageOf(agentNameOf(plane.release)).includes(`:${tagOf(images.nextAgent)}`) || imageOf(agentNameOf(plane.release)).includes("@sha256:"), detail: imageOf(agentNameOf(plane.release)) }));
  kubectl(["-n", plane.namespace, "rollout", "status", `deploy/${agentNameOf(plane.release)}`, "--timeout=240s"], { stdio: ["pipe", "inherit", "inherit"] });
  await untilServed(plane, configuration.expect.route);
  await checkTarget("local", "pass");
  await checkAnswers(app, configuration.expect.route);
  console.log("helm upgrade moved the control plane and its agent to the next release");
}

/**
 * On an IPv6-only cluster the share relay listens at the pod's IPv6 address and registers it; a run shared with
 * `telo run --share` is answered to a visitor through the session router and the relay, and the router's Service answers a session host.
 */
async function checkIpv6Relay(plane, client) {
  const [[pod, podIp]] = podsOf(plane);
  if (!podIp.includes(":")) throw new Error(`the control plane's pod has no IPv6 address (${podIp}): is this cluster IPv6-only?`);
  const relay = kubectl(["-n", plane.namespace, "get", "pod", pod, "-o", "jsonpath={.status.containerStatuses[?(@.name==\"relay\")].ready}"]).trim();
  if (relay !== "true") throw new Error(`the relay container of ${pod} is not ready: ${relay}`);
  signInCliAccount(plane);
  const sharing = spawn("pnpm", ["run", "--silent", "telo", "run", "--share=e2e-ipv6", "--share-control-plane", plane.address, join(APP, "telo.yaml")], { cwd: ROOT, env: cliEnvironment(), stdio: ["ignore", "inherit", "inherit"] });
  const forwarding = forwardRoutingLayer("ingress", 18447);
  try {
    const shared = await until("the share of the run is listed", 180, async () => {
      const answer = await client.runner("GET", "/shares");
      const id = JSON.stringify(answer.json ?? null).match(/"(?:id|shareId)"\s*:\s*"([a-z0-9]{12})"/)?.[1];
      return { ok: answer.status === 200 && Boolean(id), id, detail: `${answer.status} ${answer.text}` };
    });
    // The CLI's tunnel dials the share's own host, which exists only now.
    resolveHere(`${shared.id}.${BASE_DOMAIN}`);
    await until(`a visitor reaches the shared app through the router and the relay at [${podIp}]:8095`, 240, async () => {
      const answer = await exchange("GET", `https://8080-${shared.id}.${BASE_DOMAIN}/probe`, { connectTo: { host: "127.0.0.1", port: 18447 } }).catch((error) => ({ status: 0, text: error.message }));
      return { ok: answer.status === 200 && answer.text.includes("probe"), detail: `${answer.status} ${answer.text}` };
    });
  } finally {
    sharing.kill();
    forwarding.kill();
  }
  console.log(`the relay of ${pod} serves at [${podIp}]:8095, and a visitor reached a shared run through it`);
}

async function verifyPostgres(configuration, plane, images) {
  const prefix = "telo";
  const studio = `https://${plane.studioHost}`;
  await until("both replicas of the control plane are ready", 240, () => ({ ok: readyReplicas(plane) === 2, detail: `${readyReplicas(plane)} ready` }));
  if (tryRun("kubectl", ["-n", plane.namespace, "get", "pvc", `${plane.deployment}-state`]).ok) throw new Error("a state claim was made for a control plane on PostgreSQL and S3");
  await checkStudioAt(plane.studioHost, plane);
  const moved = await exchange("GET", `${plane.address}/`);
  if (moved.status !== 302 || moved.headers.location !== `${studio}/`) throw new Error(`/ at the control plane's host is not redirected to Studio: ${moved.status} ${moved.headers.location}`);
  const { client } = await signInOwner(plane, { origin: studio });
  if (client.allowedOrigin !== studio) throw new Error(`the token endpoint answered Studio's origin with allow-origin ${client.allowedOrigin}`);
  const origins = kubectl(["-n", plane.namespace, "exec", `deploy/${plane.deployment}`, "-c", "control-plane", "--", "/telo-control-plane", "origins", "list"]);
  if (!origins.includes(studio) || !origins.includes("(this control plane's Studio)")) throw new Error(`origins list does not show Studio as this control plane's own:\n${origins}`);
  await checkLocalTarget(plane);
  checkRouteKept(plane, "httproute");
  await checkSharesOffered(client);
  await checkSessions({
    name: configuration.name, plane, target: "local", prefix, route: "gateway", maxSessions: 1, mode: "app", client,
    during: (session) => checkReplicaKill(plane, studio, session),
  });
  await checkRollingUpgrade(configuration, plane, images);
}

/** A session front admits Studio's origin and no other; and a replica killed mid-session loses nothing. */
async function checkReplicaKill(plane, studio, { client, sessionId, sessionUrl, endpoint, connectTo }) {
  const preflight = (origin) => exchange("OPTIONS", `${sessionUrl}/v1/sessions/${sessionId}/workspace`, {
    headers: { origin, "access-control-request-method": "POST", "access-control-request-headers": "authorization,content-type,dpop" },
    connectTo,
  });
  const admitted = await preflight(studio);
  if (admitted.headers["access-control-allow-origin"] !== studio) throw new Error(`the session front does not admit Studio's origin: ${admitted.status} ${JSON.stringify(admitted.headers)}`);
  const refused = await preflight("https://elsewhere.example");
  if (refused.headers["access-control-allow-origin"] !== undefined) throw new Error("the session front admits an origin nobody listed");
  const [[killed]] = podsOf(plane);
  kubectl(["-n", plane.namespace, "delete", "pod", killed, "--grace-period=0", "--force", "--wait=false"]);
  await until("the control plane is back at two replicas", 300, () => ({ ok: readyReplicas(plane) === 2 && !podsOf(plane).some(([name]) => name === killed), detail: `${readyReplicas(plane)} ready` }));
  await until("the session is running and its app answers after the replica was killed", 240, async () => {
    const listed = await client.runner("GET", "/sessions").catch((error) => ({ status: 0, text: error.message }));
    const entry = listed.json?.sessions?.find((candidate) => candidate.sessionId === sessionId);
    const state = typeof entry?.status === "string" ? entry.status : entry?.status?.kind;
    const answer = await exchange("GET", `${endpoint.url}/probe`, { connectTo }).catch((error) => ({ status: 0, text: error.message }));
    return { ok: state === "running" && answer.status === 200 && answer.text.includes("session-probe"), detail: `session ${state}; app ${answer.status} ${answer.text}` };
  });
  console.log(`a replica was killed mid-session (${killed}) and the session lost nothing`);
}

/** With no agent and a database of the chart's own: signed in to, and the same again after an uninstall, which leaves the database running. */
async function verifyCnpg(configuration, plane, images) {
  const { client } = await signInOwner(plane);
  checkDatabaseTls(plane);
  const key = () => kubectl(["-n", plane.namespace, "get", "secret", `${plane.deployment}-encryption-key`, "-o", "jsonpath={.data.key}"]);
  const before = key();
  if (!before) throw new Error("the chart's Secret holds no encryption key though the control plane runs");
  run("helm", ["uninstall", plane.release, "--namespace", plane.namespace, "--wait", "--timeout", "3m"], { stdio: ["pipe", "inherit", "inherit"] });
  kubectl(["-n", plane.namespace, "get", `cluster.postgresql.cnpg.io/${databaseOf(plane)}`, `pvc/${plane.deployment}-state`]);
  if (key() !== before) throw new Error("helm uninstall did not leave the encryption key as it was");
  applyRelease("install", configuration, plane, images);
  await untilServed(plane, configuration.expect.route);
  if (key() !== before) throw new Error("installing again made another encryption key");
  await checkSignedIn(client);
  checkDatabaseTls(plane);
  console.log("helm uninstall left the database and its key, and installing again brought the same control plane back");
}

const POLL = { namespace: "e2e-poll", pod: "poll" };

/**
 * A pod of the cluster that asks each of the `asked` (`{ host, path }`) through the routing layer at `address`, twice a
 * second, and trusts of each host its own certificate alone. A connection the layer closed before it answered is opened
 * again once, as any client does: a proxy that reloads closes those its old workers had queued. `rounds()` is every
 * round so far, each the answers of all hosts: `200`, another status, or what curl says went wrong.
 */
function startPolling(address, asked) {
  const lines = asked.map(({ host, path }, index) => `ask ${host} ${path} /poll/${index}.crt`);
  const script = `ask() {
  for attempt in 1 2; do
    status=$(curl -s -m 30 -o /dev/null -w '%{http_code}' --cacert "$3" --resolve "$1:443:${address}" "https://$1$2"); failed=$?
    case $failed in 7|35|52|56) ;; *) break ;; esac
  done
  if [ $failed -eq 0 ]; then echo "$(date -u +%T) $1 $status"; else echo "$(date -u +%T) $1 curl-$failed"; fi
}
while :; do
  ${lines.join("\n  ")}
  sleep 0.5
done
`;
  ensure("namespace", POLL.namespace);
  const files = Object.fromEntries(asked.map(({ host }, index) => [`${index}.crt`, certificateOf(host)]));
  apply(JSON.stringify({ apiVersion: "v1", kind: "ConfigMap", metadata: { name: POLL.pod, namespace: POLL.namespace }, data: { ...files, "poll.sh": script } }));
  apply(JSON.stringify({
    apiVersion: "v1", kind: "Pod", metadata: { name: POLL.pod, namespace: POLL.namespace },
    spec: {
      terminationGracePeriodSeconds: 0,
      containers: [{ name: "poll", image: NGINX_IMAGE, command: ["sh", "/poll/poll.sh"], volumeMounts: [{ name: "poll", mountPath: "/poll" }] }],
      volumes: [{ name: "poll", configMap: { name: POLL.pod } }],
    },
  }));
  kubectl(["-n", POLL.namespace, "wait", "--for=condition=ready", `pod/${POLL.pod}`, "--timeout=180s"], { stdio: ["pipe", "inherit", "inherit"] });
  return {
    rounds() {
      const said = kubectl(["-n", POLL.namespace, "logs", POLL.pod]).split("\n").filter(Boolean);
      return Array.from({ length: Math.floor(said.length / asked.length) }, (_, index) => said.slice(index * asked.length, (index + 1) * asked.length));
    },
    stop: () => kubectl(["delete", "namespace", POLL.namespace, "--wait", "--timeout=120s"]),
  };
}

const answered = (round) => round.every((line) => line.endsWith(" 200"));

/** What is polled of a control plane: each of its hosts, at a path that answers 200. */
const hostsAsked = (plane) => [{ host: plane.host, path: "/healthz" }, ...(plane.studioHost ? [{ host: plane.studioHost, path: "/config.json" }] : [])];

/** The routing layer's address inside the cluster. */
function routingLayerAddress(route) {
  const [namespace, service] = route === "gateway" ? [ENVOY_GATEWAY.namespace, gatewayDataPlaneService()] : ["ingress-nginx", "ingress-nginx-controller"];
  return kubectl(["-n", namespace, "get", "service", service, "-o", "jsonpath={.spec.clusterIP}"]).trim();
}

/**
 * With its store in PostgreSQL and its blobs and backups on S3, a `helm upgrade` that replaces every pod of the control
 * plane leaves no request unanswered: each round is a 200 of every host, until the last earlier pod is gone.
 */
async function checkRollingUpgrade(configuration, plane, images) {
  const earlier = podsOf(plane).map(([name]) => name);
  const polling = startPolling(routingLayerAddress(configuration.expect.route), hostsAsked(plane));
  const steady = (after) => {
    const since = polling.rounds().slice(after);
    return { ok: since.length >= 10 && since.slice(-10).every(answered), detail: since.slice(-10).flat().join("; ") };
  };
  await until("the control plane's hosts are answered before the upgrade", 60, () => steady(0));
  const begun = polling.rounds().length;
  // Any change of the pod template replaces the pods, as another image does.
  applyRelease("upgrade", configuration, plane, images, ["resources.requests.cpu=60m"]);
  kubectl(["-n", plane.namespace, "rollout", "status", `deploy/${plane.deployment}`, "--timeout=240s"], { stdio: ["pipe", "inherit", "inherit"] });
  await until("every earlier pod of the control plane is gone", 120, () => {
    const left = podsOf(plane).map(([name]) => name).filter((name) => earlier.includes(name));
    return { ok: left.length === 0, detail: left.join() };
  });
  const replaced = polling.rounds().length;
  await until("the control plane's hosts are answered after the upgrade", 60, () => {
    const { length } = polling.rounds();
    return { ok: length >= replaced + 10, detail: `${length - replaced} rounds since` };
  });
  const rounds = polling.rounds().slice(begun);
  polling.stop();
  const unanswered = rounds.filter((round) => !answered(round));
  if (unanswered.length > 0) throw new Error(`a rolling upgrade left the control plane's hosts unanswered:\n  ${unanswered.flat().join("\n  ")}`);
  console.log(`helm upgrade replaced ${earlier.join()} and every one of ${rounds.length} rounds of requests was answered`);
}

/**
 * The published chart installed with its published images, and upgraded to this tree's. Its agent routed the hosts and
 * was named as the release: the chart's own routes take over, the earlier agent's go and so does its Deployment, one
 * agent is left and holds the Lease, and the hosts are answered throughout under the certificate they had. While the
 * control plane's pods are replaced its Service may have none, which the routing layer says by a 502, 503 or 504; what
 * says there is no route (a 404), no connection or another certificate is never excused.
 */
async function upgradeFromPublished(configuration, plane, images, env) {
  const { release, name, expect: { route } } = configuration;
  const { namespace } = plane;
  const values = configuration.values(env);
  // Its own images.
  delete values.image;
  delete values.agent.image;
  // Its values schema has no such key: its backups took the blobs' credentials.
  delete values.backups?.existingSecret;
  const published = join(work, `${name}-published.json`);
  writeFileSync(published, JSON.stringify(values, null, 2));
  const chart = downloadChart(PUBLISHED_CHART.chart, PUBLISHED_CHART.version);
  run("helm", ["install", release, chart, "-f", published, "--namespace", namespace, "--wait", "--timeout", "10m"], { stdio: ["pipe", "inherit", "inherit"] });

  const kind = route === "gateway" ? "httproutes" : "ingresses";
  const earlierRoutes = () => kubectl(["-n", namespace, "get", kind, "-l", "deploy.telo.run/scope=control-plane", "-o", "name"]).split("\n").filter(Boolean);
  const asked = hostsAsked(plane);
  const polling = startPolling(routingLayerAddress(route), asked);
  // The last rounds, so many that what a layer does a moment after a change is among them.
  const steady = (after) => {
    const since = polling.rounds().slice(after);
    return { ok: since.length >= 10 && since.slice(-10).every(answered), detail: since.slice(-10).flat().join("; ") };
  };
  await until("the published agent routes the control plane's hosts", 300, () => {
    const routes = earlierRoutes();
    const { ok, detail } = steady(0);
    return { ok: ok && routes.length === asked.length, detail: `${routes.join() || "no route"}; ${detail}` };
  });
  const begun = polling.rounds().length;

  run("helm", ["upgrade", release, CONTROL_PLANE_CHART, "-f", join(work, `${name}.json`), "--namespace", namespace, "--wait", "--timeout", "10m"], { stdio: ["pipe", "inherit", "inherit"] });
  kubectl(["-n", namespace, "rollout", "status", `deploy/${plane.deployment}`, "--timeout=240s"], { stdio: ["pipe", "inherit", "inherit"] });
  const rolledOut = polling.rounds().length;
  await until("the hosts are answered once the control plane is replaced", 60, () => steady(rolledOut));
  const replaced = polling.rounds().length;

  await until(`Deployment ${release} is gone and the one agent left holds the Lease`, 240, () => {
    const earlier = tryRun("kubectl", ["-n", namespace, "get", "deploy", release]);
    const pods = kubectl(["-n", namespace, "get", "pods", "-l", `app.kubernetes.io/name=telo-agent,app.kubernetes.io/instance=${release}`, "-o", "jsonpath={.items[*].metadata.name}"]).trim();
    const holder = kubectl(["-n", `${values.agent.namespacePrefix ?? "telo"}-state`, "get", "lease", "agent", "-o", "jsonpath={.spec.holderIdentity}"]).trim();
    const gone = !earlier.ok && earlier.output.includes("NotFound");
    return { ok: gone && pods.startsWith(`${agentNameOf(release)}-`) && holder.startsWith(`${pods}_`), detail: `Deployment ${release} ${gone ? "gone" : "there"}, agents ${pods}, the Lease held by ${holder || "nobody"}` };
  });
  await until("the published agent's routes are removed", 300, () => {
    const routes = earlierRoutes();
    return { ok: routes.length === 0, detail: routes.join() };
  });
  const removed = polling.rounds().length;
  await until("the hosts are answered with the chart's routes alone", 60, () => steady(removed));
  const rounds = polling.rounds();
  polling.stop();
  const excused = (round, index) => index < replaced && round.every((line) => / (200|502|503|504)$/.test(line));
  const unanswered = rounds.filter((round, index) => index >= begun && !answered(round) && !excused(round, index));
  if (unanswered.length > 0) throw new Error(`the upgrade left the control plane's hosts unanswered:\n  ${unanswered.flat().join("\n  ")}`);
  const restarting = rounds.slice(begun).filter((round) => !answered(round)).length;
  console.log(`upgraded from ${PUBLISHED_CHART.version}: ${rounds.length - begun} rounds of requests, ${restarting} of them while the control plane was replaced; its earlier routes and agent are gone`);
  keepRuntimeImage(plane, images);
}

async function verifyNoStudio(configuration, plane) {
  const prefix = "telo";
  await checkNoStudio(plane);
  const { client } = await signInOwner(plane);
  // The sign-in page of a request, and a sign-in redirected to a loopback port, as Studio desktop does it.
  const loopback = "http://127.0.0.1:53682/callback";
  const begun = await client.authorize(loopback);
  const page = await exchange("GET", `${plane.address}/sign-in?request=${begun.request}`);
  if (page.status !== 200) throw new Error(`/sign-in?request=… is answered ${page.status}`);
  const desktop = new RunnerClient(plane.address);
  await desktop.signIn(signInFromNotes(plane), loopback);
  // Studio desktop's webview: a token request from its origin gets CORS; a page nobody admitted is refused.
  await desktop.token({ grant_type: "refresh_token", client_id: "studio", refresh_token: desktop.refresh, resource: plane.address }, "tauri://localhost");
  if (desktop.allowedOrigin !== "tauri://localhost") throw new Error(`a token request from tauri://localhost got allow-origin ${desktop.allowedOrigin}`);
  const refused = await desktop.rawToken({ grant_type: "refresh_token", client_id: "studio", refresh_token: desktop.refresh, resource: plane.address }, "https://elsewhere.example");
  if (refused.status !== 403 || !refused.text.includes("origin_not_allowed")) throw new Error(`a token request from an unlisted page was answered ${refused.status} ${refused.text}`);
  await checkLocalTarget(plane);
  await checkSessions({ name: configuration.name, plane, target: "local", prefix, route: "ingress", maxSessions: 1, mode: "running", client: desktop });
  console.log("Studio is off: everything Studio desktop needs is served");
}

function showCluster(configuration) {
  const release = configuration.release;
  for (const [command, args] of [
    ["helm", ["status", release, "-n", release]],
    ["kubectl", ["get", "pods,deployments,services,pvc,validatingadmissionpolicies", "-A", "-o", "wide"]],
    ["kubectl", ["-n", release, "describe", "pods"]],
    ["kubectl", ["-n", release, "describe", "ingresses"]],
    ["kubectl", ["-n", release, "describe", "httproutes"]],
    ["kubectl", ["-n", release, "describe", "clusters.postgresql.cnpg.io"]],
    ["kubectl", ["-n", CLOUDNATIVE_PG.namespace, "logs", "deploy/cnpg-controller-manager", "--tail", "50"]],
    ["kubectl", ["-n", POLL.namespace, "logs", POLL.pod, "--tail", "60"]],
    ["kubectl", ["get", "events", "-A", "--sort-by=.lastTimestamp"]],
    ["tail", ["-n", "60", FRONT_LOG]],
    ["kubectl", ["-n", "local-path-storage", "logs", "deploy/local-path-provisioner", "--tail", "50"]],
    ["kubectl", ["-n", "kube-flannel", "logs", "ds/kube-flannel-ds", "--tail", "50"]],
    ["kubectl", ["-n", release, "logs", `deploy/${agentNameOf(release)}`, "--tail", "200"]],
    ["kubectl", ["-n", release, "logs", `deploy/${agentNameOf(release)}`, "--previous", "--tail", "200"]],
    ["kubectl", ["-n", CONTROL_PLANE_NAMESPACE, "logs", `deploy/${CONTROL_PLANE_DEPLOYMENT}`, "-c", "control-plane", "--tail", "100"]],
    ["kubectl", ["-n", "telo", "logs", "-l", "app.kubernetes.io/name=telo-control-plane", "--all-containers", "--prefix", "--max-log-requests", "12", "--tail", "100"]],
    // The local agent's token: when it was carried and how long it is, never its text.
    ["kubectl", ["-n", "telo", "get", "secret", "telo-enrollment", "-o", 'go-template={{.metadata.annotations}} token bytes: {{len (or .data.token "")}}{{"\\n"}}']],
  ]) {
    console.log(`\n$ ${command} ${args.join(" ")}`);
    const result = spawnSync(command, args, { encoding: "utf8" });
    process.stdout.write(`${result.stdout ?? ""}${result.stderr ?? ""}`);
  }
}

function uninstallAll(configs) {
  for (const configuration of configs) {
    tryRun("helm", ["uninstall", configuration.release, "--namespace", configuration.release, "--wait", "--timeout", "3m"]);
  }
  const labelled = kubectl(["get", "namespaces", "-l", "deploy.telo.run/machine", "-o", "name"]).split("\n").filter(Boolean);
  // The agent removes its own check namespaces, so one listed may be gone by now.
  if (labelled.length > 0) kubectl(["delete", ...labelled, "--ignore-not-found", "--wait", "--timeout=180s"], { stdio: ["pipe", "inherit", "inherit"] });
  const releases = [...new Set(configs.map((configuration) => configuration.release))];
  // A PostgreSQL gives those connected to it 180 seconds to leave before it ends.
  kubectl(["delete", "namespace", ...releases, "--ignore-not-found", "--wait", "--timeout=420s"], { stdio: ["pipe", "inherit", "inherit"] });
}

// ---------------------------------------------------------------------------------------------
// The cnpg provisioner: an application, so no chart. Its test manifest plays what a host does.

async function checkCnpgProvisioner() {
  const provisioner = join(ROOT, "provisioners/cnpg");
  const namespace = "cnpg-provisioner";
  await ensureCloudNativePg();

  // The rights a host gives for the need: the rules the manifest asks, on the service account `app`.
  const [application] = parseAllDocuments(readFileSync(join(provisioner, "telo.yaml"), "utf8"), { logLevel: "error" });
  const { rules } = application.toJSON().needs.access.parameters;
  ensure("namespace", namespace);
  apply(JSON.stringify({
    apiVersion: "v1",
    kind: "List",
    items: [
      { apiVersion: "v1", kind: "ServiceAccount", metadata: { name: "app", namespace } },
      { apiVersion: "rbac.authorization.k8s.io/v1", kind: "Role", metadata: { name: "app", namespace }, rules },
      {
        apiVersion: "rbac.authorization.k8s.io/v1", kind: "RoleBinding", metadata: { name: "app", namespace },
        roleRef: { apiGroup: "rbac.authorization.k8s.io", kind: "Role", name: "app" },
        subjects: [{ kind: "ServiceAccount", name: "app", namespace }],
      },
    ],
  }));

  const [{ cluster }] = JSON.parse(kubectl(["config", "view", "--raw", "--minify", "--flatten", "-o", "json"])).clusters;
  const tokenFile = join(work, "cnpg-provisioner.token");
  writeFileSync(tokenFile, kubectl(["-n", namespace, "create", "token", "app", "--duration", "1h"]), { mode: 0o600 });
  try {
    run("pnpm", ["run", "--silent", "telo", join(provisioner, "tests/provisioner.yaml")], {
      cwd: ROOT,
      stdio: ["ignore", "inherit", "inherit"],
      env: {
        ...process.env,
        KUBERNETES_SERVER: cluster.server,
        KUBERNETES_NAMESPACE: namespace,
        KUBERNETES_CA_CERTIFICATE: Buffer.from(cluster["certificate-authority-data"], "base64").toString("utf8"),
        KUBERNETES_TOKEN_FILE: tokenFile,
        CNPG_IMAGE: CLOUDNATIVE_PG.postgresql,
      },
    });
  } catch (error) {
    for (const args of [
      ["-n", namespace, "get", "clusters,databases,databaseroles,pods,pvc,networkpolicies", "-o", "wide"],
      ["-n", namespace, "describe", "clusters,databases,databaseroles,pods"],
      ["-n", namespace, "get", "events", "--sort-by=.lastTimestamp"],
      ["-n", CLOUDNATIVE_PG.namespace, "logs", "deploy/cnpg-controller-manager", "--tail", "200"],
    ]) {
      console.log(`\n$ kubectl ${args.join(" ")}`);
      console.log(tryRun("kubectl", args).output);
    }
    throw error;
  }
  console.log("cnpg-provisioner: verified");
}

// ---------------------------------------------------------------------------------------------

const { positionals, values: options } = parseArgs({
  allowPositionals: true,
  options: {
    "agent-image": { type: "string", default: "telo-agent:e2e" },
    "control-plane-image": { type: "string" },
    "runtime-image": { type: "string" },
    "runtime-ca": { type: "string" },
    "next-control-plane-image": { type: "string" },
    "next-agent-image": { type: "string" },
    ipv6: { type: "boolean", default: false },
    "broken-control-plane-image": { type: "string" },
    "broken-agent-image": { type: "string" },
    "next-version": { type: "string" },
    "broken-version": { type: "string" },
    "registry-origin": { type: "string" },
    shape: { type: "string" },
    skip: { type: "string", multiple: true, default: [] },
  },
});
const [command, name] = positionals;
const all = configurations();
const [agentRepository, agentTag] = options["agent-image"].split(/:(?=[^/]*$)/);
const images = {
  agentRepository, agentTag, agentRepositoryRef: agentRepository.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"),
  controlPlane: options["control-plane-image"], runtime: options["runtime-image"], runtimeCa: options["runtime-ca"],
  nextControlPlane: options["next-control-plane-image"], nextAgent: options["next-agent-image"], brokenControlPlane: options["broken-control-plane-image"],
  brokenAgent: options["broken-agent-image"], nextVersion: options["next-version"], brokenVersion: options["broken-version"], registryOrigin: options["registry-origin"],
};

if (command === "render") {
  checkCoverage(all);
  for (const configuration of all) {
    const objects = renderConfiguration(configuration);
    if (configuration.chart === "control-plane") assertControlPlaneRights(configuration, objects);
    if (configuration.values(renderEnv).agent?.enabled !== false) assertRights(configuration, objects);
    console.log(`${configuration.name}: renders strictly${configuration.renderOnly ? " (render only)" : ""}`);
  }
  assertPrivateNames();
  rendersWithoutNewKeys();
  refusesBadValues();
} else if (command === "install") {
  const configuration = all.find((candidate) => candidate.name === name);
  if (!configuration) throw new Error(`no configuration '${name}'; there are ${all.map((candidate) => candidate.name).join(", ")}`);
  await install(configuration, images);
} else if (command === "all") {
  if (!options.shape) throw new Error(`--shape is one of ${[...new Set(all.map((candidate) => candidate.shape))].join(", ")}`);
  // An IPv6-only cluster runs the configurations that name it; every other run is of the IPv4 cluster.
  const chosen = all.filter((candidate) => candidate.shape === options.shape && !options.skip.includes(candidate.name) && (!options.ipv6 || candidate.expect.ipv6));
  if (chosen.length === 0) throw new Error(`no configuration has the shape ${options.shape}`);
  for (const configuration of chosen) {
    await install(configuration, images);
    // A side-by-side pair stays until both are in.
    if (!chosen.some((other) => other.sideBySideWith === configuration.name)) uninstallAll(all.filter((candidate) => candidate.shape === options.shape));
  }
  uninstallAll(all.filter((candidate) => candidate.shape === options.shape));
} else if (command === "uninstall") {
  uninstallAll(all);
} else if (command === "cnpg-provisioner") {
  await checkCnpgProvisioner();
} else {
  throw new Error("usage: chart-e2e.mjs render | install <configuration> | all --shape <shape> [--skip <configuration>]... [--ipv6] | uninstall | cnpg-provisioner");
}
process.exit(0);
