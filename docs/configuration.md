# Configuration

The config file's fields, defaults and validation rules: everything artifluxync reads at start.

## Environment

| Variable | Default | Meaning |
| --- | --- | --- |
| `ARTIFLUXYNC_CONFIG` | required | path of the TOML config file |
| `RUST_LOG` | `info` | log filter (`tracing` `EnvFilter` syntax) |

The Kubernetes client uses the standard discovery: in a pod, the service account token, CA and namespace under `/var/run/secrets/kubernetes.io/serviceaccount`; elsewhere, the kubeconfig.

## File

```toml
root = "/space"
interval_secs = 60

[limits]
max_download_bytes = 16777216

[[source]]
namespace = "silverbullet"
gitrepository = "infra"
include = ["docs"]
dest = "infra"
```

| Field | Required | Meaning |
| --- | --- | --- |
| `root` | yes | absolute path of the folder that holds every `dest` |
| `interval_secs` | yes | seconds between polls, from 10 to 86400 |
| `limits` | no | table of caps, see below |
| `source` | yes | one or more `[[source]]` tables |
| `source.namespace` | yes | namespace of the `GitRepository` |
| `source.gitrepository` | yes | name of the `GitRepository` |
| `source.include` | yes | paths inside the repo to publish, at least one |
| `source.dest` | yes | folder name under `root` |

Unknown fields are errors, so a typo such as `includes` fails at start instead of publishing nothing.

## Limits

| Field | Default | Caps |
| --- | --- | --- |
| `max_download_bytes` | 64 MiB | compressed artifact size |
| `max_archive_bytes` | 256 MiB | decompressed tar stream, kept entries or not (the gzip-bomb guard) |
| `max_files` | 10000 | files kept under `include` |
| `max_file_bytes` | 10 MiB | size of one kept file |

Everything is held in memory during a sync, so the peak is about `max_download_bytes + max_archive_bytes` plus the kept files. Size the container's memory limit from these, and lower them when the artifact is small: a `GitRepository` with `spec.ignore` that keeps only the needed folder makes it much smaller.

## Validation

The process exits at start with a message on any of these, so a broken config shows up as a crash loop rather than a silent sidecar:

- `root` is not absolute.
- `interval_secs` is outside 10 to 86400.
- There is no `[[source]]`, or a source has an empty `namespace`, `gitrepository` or `include`.
- A `dest` is empty, starts with a dot, or contains `/`. One plain name keeps it inside `root`: a `dest` such as `../notes` would make cleanup delete another folder's contents.
- Two sources share a `dest`.
- An `include` path is absolute, empty, or contains `.` or `..`. Paths are matched by whole components, so `docs` matches `docs/a.md` but not `docs2/a.md`, and `docs/` means the same as `docs`.
