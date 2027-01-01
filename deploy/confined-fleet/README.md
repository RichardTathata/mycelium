# A confined fleet on Kubernetes

For agents whose code you do not know. They run in pods of their own, from which only the gateway can be reached, and hold no key of the fleet.
[Limit what work can reach](../../docs/secure/confinement-and-egress.md#run-agents-that-you-do-not-trust) says why, and [the runbook](../../docs/operations/confined-fleet.md) goes through every setting.

| File | What it is |
|---|---|
| `namespace.yaml` | the namespace |
| `gateway.yaml` | the gateway, a member of the fleet. The member's key is here and nowhere else |
| `agents.yaml` | the agents: no key, no account at the cluster or the cloud |
| `network-policy.yaml` | agents reach the gateway's port for programs, and the cluster's name service. Nothing else |

1. Put your images in place of `GATEWAY_IMAGE` and `AGENT_IMAGE`, and your ports in place of 8080 and 9090.
2. Make the secret `member-key` from the gateway's certificate and key.
3. `kubectl apply -f deploy/confined-fleet/`
4. **Try it.** From an agent's pod, a call to the outside must fail. From another pod the same call must work. Some networks for Kubernetes take these rules and do not apply them, without a word.

Agents and gateway cannot share a pod: containers in one pod share its network, so there would be no wall between them.

`make test-confined-fleet` applies these files to a small cluster on your machine, and tries all of this.
