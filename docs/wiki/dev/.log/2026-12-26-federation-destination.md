## [2026-12-26] ingest | a federation credential names its destination; the first records in the signing envelope

- Credential, catalogue reply and descriptor are signed as `federation/call`, `federation/catalogue`,
  `federation/descriptor` (`src/federation.rs` → `sign_as`, `PartnerKeys`). Page: [security](../security.md), the
  federation and signing sections. Behaviour and upgrade: `deprecations.md` §270.
- **The fault, reproduced first:** a partner's gateway that kept what it received presented it at another partner trusting
  the same origin, and the provider there ran the call. The body binding does not help: the partner holds the body.
- **Every door goes through one function**, `call.rs` → `authentic`: the auth layer, the handler and the catalogue.
  `FederationEdge::claim` checks nothing, so it is no longer public; `authorize_and_claim` is the door.
- **A second gap at the same place:** a client given no partner key checked which domain answered and not whom the list was
  filtered for. It asks both now.
- **A raw key in configuration may be no key.** The envelope refuses small-order and mixed-order keys when it reads one, so
  a bundle's bad key would have shown as the partner's `BadSignature`, which this module reserves for a forgery. It has a
  refusal of its own, `KeyUnusable`. **After review:** only when the partner has no usable key left. The first version said
  it to a forger too, and told the caller which key was wrong.
- **After review, the catalogue:** an unverified reply set the policy revision a client remembers, so one reply with the
  highest number locked it out for good; a signed reply had no age limit. The request's own time is the bound, so no new
  setting was needed.
- **Unsigned catalogues are refused altogether** (decided 2026-12-26). The keys became constructor arguments of the edge and
  the client: a mistake is then a compile error or a refusal at construction, not a partner's failure at the first connect.
  `fed.catalogue_signed` is met by construction, as `fed.body_bound` is.
- **Making a check mandatory makes its key's lifecycle mandatory too.** The first version took one key, and rotation, which
  calls had, was missing for catalogues. A new check needs a clock setting and a next-gateway rule as well: found in review.
- **Pin every layout.** Moving a field in the catalogue's bytes broke no test: signer and reader share the function.
- **Enumerating with one search was not enough:** `require_body_binding` was a transition switch with a guarantee, a
  template and a Docker probe built on it. The search that found all of it was for the setting, not for the signature.
