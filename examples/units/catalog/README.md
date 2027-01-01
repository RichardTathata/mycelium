# One declaration, two ways to get the files

The same four unit files run in two set-ups. What differs is where the files of the components come from, and that is an option at the start, and not in the unit files:

| Set-up | The librarian | The installer |
|---|---|---|
| `catalog` | has a directory and offers its content to the fleet | has nothing, and fetches from whoever offers it |
| `catalog_store` | reads an object store, `--library s3://…` | reads the same store itself |

Run one with `make test-stem-examples STEM_DEMOS=catalog`, or `STEM_DEMOS=catalog_store`. This needs Docker. The store is a stand-in. What was shown with a real one is in
[what is proven](../../../docs/operations/what-is-proven.md).

`late.toml` belongs to `catalog`: a host that comes after the librarian has been stopped, and gets the files from the installer.

[Artifacts](../../../docs/operations/artifacts.md) says how to run a library.
