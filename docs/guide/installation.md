# Install it

You can use Mycelium in four ways. All four give nodes that work together in one fleet.

| You | Take | Begin here |
|---|---|---|
| write in Rust | the library, in your own program | [building on Mycelium](building-on-mycelium.md) |
| write in Python or TypeScript | a node next to your program, and the client for your language | [the first hour](../develop/first-hour.md), then [Python, TypeScript and frameworks](../develop/sdks-and-frameworks.md) |
| want to run nodes, and write nothing | [the published node](#the-published-node) | [get a node and start it](../operate/get-and-start-a-node.md) |
| want machines that install what is needed | `mycelium-stem`, in the same archive | [a fleet that grows, in fifteen minutes](../examples/first-fleet.md) |

## The published node

Each release has an archive for Linux on x86_64, Linux on aarch64, and macOS on Apple silicon. In it are `mycelium`, the node and its tools, `mycelium-stem`, and `mycelium-artifact`, which signs and publishes components. You need no compiler.
Beside the archives is `seeds-lookup.wasm`, a small component to try installing with. Nobody has signed it: you do.
On Linux it needs glibc 2.36 or newer, as in Debian 12, and `libssl3`.

```sh
MYCELIUM_RELEASE_TAG="v2.46.0"   # a release anchor: moved by the release script with building-on-mycelium.md §1
arch="linux-x86_64"               # or linux-aarch64, macos-aarch64
base="https://github.com/RichardTathata/mycelium/releases/download/$MYCELIUM_RELEASE_TAG"
curl -fsSLO "$base/mycelium-${MYCELIUM_RELEASE_TAG#v}-$arch.tar.gz" && curl -fsSLO "$base/SHA256SUMS"
grep " mycelium-${MYCELIUM_RELEASE_TAG#v}-$arch.tar.gz$" SHA256SUMS | sha256sum -c - && tar -xzf "mycelium-${MYCELIUM_RELEASE_TAG#v}-$arch.tar.gz"
"./mycelium-${MYCELIUM_RELEASE_TAG#v}-$arch/mycelium" --version
```

On a Mac without `sha256sum`, write `shasum -a 256 -c -`.

The checksum shows that the download is complete. To see that our release workflow built the file from this tag, ask for its proof of origin. That needs [`gh`](https://cli.github.com), logged in to any account:

```sh
gh attestation verify "mycelium-${MYCELIUM_RELEASE_TAG#v}-$arch.tar.gz" --repo RichardTathata/mycelium --deny-self-hosted-runners \
  --cert-identity "https://github.com/RichardTathata/mycelium/.github/workflows/release.yml@refs/tags/$MYCELIUM_RELEASE_TAG"
```

[How to check without a network, or with `cosign`](../../RELEASING.md#8-publish-the-github-release).

### As a container

```sh
docker run --rm "ghcr.io/richardtathata/mycelium:${MYCELIUM_RELEASE_TAG#v}" --version   # here the tag has no v
gh attestation verify "oci://ghcr.io/richardtathata/mycelium:${MYCELIUM_RELEASE_TAG#v}" --repo RichardTathata/mycelium --deny-self-hosted-runners \
  --cert-identity "https://github.com/RichardTathata/mycelium/.github/workflows/release.yml@refs/tags/$MYCELIUM_RELEASE_TAG"
```

In the container, the node listens for other nodes on every address. For clients it listens only where the file says so ([the command with ports and a file](../operations/deployment.md#get-the-node)).

### What is in it

| Program | Built with |
|---|---|
| `mycelium` | `cli`, `tls`, `compliance`, `a2a`, `llm`, `metrics` |
| `mycelium-stem` | `stem`, `gateway`, `llm`, `object_store`, `compliance`, and with that `tls` |

If a file asks for something that a program was not built with, the program does not start, and says what is missing. So a stem refuses `gateway_a2a`. For other parts, build from the source.

### Then

```sh
mycelium init my-fleet --template governed-call-py   # a small fleet, used from Python
cd my-fleet && mycelium doctor node.toml             # would this file start, and what does it protect?
```

[`init`](../features/init.md) has templates in Rust and Python, and one with two fleets. [`doctor`](../features/doctor.md) starts nothing.

## Pin the source

You need Rust **1.89** or newer for `mycelium` and `mycelium-core`, and **1.97** for `mycelium-wasm-host`. In a checkout, `rust-toolchain.toml` takes care of that.

Mycelium comes from a git tag, and not from crates.io. Do not use a package there that has a similar name. [The lines for your `Cargo.toml`](building-on-mycelium.md#1-the-dependency) are on the page for integrators. To run the examples:

```sh
# MYCELIUM_RELEASE_TAG as set under "The published node"
git clone --branch "$MYCELIUM_RELEASE_TAG" https://github.com/RichardTathata/mycelium.git
cd mycelium
cargo run --example fridge_board
```

The crates around it, and the clients for Python and TypeScript, have version numbers of their own. Take them from the same tag.

## Before others can reach it

A node without a configuration is open to everybody who reaches it. Give it certificates, tokens and HTTPS first: [secure the gateway](../secure/securing-the-gateway.md), then [the list before you go live](../operate/before-go-live.md).
In Rust, the parts for that are behind the features `tls` and `compliance`, which are not on by default.
