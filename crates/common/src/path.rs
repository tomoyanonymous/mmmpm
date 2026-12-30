//! Paths of files in a package

use std::collections::BTreeSet;
use thiserror::Error;

/// Characters that Windows does not allow in file names, or that separate its paths
const FORBIDDEN_CHARACTERS: [char; 8] = ['\\', ':', '*', '?', '"', '<', '>', '|'];

/// Reason why the path of a file in a package is rejected
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PackagePathError {
    #[error("'{0}' is not a relative path inside of the package")]
    NotInside(String),
    #[error("The path '{0}' contains a character that is not allowed on every system")]
    Character(String),
    #[error("The path '{0}' occurs twice, if upper and lower case are not distinguished")]
    Duplicate(String),
}

/// Check that a path uses `/`, stays inside of the package, and can exist on every system.
pub fn validate_package_path(path: &str) -> Result<(), PackagePathError> {
    if path
        .chars()
        .any(|c| c.is_control() || FORBIDDEN_CHARACTERS.contains(&c))
    {
        return Err(PackagePathError::Character(path.to_string()));
    }
    // An absolute path starts with an empty part.
    if path.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return Err(PackagePathError::NotInside(path.to_string()));
    }
    Ok(())
}

/// Check all paths of a package. Paths that differ only in case are one file on some systems.
pub fn validate_package_paths<'a>(
    paths: impl IntoIterator<Item = &'a str>,
) -> Result<(), PackagePathError> {
    let mut seen = BTreeSet::new();
    paths.into_iter().try_for_each(|path| {
        validate_package_path(path)?;
        if seen.insert(path.to_lowercase()) {
            Ok(())
        } else {
            Err(PackagePathError::Duplicate(path.to_string()))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_of_the_package() {
        ["main.mmm", "samples/雨 01.wav", "a/..b/.c"]
            .iter()
            .for_each(|path| assert_eq!(validate_package_path(path), Ok(()), "{path}"));
        ["", "/etc/x", "../x", "a/../../x", "a//b", "./a", "a/"]
            .iter()
            .for_each(|path| {
                assert_eq!(
                    validate_package_path(path),
                    Err(PackagePathError::NotInside(path.to_string()))
                );
            });
        ["C:x", "a\\b", "a?", "a\0"].iter().for_each(|path| {
            assert_eq!(
                validate_package_path(path),
                Err(PackagePathError::Character(path.to_string()))
            );
        });
    }

    #[test]
    fn paths_differ_by_more_than_case() {
        assert_eq!(validate_package_paths(["a.wav", "b.wav"]), Ok(()));
        assert_eq!(
            validate_package_paths(["Kick.wav", "kick.wav"]),
            Err(PackagePathError::Duplicate("kick.wav".to_string()))
        );
    }
}
