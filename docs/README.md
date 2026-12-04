# artifluxync

A sidecar that mirrors chosen paths of Flux `GitRepository` artifacts into folders on a shared volume, verified and swapped in atomically.

- [Architecture](architecture.md): the sync loop, how a folder is replaced, and the decisions behind it.
- [Configuration](configuration.md): the TOML file, its limits and validation rules.
- [Deployment](deployment.md): running it as a sidecar in Kubernetes, with RBAC, network policies and a token for its container only.
- [Security](security.md): what is trusted, what is checked, and how to verify the image.
- [Releasing](releasing.md): versions from commit messages, the release workflow, signatures and attestations.
- [Debugging](debugging.md): log messages, their causes and fixes.
