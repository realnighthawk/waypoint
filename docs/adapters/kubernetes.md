# Kubernetes: workloads beside Tower

Accepts pods in Tower's own cluster by a service-account token minted for the audience `waypoint-tower`. They act for the person Tower is for, and
may also read the notices at `/hub/events`.

| Setting | What it is |
|---|---|
| `TOWER_KUBERNETES_ACCEPTS` | The service accounts, comma-separated: `system:serviceaccount:<namespace>:<name>` |

It needs a caller-identity adapter for people, which says whom they act for, and Tower's own service-account token mounted. Give a workload its
token as a projected volume with that audience, and have it read the file for each request: the cluster renews it in place.
