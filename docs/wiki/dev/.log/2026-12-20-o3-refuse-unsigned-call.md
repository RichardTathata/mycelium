## [2026-12-20] ingest | O3: a certificate holder's unsigned call is refused at the door and at the provider

- **The invariant:** a `token:` principal with a client certificate on record must sign every call it makes through a
  door that reads `cs` (`/mcp` `tools/call`, both `/a2a` sends). Without `cs`/`cn` the call is refused
  `client_signature_required` twice: at the gateway door (`client_sig::at_door`, before the preflight, so no grant
  use is claimed and no evidence record is written), and at the provider's receive boundary
  (`gateway_caller::verify_received`) for `mcp.invoke` and `skill.invoke`, answered and not dropped. The second refusal
  is what makes the rule hold against a gateway that strips `cs` (the gateway's own signature does not cover it) or one
  that predates the door's refusal. A principal with no certificate on record is unchanged.
- **The counter precedent, a second use:** as §40 (row F2) and O5 (§241) did, the window's counters stay on `/stats`
  reading 0 and the refusals get their own (`…_unsigned_refused`); the window's metrics stop being emitted.
- Pages: [security](../security.md) (the client-signature paragraph), `docs/features/client-certificates.md`,
  `docs/guide/06-tool-discovery.md`, `docs/guide/deprecations.md` §242 (§87 amended), the plan's §9 O3.
