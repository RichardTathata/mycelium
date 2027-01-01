# A fleet on Kubernetes, to look at

One first contact, as many workers as you like, and a page that shows them. **This is a demonstration:** it has no certificates, keeps nothing on disk, and asks for no token.
[Get and start a node](../../docs/operate/get-and-start-a-node.md#on-kubernetes-and-in-the-cloud) has what a real one needs.

## Run it

Build the image, and put it where your cluster can fetch it:

```sh
docker build -t registry.example/mycelium-demo:1 -f docker/Dockerfile .
docker push  registry.example/mycelium-demo:1
```

Name it under `images:` in [`kustomization.yaml`](kustomization.yaml). With a local cluster made by kind, `kind load docker-image mycelium-demo:latest` is enough.

```sh
kubectl apply -k deploy/kubernetes
kubectl -n mycelium rollout status statefulset/mycelium-seed
kubectl -n mycelium port-forward svc/mycelium-mgmt 8090:8090       # then open http://localhost:8090
kubectl -n mycelium scale statefulset mycelium-worker --replicas=50
```

Delete a pod, and watch it disappear from the page and come back.

On one machine, a fleet in Docker meets a limit at about a hundred nodes, since all of them share one network bridge. In a cluster the pods are spread over machines, `kubectl get pods -o wide` shows how, and that limit is gone. To
make sure that they are spread, add a `topologySpreadConstraint` to `worker.yaml`.

## Before you use it for work

- **Certificates.** Every node needs its own, and the nodes do not start without them on a network that others can reach ([certificates](../../docs/operations/cert-rotation.md)).
- **A disk for each pod,** with a `volumeClaimTemplates`. Otherwise a pod forgets its state and its name ([persistence](../../docs/operate/persistence-and-recovery.md)).
- **Tokens and HTTPS at the gateway.** This image sets `gateway_allow_unauthenticated`, so that it starts without ([secure the gateway](../../docs/secure/securing-the-gateway.md)).
- **Sizes.** The numbers in the files are placeholders ([tuning and scaling](../../docs/operate/tuning-and-scaling.md)).
- **The list** of [before you go live](../../docs/operate/before-go-live.md).

CI checks that these files are well formed, and does not apply them to a cluster.
