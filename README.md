<p align="center">
  <img src="https://raw.githubusercontent.com/telorun/telo/main/assets/telo.svg" alt="Telo" width="120" />
</p>

<h1 align="center">Telo Platform</h1>

The hosted side of [Telo](https://github.com/telorun/telo): the programs that deploy Telo applications to machines you own, and the editor and authoring agent that write them.

## What's in it

| Program | What it does |
| --- | --- |
| [Studio](apps/studio/README.md) | Web and desktop editor for Telo manifests, with Graph, Outline, Run and Source views. Open it at [studio.telo.run](https://studio.telo.run). |
| [Control plane](apps/control-plane/README.md) | The server `telo deploy` talks to. It keeps projects, stages, apps, values and history, and decides what each machine runs. |
| [Agent](apps/agent/README.md) | Runs on each machine, does what the control plane says and keeps it running, with the control plane or without it. |
| [Studio server](apps/studio-server/README.md) | The whole stack on one computer, in one executable, with no Docker. It's what runs Studio's **This computer** target. |
| [Authoring agent](apps/authoring-agent/README.md) | The AI agent behind Studio's chat panel. It edits a directory of manifests for you. |
| [Router](apps/router/README.md) | Sends each request on an application's public address to the right upstream. |
| [cnpg-provisioner](provisioners/cnpg/README.md) | An application you deploy to give other applications their own PostgreSQL databases on CloudNativePG. |

Two libraries sit under them: the [agent protocol](packages/agent-protocol/README.md), the contract between control plane and agents, and [process containment](packages/process-containment/README.md).

## Getting started

- **Edit manifests:** open [studio.telo.run](https://studio.telo.run), or install the desktop build. See [Telo Studio](docs/studio.md).
- **Deploy to your own machine:** one command on a Linux machine with Docker installs a control plane and its agent. See [Deploying to machines you host](docs/self-hosting.md).
- **Other targets:** [Kubernetes](docs/kubernetes.md), [machines without Docker](docs/machines.md).
- **Supply what apps need:** [need offerings](docs/need-offerings.md) give each app its own database or queue, with nothing typed by hand.
- **Configuration:** [environment variables](docs/environment-variables.md).

## How the parts fit

```
Studio ──▶ control plane ◀── agent ──▶ router ──▶ your applications
              (decides)     (outbound   (public
                             only)      addresses)
```

The agent only connects outward to the control plane, so a machine needs no inbound port for it.
The authoring agent serves Studio's chat. The studio server runs the control plane and an agent in one process on your computer.

## Security

Report vulnerabilities as described in [SECURITY.md](SECURITY.md).

## License

[Sustainable Use License](LICENSE). Free to use, modify and distribute, including commercially. You may not offer the software to third parties as a managed service. For commercial licensing, contact contact@codenet.pl.
