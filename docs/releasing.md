# Releasing

Releases are automatic: every push to `main` that changes the shipped binary publishes a new version, computed from the commit messages.

## Versions

Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/). git-cliff reads the commits since the last `v*` tag (rules in `cliff.toml`):

| Commits since the last tag | Next version |
| --- | --- |
| any type with `!`, or a `BREAKING CHANGE` footer | major |
| `feat` | minor |
| `fix`, `perf`, `refactor` | patch |
| only `docs`, `chore`, `test`, `ci` | no release |

The first release is `v0.1.0`. Before `1.0.0`, a breaking change moves straight to `1.0.0`.

Code cleanups that change the binary are `refactor`, not `chore`, so they get released.

## Workflow

`.github/workflows/release.yaml` runs on every push to `main`:

1. **CI**: `ci.yaml` (nightly `rustfmt`, `clippy -D warnings`, and `nix flake check`, which runs the tests on Linux). Nothing is published if it fails. Pull requests run the same workflow.
2. **Version**: git-cliff computes the next version; the run stops if it equals the last tag.
3. **Images**: `nix build .#image` on native amd64 and arm64 runners, pushed with nix2container's `copyTo` as `<version>-amd64` and `<version>-arm64`.
4. **Publish**: a multi-arch `<version>` index joins them, then it is signed with cosign (keyless) and attested (build provenance), both by digest.
5. **Release**: the tag and a GitHub Release with the changelog are created last, so a failed run leaves no tag and the next push retries the same version.

Only one release runs at a time. Actions are pinned by commit SHA, and the registry token goes through `docker/login-action`, never a command line.

## Checking a release

```sh
gh run list -R dnnnvx/artifluxync -L 3
gh release list -R dnnnvx/artifluxync -L 3
crane manifest ghcr.io/dnnnvx/artifluxync:<version> | jq '.manifests[].platform'
```

Then verify the signature and attestation as in [Security](security.md#verifying-the-image).

## Local checks

The pre-commit hook (`.githooks/pre-commit`, enabled by the dev shell) runs the same fmt, clippy and test steps as CI. `nix build .#image` builds the image on Linux or with a Linux builder.
