# Debugging

Log messages from artifluxync, what causes them, and how to fix them. Every failed sync keeps the published copy as it was and retries at the next interval, so the warning repeats until the cause is gone.

Read the log with:

```sh
kubectl -n <namespace> logs deploy/<app> -c artifluxync
```

## Exits at start

- **`ARTIFLUXYNC_CONFIG is not set`**, or **`reading <path>`**: the env var or the ConfigMap mount is missing.
- **`parsing <path>`**: the config is invalid; the cause follows (see [Configuration](configuration.md#validation)).
- **`building the kube client`**: no in-cluster credentials. Check that the token volume is mounted at `/var/run/secrets/kubernetes.io/serviceaccount` in this container.
- **`cleaning up <dest>`**: the volume isn't writable by the container's user. Check `runAsUser`/`fsGroup` against the volume's owner.

## Sync failures

Logged as `<namespace>/<name>: sync failed: <cause>`.

- **`<root>/<dest> is not a symlink: remove it once by hand`**: a real folder sits where the link goes, usually left by an older sync. Remove it (see [Deployment](deployment.md#replacing-an-older-sync)).
- **`getting the GitRepository` with a 403**: the `Role` doesn't list this name in `resourceNames`, or the `RoleBinding` points at another service account. Check the applied Role with `kubectl get role <name> -o yaml`: kustomize rewrites a name that matches a `configMapGenerator` to the ConfigMap's hashed name.
- **`getting the GitRepository` with a 404**: wrong `namespace` or `gitrepository` in the config, or the object doesn't exist yet.
- **`getting the GitRepository` with a connection error or timeout**: egress to the API server is blocked.
- **`no artifact yet`**: source-controller hasn't produced a first artifact. Check `flux get sources git -n <namespace>`.
- **`status.artifact.digest is missing`** or **`digest ... is not sha256:<64 lowercase hex>`**: the artifact can't be verified, so it's never published. Check the Flux version.
- **`request: ...` with a connection error or timeout**: source-controller's port 9090 isn't reachable. Check the pod's egress rule and the ingress allowance in `flux-system`.
- **`server answered <status>`**: source-controller answered with an error or a redirect (redirects are never followed). A 404 usually means the artifact was garbage-collected between the read and the download, and the next tick fixes it.
- **`artifact is larger than <n> bytes`**: raise `max_download_bytes`, or shrink the artifact with `spec.ignore`.
- **`digest mismatch`**: the bytes differ from `status.artifact.digest`. Rare races aside, treat it as tampering on the path to source-controller and investigate.
- **`archive unpacks to more than <n> bytes`**, **`more than <n> files`**, **`<path> is larger than <n> bytes`**: a limit was hit. Raise it if the content is legitimate.
- **`unsafe path`**, or **`<path> is a <type>, only regular files are allowed`**: the archive contains a path with `..` or an absolute path, or a link or device under `include`. Fix the repo; a symlink under the published paths is never followed.
- **`no files under include at <revision>`**: nothing matched `include`. Check for a typo, or a folder renamed or deleted in the repo.
- **A write error with a path** (`No space left on device`, `Permission denied`): the volume is full or not writable.
