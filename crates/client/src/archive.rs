//! Selecting the files of a package and packing them

use crate::error::{FileError, FileOperation};
use crate::project::PACKAGES_DIR;
use flate2::write::GzEncoder;
use flate2::Compression;
use ignore::WalkBuilder;
use mmmpm_common::path::{validate_package_paths, PackagePathError};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use tar::{Builder, EntryType, Header};
use tempfile::NamedTempFile;
use thiserror::Error;

/// Failure to pack a package
#[derive(Debug, Error)]
pub enum ArchiveError {
    #[error("Failed to list the files of the package")]
    List(#[from] ignore::Error),
    #[error("{} is a link or a special file, which cannot be published", .0.display())]
    NotRegular(PathBuf),
    #[error("{} is a private key, which must not be published", .0.display())]
    PrivateKey(PathBuf),
    #[error("The path {} is not valid Unicode", .0.display())]
    NotUnicode(PathBuf),
    #[error(transparent)]
    Path(#[from] PackagePathError),
    #[error("No file of the package belongs to '{0}' in 'assets'. Files that git ignores are not published")]
    MissingAsset(String),
    #[error(transparent)]
    File(#[from] FileError),
    #[error("Failed to pack the files")]
    Pack(#[source] io::Error),
}

/// File of a package
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageFile {
    /// Path in the package, with `/` as separator
    pub path: String,
    /// Place on this computer
    pub source: PathBuf,
}

/// Files that are published, sorted by path
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageFiles {
    /// Files in the archive
    pub archive: Vec<PackageFile>,
    /// Files that are sent one by one
    pub assets: Vec<PackageFile>,
}

impl PackageFiles {
    /// Find the files of the package in `root`, without hidden files and files that git ignores.
    ///
    /// `assets` lists files and directories that do not go into the archive.
    pub fn collect(root: &Path, assets: &[String]) -> Result<Self, ArchiveError> {
        let links = root.join(PACKAGES_DIR);
        let mut files = WalkBuilder::new(root)
            .require_git(false)
            .ignore(false)
            // A pattern such as `!.env` in `.gitignore` would include a hidden file again.
            .filter_entry(move |entry| {
                let hidden = entry.file_name().as_encoded_bytes().starts_with(b".");
                entry.depth() == 0 || (!hidden && entry.path() != links)
            })
            .build()
            .filter_map(|entry| match entry {
                Ok(entry) if entry.file_type().is_some_and(|kind| kind.is_dir()) => None,
                Ok(entry) if entry.file_type().is_some_and(|kind| kind.is_file()) => {
                    Some(package_file(root, entry.into_path()))
                }
                Ok(entry) => Some(Err(ArchiveError::NotRegular(entry.into_path()))),
                Err(error) => Some(Err(error.into())),
            })
            .collect::<Result<Vec<_>, _>>()?;
        files.sort_by(|a, b| a.path.cmp(&b.path));
        // A release cannot be taken back, so this mistake would be permanent.
        files.iter().try_for_each(refuse_private_key)?;
        validate_package_paths(files.iter().map(|file| file.path.as_str()))?;

        let assets: Vec<&str> = assets
            .iter()
            .map(|asset| asset.trim_start_matches("./").trim_end_matches('/'))
            .collect();
        if let Some(missing) = assets
            .iter()
            .find(|asset| !files.iter().any(|file| belongs_to(&file.path, asset)))
        {
            return Err(ArchiveError::MissingAsset(missing.to_string()));
        }
        let (assets, archive) = files
            .into_iter()
            .partition(|file| assets.iter().any(|asset| belongs_to(&file.path, asset)));
        Ok(Self { archive, assets })
    }

    /// Pack the archive into a temporary file.
    ///
    /// Equal files give equal archives, because times and owners are left out.
    pub fn pack(&self) -> Result<NamedTempFile, ArchiveError> {
        let file = NamedTempFile::new().map_err(ArchiveError::Pack)?;
        let encoder = GzEncoder::new(&file, Compression::best());
        let builder = self
            .archive
            .iter()
            .try_fold(Builder::new(encoder), append)?;
        builder
            .into_inner()
            .and_then(GzEncoder::finish)
            .map_err(ArchiveError::Pack)?;
        Ok(file)
    }
}

/// Whether `path` is `asset`, or a file in the directory `asset`
fn belongs_to(path: &str, asset: &str) -> bool {
    path.strip_prefix(asset)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn package_file(root: &Path, source: PathBuf) -> Result<PackageFile, ArchiveError> {
    let parts = source
        .strip_prefix(root)
        .unwrap_or(&source)
        .components()
        .map(|part| part.as_os_str().to_str())
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| ArchiveError::NotUnicode(source.clone()))?;
    Ok(PackageFile {
        path: parts.join("/"),
        source,
    })
}

/// Refuse files that start like a private key in PEM format, as used by OpenSSH and mmmpm.
fn refuse_private_key(file: &PackageFile) -> Result<(), ArchiveError> {
    let mut start = Vec::new();
    File::open(&file.source)
        .and_then(|content| content.take(64).read_to_end(&mut start))
        .map_err(FileError::at(FileOperation::Read, &file.source))?;
    let start = String::from_utf8_lossy(&start);
    let is_key = start
        .lines()
        .next()
        .is_some_and(|line| line.starts_with("-----BEGIN ") && line.contains("PRIVATE KEY"));
    if is_key {
        Err(ArchiveError::PrivateKey(file.source.clone()))
    } else {
        Ok(())
    }
}

fn append<W: io::Write>(
    mut builder: Builder<W>,
    file: &PackageFile,
) -> Result<Builder<W>, ArchiveError> {
    let read = |path| FileError::at(FileOperation::Read, path);
    let content = File::open(&file.source).map_err(read(&file.source))?;
    let size = content.metadata().map_err(read(&file.source))?.len();
    let mut header = Header::new_gnu();
    header.set_entry_type(EntryType::Regular);
    header.set_mode(0o644);
    header.set_mtime(0);
    header.set_uid(0);
    header.set_gid(0);
    header.set_size(size);
    // The size is in the header already, so a file that grows meanwhile must not write more.
    builder
        .append_data(&mut header, &file.path, content.take(size))
        .map_err(ArchiveError::Pack)?;
    Ok(builder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(root: &Path, path: &str, content: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn paths(files: &[PackageFile]) -> Vec<&str> {
        files.iter().map(|file| file.path.as_str()).collect()
    }

    #[test]
    fn private_and_generated_files_are_left_out() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        [
            "main.mmm",
            "src/util.mmm",
            "samples/kick.wav",
            "samples/deep/snare.wav",
            "samples.md",
            "cover.png",
            ".env",
            "build/out.wav",
            "mmmpm_packages/dep.mmm",
        ]
        .iter()
        .for_each(|path| write(root, path, path));
        write(root, ".gitignore", "build/\n!.env\n");

        let assets = ["./samples/".to_string(), "cover.png".to_string()];
        let files = PackageFiles::collect(root, &assets).unwrap();
        assert_eq!(
            paths(&files.archive),
            ["main.mmm", "samples.md", "src/util.mmm"]
        );
        assert_eq!(
            paths(&files.assets),
            ["cover.png", "samples/deep/snare.wav", "samples/kick.wav"]
        );
        assert!(matches!(
            PackageFiles::collect(root, &["build".to_string()]),
            Err(ArchiveError::MissingAsset(_))
        ));
    }

    #[test]
    fn equal_files_give_equal_archives() {
        let pack = |delay_name: &str| {
            let directory = tempfile::tempdir().unwrap();
            write(directory.path(), delay_name, "x");
            write(directory.path(), "main.mmm", "fn dsp(){ 0.0 }");
            let time = fs::FileTimes::new().set_modified(
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(delay_name.len() as u64),
            );
            File::options()
                .write(true)
                .open(directory.path().join("main.mmm"))
                .unwrap()
                .set_times(time)
                .unwrap();
            fs::remove_file(directory.path().join(delay_name)).unwrap();
            let files = PackageFiles::collect(directory.path(), &[]).unwrap();
            fs::read(files.pack().unwrap()).unwrap()
        };
        assert_eq!(pack("a"), pack("longer"));
    }

    #[test]
    fn private_keys_are_rejected() {
        let directory = tempfile::tempdir().unwrap();
        write(
            directory.path(),
            "author",
            "-----BEGIN OPENSSH PRIVATE KEY-----\n",
        );
        assert!(matches!(
            PackageFiles::collect(directory.path(), &[]),
            Err(ArchiveError::PrivateKey(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn links_are_rejected() {
        let directory = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/etc/passwd", directory.path().join("notes")).unwrap();
        assert!(matches!(
            PackageFiles::collect(directory.path(), &[]),
            Err(ArchiveError::NotRegular(_))
        ));
    }
}
