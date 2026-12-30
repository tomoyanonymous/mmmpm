//! Getting packages from a registry
//!
//! A release is verified with the keys of the owner of its name. The lock file then pins the
//! digests of the release and of the owner, so later installations do not depend on the registry.
//! See ADR-0005.

use crate::archive::{unpack, ArchiveError};
use crate::cache::{cache_dir, move_into_place, temporary_directory, CacheError};
use crate::error::{FileError, FileOperation};
use crate::project::{read_manifest, ProjectError, MANIFEST_FILE};
use crate::registry::{Registry, RegistryError};
use crate::solve::{solve, Conflict, Index, Requirement, Unsolved};
use mmmpm_common::api::ReleaseSummary;
use mmmpm_common::crypto::Digest;
use mmmpm_common::dsse::Envelope;
use mmmpm_common::name_record::{NameHistory, OwnerChange};
use mmmpm_common::path::{validate_package_paths, PackagePathError};
use mmmpm_common::release::{Artifact, ArtifactKind, Release, ReleaseError, VerifiedRelease};
use mmmpm_common::{PackageLock, PackageManifest};
use semver::Version;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Release with its signatures, in the directory of a downloaded package
const RELEASE_FILE: &str = "release.json";
/// Files of the package, in the directory of a downloaded package
const FILES_DIR: &str = "files";

/// Failure to get packages from a registry
#[derive(Debug, Error)]
pub enum FetchError {
    #[error(transparent)]
    Registry(#[from] RegistryError),
    #[error(transparent)]
    Conflict(#[from] Conflict),
    #[error("'{name}' is not registered in {registry}")]
    UnknownName { name: String, registry: String },
    #[error("The owner of a package changed since it was installed. If you trust the new owner, remove the package from mmmpm.lock and install again")]
    Owner(#[from] OwnerChange),
    #[error("The registry sent an invalid release of '{name}'")]
    Release {
        name: String,
        source: Box<ReleaseError>,
    },
    #[error("The registry has no release {digest} of '{name}'")]
    UnknownRelease { name: String, digest: Digest },
    #[error("The release {digest} of '{name}' is not the version {version}")]
    OtherVersion {
        name: String,
        digest: Digest,
        version: Version,
    },
    #[error("'{name}' {version} contains a native plugin, which mmmpm cannot install yet")]
    PluginUnsupported { name: String, version: Version },
    #[error("Failed to unpack '{name}' {version}")]
    Unpack {
        name: String,
        version: Version,
        source: ArchiveError,
    },
    #[error("'{name}' {version} has files with conflicting paths")]
    Paths {
        name: String,
        version: Version,
        source: PackagePathError,
    },
    #[error("{MANIFEST_FILE} of '{name}' {version} belongs to '{found}'")]
    OtherManifest {
        name: String,
        version: Version,
        found: String,
    },
    #[error(transparent)]
    Manifest(#[from] ProjectError),
    #[error(transparent)]
    Cache(#[from] CacheError),
    #[error(transparent)]
    File(#[from] FileError),
    #[error("Failed to write {RELEASE_FILE}")]
    Serialize(#[source] serde_json::Error),
}

/// Package from a registry in the cache
#[derive(Debug, Clone)]
pub struct FetchedPackage {
    pub manifest: PackageManifest,
    /// Canonical directory of the package
    pub root: PathBuf,
    /// Digest of the release
    pub release: Digest,
    /// Digest of the name record that is the owner of the name
    pub owner: Digest,
    /// Dependencies, as signed in the release
    pub requirements: Vec<Requirement>,
}

/// Release that can be installed, with the owner to pin
#[derive(Debug, Clone)]
struct KnownRelease {
    digest: Digest,
    owner: Digest,
    envelope: Envelope,
    release: Release,
}

/// Name whose records are verified
#[derive(Debug)]
struct KnownName {
    history: NameHistory,
    releases: Vec<ReleaseSummary>,
}

/// Select versions for the requirements, and download the packages that are not in the cache.
///
/// Versions in the lock file are kept if they satisfy the requirements.
pub async fn fetch(
    registry: &Registry,
    lock: &PackageLock,
    requirements: &[Requirement],
) -> Result<BTreeMap<String, FetchedPackage>, FetchError> {
    let mut index = Index {
        locked: lock
            .registry_packages()
            .map(|(package, _)| (package.name.clone(), package.version.clone()))
            .collect(),
        ..Index::default()
    };
    let mut names = BTreeMap::new();
    let mut releases = BTreeMap::new();
    let selection = loop {
        match solve(&index, requirements) {
            Ok(selection) => break selection,
            Err(Unsolved::Conflict(conflict)) => return Err(conflict.into()),
            Err(Unsolved::MissingVersions(name)) => {
                let known = load_name(registry, lock, &name).await?;
                let versions = known
                    .releases
                    .iter()
                    .filter(|release| !release.yanked)
                    .map(|release| release.version.clone())
                    .collect();
                index.versions.insert(name.clone(), versions);
                names.insert(name, known);
            }
            Err(Unsolved::MissingRelease(name, version)) => {
                let known = load_release(registry, lock, names.get(&name), &name, &version).await?;
                let key = (name, version);
                index
                    .dependencies
                    .insert(key.clone(), known.release.dependencies.clone());
                releases.insert(key, known);
            }
        }
    };

    let mut packages = BTreeMap::new();
    for key in selection {
        // The search has loaded every release that it selects.
        if let Some(known) = releases.remove(&key) {
            packages.insert(key.0, install(registry, known).await?);
        }
    }
    Ok(packages)
}

async fn load_name(
    registry: &Registry,
    lock: &PackageLock,
    name: &str,
) -> Result<KnownName, FetchError> {
    let unknown = || FetchError::UnknownName {
        name: name.to_string(),
        registry: registry.url().to_string(),
    };
    let work = registry.work(name).await?.ok_or_else(unknown)?;
    // Loaded after the releases, so that it contains the record of each of them.
    let history = registry.name_history(name).await?.ok_or_else(unknown)?;
    lock.registry_packages()
        .find(|(package, _)| package.name == name)
        .map_or(Ok(()), |(_, pin)| history.check_owner(&pin.owner))?;
    Ok(KnownName {
        history,
        releases: work.releases,
    })
}

async fn load_release(
    registry: &Registry,
    lock: &PackageLock,
    known: Option<&KnownName>,
    name: &str,
    version: &Version,
) -> Result<KnownRelease, FetchError> {
    let invalid = |source| FetchError::Release {
        name: name.to_string(),
        source: Box::new(source),
    };
    let pin = lock
        .registry_packages()
        .find(|(package, _)| package.name == name && package.version == *version)
        .map(|(_, pin)| pin);
    let listed = known.and_then(|known| {
        known
            .releases
            .iter()
            .find(|release| release.version == *version)
            .map(|release| (known, release.digest))
    });
    let (envelope, verified, owner) = match (pin, listed) {
        (Some(pin), _) => {
            let envelope = match read_cached_release(&pin.release)? {
                Some(envelope) => envelope,
                None => download_release(registry, name, &pin.release).await?,
            };
            let verified =
                VerifiedRelease::from_pinned(&envelope, name, &pin.release).map_err(invalid)?;
            (envelope, verified, pin.owner)
        }
        (None, Some((known, digest))) => {
            let envelope = download_release(registry, name, &digest).await?;
            let verified = VerifiedRelease::verify(&envelope, &known.history).map_err(invalid)?;
            (envelope, verified, known.history.owner())
        }
        // Not reached, because the search only asks for locked and for listed versions.
        (None, None) => {
            return Err(FetchError::UnknownName {
                name: name.to_string(),
                registry: registry.url().to_string(),
            })
        }
    };
    if verified.release().version != *version {
        return Err(FetchError::OtherVersion {
            name: name.to_string(),
            digest: verified.digest(),
            version: version.clone(),
        });
    }
    Ok(KnownRelease {
        digest: verified.digest(),
        owner,
        envelope,
        release: verified.release().clone(),
    })
}

async fn download_release(
    registry: &Registry,
    name: &str,
    digest: &Digest,
) -> Result<Envelope, FetchError> {
    registry
        .release(digest)
        .await?
        .ok_or_else(|| FetchError::UnknownRelease {
            name: name.to_string(),
            digest: *digest,
        })
}

fn package_dir(release: &Digest) -> Result<PathBuf, CacheError> {
    Ok(cache_dir()?.join("registry").join(release.hex()))
}

/// Release of a package that was downloaded before. An unreadable file is downloaded again.
fn read_cached_release(digest: &Digest) -> Result<Option<Envelope>, CacheError> {
    let content = fs::read(package_dir(digest)?.join(RELEASE_FILE)).ok();
    Ok(content
        .and_then(|json| serde_json::from_slice::<Envelope>(&json).ok())
        .filter(|envelope| {
            envelope
                .open::<Release>()
                .is_ok_and(|opened| opened.digest() == *digest)
        }))
}

/// Package of a verified release, downloaded unless it is already in the cache.
async fn install(registry: &Registry, known: KnownRelease) -> Result<FetchedPackage, FetchError> {
    let release = &known.release;
    if release
        .artifacts
        .iter()
        .any(|artifact| artifact.kind == ArtifactKind::Plugin)
    {
        return Err(FetchError::PluginUnsupported {
            name: release.name.clone(),
            version: release.version.clone(),
        });
    }
    let target = package_dir(&known.digest)?;
    if !target.is_dir() {
        download(registry, &known, &target).await?;
    }
    let files = target.join(FILES_DIR);
    let root = files
        .canonicalize()
        .map_err(FileError::at(FileOperation::Read, &files))?;
    Ok(FetchedPackage {
        manifest: read_manifest(&root)?,
        root,
        release: known.digest,
        owner: known.owner,
        requirements: release
            .dependencies
            .iter()
            .map(|dependency| Requirement {
                name: dependency.name.clone(),
                version_req: dependency.version_req.clone(),
                required_by: release.name.clone(),
            })
            .collect(),
    })
}

async fn download(
    registry: &Registry,
    known: &KnownRelease,
    target: &Path,
) -> Result<(), FetchError> {
    let release = &known.release;
    let (name, version) = (&release.name, &release.version);
    eprintln!("Downloading {name} {version}");
    let parent = cache_dir()?.join("registry");
    let temporary = temporary_directory(&parent)?;
    let complete = temporary.path().join("package");
    let files = complete.join(FILES_DIR);
    fs::create_dir_all(&files).map_err(FileError::at(FileOperation::Create, &files))?;

    let mut paths = Vec::new();
    for artifact in &release.artifacts {
        match (artifact.kind, &artifact.path) {
            (ArtifactKind::Package, _) => {
                let archive = temporary.path().join("archive");
                registry.download(artifact, &archive).await?;
                let unpacked = unpack(&archive, &files).map_err(|source| FetchError::Unpack {
                    name: name.clone(),
                    version: version.clone(),
                    source,
                })?;
                paths.extend(unpacked);
            }
            (_, Some(path)) => paths.push(path.clone()),
            (_, None) => {}
        }
    }
    // Checked before the assets are written, so that none can replace a file of the archive.
    validate_package_paths(paths.iter().map(String::as_str)).map_err(|source| {
        FetchError::Paths {
            name: name.clone(),
            version: version.clone(),
            source,
        }
    })?;
    for (artifact, path) in assets(&release.artifacts) {
        let file = files.join(path);
        if let Some(directory) = file.parent() {
            fs::create_dir_all(directory)
                .map_err(FileError::at(FileOperation::Create, directory))?;
        }
        registry.download(artifact, &file).await?;
    }

    let manifest = read_manifest(&files)?;
    if manifest.name != *name || manifest.version != *version {
        return Err(FetchError::OtherManifest {
            name: name.clone(),
            version: version.clone(),
            found: format!("{} {}", manifest.name, manifest.version),
        });
    }
    let envelope = serde_json::to_string(&known.envelope).map_err(FetchError::Serialize)?;
    let release_file = complete.join(RELEASE_FILE);
    fs::write(&release_file, envelope)
        .map_err(FileError::at(FileOperation::Write, &release_file))?;
    Ok(move_into_place(&complete, target)?)
}

fn assets(artifacts: &[Artifact]) -> impl Iterator<Item = (&Artifact, &String)> {
    artifacts
        .iter()
        .filter_map(|artifact| artifact.path.as_ref().map(|path| (artifact, path)))
}
