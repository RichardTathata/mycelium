## [2027-01-01] ingest | what a node keeps on disk is its own user's alone to read

- One place makes such a file and such a directory: `mycelium-core/src/owner_only.rs`, lent to the companions as `mycelium::owner_only`. A new file that holds
  state, a key or a record goes through it; private keys keep to `tls.rs`, which has more to check.
- A lock file counts too: whoever can open one can hold it, and the node does not start.
- What an older release left is closed by walking `<base_path>/<node>/` at the start. Only that directory bears the node's name; another that exists is the
  operator's and is left.
- **A mode is changed by an open handle, never by a name**: `std::fs::set_permissions(path)` follows a link, and one put in a file's place during the walk had
  its target changed in most tries. Names are opened from the directory's handle with `O_NOFOLLOW`; a file with a second name is left.
- A missing directory outside the node's own is left to the umask: certificates often lie beside it.
- The test walks every file a node has made, so a new one left to the umask fails it (`everything_a_node_keeps_is_its_users_alone_to_read`).
