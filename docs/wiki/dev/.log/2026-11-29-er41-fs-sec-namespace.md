## [2026-11-29] ingest | ER41: FsStore's page and section namespaces no longer meet

Engineering review R23 (wiki). `FsStore` stores a page's sections in `{page}/sec/` and accepted `sec` as a page-path
component. Three consequences, two of them data loss: the walk skipped every `sec` directory (a page under one was
missing from list and query); `remove_page("a")` `remove_dir_all`ed `a/sec/`, erasing every page nested there; and
`write_page("x")`'s GC parsed page `x/sec`'s `manifest.vN.json` as a section `manifest` and deleted it. Found while
building: a component shaped like an object (`a/manifest.v9.json`) made `a` read as a page whose manifest is a
directory. The durable finding: **a store whose layout reserves names must refuse them at the door and keep every
deletion to the objects it owns** — refusal alone leaves the legacy pages exposed to the parent's deletes. Fix: refuse
`sec`, object-shaped components and section id `manifest` at write; objects are files only; the walk descends into
every directory; erase and GC delete only the page's own files. The curator now drops a `BadPath` proposal (it had
retried it every drain). Not a layout change.

Pages: `companions/wiki.md` (the erase verb). Outside the wiki: the feature page `wiki-substrate.md`;
`deprecations.md` §TBD-ER41; `CHANGELOG.md`.
