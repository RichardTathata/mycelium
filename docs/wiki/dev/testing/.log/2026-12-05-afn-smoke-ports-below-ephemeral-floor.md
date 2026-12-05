## [2026-12-05] ingest | #893: the AFN smoke's ports sat in Linux's ephemeral range; its workers outlived their mode

**`examples/fluid_pipeline/ci_smoke.sh`, push mode** (CI run 47428160472 on #890). The push-mode seeder never
answered `/health` on :58400, and the script printed no node log. The smoke's ports, 57400–58402, are inside Linux's
ephemeral range (32768–60999). Between modes, any outbound connection on the runner can be handed one of them as its
source port: curl's health polls, the worker nodes dialling the seeder, or the pull-mode workers. Those workers
outlived their mode, because `cleanup` killed each worker's subshell and not python, so two were left behind every
run (20 after 10 runs on Linux). While such a socket holds the port, the restarted node's gateway bind fails with
`AddrInUse`, even with `SO_REUSEADDR`. So it does after the socket closes normally: the client side sits in TIME_WAIT
for up to 60 s, and Linux lets a `SO_REUSEADDR` bind past a TIME_WAIT socket only if that socket also had
`SO_REUSEADDR`, which outbound sockets do not (reproduced by #894's reviewer). Every process can be dead and the port
still blocked; only the port move fixes that. Linux will even connect a socket to itself on a closed port in that range (2
in 60 000 connects in a container).

Evidence:
- Unplanted, the failure did not reproduce: 0 of 5 runs on macOS, 0 of 10 in a Linux container.
- Planted, by holding the seed HTTP port in a client connection: the old script failed with CI's exact line and no
  reason, while the new one prints `node_seed.log`, whose panic names
  `bind 0.0.0.0:15500: Address already in use (os error 98)`.
- The nodes themselves restart cleanly: both listeners set `SO_REUSEADDR`, and a node that cannot bind exits
  non-zero, naming the address.

Fixed in the script, the same rule as `test_util::alloc_port` (analysis Run 27), now stated for shell harnesses in
[testing.md § Ports](../testing.md):
- the ports move to 15400–15502, below every OS ephemeral floor and below `alloc_port`'s range;
- the workers are `exec`'d, so the recorded PID is python's (0 left behind);
- every failure path prints the tail of every node, worker and coordinator log of its mode.
