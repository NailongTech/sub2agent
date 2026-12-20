use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};

use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;

use super::{Access, Entry, Kind, Last, MAX_LINKS, Modes};

/// Names one file or directory, whatever path leads to it: other spellings
/// on a case-insensitive disk, hard links, bind mounts and macOS firmlinks
/// all give the same one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileId {
    dev: u64,
    ino: u64,
}

impl FileId {
    // The widths of these fields differ between systems.
    #[allow(clippy::unnecessary_cast)]
    fn of(st: &fs::Stat) -> Self {
        FileId {
            dev: st.st_dev as u64,
            ino: st.st_ino as u64,
        }
    }
}

/// Only used as the start of lookups: on Linux it needs no read permission.
#[cfg(target_os = "linux")]
const DIR_HANDLE: OFlags = OFlags::PATH;
#[cfg(not(target_os = "linux"))]
const DIR_HANDLE: OFlags = OFlags::RDONLY;

fn open_dir_at(parent: impl AsFd, name: &OsStr, how: OFlags) -> io::Result<OwnedFd> {
    let flags = how | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(fs::openat(parent, name, flags, Mode::empty())?)
}

struct Level {
    fd: OwnedFd,
    id: FileId,
    name: OsString,
}

impl Level {
    fn new(fd: OwnedFd, name: OsString) -> io::Result<Self> {
        let id = FileId::of(&fs::fstat(&fd)?);
        Ok(Level { fd, id, name })
    }
}

/// Where a path really leads.
pub struct Located {
    /// The path with every link resolved.
    pub real: PathBuf,
    pub kind: Kind,
    id: Option<FileId>,
    /// The directories from `/` down to the place, itself included when it
    /// is one.
    levels: Vec<Level>,
    /// What is below the last of `levels`: one name, or several when parent
    /// directories are missing too.
    rest: Vec<OsString>,
    /// A component that should be a directory is a file.
    pub under_file: bool,
    /// The missing part is named by a link, not by the path itself.
    dangling: bool,
}

fn parts(p: &Path) -> Vec<OsString> {
    let mut v: Vec<OsString> = p
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_os_string()),
            Component::ParentDir => Some("..".into()),
            _ => None,
        })
        .collect();
    v.reverse();
    v
}

/// Follows `path`, which must be absolute. An error means it could not be
/// verified, and the caller must refuse it.
pub fn locate(path: &Path, last: Last) -> io::Result<Located> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not an absolute path",
        ));
    }
    if path.as_os_str().as_bytes().contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid argument",
        ));
    }
    let root = fs::open(
        "/",
        DIR_HANDLE | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let mut levels = vec![Level::new(root, OsString::new())?];
    let mut todo = parts(path);
    let mut links = 0;
    // How many of the components in `todo` are from the path itself; what
    // links add is put on top of them.
    let mut own = todo.len();
    let done = |levels: Vec<Level>, kind, id, rest: Vec<OsString>, under_file| {
        let mut real = PathBuf::from("/");
        real.extend(levels.iter().skip(1).map(|l| &l.name));
        real.extend(&rest);
        Ok(Located {
            real,
            kind,
            id,
            levels,
            rest,
            under_file,
            dangling: false,
        })
    };
    while let Some(name) = todo.pop() {
        let from_link = todo.len() >= own;
        own = own.min(todo.len());
        if name == ".." {
            // The parent of where we really are, as the system does it.
            if levels.len() > 1 {
                levels.pop();
            }
            continue;
        }
        let Some(top) = levels.last() else {
            return Err(Errno::NOENT.into());
        };
        let st = match fs::statat(&top.fd, &name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) => st,
            Err(Errno::NOENT) => {
                if todo.iter().any(|c| c == "..") {
                    return Err(Errno::NOENT.into());
                }
                todo.push(name);
                todo.reverse();
                return done(levels, Kind::Missing, None, todo, false).map(|l| Located {
                    dangling: from_link,
                    ..l
                });
            }
            Err(e) => return Err(e.into()),
        };
        match FileType::from_raw_mode(st.st_mode) {
            FileType::Symlink if todo.is_empty() && last == Last::Keep => {
                return done(levels, Kind::Link, Some(FileId::of(&st)), vec![name], false);
            }
            FileType::Symlink => {
                links += 1;
                if links > MAX_LINKS {
                    return Err(Errno::LOOP.into());
                }
                // The text is followed, never the link itself, so a /proc
                // link cannot lead to one of this process's open files.
                let target = fs::readlinkat(&top.fd, &name, Vec::new())?.into_bytes();
                let target = PathBuf::from(OsString::from_vec(target));
                if target.as_os_str().is_empty() {
                    return Err(Errno::NOENT.into());
                }
                if target.is_absolute() {
                    levels.truncate(1);
                }
                todo.extend(parts(&target));
            }
            FileType::Directory => {
                let fd = open_dir_at(&top.fd, &name, DIR_HANDLE)?;
                levels.push(Level::new(fd, name)?);
            }
            ft => {
                let id = Some(FileId::of(&st));
                if !todo.is_empty() {
                    todo.push(name);
                    todo.reverse();
                    return done(levels, Kind::Missing, None, todo, true);
                }
                let kind = if ft == FileType::RegularFile {
                    Kind::File
                } else {
                    Kind::Other
                };
                return done(levels, kind, id, vec![name], false);
            }
        }
    }
    let id = levels.last().map(|l| l.id);
    done(levels, Kind::Dir, id, Vec::new(), false)
}

impl Located {
    pub fn id(&self) -> Option<FileId> {
        self.id
    }

    /// Whether the place is `id` or anywhere below it.
    pub fn is_within(&self, id: &FileId) -> bool {
        self.id == Some(*id) || self.levels.iter().any(|l| l.id == *id)
    }

    /// How many components at the end of the path are not there.
    pub fn missing(&self) -> usize {
        if self.kind == Kind::Missing {
            self.rest.len()
        } else {
            0
        }
    }

    fn top(&self) -> io::Result<&OwnedFd> {
        self.levels
            .last()
            .map(|l| &l.fd)
            .ok_or_else(|| Errno::NOENT.into())
    }

    /// Opens the file that was checked; an error if it is something else now.
    pub fn open(&self, access: Access) -> io::Result<File> {
        let Some(name) = self.rest.first().filter(|_| self.kind == Kind::File) else {
            return Err(match self.kind {
                Kind::Missing if self.under_file => Errno::NOTDIR,
                Kind::Missing => Errno::NOENT,
                Kind::Dir => Errno::ISDIR,
                Kind::Link => Errno::LOOP,
                _ => return Err(not_regular()),
            }
            .into());
        };
        open_file_at(self.top()?, name, access, self.id)
    }

    /// Creates the missing file and its missing parents.
    pub fn create(&self, modes: Modes, access: Access) -> io::Result<File> {
        if self.kind != Kind::Missing || self.under_file {
            return Err(if self.under_file {
                Errno::NOTDIR
            } else {
                Errno::EXIST
            }
            .into());
        }
        let Some((name, dirs)) = self.rest.split_last() else {
            return Err(Errno::NOENT.into());
        };
        if self.dangling && !dirs.is_empty() {
            // Folders at a place that only the link names.
            return Err(Errno::NOENT.into());
        }
        let mut made: Option<OwnedFd> = None;
        for d in dirs {
            let at = match &made {
                Some(fd) => fd,
                None => self.top()?,
            };
            match fs::mkdirat(at, d, Mode::from_raw_mode(modes.dir as _)) {
                Ok(()) | Err(Errno::EXIST) => {}
                Err(e) => return Err(e.into()),
            }
            made = Some(open_dir_at(at, d, DIR_HANDLE)?);
        }
        let at = match &made {
            Some(fd) => fd,
            None => self.top()?,
        };
        let flags = flags(access) | OFlags::CREATE | OFlags::EXCL;
        Ok(File::from(fs::openat(
            at,
            name,
            flags,
            Mode::from_raw_mode(modes.file as _),
        )?))
    }

    /// Removes the entry itself: a file, a link, or an empty directory.
    pub fn remove(&self) -> io::Result<()> {
        if self.kind == Kind::Dir {
            let [.., parent, dir] = self.levels.as_slice() else {
                return Err(Errno::BUSY.into());
            };
            return Ok(fs::unlinkat(&parent.fd, &dir.name, AtFlags::REMOVEDIR)?);
        }
        let Some(name) = self.rest.first().filter(|_| self.kind != Kind::Missing) else {
            return Err(Errno::NOENT.into());
        };
        Ok(fs::unlinkat(self.top()?, name, AtFlags::empty())?)
    }

    pub fn dir(&self) -> io::Result<Dir> {
        if self.kind != Kind::Dir {
            return Err(Errno::NOTDIR.into());
        }
        Ok(Dir {
            fd: open_dir_at(self.top()?, OsStr::new("."), OFlags::RDONLY)?,
        })
    }
}

fn not_regular() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "not a regular file")
}

fn flags(access: Access) -> OFlags {
    let how = match access {
        Access::Read => OFlags::RDONLY,
        Access::Write => OFlags::WRONLY,
        Access::ReadWrite => OFlags::RDWR,
    };
    // NONBLOCK: opening must not hang if a pipe took the file's place.
    how | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC
}

fn open_file_at(
    dir: &OwnedFd,
    name: &OsStr,
    access: Access,
    id: Option<FileId>,
) -> io::Result<File> {
    let fd = fs::openat(dir, name, flags(access), Mode::empty())?;
    let st = fs::fstat(&fd)?;
    if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile {
        return Err(not_regular());
    }
    if id.is_some_and(|id| id != FileId::of(&st)) {
        return Err(io::Error::other(
            "the file changed while it was being checked",
        ));
    }
    Ok(File::from(fd))
}

/// A directory opened for reading its entries.
pub struct Dir {
    fd: OwnedFd,
}

impl Dir {
    /// The identity of an entry, links not followed.
    pub fn id_of(&self, name: &OsStr) -> Option<FileId> {
        fs::statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW)
            .ok()
            .map(|st| FileId::of(&st))
    }

    pub fn child(&self, name: &OsStr) -> io::Result<Dir> {
        Ok(Dir {
            fd: open_dir_at(&self.fd, name, OFlags::RDONLY)?,
        })
    }

    pub fn open_file(&self, name: &OsStr) -> io::Result<File> {
        open_file_at(&self.fd, name, Access::Read, None)
    }

    /// The entries in name order.
    pub fn entries(&self) -> io::Result<Vec<Entry>> {
        let mut out = Vec::new();
        for e in fs::Dir::read_from(&self.fd)? {
            let e = e?;
            let name = OsStr::from_bytes(e.file_name().to_bytes());
            if name == "." || name == ".." {
                continue;
            }
            let mut ft = e.file_type();
            if ft == FileType::Unknown {
                let Ok(st) = fs::statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW) else {
                    continue;
                };
                ft = FileType::from_raw_mode(st.st_mode);
            }
            let kind = match ft {
                FileType::RegularFile => Kind::File,
                FileType::Directory => Kind::Dir,
                FileType::Symlink => Kind::Link,
                _ => Kind::Other,
            };
            out.push(Entry {
                name: name.to_os_string(),
                kind,
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }
}
