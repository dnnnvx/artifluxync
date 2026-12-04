# Architecture

How artifluxync turns a Flux `GitRepository` into a folder that other containers read, and why it works this way.

## Why it exists

Flux's source-controller already clones the repositories the cluster cares about and serves each as a `.tar.gz` artifact. A pod that needs files from a repo (docs for a wiki, data for a service) can reuse that instead of running its own `git clone`: no git or shell in the pod, no credentials or internet egress, and the same revision Flux sees.

## The loop

Every `interval_secs`, for each `[[source]]` in order:

1. **Read the artifact**: `get` the `GitRepository` and read `status.artifact` (`url`, `digest`, `revision`). The Ready condition is ignored: while a newer fetch fails, Flux keeps serving the last good artifact, which is still safe to publish.
2. **Skip if unchanged**: if the revision equals the last one this process published, do nothing.
3. **Download**: fetch the artifact from source-controller into memory, stopping once it passes `max_download_bytes`.
4. **Verify**: compare its SHA-256 with `status.artifact.digest`. The digest covers the exact `.tar.gz` bytes (source-controller hashes the gzip stream as it writes the file).
5. **Unpack**: in memory, keep only regular files under `include`, and fail on the first unsafe entry (see [Security](security.md#unpacking)).
6. **Refuse an empty result**: a typo in `include`, or a folder renamed in the repo, would otherwise wipe the published copy.
7. **Publish**: write a new version folder and flip the link to it (below).

Any failure is logged and leaves the published copy as it was; the next tick tries again. Retrying is always safe because a failed step changes nothing.

The last published revision lives in memory only, so every start syncs each source once. See [why no fsync](#no-fsync-a-full-sync-at-start-instead).

## On disk

For `root = "/space"` and `dest = "infra"`:

```text
/space/infra -> .artifluxync/infra/1733339145468902000    relative symlink
/space/.artifluxync/infra/1733339145468902000/docs/...    the files, with their repo paths
/space/.artifluxync/infra/1733339145468902000/.revision   e.g. main@sha1:bc1bd002...
```

- **Paths are kept as in the repo**: `include = ["docs"]` publishes `<dest>/docs/...`, not the contents of `docs/` at `<dest>`. Consumers adapt to the layout rather than the tool rewriting paths.
- **Dot-prefixed bookkeeping**: `.artifluxync/` and the temporary `.<dest>.link` stay out of tools that skip hidden files, such as SilverBullet's index.
- **`.revision`** sits inside the version folder, so the files and their revision always change together. Consumers that load data once can watch it to know when to reload.

## Replacing a folder atomically

Publishing writes the files into a version folder with a new name every time, then:

1. creates a temporary symlink `.<dest>.link` pointing at it, with a relative target,
2. `rename`s it over `<dest>`,
3. removes every other version folder of that `dest`.

`rename(2)` replaces an existing name in one step, so every lookup of `<dest>` finds the old tree or the new one, never nothing. Removing the old link and creating a new one would leave a gap: a 404 for a reader, and, after a crash between the two steps, no link at all until the next sync. Kubernetes ConfigMap volumes use the same trick with their `..data` symlink.

The target is relative because the volume is usually mounted at a different path in each container (`/space` in the sidecar, `/data/spaces/docs` in the app). A reader that already has a file open keeps reading it after the cleanup, since Linux keeps the inode until it's closed.

Cleanup runs at start too, which removes what a crash between writing and flipping leaves behind. If `<dest>` exists and is not a symlink (a folder left by an older sync, say), publishing refuses to touch it: deleting data it didn't create isn't its job.

## Decisions

### Polling, not watching

The `Role` grants `get` with `resourceNames`. Kubernetes can't restrict `list` or `watch` to named objects, so a watch would need read access to every `GitRepository` in the namespace. One `get` per source per interval is cheap.

### Plain HTTP to source-controller

source-controller serves artifacts over plain HTTP inside the cluster. Integrity comes from the digest, which arrives separately from the API server over TLS, so a changed byte on the wire fails verification. The HTTP client also refuses redirects, has no TLS stack, and never decompresses the body (the digest covers the compressed bytes).

### No fsync: a full sync at start instead

Nothing is fsynced. After a power cut, the link may point at files that never reached the disk. Rather than trusting on-disk state (`.revision`) at start, the sidecar syncs every source again, at the cost of one download per source per start.

### Not Flux's ArtifactGenerator

Flux 2.7's ArtifactGenerator (source-watcher) can merge several sources into one artifact with globs. It was rejected: a merged artifact's revision is `latest@sha256:<content hash>`, which loses each repo's commit, it needs an extra controller, and the unpack checks would still be needed.

### Fail the whole archive on one bad entry

An unsafe entry never appears in an artifact Flux built from a normal repo, so it signals tampering; publishing nothing beats publishing part of a tree. Links and devices are only rejected under `include`, so an unrelated symlink elsewhere in the repo doesn't block the sync.

## Code map

| File | Role |
| --- | --- |
| `src/main.rs` | startup, the loop, one sync per source, SIGTERM |
| `src/config.rs` | TOML parsing; `Dest` and `Include` check themselves when parsed |
| `src/source.rs` | reads `status.artifact` from the `GitRepository` |
| `src/fetch.rs` | bounded download and SHA-256 verification |
| `src/unpack.rs` | `.tar.gz` to files, with the safety checks and limits |
| `src/publish.rs` | version folders, the symlink flip, cleanup |
