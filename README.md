# Fathom

**Draw your network, check it, and plan changes to it, on a server you run.**

[![CI](https://github.com/keyxmakerx/Fathom/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/keyxmakerx/Fathom/actions/workflows/ci.yml)
[![Licence: Apache-2.0](https://img.shields.io/badge/licence-Apache--2.0-blue)](LICENSE)

Fathom is a self-hosted tool for documenting networks. You draw racks, devices, ports and cables, or
paste a device's config, and it builds one model of the network that the rack drawing, the diagram, the
inventory, the checks and the change plans all share. It is made for running a real estate and for
learning how networks work, from a home lab to many sites.

![Zooming from a whole home lab into the ports on a switch, then asking whether the desktop can reach the NAS and watching the path light up hop by hop](docs/images/readme/tour.gif)

> **Status: pre-release.** The features below work today, but a release candidate is out (`v0.1.0-rc.2`,
> a pre-release) and rough edges remain. [What is built](docs/STATE.md) · [Open issues](https://github.com/keyxmakerx/Fathom/issues)

**Contents:** [What it does](#what-it-does) · [Install](#install) · [Supported configs](#supported-configs) ·
[Security](#security) · [Documentation](#documentation) · [Development](#development) · [Licence](#licence)

## What it does

| You can | How it works |
|---|---|
| **Draw** | Racks, shelves, walls, devices, ports and cables on one canvas that shows more detail as you zoom in. Switch to a plain diagram at any time, and edit with others live. |
| **Keep an inventory** | Every device, port, cable, part and spare in filterable tables, with an IP plan, tags, docs and printable labels. Import from CSV, NetBox, Proxmox or nmap. |
| **Check** | Written rules catch mismatched subnets and VLANs, wrong cable media, single points of failure and more. Each finding explains why it matters and how to fix it. |
| **Trace and troubleshoot** | Ask whether one device can reach another and follow the path through cables, VLANs, routes and firewall policies. "It's down" walks you through a fault in order. |
| **Plan changes** | Build a change as ordered steps, see what it touches before you start, work through it as a checklist, and back out if you need to. Firmware upgrades are planned the same way. |
| **Learn** | A sample network, a practice lab with mistakes to find, and short lessons on real topics such as VLANs and firewall policy order. |
| **Connect an AI** | Optional. Lets an AI app you choose read a design and suggest changes. Nothing changes until a person accepts it. |

<table>
  <tr>
    <td width="50%"><img src="docs/images/readme/checks.png" alt="The Checks panel beside a rack, with a Why card explaining that the two ends of a link are in different subnets and how to fix it"><br><b>Checks</b> say what is wrong, why, and how to fix it.</td>
    <td width="50%"><img src="docs/images/readme/plan.png" alt="A two-step change drawn in purple on the rack, with a warning that one of the ports already has a cable"><br><b>Plans</b> show a problem before the work starts.</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/images/readme/diagram.png" alt="The same network as a plain diagram of labelled boxes joined by coloured cables"><br><b>Diagram</b> is the same network without the racks.</td>
    <td width="50%"><img src="docs/images/readme/inventory.png" alt="The inventory table listing every device with its model, place and cables"><br><b>Inventory</b> lists everything in the drawing.</td>
  </tr>
</table>

## Install

You need [Docker](https://docs.docker.com/engine/install/) with Compose. PostgreSQL is included.

**1. Get Fathom and create its settings file.**

```sh
git clone https://github.com/keyxmakerx/Fathom.git
cd Fathom
cp .env.example .env
```

**2. Set two values in `.env`.** The password opens the first-time setup screen. It must be at least 15
characters; `openssl rand -base64 24` makes a good one. Keep the single quotes.

```sh
FATHOM_OPERATOR_NOTICE_ADDRESS=you@example.com
FATHOM_SETUP_PASSWORD='your-generated-password'
```

**3. Start it.**

```sh
docker compose up -d
```

**4. Open <http://localhost:8080>** within 30 minutes and enter the setup password. Fathom walks you through
choosing your own password and adding an authenticator app. Then choose **Open sample** to look around.

**Before other people use it**

- **Put it behind HTTPS.** Browsers only allow sign-in over HTTPS or on `localhost`, so any other address
  needs a reverse proxy such as Caddy, nginx or Traefik. [Proxy settings](docs/RUNNING-IT.md#docker-compose)
- **Back up the keys as well as the database.** Without the keys, the data cannot be recovered.
  [Keys and backups](docs/OPERATING.md)
- **Remove `FATHOM_SETUP_PASSWORD`** from `.env` once setup is done, and run `docker compose up -d` again.

**To update**, take a backup, then run `git pull`, `docker compose pull` and `docker compose up -d`. The default
image follows `main`; set `FATHOM_TAG` in `.env` to stay on one build.

## Supported configs

Paste a config onto the canvas and Fathom reads its interfaces, addresses and whatever else it supports for that
platform. Passwords and keys are removed in your browser before anything is saved.

![Pasting a firewall config: a card lists the interfaces and routes it read and the three credentials it destroyed, then the saved config shows black blocks where they were](docs/images/readme/paste.gif)

| Vendor | Platforms |
|---|---|
| Juniper | Junos SRX, Junos EX |
| Arista | EOS |
| F5 | BIG-IP * |
| MikroTik | RouterOS |
| Netgate / Deciso | pfSense, OPNsense |
| Ubiquiti | EdgeOS, UniFi switches * |
| TP-Link | JetStream and Omada switches |
| Linux | `ip addr` and `ip link` output |

\* Not yet checked against output from a real device.

You can draw equipment from any vendor by hand. More platforms are tracked in
[#47](https://github.com/keyxmakerx/Fathom/issues/47).

## Security

- **Credentials in a pasted config are destroyed in your browser.** The server checks again and refuses any that
  still arrive. Text you type by hand is stored as typed.
- **Passwords are kept only if you choose to.** A separate [password vault](docs/IS-IT-SAFE.md#where-credentials-go) holds device logins.
  They never appear in a design, an export or an AI reading.
- **Fathom never changes a device.** It can read one with a read-only login you provide. That is off by default.
- **No telemetry and no update checks.** The server makes no outside connection that you have not configured.
- **Designs are encrypted in the database, and every save goes into a tamper-evident history.** The server holds the
  encryption keys, so whoever runs the server can read the data.

[Is it safe to point at my network?](docs/IS-IT-SAFE.md) lists every connection Fathom can make and shows how to
verify that an image came from this repository.

## Documentation

| Guide | What it covers |
|---|---|
| [Running Fathom](docs/RUNNING-IT.md) | Docker, building from source, reverse proxies, running several servers |
| [Operating Fathom](docs/OPERATING.md) | Keys, backups, restore, upgrades, mail, AI connections |
| [Worked examples](docs/EXAMPLES.md) | Short tasks to try, step by step |
| [Is it safe?](docs/IS-IT-SAFE.md) | Connections, credentials and limits |
| [What is built](docs/STATE.md) | Every feature, and what is missing |
| [Decisions](docs/decisions/) | Why Fathom works the way it does |

**Not built yet:** live monitoring, scheduled device reads, and private notes. The
[roadmap](https://github.com/keyxmakerx/Fathom/issues/61) has the rest.

## Development

The engine and server are written in Rust, and the client in React. The engine also runs in the browser, as
WebAssembly.

| Path | What is there |
|---|---|
| `crates/` | The engine and the server |
| `client/` | The web app |
| `schema/` | The network model |
| `corpus/` | Device catalogue, config dictionaries, check rules and lessons |
| `deploy/`, `compose.yaml` | The container images and the Compose stack |
| `scripts/` | Build scripts, checks and browser tests |

To run it from source, follow [Running Fathom](docs/RUNNING-IT.md#from-source). Before you open a pull request, read
[CONTRIBUTING.md](CONTRIBUTING.md): commits need a sign-off (DCO), and section 4 lists the checks to run.

Found a bug or have an idea? [Open an issue](https://github.com/keyxmakerx/Fathom/issues/new). Please leave real
configs, addresses and passwords out of it.

## Licence

[Apache-2.0](LICENSE), except [`corpus/`](corpus/), which is [CC BY-SA 4.0](corpus/LICENSE). *Fathom* is a working
name and may change.
