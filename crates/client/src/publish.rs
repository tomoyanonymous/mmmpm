//! Publishing a package in a registry

use crate::archive::{ArchiveError, PackageFile, PackageFiles};
use crate::error::{FileError, FileOperation};
use crate::key::{author_public_key, author_signing_key, KeyError};
use crate::plugin::{built_plugins, check_plugin, known_targets, BuiltPlugin, PluginError};
use crate::project::{find_project_root, read_manifest, ProjectError, MANIFEST_FILE};
use crate::prompt;
use crate::registry::{Registry, RegistryError, Upload};
use chrono::{SecondsFormat, Utc};
use ed25519_dalek::SigningKey;
use mmmpm_common::api::{KeyStatus, LimitError, MAX_ENVELOPE_SIZE};
use mmmpm_common::crypto::{Digest, DigestBuilder, PublicKey};
use mmmpm_common::dsse::{Envelope, EnvelopeError};
use mmmpm_common::name_record::{NameRecord, NameRecordVersion};
use mmmpm_common::release::{
    Artifact, ArtifactKind, Release, ReleaseDependency, ReleaseError, ReleaseMetadata,
    ReleaseVersion,
};
use mmmpm_common::types::AiUse;
use mmmpm_common::{validate_package_name, Dependency, PackageManifest, PackageNameError};
use semver::Version;
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};
use thiserror::Error;

/// Time in which the author can confirm a key
const CONFIRMATION_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const CONFIRMATION_INTERVAL: Duration = Duration::from_secs(3);

/// Failure to publish a package
#[derive(Debug, Error)]
pub enum PublishError {
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error(transparent)]
    Name(#[from] PackageNameError),
    #[error("The dependency '{0}' is a local directory or a git repository. A published package can only depend on packages in the same registry")]
    LocalDependency(String),
    #[error("The dependency '{name}' is not registered in {registry}. Publish it first")]
    UnregisteredDependency { name: String, registry: String },
    #[error("The entry file '{0}' is not among the published files. It has to exist, and must not be hidden, ignored by git, or an asset")]
    EntryMissing(String),
    #[error(transparent)]
    Plugin(#[from] PluginError),
    #[error(transparent)]
    Archive(#[from] ArchiveError),
    #[error(transparent)]
    File(#[from] FileError),
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error(transparent)]
    Registry(#[from] RegistryError),
    #[error("The name '{name}' in {registry} belongs to someone else. Your key is {key}")]
    NotOwner {
        name: String,
        registry: String,
        key: String,
    },
    #[error(
        "Version {version} of '{name}' was already published. Raise the version in {MANIFEST_FILE}"
    )]
    VersionExists { name: String, version: Version },
    #[error(transparent)]
    Release(#[from] ReleaseError),
    #[error(transparent)]
    TooLarge(#[from] LimitError),
    #[error("The signed list of files has {0} bytes, but at most {MAX_ENVELOPE_SIZE} are allowed. Publish fewer assets, for example by keeping small files in the archive")]
    TooManyFiles(usize),
    #[error("{MANIFEST_FILE} is not among the published files. It must not be ignored by git, or an asset")]
    ManifestMissing,
    #[error("The registry needs your confirmation, and maybe your agreement to its policy. Open {0} in your browser, and publish again")]
    KeyNotConfirmed(String),
    #[error("Failed to sign the package")]
    Sign(#[from] EnvelopeError),
}

/// Sign the current package and publish it.
pub async fn handle_publish(registry: Option<&str>, dry_run: bool) -> Result<(), PublishError> {
    let root = find_project_root()?;
    let manifest = read_manifest(&root)?;
    validate_package_name(&manifest.name)?;
    let dependencies = registry_dependencies(&manifest)?;
    let registry = Registry::select(registry)?;

    let built = match &manifest.plugin {
        Some(config) => built_plugins(&root, config)?,
        None => Vec::new(),
    };
    let plugin_paths: Vec<&str> = built.iter().map(|plugin| plugin.path.as_str()).collect();
    let files = PackageFiles::collect(&root, &manifest.assets)?.without(&plugin_paths);
    check_required_files(&manifest, &files)?;
    let archive = files.pack()?;
    let package = artifact(ArtifactKind::Package, archive.path(), None)?;
    let assets = files
        .assets
        .iter()
        .map(|file| artifact(ArtifactKind::Asset, &file.source, Some(file)))
        .collect::<Result<Vec<_>, _>>()?;
    let abi = manifest.plugin.as_ref().map(|config| config.abi.as_str());
    let plugins = built
        .iter()
        .map(|plugin| plugin_artifact(plugin, abi))
        .collect::<Result<Vec<_>, _>>()?;
    print_summary(&manifest, &files, &package, &assets);
    print_plugins(abi, &built, &plugins);
    let sources = std::iter::once(archive.path())
        .chain(files.assets.iter().map(|file| file.source.as_path()))
        .chain(built.iter().map(|plugin| plugin.file.as_path()));
    let artifacts: Vec<Artifact> = std::iter::once(package)
        .chain(assets)
        .chain(plugins)
        .collect();
    let uploads = uploads(&artifacts, sources);
    let draft = Release {
        schema_version: ReleaseVersion::V1,
        name: manifest.name.clone(),
        // Replaced as soon as the owner of the name is known
        name_record: Digest::of(b""),
        version: manifest.version.clone(),
        created_at: now(),
        mimium_req: manifest.mimium_req.clone(),
        dependencies,
        artifacts,
        metadata: ReleaseMetadata {
            title: manifest.title.clone(),
            authors: manifest.authors.clone(),
            license: manifest.license.clone(),
            samples_license: manifest.samples_license.clone(),
            url: manifest.url.clone(),
            ai: manifest.ai.clone(),
        },
    };
    draft.check_content()?;
    if dry_run {
        println!("Nothing was published, because of --dry-run");
        return Ok(());
    }

    // Registering a name is permanent, so everything else is checked before.
    let owner = check_ownership(&registry, &manifest).await?;
    check_dependencies(&registry, &draft.dependencies).await?;
    registry.limits().await?.check(&draft.artifacts)?;
    let key = author_signing_key()?;
    wait_for_confirmation(&registry, &key, owner.is_none()).await?;
    let (name_record, claim) = match owner {
        Some(record) => (record, None),
        None => {
            let claim = claim_name(&registry, &manifest.name, &key)?;
            (claim.open::<NameRecord>()?.digest(), Some(claim))
        }
    };
    let release = Release {
        name_record,
        ..draft
    };
    let envelope = Envelope::sign(&release, &[&key])?;
    check_envelope_size(&envelope)?;

    if let Some(claim) = claim {
        registry.publish_name_record(&claim).await?;
        println!("Registered the name '{}' for your key", manifest.name);
    }
    let published = registry.publish_release(&envelope, &uploads).await?;
    println!(
        "Published {} {} in {} ({})",
        manifest.name,
        manifest.version,
        registry.url(),
        published.digest
    );
    Ok(())
}

/// Wait until the author confirmed a key in the browser, if the registry needs that.
///
/// Only a new name needs a confirmed key, but everyone has to agree to the policy.
async fn wait_for_confirmation(
    registry: &Registry,
    signing_key: &SigningKey,
    new_name: bool,
) -> Result<(), PublishError> {
    let key = PublicKey::from(signing_key);
    let is_ready = |status: &KeyStatus| status.agreed && (status.confirmed || !new_name);
    let status = registry.key_status(&key).await?;
    if is_ready(&status) {
        return Ok(());
    }
    let url = registry.confirmation_url(signing_key, status.policy)?;
    if !prompt::can_ask() {
        return Err(PublishError::KeyNotConfirmed(url));
    }
    if status.agreed {
        println!("Your key is new in this registry. Confirm it once in your browser:");
    } else {
        println!("Read the policy of this registry, and confirm your key in your browser:");
    }
    println!("  {url}");
    println!("Waiting for the confirmation...");
    let end = Instant::now() + CONFIRMATION_TIMEOUT;
    while Instant::now() < end {
        tokio::time::sleep(CONFIRMATION_INTERVAL).await;
        // A short failure must not end the wait while the author is in the browser.
        if registry
            .key_status(&key)
            .await
            .is_ok_and(|status| is_ready(&status))
        {
            println!("Your key is confirmed");
            return Ok(());
        }
    }
    Err(PublishError::KeyNotConfirmed(url))
}

/// Check that the registry accepts the size of a signed release.
fn check_envelope_size(envelope: &Envelope) -> Result<(), PublishError> {
    let size = serde_json::to_string(envelope)
        .map_err(RegistryError::from)?
        .len();
    if size > MAX_ENVELOPE_SIZE {
        Err(PublishError::TooManyFiles(size))
    } else {
        Ok(())
    }
}

fn registry_dependencies(
    manifest: &PackageManifest,
) -> Result<Vec<ReleaseDependency>, PublishError> {
    manifest
        .dependencies
        .iter()
        .map(|(name, dependency)| match dependency {
            Dependency::Registry(version_req) => Ok(ReleaseDependency {
                name: name.clone(),
                version_req: version_req.clone(),
            }),
            Dependency::Path(_) | Dependency::Git(_) => {
                Err(PublishError::LocalDependency(name.clone()))
            }
        })
        .collect()
}

/// Check that the archive has the files without which nobody can use the package.
fn check_required_files(
    manifest: &PackageManifest,
    files: &PackageFiles,
) -> Result<(), PublishError> {
    if !files.archive.iter().any(|file| file.path == MANIFEST_FILE) {
        return Err(PublishError::ManifestMissing);
    }
    let entry = manifest.entry_path();
    // Compared as paths, so that `./main.mmm` is the same file as `main.mmm`.
    let is_entry = |file: &PackageFile| {
        let normal = |path: &Path| {
            path.components()
                .filter(|part| *part != std::path::Component::CurDir)
                .collect::<std::path::PathBuf>()
        };
        normal(Path::new(&file.path)) == normal(&entry)
    };
    if files.archive.iter().any(is_entry) {
        Ok(())
    } else {
        Err(PublishError::EntryMissing(entry.display().to_string()))
    }
}

/// Name record under which the author can publish, or `None` if the name is free.
async fn check_ownership(
    registry: &Registry,
    manifest: &PackageManifest,
) -> Result<Option<Digest>, PublishError> {
    let key = author_public_key()?;
    let Some(history) = registry.name_history(&manifest.name).await? else {
        return Ok(None);
    };
    let owner = history.owner();
    if !history.keys(&owner).is_some_and(|keys| keys.contains(&key)) {
        return Err(PublishError::NotOwner {
            name: manifest.name.clone(),
            registry: registry.url().to_string(),
            key: key.to_string(),
        });
    }
    let exists = registry.work(&manifest.name).await?.is_some_and(|work| {
        work.releases
            .iter()
            // Like the registry, this ignores build metadata.
            .any(|release| release.version.cmp_precedence(&manifest.version) == Ordering::Equal)
    });
    if exists {
        return Err(PublishError::VersionExists {
            name: manifest.name.clone(),
            version: manifest.version.clone(),
        });
    }
    Ok(Some(owner))
}

async fn check_dependencies(
    registry: &Registry,
    dependencies: &[ReleaseDependency],
) -> Result<(), PublishError> {
    for dependency in dependencies {
        if registry.work(&dependency.name).await?.is_none() {
            return Err(PublishError::UnregisteredDependency {
                name: dependency.name.clone(),
                registry: registry.url().to_string(),
            });
        }
    }
    Ok(())
}

/// Signed record that registers a name for the author
fn claim_name(
    registry: &Registry,
    name: &str,
    key: &SigningKey,
) -> Result<Envelope, EnvelopeError> {
    let record = NameRecord {
        schema_version: NameRecordVersion::V1,
        registry: registry.url().to_string(),
        name: name.to_string(),
        keys: vec![PublicKey::from(key)],
        previous: None,
        reset: false,
        created_at: now(),
    };
    Envelope::sign(&record, &[key])
}

fn artifact(
    kind: ArtifactKind,
    source: &Path,
    file: Option<&PackageFile>,
) -> Result<Artifact, FileError> {
    let (digest, size) = digest_of_file(source)?;
    Ok(Artifact {
        kind,
        digest,
        size,
        media_type: file
            .map_or("application/gzip", |file| media_type(&file.path))
            .to_string(),
        path: file.map(|file| file.path.clone()),
        target: None,
        abi: None,
    })
}

/// Artifact of a native plugin, after checking the file
fn plugin_artifact(plugin: &BuiltPlugin, abi: Option<&str>) -> Result<Artifact, PublishError> {
    check_plugin(&plugin.file, plugin.target)?;
    let (digest, size) = digest_of_file(&plugin.file)?;
    Ok(Artifact {
        kind: ArtifactKind::Plugin,
        digest,
        size,
        media_type: "application/octet-stream".to_string(),
        path: None,
        target: Some(plugin.target.to_string()),
        abi: abi.map(str::to_string),
    })
}

fn digest_of_file(path: &Path) -> Result<(Digest, u64), FileError> {
    let read = || {
        let mut file = File::open(path)?;
        let mut builder = DigestBuilder::default();
        let mut buffer = vec![0; 64 * 1024];
        let mut size = 0;
        loop {
            match file.read(&mut buffer)? {
                0 => return Ok((builder.finish(), size)),
                count => {
                    builder.update(&buffer[..count]);
                    size += count as u64;
                }
            }
        }
    };
    read().map_err(FileError::at(FileOperation::Read, path))
}

/// Media type for the extension of a file
fn media_type(path: &str) -> &'static str {
    let extension = path.rsplit_once('.').map(|(_, extension)| extension);
    match extension.unwrap_or_default().to_lowercase().as_str() {
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "aif" | "aiff" => "audio/aiff",
        "mid" | "midi" => "audio/midi",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        _ => "application/octet-stream",
    }
}

/// One upload for each different file. `sources` has the order of `artifacts`.
fn uploads<'a>(artifacts: &[Artifact], sources: impl Iterator<Item = &'a Path>) -> Vec<Upload> {
    let mut seen = BTreeSet::new();
    artifacts
        .iter()
        .zip(sources)
        .filter(|(artifact, _)| seen.insert(artifact.digest))
        .map(|(artifact, source)| Upload {
            name: artifact.digest.to_string(),
            path: source.to_path_buf(),
            size: artifact.size,
        })
        .collect()
}

/// Describe the declared use of AI, so that the author notices missing or mistyped fields.
fn describe_ai_use(ai: Option<&AiUse>) -> String {
    let describe = |kind: &str, models: Option<&Vec<String>>| match models {
        None => format!("{kind} not declared"),
        Some(models) if models.is_empty() => format!("{kind} without AI"),
        Some(models) => format!("{kind} with {}", models.join(", ")),
    };
    [
        describe("code", ai.and_then(|ai| ai.code.as_ref())),
        describe("samples", ai.and_then(|ai| ai.samples.as_ref())),
    ]
    .join("; ")
}

fn print_summary(
    manifest: &PackageManifest,
    files: &PackageFiles,
    package: &Artifact,
    assets: &[Artifact],
) {
    println!("{} {}", manifest.name, manifest.version);
    println!("Authors: {}", manifest.authors.join(", "));
    println!("License: {}", manifest.license);
    if let Some(license) = &manifest.samples_license {
        println!("License of the samples: {license}");
    }
    println!("Use of AI: {}", describe_ai_use(manifest.ai.as_ref()));
    println!("Archive ({} bytes):", package.size);
    files
        .archive
        .iter()
        .for_each(|file| println!("  {}", file.path));
    if !assets.is_empty() {
        println!("Assets:");
        assets
            .iter()
            .zip(&files.assets)
            .for_each(|(asset, file)| println!("  {} ({} bytes)", file.path, asset.size));
    }
    if manifest.contact_email.is_some() {
        println!("Note: 'contact_email' in {MANIFEST_FILE} will be public");
    }
}

/// List the plugins, and the systems without one, because a release cannot get more plugins later.
fn print_plugins(abi: Option<&str>, built: &[BuiltPlugin], artifacts: &[Artifact]) {
    let Some(abi) = abi else { return };
    println!("Native plugins with the plugin ABI '{abi}':");
    built.iter().zip(artifacts).for_each(|(plugin, artifact)| {
        println!(
            "  {} ({} bytes, {})",
            plugin.target, artifact.size, plugin.path
        )
    });
    let missing: Vec<&str> = known_targets()
        .filter(|target| !built.iter().any(|plugin| plugin.target == *target))
        .collect();
    if !missing.is_empty() {
        println!("  none for {}", missing.join(", "));
    }
}

pub(crate) fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}
