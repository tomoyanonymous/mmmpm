//! Selecting the files of a package and packing them

use crate::error::{FileError, FileOperation};
use crate::project::PACKAGES_DIR;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use ignore::WalkBuilder;
use mmmpm_common::path::{validate_package_path, validate_package_paths, PackagePathError};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use tar::{Archive, Builder, EntryType, Header};
use tempfile::NamedTempFile;
use thiserror::Error;

/// Size limit of the unpacked files of an archive in bytes. Larger files have to be assets.
const MAX_UNPACKED_SIZE: u64 = 512 * 1024 * 1024;

/// Failure to pack or unpack a package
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
    #[error("The files of the package have more than {MAX_UNPACKED_SIZE} bytes without the assets. Large files such as recordings have to be assets")]
    TooLarge,
    #[error("Failed to read the archive")]
    Read(#[source] io::Error),
    #[error("The archive contains '{0}', which is not a regular file")]
    SpecialEntry(String),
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

    /// Leave out files that are published in another way.
    pub fn without(self, paths: &[&str]) -> Self {
        let keep = |files: Vec<PackageFile>| {
            files
                .into_iter()
                .filter(|file| !paths.contains(&file.path.as_str()))
                .collect()
        };
        Self {
            archive: keep(self.archive),
            assets: keep(self.assets),
        }
    }

    /// Pack the archive into a temporary file.
    ///
    /// Equal files give equal archives, because times and owners are left out.
    pub fn pack(&self) -> Result<NamedTempFile, ArchiveError> {
        let size = self.archive.iter().try_fold(0, |total: u64, file| {
            let metadata = fs::metadata(&file.source)
                .map_err(FileError::at(FileOperation::Read, &file.source))?;
            Ok::<_, ArchiveError>(total.saturating_add(metadata.len()))
        })?;
        if size > MAX_UNPACKED_SIZE {
            return Err(ArchiveError::TooLarge);
        }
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

/// Unpack an archive into an empty directory, and return the paths of its files.
///
/// Only regular files with valid paths are written, so nothing gets outside of `directory`.
pub fn unpack(archive: &Path, directory: &Path) -> Result<Vec<String>, ArchiveError> {
    let file = File::open(archive).map_err(FileError::at(FileOperation::Read, archive))?;
    // A small archive can expand to a huge amount of data, also in its headers.
    let content = GzDecoder::new(file).take(2 * MAX_UNPACKED_SIZE);
    let mut archive = Archive::new(content);
    let entries = archive.entries().map_err(ArchiveError::Read)?;
    let mut total = 0u64;
    let unpacked = entries.map(|entry| {
        let mut entry = entry.map_err(ArchiveError::Read)?;
        let path = String::from_utf8(entry.path_bytes().into_owned()).map_err(|error| {
            let lossy = String::from_utf8_lossy(error.as_bytes()).into_owned();
            ArchiveError::NotUnicode(lossy.into())
        })?;
        if entry.header().entry_type() != EntryType::Regular {
            return Err(ArchiveError::SpecialEntry(path));
        }
        validate_package_path(&path)?;
        let target = directory.join(&path);
        total = total.saturating_add(entry.size());
        if total > MAX_UNPACKED_SIZE {
            return Err(ArchiveError::TooLarge);
        }
        let written = |entry: &mut dyn Read| {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            // Fails if the file exists, for example because the path occurs twice.
            io::copy(entry, &mut File::create_new(&target)?)
        };
        written(&mut entry).map_err(FileError::at(FileOperation::Write, &target))?;
        Ok(path)
    });
    let paths = unpacked.collect::<Result<Vec<_>, _>>()?;
    validate_package_paths(paths.iter().map(String::as_str))?;
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn packed_files_can_be_unpacked() {
        let directory = tempfile::tempdir().unwrap();
        let (source, target) = (directory.path().join("a"), directory.path().join("b"));
        let long = format!("src/{}/雨.mmm", "deep/".repeat(40).trim_end_matches('/'));
        write(&source, "main.mmm", "fn dsp(){ 0.0 }");
        write(&source, &long, "rain");
        let packed = PackageFiles::collect(&source, &[]).unwrap().pack().unwrap();
        let paths = unpack(packed.path(), &target).unwrap();
        assert_eq!(paths, ["main.mmm", &long]);
        assert_eq!(fs::read_to_string(target.join(&long)).unwrap(), "rain");
    }

    #[test]
    fn too_large_file_is_not_written() {
        let archive = NamedTempFile::new().unwrap();
        let mut header = Header::new_gnu();
        header.set_path("large").unwrap();
        header.set_size(MAX_UNPACKED_SIZE + 1);
        header.set_cksum();
        // Only the header is there, because the declared size decides.
        let mut encoder = GzEncoder::new(&archive, Compression::fast());
        io::Write::write_all(&mut encoder, header.as_bytes()).unwrap();
        encoder.finish().unwrap();
        let target = tempfile::tempdir().unwrap();
        assert!(matches!(
            unpack(archive.path(), target.path()),
            Err(ArchiveError::TooLarge)
        ));
        assert!(!target.path().join("large").exists());
    }

    /// Archive with entries that `pack` never writes.
    fn hostile_archive(entries: &[(&[u8], EntryType)]) -> NamedTempFile {
        let file = NamedTempFile::new().unwrap();
        let mut builder = Builder::new(GzEncoder::new(&file, Compression::fast()));
        entries.iter().for_each(|(path, kind)| {
            let mut header = Header::new_gnu();
            // `set_path` would refuse these paths.
            header.as_old_mut().name[..path.len()].copy_from_slice(path);
            header.set_entry_type(*kind);
            header.set_size(1);
            header.set_cksum();
            builder.append(&header, &b"x"[..]).unwrap();
        });
        builder.into_inner().unwrap().finish().unwrap();
        file
    }

    #[test]
    fn hostile_archives_are_rejected() {
        let regular = EntryType::Regular;
        let unpack = |entries: &[(&[u8], EntryType)]| {
            let directory = tempfile::tempdir().unwrap();
            let target = directory.path().join("package");
            let result = unpack(hostile_archive(entries).path(), &target);
            assert!(!directory.path().join("evil").exists());
            result.unwrap_err()
        };
        assert!(matches!(
            unpack(&[(b"../evil", regular)]),
            ArchiveError::Path(PackagePathError::NotInside(_))
        ));
        assert!(matches!(
            unpack(&[(b"/tmp/evil", regular)]),
            ArchiveError::Path(PackagePathError::NotInside(_))
        ));
        assert!(matches!(
            unpack(&[(b"link", EntryType::Symlink)]),
            ArchiveError::SpecialEntry(_)
        ));
        assert!(matches!(
            unpack(&[(b"a", regular), (b"a", regular)]),
            ArchiveError::File(_)
        ));
        assert!(matches!(
            unpack(&[(b"\xff", regular)]),
            ArchiveError::NotUnicode(_)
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
