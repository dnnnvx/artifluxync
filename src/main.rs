//! Mirrors paths of Flux GitRepository artifacts into folders under a root.
//!
//! | Env | Default | Meaning |
//! |---|---|---|
//! | `ARTIFLUXYNC_CONFIG` | required | path of the TOML config (see `config.rs`) |
//! | `RUST_LOG` | `info` | log filter |

use std::collections::HashMap;

use anyhow::{Context, Result, bail};
use artifluxync::config::{self, Config, Source};
use artifluxync::{fetch, publish, source, unpack};
use kube::api::{Api, ApiResource, DynamicObject, GroupVersionKind};
use tokio::signal::unix::{SignalKind, signal};
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

// One task does everything, so blocking file I/O on the runtime thread stalls nobody.
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let path = std::env::var("ARTIFLUXYNC_CONFIG").context("ARTIFLUXYNC_CONFIG is not set")?;
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {path}"))?;
    let config = config::parse(&text).with_context(|| format!("parsing {path}"))?;
    let kube = kube::Client::try_default()
        .await
        .context("building the kube client")?;
    let http = fetch::client().context("building the http client")?;
    let resource = ApiResource::from_gvk_with_plural(
        &GroupVersionKind::gvk("source.toolkit.fluxcd.io", "v1", "GitRepository"),
        "gitrepositories",
    );

    for source in &config.sources {
        publish::cleanup(&config.root, &source.dest)
            .with_context(|| format!("cleaning up {}", source.dest.as_str()))?;
    }
    // In memory only: on-disk state is never trusted (see publish::cleanup), so every
    // start re-syncs each source once.
    let mut published: HashMap<&str, String> = HashMap::new();
    let mut terminate = signal(SignalKind::terminate()).context("watching SIGTERM")?;

    loop {
        for source in &config.sources {
            let name = format!("{}/{}", source.namespace, source.gitrepository);
            // get, never list or watch: the Role's resourceNames only allows get.
            let api =
                Api::<DynamicObject>::namespaced_with(kube.clone(), &source.namespace, &resource);
            let last = published.get(source.dest.as_str());
            match sync(&api, &http, &config, source, last).await {
                Ok(Some(revision)) => {
                    info!("{name}: published {revision}");
                    published.insert(source.dest.as_str(), revision);
                }
                Ok(None) => {}
                // The link still points at the old copy: try again next tick.
                Err(err) => warn!("{name}: sync failed: {err:#}"),
            }
        }
        // A sync in progress finishes first: at worst the pod's grace period runs out
        // and SIGKILL lands mid-write, which publish's atomic flip and cleanup cover.
        tokio::select! {
            _ = terminate.recv() => {
                info!("SIGTERM: exiting");
                return Ok(());
            }
            () = tokio::time::sleep(config.interval()) => {}
        }
    }
}

/// Publishes the source's current artifact if its revision differs from `last`.
/// Returns the revision it published, or `None` when there was nothing new.
async fn sync(
    api: &Api<DynamicObject>,
    http: &reqwest::Client,
    config: &Config,
    source: &Source,
    last: Option<&String>,
) -> Result<Option<String>> {
    let object = api
        .get(&source.gitrepository)
        .await
        .context("getting the GitRepository")?;
    let Some(artifact) = source::artifact(&object.data)? else {
        bail!("no artifact yet");
    };
    if last == Some(&artifact.revision) {
        return Ok(None);
    }
    let tar_gz = fetch::fetch(
        http,
        &artifact.url,
        &artifact.digest,
        config.limits.max_download_bytes,
    )
    .await?;
    let files = unpack::unpack(&tar_gz, &source.include, &config.limits.unpack())?;
    // A typo in include, or a folder renamed in the repo: publishing nothing would wipe
    // the old copy, so keep it and say why.
    if files.is_empty() {
        bail!("no files under include at {}", artifact.revision);
    }
    publish::publish(&config.root, &source.dest, &artifact.revision, &files)?;
    Ok(Some(artifact.revision))
}
