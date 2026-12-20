//! The standard library has no handle-relative opens on Windows, so here the
//! path is resolved to its final name, used in that form, and resolved again
//! after opening; nothing is read or changed if the two differ. A dangling
//! link is refused, because where it leads cannot be verified.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use super::{Access, Entry, Kind, Last, Modes};
use crate::winpath::{plain, same_or_below};

const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// The final name of a file or directory, compared without case.
#[derive(Clone, Debug)]
pub struct FileId(PathBuf);

impl PartialEq for FileId {
    fn eq(&self, other: &Self) -> bool {
        same_or_below(&self.0, &other.0) && same_or_below(&other.0, &self.0)
    }
}

pub struct Located {
    /// The path with every link resolved, without the `\\?\` prefix.
    pub real: PathBuf,
    pub kind: Kind,
    /// The same, in the form the system does not interpret any further.
    exact: PathBuf,
    missing: Vec<OsString>,
    pub under_file: bool,
}

fn kind_of(md: &fs::Metadata) -> Kind {
    if md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        Kind::Link
    } else if md.is_dir() {
        Kind::Dir
    } else if md.is_file() {
        Kind::File
    } else {
        Kind::Other
    }
}

fn refused(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, why.to_string())
}

/// Follows `path`, which must be absolute. An error means it could not be
/// verified, and the caller must refuse it.
pub fn locate(path: &Path, last: Last) -> io::Result<Located> {
    if !path.is_absolute() {
        return Err(refused("not an absolute path"));
    }
    let mut missing: Vec<OsString> = Vec::new();
    let mut at = path.to_path_buf();
    loop {
        match fs::symlink_metadata(&at) {
            Ok(md) if missing.is_empty() && last == Last::Keep && kind_of(&md) == Kind::Link => {
                let (Some(dir), Some(name)) = (at.parent(), at.file_name()) else {
                    return Err(refused("invalid path"));
                };
                let exact = fs::canonicalize(dir)?.join(name);
                return Ok(Located {
                    real: plain(&exact),
                    kind: Kind::Link,
                    exact,
                    missing,
                    under_file: false,
                });
            }
            Ok(_) => break,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) if e.kind() == io::ErrorKind::NotADirectory => {}
            Err(e) => return Err(e),
        }
        let (Some(dir), Some(name)) = (at.parent(), at.file_name()) else {
            return Err(refused("no such drive"));
        };
        missing.push(name.to_os_string());
        at = dir.to_path_buf();
    }
    missing.reverse();
    // Fails for a dangling link, which is what we want.
    let base = fs::canonicalize(&at)?;
    let found = kind_of(&fs::symlink_metadata(&base)?);
    let mut exact = base;
    exact.extend(&missing);
    let kind = if missing.is_empty() {
        found
    } else {
        Kind::Missing
    };
    let under_file = !missing.is_empty() && found != Kind::Dir;
    Ok(Located {
        real: plain(&exact),
        kind,
        exact,
        missing,
        under_file,
    })
}

fn check_unmoved(exact: &Path) -> io::Result<()> {
    let now = plain(&fs::canonicalize(exact)?);
    let then = plain(exact);
    if same_or_below(&now, &then) && same_or_below(&then, &now) {
        return Ok(());
    }
    Err(io::Error::other(
        "the path changed while it was being checked",
    ))
}

fn open_exact(exact: &Path, access: Access, create: bool) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.read(access != Access::Write)
        .write(access != Access::Read)
        .create_new(create);
    o.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    let f = o.open(exact)?;
    if kind_of(&f.metadata()?) != Kind::File {
        return Err(refused("not a regular file"));
    }
    check_unmoved(exact)?;
    Ok(f)
}

impl Located {
    pub fn id(&self) -> Option<FileId> {
        (self.kind != Kind::Missing).then(|| FileId(self.real.clone()))
    }

    pub fn is_within(&self, id: &FileId) -> bool {
        same_or_below(&id.0, &self.real)
    }

    pub fn missing(&self) -> usize {
        self.missing.len()
    }

    pub fn open(&self, access: Access) -> io::Result<File> {
        match self.kind {
            Kind::File => open_exact(&self.exact, access, false),
            Kind::Missing => Err(io::ErrorKind::NotFound.into()),
            Kind::Dir => Err(io::ErrorKind::IsADirectory.into()),
            _ => Err(refused("not a regular file")),
        }
    }

    pub fn create(&self, _modes: Modes, access: Access) -> io::Result<File> {
        if self.kind != Kind::Missing || self.under_file {
            return Err(refused("cannot create the file here"));
        }
        let mut dir = self.exact.clone();
        for _ in 0..self.missing.len() {
            dir.pop();
        }
        let parents = self.missing.split_last().map_or(&[][..], |(_, d)| d);
        for d in parents {
            dir.push(d);
            match fs::create_dir(&dir) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => check_unmoved(&dir)?,
            }
        }
        open_exact(&self.exact, access, true)
    }

    pub fn remove(&self) -> io::Result<()> {
        let is_dir = fs::symlink_metadata(&self.exact)?.is_dir();
        if is_dir {
            fs::remove_dir(&self.exact)
        } else {
            fs::remove_file(&self.exact)
        }
    }

    pub fn dir(&self) -> io::Result<Dir> {
        if self.kind != Kind::Dir {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        Ok(Dir {
            exact: self.exact.clone(),
        })
    }
}

pub struct Dir {
    exact: PathBuf,
}

impl Dir {
    pub fn id_of(&self, name: &OsStr) -> Option<FileId> {
        Some(FileId(plain(&self.exact.join(name))))
    }

    pub fn child(&self, name: &OsStr) -> io::Result<Dir> {
        let exact = self.exact.join(name);
        if kind_of(&fs::symlink_metadata(&exact)?) != Kind::Dir {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        check_unmoved(&exact)?;
        Ok(Dir { exact })
    }

    pub fn open_file(&self, name: &OsStr) -> io::Result<File> {
        open_exact(&self.exact.join(name), Access::Read, false)
    }

    pub fn entries(&self) -> io::Result<Vec<Entry>> {
        let mut out = Vec::new();
        for e in fs::read_dir(&self.exact)? {
            let e = e?;
            let Ok(md) = e.metadata() else { continue };
            out.push(Entry {
                name: e.file_name(),
                kind: kind_of(&md),
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }
}
