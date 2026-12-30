//! Selecting versions of registry packages
//!
//! A project has one version of each package, so all requirements for a name have to agree. The
//! search tries the locked version first and then the others from the newest to the oldest.
//!
//! It works only on data that is already loaded. If something is missing, it says what, and the
//! caller loads that and starts again.

use crate::mimium::OtherMimium;
use crate::plugin::UnsupportedSystem;
use mmmpm_common::module_name;
use mmmpm_common::release::ReleaseDependency;
use semver::{Version, VersionReq};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

/// Number of versions that a search tries before it gives up. Conflicts can take exponential time.
const MAX_ATTEMPTS: usize = 100_000;

/// Dependency on a package in the registry
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requirement {
    pub name: String,
    pub version_req: VersionReq,
    /// Package that has the dependency
    pub required_by: String,
}

/// What is known about the packages in the registry
#[derive(Debug, Clone, Default)]
pub struct Index {
    /// Module names that packages from other sources use, with a description of the source
    pub reserved: BTreeMap<String, String>,
    /// Versions in the lock file
    pub locked: BTreeMap<String, Version>,
    /// Packages whose newest versions are wanted. Their versions are selected as early as possible,
    /// so that locked packages give way to them and not the other way round.
    pub preferred: BTreeSet<String>,
    /// Versions that can be selected
    pub versions: BTreeMap<String, Vec<Version>>,
    /// Dependencies of the versions that were considered so far
    pub dependencies: BTreeMap<(String, Version), Vec<ReleaseDependency>>,
    /// Considered versions that do not work on this computer
    pub unsupported: BTreeMap<(String, Version), Unsupported>,
}

/// Reason why a version does not work on this computer
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Unsupported {
    /// It has no native plugin for this system.
    #[error(transparent)]
    System(#[from] Box<UnsupportedSystem>),
    /// It needs another version of mimium.
    #[error(transparent)]
    Mimium(#[from] Box<OtherMimium>),
}

/// Selected versions by package name
pub type Selection = BTreeMap<String, Version>;

/// Reason why no selection satisfies all requirements
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Conflict {
    #[error("No version of '{name}' satisfies '{version_req}' (required by '{required_by}'){}", .newest.as_ref().map(|version| format!(". The newest one is {version}")).unwrap_or_default())]
    NoVersion {
        name: String,
        version_req: VersionReq,
        required_by: String,
        newest: Option<Version>,
    },
    #[error("'{required_by}' needs '{name}' in the version '{version_req}', but '{other}' needs '{other_req}'")]
    Requirements {
        name: String,
        version_req: VersionReq,
        required_by: String,
        other: String,
        other_req: VersionReq,
    },
    #[error("'{required_by}' needs '{name}' in the version '{version_req}', but other packages need the version {selected}")]
    Selected {
        name: String,
        version_req: VersionReq,
        required_by: String,
        selected: Version,
    },
    #[error(
        "Conflicting sources for '{name}': {known} and the registry (required by '{required_by}')"
    )]
    OtherSource {
        name: String,
        known: String,
        required_by: String,
    },
    #[error(transparent)]
    Unsupported(Unsupported),
    #[error("Found no matching versions after {MAX_ATTEMPTS} attempts. Use narrower version requirements")]
    TooManyAttempts,
}

/// Reason why a search ended without a selection
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsolved {
    /// The available versions of a name are not loaded.
    MissingVersions(String),
    /// The dependencies of a version are not loaded.
    MissingRelease(String, Version),
    Conflict(Conflict),
}

/// Select a version for each requirement and for the dependencies of the selected versions.
pub fn solve(index: &Index, requirements: &[Requirement]) -> Result<Selection, Unsolved> {
    search(index, Selection::new(), requirements, &Cell::new(0))
}

fn search(
    index: &Index,
    selected: Selection,
    pending: &[Requirement],
    attempts: &Cell<usize>,
) -> Result<Selection, Unsolved> {
    let position = pending
        .iter()
        .position(|requirement| index.preferred.contains(&requirement.name))
        .unwrap_or_default();
    let Some(next) = pending.get(position) else {
        return Ok(selected);
    };
    let rest = &[&pending[..position], &pending[position + 1..]].concat();
    if let Some(known) = index.reserved.get(&module_name(&next.name)) {
        return Err(Unsolved::Conflict(Conflict::OtherSource {
            name: next.name.clone(),
            known: known.clone(),
            required_by: next.required_by.clone(),
        }));
    }
    if let Some(version) = selected.get(&next.name) {
        return if next.version_req.matches(version) {
            search(index, selected, rest, attempts)
        } else {
            Err(Unsolved::Conflict(Conflict::Selected {
                name: next.name.clone(),
                version_req: next.version_req.clone(),
                required_by: next.required_by.clone(),
                selected: version.clone(),
            }))
        };
    }

    let fits = |version: &Version| {
        pending
            .iter()
            .filter(|other| other.name == next.name)
            .all(|other| other.version_req.matches(version))
    };
    let attempt = |version: &Version| {
        attempts.set(attempts.get() + 1);
        if attempts.get() > MAX_ATTEMPTS {
            return Err(Unsolved::Conflict(Conflict::TooManyAttempts));
        }
        let key = (next.name.clone(), version.clone());
        if let Some(unsupported) = index.unsupported.get(&key) {
            let conflict = Conflict::Unsupported(unsupported.clone());
            return Err(Unsolved::Conflict(conflict));
        }
        let dependencies = index
            .dependencies
            .get(&key)
            .ok_or_else(|| Unsolved::MissingRelease(next.name.clone(), version.clone()))?;
        let pending: Vec<Requirement> = rest
            .iter()
            .cloned()
            .chain(dependencies.iter().map(|dependency| Requirement {
                name: dependency.name.clone(),
                version_req: dependency.version_req.clone(),
                required_by: next.name.clone(),
            }))
            .collect();
        let selected = selected
            .clone()
            .into_iter()
            .chain([(next.name.clone(), version.clone())])
            .collect();
        search(index, selected, &pending, attempts)
    };

    let locked = index
        .locked
        .get(&next.name)
        .filter(|version| fits(version))
        .map(attempt);
    let locked_conflict = match locked {
        Some(Err(Unsolved::Conflict(conflict))) if conflict != Conflict::TooManyAttempts => {
            Some(conflict)
        }
        Some(result) => return result,
        None => None,
    };
    let versions = index
        .versions
        .get(&next.name)
        .ok_or_else(|| Unsolved::MissingVersions(next.name.clone()))?;
    let mut candidates: Vec<&Version> = versions
        .iter()
        .filter(|version| index.locked.get(&next.name) != Some(version) && fits(version))
        .collect();
    candidates.sort_by(|a, b| b.cmp(a));
    candidates
        .into_iter()
        .try_fold(locked_conflict, |first, version| match attempt(version) {
            // The conflict of the preferred version says most about what the user can change.
            Err(Unsolved::Conflict(conflict)) if conflict != Conflict::TooManyAttempts => {
                Ok(first.or(Some(conflict)))
            }
            result => Err(result),
        })
        .map_or_else(
            |finished| finished,
            |conflict| {
                Err(Unsolved::Conflict(
                    conflict.unwrap_or_else(|| no_candidate(versions, next, rest)),
                ))
            },
        )
}

/// Explain why no version satisfies all requirements for the package of `next`.
fn no_candidate(versions: &[Version], next: &Requirement, rest: &[Requirement]) -> Conflict {
    let unsatisfiable =
        |requirement: &Requirement| !versions.iter().any(|v| requirement.version_req.matches(v));
    let mut others = rest.iter().filter(|other| other.name == next.name);
    let alone = std::iter::once(next)
        .chain(others.clone())
        .find(|requirement| unsatisfiable(requirement));
    match (alone, others.next()) {
        (None, Some(other)) => Conflict::Requirements {
            name: next.name.clone(),
            version_req: next.version_req.clone(),
            required_by: next.required_by.clone(),
            other: other.required_by.clone(),
            other_req: other.version_req.clone(),
        },
        (alone, _) => {
            let requirement = alone.unwrap_or(next);
            Conflict::NoVersion {
                name: requirement.name.clone(),
                version_req: requirement.version_req.clone(),
                required_by: requirement.required_by.clone(),
                newest: versions.iter().max().cloned(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::PluginSystem;

    fn requirement(name: &str, version_req: &str) -> Requirement {
        Requirement {
            name: name.to_string(),
            version_req: version_req.parse().unwrap(),
            required_by: "app".to_string(),
        }
    }

    /// Name, version and dependencies of a release
    type Entry<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)]);

    /// Index of releases, each with its name, version and dependencies.
    fn index(releases: &[Entry]) -> Index {
        releases
            .iter()
            .fold(Index::default(), |mut index, (name, version, needs)| {
                let version: Version = version.parse().unwrap();
                index
                    .versions
                    .entry(name.to_string())
                    .or_default()
                    .push(version.clone());
                let dependencies = needs
                    .iter()
                    .map(|(name, version_req)| ReleaseDependency {
                        name: name.to_string(),
                        version_req: version_req.parse().unwrap(),
                    })
                    .collect();
                index
                    .dependencies
                    .insert((name.to_string(), version), dependencies);
                index
            })
    }

    fn versions(selection: Result<Selection, Unsolved>) -> Vec<String> {
        selection
            .unwrap()
            .iter()
            .map(|(name, version)| format!("{name} {version}"))
            .collect()
    }

    #[test]
    fn newest_matching_versions_are_selected() {
        let index = index(&[
            ("a", "1.0.0", &[]),
            ("a", "1.10.0", &[("b", "^1")]),
            ("a", "1.9.0", &[]),
            ("a", "2.0.0", &[]),
            ("b", "1.0.0", &[("a", "*")]),
        ]);
        let selection = solve(&index, &[requirement("a", "^1")]);
        assert_eq!(versions(selection), ["a 1.10.0", "b 1.0.0"]);
    }

    #[test]
    fn older_version_avoids_a_conflict() {
        let index = index(&[
            ("a", "1.1.0", &[("shared", "^2")]),
            ("a", "1.0.0", &[("shared", "^1")]),
            ("b", "1.0.0", &[("shared", "^1")]),
            ("shared", "1.0.0", &[]),
            ("shared", "2.0.0", &[]),
        ]);
        let selection = solve(&index, &[requirement("a", "^1"), requirement("b", "^1")]);
        assert_eq!(versions(selection), ["a 1.0.0", "b 1.0.0", "shared 1.0.0"]);

        let conflict = solve(&index, &[requirement("a", "^1.1"), requirement("b", "^1")]);
        let Err(Unsolved::Conflict(conflict)) = conflict else {
            panic!("{conflict:?}");
        };
        let message = conflict.to_string();
        assert!(message.contains("'a' needs 'shared'"), "{message}");
        assert!(message.contains("'b' needs '^1'"), "{message}");
    }

    #[test]
    fn older_version_avoids_a_package_from_another_source() {
        let mut index = index(&[
            ("my-synth", "2.0.0", &[("my-reverb", "*")]),
            ("my-synth", "1.0.0", &[]),
            ("my-reverb", "1.0.0", &[]),
        ]);
        index
            .reserved
            .insert("my_reverb".to_string(), "../reverb".to_string());
        let selection = solve(&index, &[requirement("my-synth", "*")]);
        assert_eq!(versions(selection), ["my-synth 1.0.0"]);
        assert!(matches!(
            solve(&index, &[requirement("my-synth", "^2")]),
            Err(Unsolved::Conflict(Conflict::OtherSource { known, .. })) if known == "../reverb"
        ));
    }

    #[test]
    fn older_version_supports_this_system() {
        let mut index = index(&[("a", "1.1.0", &[]), ("a", "1.0.0", &[])]);
        let unsupported = UnsupportedSystem {
            name: "a".to_string(),
            version: Version::new(1, 1, 0),
            host: PluginSystem {
                target: "x86_64-unknown-linux-gnu".to_string(),
                abi: "1".to_string(),
            },
            supported: Vec::new(),
        };
        index.unsupported.insert(
            ("a".to_string(), Version::new(1, 1, 0)),
            Box::new(unsupported).into(),
        );
        let select = |version_req| solve(&index, &[requirement("a", version_req)]);
        assert_eq!(versions(select("^1")), ["a 1.0.0"]);
        assert!(matches!(
            select("^1.1"),
            Err(Unsolved::Conflict(Conflict::Unsupported(
                Unsupported::System(_)
            )))
        ));
    }

    #[test]
    fn prerelease_has_to_be_requested() {
        let index = index(&[("a", "1.0.0", &[]), ("a", "2.0.0-beta", &[])]);
        let select = |version_req| solve(&index, &[requirement("a", version_req)]);
        assert_eq!(versions(select("*")), ["a 1.0.0"]);
        assert_eq!(versions(select("^2.0.0-beta")), ["a 2.0.0-beta"]);
    }

    #[test]
    fn locked_version_is_kept_while_it_fits() {
        let mut index = index(&[("a", "1.0.0", &[]), ("a", "1.1.0", &[])]);
        index.locked.insert("a".to_string(), Version::new(1, 0, 0));
        let solve = |index: &Index, version_req| solve(index, &[requirement("a", version_req)]);
        assert_eq!(versions(solve(&index, "^1")), ["a 1.0.0"]);
        assert_eq!(versions(solve(&index, "^1.1")), ["a 1.1.0"]);

        // The list of versions is not needed for it.
        index.versions.clear();
        assert_eq!(versions(solve(&index, "^1")), ["a 1.0.0"]);
        assert_eq!(
            solve(&index, "^1.1"),
            Err(Unsolved::MissingVersions("a".to_string()))
        );
        index.dependencies.clear();
        assert_eq!(
            solve(&index, "^1"),
            Err(Unsolved::MissingRelease(
                "a".to_string(),
                Version::new(1, 0, 0)
            ))
        );
    }

    #[test]
    fn locked_version_gives_way_to_a_preferred_package() {
        let mut index = index(&[
            ("a", "1.0.0", &[]),
            ("a", "1.1.0", &[]),
            ("b", "1.0.0", &[("a", "^1")]),
            ("b", "1.1.0", &[("a", "^1.1")]),
        ]);
        index.locked.insert("a".to_string(), Version::new(1, 0, 0));
        let requirements = [requirement("a", "^1"), requirement("b", "^1")];
        assert_eq!(
            versions(solve(&index, &requirements)),
            ["a 1.0.0", "b 1.0.0"]
        );
        index.preferred.insert("b".to_string());
        assert_eq!(
            versions(solve(&index, &requirements)),
            ["a 1.1.0", "b 1.1.0"]
        );
    }

    #[test]
    fn missing_version_is_explained() {
        let index = index(&[("a", "1.0.0", &[])]);
        let message = |requirements: &[Requirement]| match solve(&index, requirements) {
            Err(Unsolved::Conflict(conflict)) => conflict.to_string(),
            other => panic!("{other:?}"),
        };
        let newer = message(&[requirement("a", "*"), requirement("a", "^2")]);
        assert!(newer.contains("satisfies '^2'"), "{newer}");
        assert!(newer.contains("newest one is 1.0.0"), "{newer}");
    }

    #[test]
    fn hopeless_search_ends() {
        let names: Vec<String> = (0..12).map(|i| format!("p{i}")).collect();
        let mut index = index(&[("z", "1.0.0", &[])]);
        names.iter().for_each(|name| {
            let all: Vec<Version> = (0..8).map(|minor| Version::new(1, minor, 0)).collect();
            all.iter().for_each(|version| {
                index
                    .dependencies
                    .insert((name.clone(), version.clone()), Vec::new());
            });
            index.versions.insert(name.clone(), all);
        });
        index.dependencies.insert(
            ("p11".to_string(), Version::new(1, 0, 0)),
            vec![ReleaseDependency {
                name: "z".to_string(),
                version_req: "^2".parse().unwrap(),
            }],
        );
        index
            .versions
            .insert("p11".to_string(), vec![Version::new(1, 0, 0)]);
        let requirements: Vec<Requirement> =
            names.iter().map(|name| requirement(name, "*")).collect();
        assert_eq!(
            solve(&index, &requirements),
            Err(Unsolved::Conflict(Conflict::TooManyAttempts))
        );
    }
}
