# A cluster for it, with Terraform

These files make a Kubernetes cluster with a group of machines and a place for images: [`aws/`](aws/) at Amazon (EKS, ECR), [`gcp/`](gcp/) at Google (GKE, Artifact Registry). Then you put
[the demonstration](../kubernetes/README.md) on it. They are a start to copy and change, and no finished set-up.

> **This costs money from the first minute,** and until you take it down again.

```sh
cd deploy/terraform/aws
terraform init
terraform plan                                      # read what it would make
terraform apply
eval "$(terraform output -raw configure_kubectl)"
REPO=$(terraform output -raw ecr_repository_url)

cd ../../..
docker build -t "$REPO:1" -f docker/Dockerfile .    # log Docker in at the registry first
docker push "$REPO:1"
# write $REPO and the tag 1 into deploy/kubernetes/kustomization.yaml, under images:
kubectl apply -k deploy/kubernetes
```

At Google it is `gcp/`, with `-var project=<your project>`, and the output is called `artifact_registry_url`. You also need the plugin `gke-gcloud-auth-plugin`.

For more machines: `-var node_max=20 -var node_desired=12` at Amazon, `-var node_max=8` for each zone at Google.

**Take it down again,** the fleet first:

```sh
kubectl delete -k deploy/kubernetes
terraform destroy
```

`destroy` also deletes the images and the cluster, without asking about them.

## What is missing

Nobody has applied these files in our tests, and CI does not check them. Run `terraform validate` first. They have no shared place for Terraform's state, no private network, no way in from outside, and only the rights that the modules
give by default. [Before you go live](../../docs/operate/before-go-live.md) has the rest.
