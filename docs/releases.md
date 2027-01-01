# Releases

- **What changed in each release**, and the security fixes: [the changelog](../CHANGELOG.md).
- **Coming from 2.x:** 3.0 reads no 2.x data and does not talk to a 2.x node. Start a new fleet, with a new authority and empty
  directories. A fleet that carried out [effects outside itself](features/side-effects.md) under 2.x, such as payments or orders, brings
  their history over, or checks at the destination first: with an empty one they can be carried out a second time.
- **From one 3.x release to the next:** [rolling upgrades](operations/deployment.md#rolling-upgrades).
- **The published programs and images** of every release: [GitHub releases](https://github.com/RichardTathata/mycelium/releases).

The changelog is long, so it is read in the repository and not on this site. The pages here describe the library as
it is at the commit named at the foot of each page.
