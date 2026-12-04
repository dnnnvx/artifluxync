# artifluxync

A small Rust sidecar that keeps local folders in sync with Flux `GitRepository` artifacts. It reads each artifact's URL and digest from the cluster, downloads it from source-controller, verifies its SHA-256, unpacks only the paths you ask for (rejecting `..`, absolute paths, links, devices and oversized archives), and swaps the result in with one atomic symlink flip. No git, shell or internet access in the pod: Flux has already done the clone.

```toml
root = "/space"
interval_secs = 60

[[source]]
namespace = "silverbullet"
gitrepository = "infra"
include = ["docs"]
dest = "infra"
```

Images: `ghcr.io/dnnnvx/artifluxync` (amd64 and arm64, cosign-signed, with build provenance).

Docs: [`docs/`](docs/README.md), also published at [docs.marcods.dev/artifluxync](https://docs.marcods.dev/artifluxync).

Licensed under Apache-2.0.
