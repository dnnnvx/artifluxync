//! Reads the artifact a GitRepository's status points at.

use anyhow::anyhow;
use serde_json::Value;

use crate::fetch::Digest;

#[derive(Debug, PartialEq, Eq)]
pub struct Artifact {
    pub url: String,
    pub digest: Digest,
    pub revision: String,
}

/// `object` is the GitRepository without its metadata (`DynamicObject::data`).
/// `None` until source-controller has produced a first artifact.
/// Doesn't look at the Ready condition: while a newer fetch fails, Flux keeps serving the
/// last good artifact, and that one is still safe to publish.
pub fn artifact(object: &Value) -> anyhow::Result<Option<Artifact>> {
    let Some(artifact) = object.pointer("/status/artifact") else {
        return Ok(None);
    };
    let field = |name: &str| {
        artifact[name]
            .as_str()
            .ok_or_else(|| anyhow!("status.artifact.{name} is missing"))
    };
    // digest is optional in the API (older Flux wrote none): unverifiable means unpublished.
    let digest = field("digest")?.parse()?;
    Ok(Some(Artifact {
        url: field("url")?.to_owned(),
        digest,
        revision: field("revision")?.to_owned(),
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const DIGEST: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    /// Shaped like a real source.toolkit.fluxcd.io/v1 GitRepository.
    fn git_repository(artifact: &Value) -> Value {
        json!({
            "spec": { "url": "https://github.com/dnnnvx/infra", "ref": { "branch": "main" } },
            "status": {
                "artifact": artifact,
                "conditions": [{ "type": "Ready", "status": "False", "reason": "GitOperationFailed" }]
            }
        })
    }

    #[test]
    fn reads_the_artifact_even_when_not_ready() {
        let object = git_repository(&json!({
            "digest": DIGEST,
            "lastUpdateTime": "2026-12-04T10:12:00Z",
            "path": "gitrepository/silverbullet/infra/3f2a.tar.gz",
            "revision": "main@sha1:3f2a9c1e",
            "size": 1234,
            "url": "http://source-controller.flux-system.svc.cluster.local./gitrepository/silverbullet/infra/3f2a.tar.gz"
        }));
        let artifact = artifact(&object).unwrap().unwrap();
        assert_eq!(artifact.revision, "main@sha1:3f2a9c1e");
        assert_eq!(artifact.digest.to_string(), DIGEST);
        assert!(artifact.url.ends_with("/3f2a.tar.gz"));
    }

    #[test]
    fn none_before_the_first_artifact() {
        assert_eq!(artifact(&json!({ "spec": {} })).unwrap(), None);
        assert_eq!(artifact(&json!({ "status": {} })).unwrap(), None);
    }

    #[test]
    fn rejects_an_artifact_without_a_valid_digest() {
        let base = json!({ "revision": "main@sha1:3f2a", "url": "http://x/a.tar.gz" });
        artifact(&git_repository(&base)).unwrap_err();
        let mut bad = base;
        bad["digest"] = json!("sha1:3f2a");
        artifact(&git_repository(&bad)).unwrap_err();
    }
}
