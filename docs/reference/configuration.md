# Configuration

Every setting of a node, with its default. You need very few of them. To begin:

- **On your own machine, for trying things out:** none.
- **For a fleet:** `bind_address`, `bootstrap_peers`, `[tls]` and `[persistence]` ([get a node and start it](../operate/get-and-start-a-node.md)).
- **With a gateway that others can reach:** also `http_port`, `http_addr`, `[gateway_tls]` and tokens ([secure the gateway](../secure/securing-the-gateway.md)).
- **In a large fleet:** see [tuning and scaling](../operate/tuning-and-scaling.md) before you change a number.

Check your file before you use it. This starts nothing, and shows each setting and where it comes from:

```sh
mycelium doctor node.toml
```

## How it works

- **A file in TOML, and variables.** A variable wins over the file. Its name is in the table. Where the table has none, only the file can set it.
- **A change needs a restart.** The five settings marked ↻ can also be changed while the node runs, [for the whole fleet](../operate/stability-and-control.md).
- **A value that cannot be right is refused**, and the node does not start. `doctor` says the same before.
- **A setting that your build cannot do is refused too**, such as `[tls]` in a program without the feature `tls`. The published node has all that stands here.
- **A name that nobody knows is not refused.** The node logs a warning, and ignores it. So read the log after a change, or ask `doctor`. In `[authority]`, `[[mcp_bridge]]` and `[[gateway_consent_principals]]` it is refused.
- On Kubernetes, a service whose name begins with `gossip` puts variables into every pod that look like ours. Name it otherwise, or set `enableServiceLinks: false`.
- `GossipConfig::auto()` chooses `default_ttl`, `writer_channel_depth`, `max_seen_entries`, `ping_peer_sample_size` and `propagation_window_secs` by the number of first contacts. In a program, a 0 in one of these means the same. In a file, 0 is refused.
- <a id="gateway_caller_profile"></a>Two settings no longer exist, and a file that has them is refused: `consensus_votes_to_proposer`, and `gateway_caller_profile` with any value but `secure`.

## The fields

### Who this node is, and whom it knows

| field | default | variable | what it does |
|---|---|---|---|
| bind_address | `"127.0.0.1"` | `GOSSIP_BIND_ADDRESS` | <a id="bind_address"></a>The address at which other nodes reach it. Must be an IP address |
| bind_port | `8080` | `GOSSIP_BIND_PORT` | <a id="bind_port"></a>The port for that. Not the same as `http_port` |
| bootstrap_peers | `[]` | `GOSSIP_BOOTSTRAP_PEERS`, with commas | <a id="bootstrap_peers"></a>Nodes to begin with, as `ip:port`. It learns the others from them. Name two or three |
| cluster_name | none | `GOSSIP_CLUSTER_NAME` | <a id="cluster_name"></a>A name for people, on metrics and in `/stats`. **It keeps nobody out** |
| locality_path | `[]` | `GOSSIP_LOCALITY_PATH` | <a id="locality_path"></a>Where it stands, from large to small: `["eu-west", "hall-2"]` ([locality](../features/locality.md)) |
| topology_policies | `{}` | | <a id="topology_policies"></a>For each group, how its voters must be spread over places: [below](#the-table-topology_policiesgroup) |
| profile | none | `GOSSIP_PROFILE` | <a id="profile"></a>`"secure-single-domain"` or `"secure-multi-domain"`: do not start unless all of this is protected ([what it asks for](guarantee-catalogue.md)) |
| domain_profile | `"open"` | `GOSSIP_DOMAIN_PROFILE` | <a id="domain_profile"></a>`"enforced"` for a fleet that [works with others](../features/multi-domain-profile.md). It then wants `[tls]`, and `swim_failure_detector = false` |

### Certificates and signatures

| field | default | variable | what it does |
|---|---|---|---|
| tls | none | | <a id="tls"></a>Certificates between nodes: [below](#the-table-tls). **Without it, whoever reaches the port is a member** |
| membership_authorities | `[]` | `GOSSIP_MEMBERSHIP_AUTHORITIES`, with commas | <a id="membership_authorities"></a>The keys that may remove a member ([how](../operations/cert-rotation.md#removing-a-member)). The same on every node. If you take a key off the list, all that it signed counts for nothing. `mycelium authority keygen` prints the line. It needs `[tls]` |
| capability_authorities | `[]` | `GOSSIP_CAPABILITY_AUTHORITIES`, with commas | <a id="capability_authorities"></a>The keys whose word counts on [who may offer a capability](../operations/rbac.md#who-may-provide-a-capability). With none, no such rule holds here, and those it meets are counted |
| require_identity_proofs | `true` | `GOSSIP_REQUIRE_IDENTITY_PROOFS` | <a id="require_identity_proofs"></a>A node must prove that a key is its own. Leave it on |
| max_clock_drift_ms | `300000` | `GOSSIP_MAX_CLOCK_DRIFT_MS` | <a id="max_clock_drift_ms"></a>How far the clocks of two nodes may be apart. 0 turns the limit off. A gateway that cannot know what it answered before its start refuses signed answers to grants for this long ([grants](../features/grants.md)) |

### What it keeps

| field | default | variable | what it does |
|---|---|---|---|
| persistence | none | | <a id="persistence"></a>Write to the disk: [below](#the-table-persistence). **Without it, what all nodes forget is gone** |
| max_store_entries | `0`, no limit | `GOSSIP_MAX_STORE_ENTRIES` | <a id="max_store_entries"></a>How many entries it holds. Beyond that, a new key is refused with `store_full`. What is there can still be changed and deleted |
| propagation_window_secs | `60` | `GOSSIP_PROPAGATION_WINDOW_SECS` | <a id="propagation_window_secs"></a>How long the fleet takes to tell everybody something. That something was deleted is remembered for this × `default_ttl` × 10, which is 50 minutes with the defaults. **A node that was away for longer can bring deleted entries back.** At least `health_check_interval_secs` × `peer_eviction_intervals` |
| wal_ack_timeout_ms | `5000` | `GOSSIP_WAL_ACK_TIMEOUT_MS` | <a id="wal_ack_timeout_ms"></a>How long a write waits for the disk, up to 300000. Then the answer says `unknown`. **Clients must wait longer** than this and `gossip_room_timeout_ms` together. With a large store, raise it ([how far](../operate/tuning-and-scaling.md#wal-ack-timeout-sizing)) |
| gossip_room_timeout_ms | `2000` | `GOSSIP_GOSSIP_ROOM_TIMEOUT_MS` | <a id="gossip_room_timeout_ms"></a>How long a write waits for room in the queue to other nodes, up to 300000 |
| intern_keys | `true` | `GOSSIP_INTERN_KEYS` | <a id="intern_keys"></a>Keep each key in memory only once |
| intern_max_keys | `0`, no limit | `GOSSIP_INTERN_MAX_KEYS` | <a id="intern_max_keys"></a>For how many keys |

### The gateway

| field | default | variable | what it does |
|---|---|---|---|
| http_port | none | `GOSSIP_HTTP_PORT` | <a id="http_port"></a>The port for clients. Without it there is no gateway |
| http_addr | `"127.0.0.1"` | `GOSSIP_HTTP_ADDR` | <a id="http_addr"></a>The address for that, as an IP address. **Another than this machine's own is refused** if nobody has to show a token |
| gateway_tls | none | | <a id="gateway_tls"></a>HTTPS: [below](#the-table-gateway_tls) |
| gateway_named_tokens | `[]` | `GOSSIP_GATEWAY_NAMED_TOKENS`, as `name\|token\|scope,…;…` | <a id="gateway_named_tokens"></a>Tokens with a name and rights: [below](#the-table-gateway_named_tokens) |
| gateway_scoped_tokens | `[]` | | <a id="gateway_scoped_tokens"></a>The same without a name. The log then does not say who it was. Use named ones |
| gateway_auth_token | none | `GOSSIP_GATEWAY_AUTH_TOKEN` | <a id="gateway_auth_token"></a>One token that may do everything |
| oidc | none | | <a id="oidc"></a>Sign-on through your company's identity provider: [below](#the-table-oidc) |
| gateway_identity_issuer | its own id | `GOSSIP_GATEWAY_IDENTITY_ISSUER` | <a id="gateway_identity_issuer"></a>The first part of the names of your clients, as in `token:shop/orders`. Give all gateways the same |
| gateway_allow_unauthenticated | `false` | `GOSSIP_GATEWAY_ALLOW_UNAUTHENTICATED` | <a id="gateway_allow_unauthenticated"></a>Start although anybody can use it |
| gateway_cors_origins | `[]` | `GOSSIP_GATEWAY_CORS_ORIGINS`, with commas | <a id="gateway_cors_origins"></a>Web pages that may read from it, such as the [Ops Console](../features/ops-console.md). They still need a token. Write each as `https://ops.example.org` |
| gateway_max_connections | `1024` | `GOSSIP_GATEWAY_MAX_CONNECTIONS` | <a id="gateway_max_connections"></a>At most 65535. Each open stream takes one. **When all are taken, `/health` waits too** |
| gateway_a2a | `false` | `GOSSIP_GATEWAY_A2A` | <a id="gateway_a2a"></a>Let agents of other frameworks in at `/a2a`. Only rules protect that address, and no token ([A2A](../features/a2a.md)) |
| gateway_a2a_default_skill | none | `GOSSIP_GATEWAY_A2A_DEFAULT_SKILL` | <a id="gateway_a2a_default_skill"></a>The skill, as `ns/name`, for a message that names none. Many clients name none |

### What may be done

| field | default | variable | what it does |
|---|---|---|---|
| authority | none | | <a id="authority"></a>Enforce the rules of a [unit file](unit-file.md#rule): [below](#the-table-authority) |
| protected_rpc_kinds | `[]` | `GOSSIP_PROTECTED_RPC_KINDS`, with commas | <a id="protected_rpc_kinds"></a>More kinds of calls that must go through the checks, besides tools, skills and models |
| evidence_ack_timeout_ms | `5000` | `GOSSIP_EVIDENCE_ACK_TIMEOUT_MS` | <a id="evidence_ack_timeout_ms"></a>How long a decision waits to be written down, up to 300000. If it is not, the call is refused, if the journal is strict, as `[authority]` opens it. Keep it well below 30 seconds, the time that a gateway waits for a provider |
| evidence_refusals_per_minute | `600` | `GOSSIP_EVIDENCE_REFUSALS_PER_MINUTE` | <a id="evidence_refusals_per_minute"></a>How many refusals of one caller a gateway writes down in a minute. The others are refused too, and only counted. With 0, all are written down |
| gateway_mint_call_mandates | `false` | `GOSSIP_GATEWAY_MINT_CALL_MANDATES` | <a id="gateway_mint_call_mandates"></a>Make calls so that they can be cancelled. A rule with `cancellable` needs it ([mandates](../features/mandates.md)) |
| call_mandate_ttl_secs | `300` | `GOSSIP_CALL_MANDATE_TTL_SECS` | <a id="call_mandate_ttl_secs"></a>How long such a call may run, up to 3600. Then it is stopped |
| cancel_answer_timeout_ms | `5000` | `GOSSIP_CANCEL_ANSWER_TIMEOUT_MS` | <a id="cancel_answer_timeout_ms"></a>How long who cancels waits for an answer, up to 300000. Then it is `delivery_unknown` |
| max_drain_secs | `300` | `GOSSIP_MAX_DRAIN_SECS` | <a id="max_drain_secs"></a>How long the notes on such a call are kept after its end |
| grant_retention_secs | `604800`, a week | `GOSSIP_GRANT_RETENTION_SECS` | <a id="grant_retention_secs"></a>How long the notes on a [grant](../features/grants.md) are kept. At least 3600 |
| collect_expired_records | `false` | `GOSSIP_COLLECT_EXPIRED_RECORDS` | <a id="collect_expired_records"></a>Delete such notes when their time is over. Each node deletes only its own |
| gateway_consent_principals | `[]` | | <a id="gateway_consent_principals"></a>People who may answer a grant with their own key: [below](#the-table-gateway_consent_principals) |
| gateway_accept_unnamed_decisions | `false` | | <a id="gateway_accept_unnamed_decisions"></a>Take an answer to a grant that does not say what was seen. Only while old clients are replaced |

### Where it may go

| field | default | variable | what it does |
|---|---|---|---|
| egress | all hosts | | <a id="egress"></a>`allow_hosts = ["api.example.com", ".internal"]`: the only hosts that it may call. With a dot in front, also all below. **With an empty list, all** ([allow-list](../features/egress-allow-list.md)) |
| egress_credentials | `[]` | `GOSSIP_EGRESS_CREDENTIALS`, replaces the file's | <a id="egress_credentials"></a>Secrets that it puts into requests on their way out: [below](#the-table-egress_credentials) |
| mcp_bridge | `[]` | | <a id="mcp_bridge"></a>Tools of other servers, offered here: [below](#the-table-mcp_bridge) |

### Votes

| field | default | variable | what it does |
|---|---|---|---|
| consensus_electorate | none | `GOSSIP_CONSENSUS_ELECTORATE` | <a id="consensus_electorate"></a>The group that you expect to decide. If the fleet has fixed another, votes are refused. It does not fix it: [that is done once](../develop/agreeing.md#fix-who-may-vote) |
| consensus_require_electorate | `false` | `GOSSIP_CONSENSUS_REQUIRE_ELECTORATE` | <a id="consensus_require_electorate"></a>Refuse locks, leaders and decided values where it is not fixed who may vote |
| consensus_record_acceptance_group | `false` | `GOSSIP_CONSENSUS_RECORD_ACCEPTANCE_GROUP` | <a id="consensus_record_acceptance_group"></a>Note with each vote in which group it was cast. It makes changing the list of voters safer ([the gap](../operations/what-is-proven.md)). Turn it on at all nodes |
| membership_cooldown_secs | three times `health_check_interval_secs` | `GOSSIP_MEMBERSHIP_COOLDOWN_SECS` | <a id="membership_cooldown_secs"></a>How long to wait between two changes of the size of a group |

### Finding out who is alive

| field | default | variable | what it does |
|---|---|---|---|
| swim_failure_detector | `true` | `GOSSIP_SWIM_FAILURE_DETECTOR` | <a id="swim_failure_detector"></a>Ask each other over UDP. The same on every node. **These messages are not signed** |
| swim_udp_port | as `bind_port` | `GOSSIP_SWIM_UDP_PORT` | <a id="swim_udp_port"></a>The port for that |
| swim_probe_interval_ms | `500` | `GOSSIP_SWIM_PROBE_INTERVAL_MS` | <a id="swim_probe_interval_ms"></a>How often it asks one node |
| swim_probe_timeout_ms | `300` | `GOSSIP_SWIM_PROBE_TIMEOUT_MS` | <a id="swim_probe_timeout_ms"></a>How long it waits for the answer. A node that is slow itself waits up to four times as long |
| swim_indirect_probes | `3` | `GOSSIP_SWIM_INDIRECT_PROBES` | <a id="swim_indirect_probes"></a>How many others it then asks to try |
| swim_suspicion_timeout_ms | `4000` | `GOSSIP_SWIM_SUSPICION_TIMEOUT_MS` | <a id="swim_suspicion_timeout_ms"></a>How long a silent node can still come back. Also up to four times as long. With the defaults, a dead node is known to be dead after 19 seconds at the latest |
| swim_gossip_updates | `12` | `GOSSIP_SWIM_GOSSIP_UPDATES` | <a id="swim_gossip_updates"></a>How much news goes with each message. At least 2 |
| health_check_interval_secs | `10` ↻ | `GOSSIP_HEALTH_CHECK_INTERVAL_SECS` | <a id="health_check_interval_secs"></a>How often it looks after its neighbours, up to 3600 |
| peer_eviction_intervals | `3` | `GOSSIP_PEER_EVICTION_INTERVALS` | <a id="peer_eviction_intervals"></a>After how many silent intervals a node is given up. The two multiplied are also how long it takes until a lost entry is noticed |
| health_check_max_jitter_ms | `0`, half the interval | `GOSSIP_HEALTH_CHECK_MAX_JITTER_MS` | <a id="health_check_max_jitter_ms"></a>How much chance there is in it, so that not all ask at once |
| ping_peer_sample_size | `20` | `GOSSIP_PING_PEER_SAMPLE_SIZE` | <a id="ping_peer_sample_size"></a>How many others it names to a node, so that all get to know each other |
| max_peers | no limit | `GOSSIP_MAX_PEERS` | <a id="max_peers"></a>How many nodes it knows at most |

### Passing messages on

| field | default | variable | what it does |
|---|---|---|---|
| default_ttl | `5` | `GOSSIP_DEFAULT_TTL` | <a id="default_ttl"></a>How many times a message is passed on. **The same on every node**, since the smallest counts. 2 to the power of it should be at least the number of nodes |
| gossip_fanout | `0`, by itself | `GOSSIP_FANOUT` | <a id="gossip_fanout"></a>To how many nodes it passes each message |
| max_active_connections | `0`, no limit | `GOSSIP_MAX_ACTIVE_CONNECTIONS` | <a id="max_active_connections"></a>The upper limit for that |
| epidemic_extra_peers | `3` | `GOSSIP_EPIDEMIC_EXTRA_PEERS` | <a id="epidemic_extra_peers"></a>How many nodes outside a group also get its signals, so that they find all its members |
| group_aware_forwarding | `true` | `GOSSIP_GROUP_AWARE_FORWARDING` | <a id="group_aware_forwarding"></a>Send a signal for a group to its members first |
| max_forwarding_peers | no limit | `GOSSIP_MAX_FORWARDING_PEERS` | <a id="max_forwarding_peers"></a>To how many nodes a message goes at most |
| max_seen_entries | `100000` | `GOSSIP_MAX_SEEN_ENTRIES` | <a id="max_seen_entries"></a>How many messages it remembers, so as not to pass one on twice |
| gossip_shards | the number of processors, at most 16 | `GOSSIP_GOSSIP_SHARDS` | <a id="gossip_shards"></a>Into how many parts the work is divided. Rounded up to 2, 4, 8 and so on |
| gossip_channel_capacity | `1024` | `GOSSIP_GOSSIP_CHANNEL_CAPACITY` | <a id="gossip_channel_capacity"></a>How much may wait for each part |
| writer_channel_depth | `1024` ↻ | `GOSSIP_WRITER_CHANNEL_DEPTH` | <a id="writer_channel_depth"></a>How many messages may wait for one node. Too few, and some are lost when much happens at once. A change holds for new connections |
| max_inbound_frames_per_sec | `0`, no limit ↻ | `GOSSIP_MAX_INBOUND_FRAMES_PER_SEC` | <a id="max_inbound_frames_per_sec"></a>How many messages one sender may bring in a second |
| signal_window_secs | `600` | `GOSSIP_SIGNAL_WINDOW_SECS` | <a id="signal_window_secs"></a>How long it remembers who sent which signal |
| signal_ordered_delivery | `false` | | <a id="signal_ordered_delivery"></a>Put signals of one sender in order. That makes them slower |
| signal_reorder_max_hold_ms | `500` | | <a id="signal_reorder_max_hold_ms"></a>With that: how long it waits for a missing one |
| signal_reorder_max_depth | `64` | | <a id="signal_reorder_max_depth"></a>With that: how many may wait |

### Connections

| field | default | variable | what it does |
|---|---|---|---|
| max_connections | `1024` | `GOSSIP_MAX_CONNECTIONS` | <a id="max_connections"></a>From other nodes, at most 65535. Somebody who keeps talking keeps a connection. Certificates keep strangers out |
| max_connections_per_source | `0`, no limit | `GOSSIP_MAX_CONNECTIONS_PER_SOURCE` | <a id="max_connections_per_source"></a>From one address. If you set it, allow two for each node behind that address |
| control_lane | `true` | `GOSSIP_CONTROL_LANE` | <a id="control_lane"></a>Open a second connection to a node for what must not wait, such as a cancel. Without it, a cancel waits behind the rest |
| reconnect_backoff_secs | `5` ↻ | `GOSSIP_RECONNECT_BACKOFF_SECS` | <a id="reconnect_backoff_secs"></a>How long it waits before it tries a node again, 1 to 300 |
| tcp_accept_backlog | `1024` | `GOSSIP_TCP_ACCEPT_BACKLOG` | <a id="tcp_accept_backlog"></a>How many new connections may wait |
| handshake_timeout_ms | `10000` | `GOSSIP_HANDSHAKE_TIMEOUT_MS` | <a id="handshake_timeout_ms"></a>How long a new connection may say nothing, up to 600000. Also at the gateway |
| writer_idle_timeout_secs | `30` | `GOSSIP_WRITER_IDLE_TIMEOUT_SECS` | <a id="writer_idle_timeout_secs"></a>After how long it closes a connection that it does not need. 0 is never |
| inbound_idle_timeout_secs | `300` | `GOSSIP_INBOUND_IDLE_TIMEOUT_SECS` | <a id="inbound_idle_timeout_secs"></a>After how long it closes one that another opened. Must be more than `writer_idle_timeout_secs`. 0 is never |
| peer_read_stall_timeout_ms | `60000` | `GOSSIP_PEER_READ_STALL_TIMEOUT_MS` | <a id="peer_read_stall_timeout_ms"></a>How long a message may stop in the middle, up to 3600000 |
| peer_min_rate_bytes_per_sec | `1024` | `GOSSIP_PEER_MIN_RATE_BYTES_PER_SEC` | <a id="peer_min_rate_bytes_per_sec"></a>How fast a message must come after that time. A new node gets from many at once, so its line must carry this for each. 0 is no limit |
| peer_write_stall_timeout_ms | `1140000`, 19 minutes | `GOSSIP_PEER_WRITE_STALL_TIMEOUT_MS` | <a id="peer_write_stall_timeout_ms"></a>How long another node may take nothing, up to 3600000. It is long, because a node with a slow disk does not read while it writes. If no node has `sync_mode = "Flush"`, you can lower it |

### Large transfers

| field | default | variable | what it does |
|---|---|---|---|
| max_bulk_payload_bytes | `67108864`, 64 MiB | `GOSSIP_MAX_BULK_PAYLOAD_BYTES` | <a id="max_bulk_payload_bytes"></a>The largest, up to 16 GiB. It is held in memory while the handler runs |
| max_concurrent_bulk_handlers | `64` ↻ | `GOSSIP_MAX_CONCURRENT_BULK_HANDLERS` | <a id="max_concurrent_bulk_handlers"></a>How many at once. 0 is no limit, and then nothing limits the memory |
| bulk_fetch_timeout_secs | `30` | | <a id="bulk_fetch_timeout_secs"></a>How long fetching one may take |

### Watching itself

| field | default | variable | what it does |
|---|---|---|---|
| emergent_detectors_enabled | `false` | `GOSSIP_EMERGENT_DETECTORS` | <a id="emergent_detectors_enabled"></a>Look for things that go wrong in the fleet, and [show them as metrics](../operations/metrics.md#the-state-of-the-fleet) |
| rate_observation_enabled | `false` | `GOSSIP_RATE_OBSERVATION` | <a id="rate_observation_enabled"></a>Share with others who sends too much |
| rate_aggregate_threshold_fps | `0`, by itself | `GOSSIP_RATE_AGGREGATE_THRESHOLD_FPS` | <a id="rate_aggregate_threshold_fps"></a>From how many messages a second that is too much, over the whole fleet |
| control_max_staleness_ms | `30000` | `GOSSIP_CONTROL_MAX_STALENESS_MS` | <a id="control_max_staleness_ms"></a>How old news may be for a [governor](../operate/stability-and-control.md) to act on it |
| control_min_peers_heard | `1` | `GOSSIP_CONTROL_MIN_PEERS_HEARD` | <a id="control_min_peers_heard"></a>How many nodes it must hear for that |

## The tables in the file

### The table `[tls]`

There are two ways. Either the CA stays off the node, which is right for anything real: then give `cert_pem`, `key_pem` and `ca_cert_pem`, which [`mycelium tls issue`](../operations/cert-rotation.md) makes. Or only `auto_cert_dir`, and the node makes what is missing, the CA too.

| Name | Default | What it is |
|---|---|---|
| `cert_pem` | none | The certificate of this node. With it, the node never needs the key of the CA |
| `key_pem` | in `auto_cert_dir` | Its key |
| `ca_cert_pem` | in `auto_cert_dir` | The certificate of the CA. If you name it, no CA is made |
| `auto_cert_dir` | `"./mycelium-tls/"` | Where it looks for these, and puts what it makes |

### The table `[persistence]`

| Name | Default | What it is |
|---|---|---|
| `base_path` | required | The directory. Each node has its own in it |
| `sync_mode` | `"Async"` | `"Flush"`: each write is safe on the disk before it is confirmed. `"Async"`: a power cut can lose the last ones. `"Os"` does the same as `"Async"` |
| `snapshot_interval_secs` | `300` | How often everything is written anew |
| `snapshot_wal_threshold` | `10000` | Or after how many writes |
| `on_unreadable` | `"refuse"` | If a file is damaged: do not start, or `"quarantine"`: put it aside and get the rest from others. Such a node votes no more under its name |

[Keep state on disk](../operate/persistence-and-recovery.md) explains what each means for you.

### The table `[gateway_tls]`

| Name | Default | What it is |
|---|---|---|
| `cert_pem_path`, `key_pem_path` | the node's own | A certificate that your clients trust |
| `bulk_ca_pem_path` | | Who issued it. Required with a certificate of your own, since other nodes fetch large transfers here. It must be valid for the IP address of the node |

### The table `[[gateway_named_tokens]]`

| Name | Default | What it is |
|---|---|---|
| `name` | required | Who it is. It stands in the log |
| `token` | required | The secret. Not empty |
| `scopes` | none | [What it may do](../operations/rbac.md), such as `["kv:read"]`. `["*"]` is everything |

### The table `[oidc]`

| Name | Default | What it is |
|---|---|---|
| `issuer` | required | The address of your identity provider. `egress` must allow it |
| `audience` | required | The name of this application there |
| `group_claim` | `"groups"` | Where the token says in which groups somebody is |
| `group_scopes` | empty | What each group may do: `{ operators = ["kv:read", "mesh:serve"] }` |
| `jwks_uri` | found by itself | Where the keys of the provider are |
| `exchange_audience` | none | Ask for a proof of the person at the provider too ([sign-on](../features/gateway-sso.md)) |
| `exchange_client_id` | none | Required with that: the name of the gateway at the identity provider |
| `exchange_token_endpoint` | none | Where the gateway gets that proof |
| `exchange_client_secret_env` | `"MYCELIUM_OIDC_EXCHANGE_SECRET"` | The name of the variable with its secret |
| `exchange_max_lifetime_secs` | `300` | How long the proof may last, up to 3600 |

### The table `[authority]`

It needs `[persistence]`.

| Name | Default | What it is |
|---|---|---|
| `declarations` | required | The directory with your unit files |
| `unit` | required | The `principal` of the one whose rules hold here |
| `journal` | required | The file for the evidence |
| `scope` | the name of the unit | What the rights must be over |
| `tier` | `"serialised"` | Or `"transactional"`, for a place that checks the right in the same step as it does the work |
| `freshness_ms` | `120000` | How old the last news on withdrawn rights may be. Older, and nothing is allowed |
| `skew_ms` | `1000` | How far the clocks of those who give rights may be off. At most a sixth of `freshness_ms` |
| `entitle_grants` | `"node"` | Whose grants count: those given for this node, or with `"fleet"` also those that another node gave for an agent here |

[Declared authority](../features/declared-authority.md) has an example.

### The table `[[egress_credentials]]`

| Name | Default | What it is |
|---|---|---|
| `name` | required | What callers write instead of the secret: `mycelium-credential:<name>` |
| `host` | required | The one host that gets it |
| `port` | any | Required for `localhost` and for an IP address |
| `path_prefix` | any | Only under this path |
| `form` | required | `"bearer"`, `"basic"` with `username`, or `"header"` with `header` |
| `value_file` | | A file with the secret. Better than the next |
| `value_env` | | Or the name of a variable. Programs that the node starts can see it |
| `allow_plaintext` | `false` | Send it without HTTPS, also to another machine |

### The table `[[mcp_bridge]]`

| Name | Default | What it is |
|---|---|---|
| `url` | required | The MCP server. Without a name or password in it. `egress` must allow it |
| `credential` | none | The `name` of a secret from above |
| `probe_interval_secs` | `15` | How often to ask whether its tools have changed, up to 3600 |

### The table `[[gateway_consent_principals]]`

| Name | Default | What it is |
|---|---|---|
| `name` | required | The name in the [person's certificate](../features/consent-certificates.md) |
| `scopes` | none | `["grant:issue"]`, and nothing else |
| `signed_with` | required | The one way of signing that you accept: `"os_presence(macos, unbound)"`, `"tty"` or `"recording"` |

### The table `[topology_policies.<group>]`

| Name | Default | What it is |
|---|---|---|
| `spread_depth` | none | Which part of `locality_path` must differ |
| `spread_min_distinct` | `1` | In how many different places voters must be |
| `enforcement` | `"Soft"` | `"Hard"`: no decision otherwise. It needs `spread_depth`, and at least 2 places |
| `prefer_shared_depth` | `0` | Not used yet |
