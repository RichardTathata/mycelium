# Security policy

## Report a weakness

**Please do not open a public issue.** Everybody who runs Mycelium would be at risk until it is mended. Write to us instead:

**security@mycelium.dev** (or richard.nicholson64@protonmail.com until a dedicated address is configured)

Say, as far as you can:

- what is wrong, and what somebody could do with it;
- how to see it, in steps or with a small program. A part of it is enough;
- which release or commit you looked at.

| We | Within |
|---|---|
| answer that we have it | 48 hours |
| say what is affected, and how badly | 5 working days |
| publish a mend, or a way to live with it | 30 days if it is critical, 90 days otherwise |
| publish an advisory | at a time that we agree with you |

If we cannot keep a date, we tell you so, and why.

## What belongs here

- the library `mycelium` (`src/`);
- what goes between nodes: its form, TLS, and the signatures;
- who gets in and who may do what, at the gateway and where the work runs;
- keys: how they are made, used and checked;
- how a release is built, and its proof of origin (`.github/workflows/release.yml`).

What does not:

- the passwords in `examples/`. They are for a demonstration on your own machine;
- a weakness in a library that we use. Report it there. We take the mend as soon as there is one;
- making a test cluster slow by flooding it.

Some limits are known and written down: see [the threat model](docs/threat-model.md) and [what is proven](docs/operations/what-is-proven.md). If you can do more than these pages say, we want to know.

## Check a release

Every program archive, the list of checksums and the container image carry a proof of where they were built (SLSA build provenance, signed through Sigstore). Put the release in the place of `NEW`:

```bash
ID="https://github.com/RichardTathata/mycelium/.github/workflows/release.yml@refs/tags/vNEW"
gh attestation verify mycelium-NEW-linux-x86_64.tar.gz --repo RichardTathata/mycelium --cert-identity "$ID" --deny-self-hosted-runners
gh attestation verify oci://ghcr.io/richardtathata/mycelium:NEW --repo RichardTathata/mycelium --cert-identity "$ID" --deny-self-hosted-runners
```

Use `--cert-identity`, and not `--signer-workflow`. The second compares only the beginning of the name, and would also take a workflow with a longer one.
[How to check without a network, or with `cosign`](RELEASING.md#8-publish-the-github-release).

If this fails for a file from our releases, or names another workflow or something other than a release tag, that is a weakness. Report it as above.

## Thanks

We name those who report a weakness in the release notes, if they wish. Tell us when you write.
