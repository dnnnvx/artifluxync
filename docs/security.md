# Security

What artifluxync trusts, what it checks before writing anything, and how to verify the image it ships in.

## Trust chain

- **The digest is the anchor.** It comes from `status.artifact` over the API server's TLS, read with a token that can only `get` the listed `GitRepository` objects. The artifact bytes come over plain HTTP and must match it.
- **A match proves integrity, not safety.** It shows these are the bytes source-controller archived. Anyone who can push to the repo gets a validly signed-off artifact, so its content is untrusted input and goes through every check below.
- **Who could still forge an artifact:** whoever can patch `gitrepositories/status` in that namespace (source-controller and cluster admins), or source-controller itself.

## Unpacking

The archive is decompressed and parsed in memory, and the first violation fails the whole sync, leaving the published copy in place.

| Entry | Under `include` | Elsewhere |
| --- | --- | --- |
| path with `..`, absolute, or a prefix | rejected | rejected |
| regular file | kept | skipped |
| directory | skipped (created as needed) | skipped |
| symlink, hardlink | rejected | skipped |
| character or block device, FIFO, anything else | rejected | skipped |

- **Zip-slip**: entry paths are normalized and checked before the `include` match. Path matching compares components without resolving `..`, so `docs/../../x` would otherwise pass as "under `docs`" and be written outside the version folder.
- **Gzip bomb**: deflate reaches about 1000:1, so the decompressed stream is capped at `max_archive_bytes` before any entry is parsed, skipped entries included.
- **Counts and sizes**: `max_files` and `max_file_bytes` cap what is kept. A file's size is checked from its header, and the reader can't return more than that.

See [Configuration](configuration.md#limits) for the values.

## Writing

- Files are written only under `<root>/.artifluxync/<dest>/`, by paths that passed the checks above.
- `dest` is a single plain name, checked when the config is parsed; `publish` only accepts the parsed type, so an unchecked string can't reach it.
- A folder at `<root>/<dest>` that isn't a symlink is never deleted or replaced.

## Runtime

- **Image**: the binary and its shared libraries (glibc, libgcc) only. No shell, package manager or CA bundle; the Kubernetes client trusts only the service account's `ca.crt`.
- **Process**: runs as non-root (uid 65532 by default), needs no capabilities, and works with a read-only root filesystem; the shared volume is its only writable path.
- **Network**: talks to the API server and source-controller only, and follows no redirects.
- **Credentials**: a `get`-only token, ideally mounted in this container alone (see [Deployment](deployment.md)).

## Verifying the image

Images are signed with cosign keyless signing and carry a GitHub build-provenance attestation, both bound to the release workflow on `main`:

```sh
cosign verify ghcr.io/dnnnvx/artifluxync:<version> \
  --certificate-identity 'https://github.com/dnnnvx/artifluxync/.github/workflows/release.yaml@refs/heads/main' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
gh attestation verify oci://ghcr.io/dnnnvx/artifluxync:<version> --owner dnnnvx
```

Both succeed only for images built by that workflow from this repository. Pin the digest they verified in your manifests.

## Reporting a vulnerability

Open a [private security advisory](https://github.com/dnnnvx/artifluxync/security/advisories/new) rather than a public issue.
