//! Package names and the mimium module names derived from them.

use thiserror::Error;

/// Number of characters that a package name may have.
///
/// mimium loads a package from the file `<module name>.mmm`, and common file systems limit the
/// name of a file to 255 bytes.
pub const MAX_NAME_LENGTH: usize = 255 - ".mmm".len();

/// Words that mimium's tokenizer does not treat as identifiers.
const MIMIUM_KEYWORDS: [&str; 24] = [
    "_",
    "alias",
    "else",
    "float",
    "fn",
    "if",
    "include",
    "int",
    "let",
    "letrec",
    "macro",
    "main",
    "match",
    "mod",
    "now",
    "pub",
    "rec",
    "samplerate",
    "self",
    "stage",
    "string",
    "struct",
    "type",
    "use",
];

/// Modules in the standard library that is distributed with mimium.
///
/// `MIMIUM_LIB_PATH` is searched before the standard library, so a package with one of these
/// names would replace the standard module for every file.
const MIMIUM_STANDARD_MODULES: [&str; 18] = [
    "composition",
    "core",
    "delay",
    "drive",
    "dynamics",
    "env",
    "filter",
    "math",
    "mininotation",
    "modulation",
    "noise",
    "osc",
    "parser",
    "pattern",
    "reactive",
    "reverb",
    "sequencer",
    "space",
];

/// Reason why a package name is rejected
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PackageNameError {
    #[error("Package name cannot be empty")]
    Empty,
    #[error("Package name has {0} characters, but at most {MAX_NAME_LENGTH} are allowed")]
    TooLong(usize),
    #[error("Package name must contain only lowercase letters, numbers, hyphens, and underscores")]
    InvalidCharacter,
    #[error("Package name '{0}' cannot start with a number, because mimium could not load it as a module")]
    LeadingDigit(String),
    #[error("Package name '{0}' is a reserved word in mimium")]
    ReservedWord(String),
    #[error("Package name '{0}' is already used by a module in the mimium standard library")]
    StandardModule(String),
}

/// Name used to refer to a package in mimium code, e.g. `my_synth` for `my-synth`.
///
/// mimium identifiers cannot contain hyphens, so they are replaced with underscores.
pub fn module_name(package_name: &str) -> String {
    package_name.replace('-', "_")
}

/// Check that a name is well formed and can be loaded as a mimium module.
pub fn validate_package_name(name: &str) -> Result<(), PackageNameError> {
    if name.is_empty() {
        return Err(PackageNameError::Empty);
    }

    let valid_chars = name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !valid_chars {
        return Err(PackageNameError::InvalidCharacter);
    }

    if name.len() > MAX_NAME_LENGTH {
        return Err(PackageNameError::TooLong(name.len()));
    }

    if name.starts_with(|c: char| c.is_ascii_digit()) {
        return Err(PackageNameError::LeadingDigit(name.to_string()));
    }

    let module = module_name(name);
    if MIMIUM_KEYWORDS.contains(&module.as_str()) {
        return Err(PackageNameError::ReservedWord(name.to_string()));
    }
    if MIMIUM_STANDARD_MODULES.contains(&module.as_str()) {
        return Err(PackageNameError::StandardModule(name.to_string()));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_names() {
        ["my-package", "my_package", "my-package_123", "a", "b_c-d1"]
            .iter()
            .for_each(|name| assert!(validate_package_name(name).is_ok(), "{name}"));
    }

    #[test]
    fn invalid_names_explain_the_reason() {
        [
            ("", "empty"),
            ("My-Package", "lowercase"),
            ("my package", "lowercase"),
            ("my@package", "lowercase"),
            ("my.package", "lowercase"),
            ("my/package", "lowercase"),
            ("123package", "start with a number"),
            ("mod", "reserved word"),
            ("filter", "standard library"),
        ]
        .iter()
        .for_each(|(name, reason)| {
            let error = validate_package_name(name).unwrap_err().to_string();
            assert!(error.contains(reason), "{name}: {error}");
        });
    }

    #[test]
    fn length_is_limited() {
        assert!(validate_package_name(&"a".repeat(MAX_NAME_LENGTH)).is_ok());
        assert_eq!(
            validate_package_name(&"a".repeat(MAX_NAME_LENGTH + 1)),
            Err(PackageNameError::TooLong(MAX_NAME_LENGTH + 1))
        );
    }

    #[test]
    fn module_name_replaces_hyphens() {
        assert_eq!(module_name("my-synth"), "my_synth");
    }
}
