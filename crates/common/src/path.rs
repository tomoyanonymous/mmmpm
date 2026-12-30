//! Paths of files in a package

use std::collections::BTreeSet;
use thiserror::Error;

/// Characters that Windows does not allow in file names, or that separate its paths
const FORBIDDEN_CHARACTERS: [char; 8] = ['\\', ':', '*', '?', '"', '<', '>', '|'];

/// Names of devices on Windows, besides the numbered ports
const RESERVED_NAMES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];

/// Reason why the path of a file in a package is rejected
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PackagePathError {
    #[error("'{0}' is not a relative path inside of the package")]
    NotInside(String),
    #[error("The path '{0}' contains a character that is not allowed on every system")]
    Character(String),
    #[error("The path '{0}' contains a name that Windows does not allow")]
    Reserved(String),
    #[error("The path '{0}' belongs to a file and a directory, if upper and lower case are not distinguished")]
    FileAndDirectory(String),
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
    if path.split('/').any(is_reserved_on_windows) {
        return Err(PackagePathError::Reserved(path.to_string()));
    }
    Ok(())
}

/// Check all paths of a package.
///
/// Paths that differ only in case are the same on some systems, so a file must neither have the
/// path of another file nor that of a directory.
pub fn validate_package_paths<'a>(
    paths: impl IntoIterator<Item = &'a str>,
) -> Result<(), PackagePathError> {
    let paths: Vec<&str> = paths.into_iter().collect();
    paths
        .iter()
        .try_for_each(|path| validate_package_path(path))?;
    let lowercase: Vec<String> = paths.iter().map(|path| path.to_lowercase()).collect();
    let directories: BTreeSet<&str> = lowercase
        .iter()
        .flat_map(|path| path.match_indices('/').map(|(end, _)| &path[..end]))
        .collect();
    let mut seen = BTreeSet::new();
    paths.iter().zip(&lowercase).try_for_each(|(path, lower)| {
        if directories.contains(lower.as_str()) {
            Err(PackagePathError::FileAndDirectory(path.to_string()))
        } else if seen.insert(lower) {
            Ok(())
        } else {
            Err(PackagePathError::Duplicate(path.to_string()))
        }
    })
}

/// Whether Windows cannot create a file or directory with this name.
///
/// See <https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file>.
fn is_reserved_on_windows(name: &str) -> bool {
    if name.ends_with(['.', ' ']) {
        return true;
    }
    // A device name is also reserved with an extension.
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let stem = stem.to_uppercase();
    let is_port = ["COM", "LPT"]
        .iter()
        .filter_map(|device| stem.strip_prefix(device))
        .any(|number| {
            let mut digits = number.chars();
            matches!(
                (digits.next(), digits.next()),
                (Some('0'..='9' | '¹' | '²' | '³'), None)
            )
        });
    is_port || RESERVED_NAMES.contains(&stem.as_str())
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
    fn names_reserved_on_windows_are_rejected() {
        [
            "CON.wav",
            "aux/clip.wav",
            "a/nul",
            "com1.tar.gz",
            "LPT¹",
            "nul .txt",
            "kick.wav.",
            "dir /a",
        ]
        .iter()
        .for_each(|path| {
            assert_eq!(
                validate_package_path(path),
                Err(PackagePathError::Reserved(path.to_string()))
            );
        });
        ["console.wav", "com.mmm", "com10", "auxiliary/a", ".con"]
            .iter()
            .for_each(|path| assert_eq!(validate_package_path(path), Ok(()), "{path}"));
    }

    #[test]
    fn files_and_directories_have_different_paths() {
        [["Samples", "samples/kick.wav"], ["a/b/c", "A/B"]]
            .iter()
            .for_each(|paths| {
                let reversed = [paths[1], paths[0]];
                [*paths, reversed].into_iter().for_each(|paths| {
                    assert!(matches!(
                        validate_package_paths(paths),
                        Err(PackagePathError::FileAndDirectory(_))
                    ));
                });
            });
        assert_eq!(validate_package_paths(["a.b", "a/b", "ab"]), Ok(()));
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
