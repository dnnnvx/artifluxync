# Deployment

How to run artifluxync as a sidecar next to an app in Kubernetes, with only the access it needs. The homelab's SilverBullet docs space is a complete example: `apps/silverbullet/` in [dnnnvx/infra](https://github.com/dnnnvx/infra).

## Prerequisites

- Flux's source-controller, watching the namespace you deploy to (the default).
- A volume both containers mount, such as a PVC or an `emptyDir`.

## Steps

1. **Create a `GitRepository`** in the app's namespace rather than in `flux-system`, so the sidecar's access stays in its own namespace. Narrow the artifact with `spec.ignore`:

   ```yaml
   apiVersion: source.toolkit.fluxcd.io/v1
   kind: GitRepository
   metadata:
     name: infra
     namespace: silverbullet
   spec:
     interval: 5m
     url: https://github.com/dnnnvx/infra
     ref:
       branch: main
     ignore: |
       /*
       !/docs/
   ```

2. **Grant `get` on those names only**: a `ServiceAccount` with `automountServiceAccountToken: false`, a `Role` with `verbs: ["get"]` on `gitrepositories` in `source.toolkit.fluxcd.io` with `resourceNames` listing each source, and a `RoleBinding`. Don't add `list` or `watch`: Kubernetes can't limit them to `resourceNames`.

3. **Write the config** into a ConfigMap (see [Configuration](configuration.md)) and mount it read-only. With kustomize, don't give a `configMapGenerator` the same name as a `GitRepository`: kustomize rewrites matching `resourceNames` in Roles to the generated ConfigMap's hashed name, and the sidecar gets a 403.

4. **Add the container** to the app's pod, with the image pinned by tag and digest:

   ```yaml
   - name: artifluxync
     image: ghcr.io/dnnnvx/artifluxync:<version>@sha256:<digest>
     env:
       - name: ARTIFLUXYNC_CONFIG
         value: /config/artifluxync.toml
     securityContext:
       allowPrivilegeEscalation: false
       readOnlyRootFilesystem: true
       capabilities:
         drop: ["ALL"]
     volumeMounts:
       - name: artifluxync-config
         mountPath: /config
         readOnly: true
       - name: kube-api-access
         mountPath: /var/run/secrets/kubernetes.io/serviceaccount
         readOnly: true
       - name: data
         mountPath: /space
   ```

   The image runs as uid 65532 with no shell; a pod-level `runAsUser` overrides it, which is what you want when the app must own the files (SilverBullet runs as 1000).

5. **Mount a token in the sidecar only**. Set `serviceAccountName` and `automountServiceAccountToken: false` on the pod, then add the volume that automounting would have created, mounted in the sidecar alone (step 4):

   ```yaml
   - name: kube-api-access
     projected:
       sources:
         - serviceAccountToken:
             path: token
             expirationSeconds: 3607
         - configMap:
             name: kube-root-ca.crt
             items:
               - key: ca.crt
                 path: ca.crt
         - downwardAPI:
             items:
               - path: namespace
                 fieldRef:
                   fieldPath: metadata.namespace
   ```

   Network policies apply to the whole pod, so the egress rule to the API server covers the app container too: without a token, the app can't authenticate even if it's compromised.

6. **Allow the traffic**. The pod needs egress to DNS, the API server and source-controller's artifact port (`9090` on the pod: policies see the port after Service translation). With Flux's default network policies, source-controller only accepts ingress from `flux-system`, so also allow the pod in. With Cilium:

   ```yaml
   # in the app's namespace, added to the pod's policy
   egress:
     - toEntities:
         - kube-apiserver
     - toEndpoints:
         - matchLabels:
             io.kubernetes.pod.namespace: flux-system
             app: source-controller
       toPorts:
         - ports:
             - port: "9090"
               protocol: TCP
   ---
   # in flux-system
   apiVersion: cilium.io/v2
   kind: CiliumNetworkPolicy
   metadata:
     name: allow-artifact-consumers
     namespace: flux-system
   spec:
     endpointSelector:
       matchLabels:
         app: source-controller
     ingress:
       - fromEndpoints:
           - matchLabels:
               io.kubernetes.pod.namespace: silverbullet
               app.kubernetes.io/name: silverbullet
         toPorts:
           - ports:
               - port: "9090"
                 protocol: TCP
   ```

## Verify

```sh
kubectl -n <namespace> logs deploy/<app> -c artifluxync
```

Within one interval of the `GitRepository` becoming ready, the log shows `<namespace>/<name>: published main@sha1:<commit>`, and `<root>/<dest>` is a symlink into `<root>/.artifluxync/`.

## Replacing an older sync

If `<root>/<dest>` already exists as a real folder, the sidecar logs `... is not a symlink: remove it once by hand` every interval and leaves it alone. Remove it from a container that has a shell (the sidecar has none), and the next tick publishes:

```sh
kubectl -n <namespace> exec deploy/<app> -c <app-container> -- rm -rf <app-path-of-dest>
```

## Apps that load their data once

The sidecar starts at the same time as the app, so an app that reads the folder only at start may find it empty. Such an app should wait or retry until the folder exists, and reload when `<dest>/.revision` changes so it picks up new revisions without a restart.

## Removing a source

Removing a `[[source]]` leaves its link and version folders behind. Delete `<root>/<dest>` and `<root>/.artifluxync/<dest>` by hand.
