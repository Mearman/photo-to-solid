//! The operating-system calls that the standard library does not offer.

use std::fs::File;
use std::io;
use std::path::Path;

use artefact_store::probe::Refusal;

/// The name of the call with which [`File::sync_all`] hands a file to the device here.
pub(crate) const FLUSH: &str = if cfg!(target_vendor = "apple") {
    "F_FULLFSYNC"
} else if cfg!(windows) {
    "FlushFileBuffers"
} else {
    "fsync"
};

/// The kind of storage that a path lies on, as far as it decides whether files there may be mapped (`A-132`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum StorageClass {
    /// A disk that is built in.
    Fixed,
    /// A disk that can be pulled out.
    Removable,
    /// A file system of another machine.
    Networked,
    /// The host does not say.
    Unknown,
}

/// The host's own error for a refusal that a recorder injects.
pub(crate) fn injected(refusal: Refusal) -> io::Error {
    #[cfg(unix)]
    let code = match refusal {
        Refusal::Full => libc::ENOSPC,
        Refusal::Permission => libc::EACCES,
        Refusal::Device => libc::EIO,
        Refusal::Unnamed => libc::ENOTRECOVERABLE,
        Refusal::Unsupported => libc::ENOTSUP,
    };
    #[cfg(windows)]
    let code = {
        use windows_sys::Win32::Foundation as win;
        let code = match refusal {
            Refusal::Full => win::ERROR_DISK_FULL,
            Refusal::Permission => win::ERROR_ACCESS_DENIED,
            Refusal::Device => win::ERROR_IO_DEVICE,
            Refusal::Unnamed => win::ERROR_UNIDENTIFIED_ERROR,
            Refusal::Unsupported => win::ERROR_NOT_SUPPORTED,
        };
        code.cast_signed()
    };
    io::Error::from_raw_os_error(code)
}

/// Whether an error means that the file system cannot do what was asked, and not that it failed to.
pub(crate) fn is_unsupported(error: &io::Error) -> bool {
    if error.kind() == io::ErrorKind::Unsupported {
        return true;
    }
    #[cfg(unix)]
    let unsupported = matches!(
        error.raw_os_error(),
        Some(libc::ENOTSUP | libc::ENOSYS | libc::EINVAL)
    );
    #[cfg(windows)]
    let unsupported = {
        use windows_sys::Win32::Foundation::{ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED};
        let code = error.raw_os_error().map(i32::cast_unsigned);
        matches!(code, Some(ERROR_NOT_SUPPORTED | ERROR_INVALID_FUNCTION))
    };
    unsupported
}

#[cfg(unix)]
fn path_text(path: &Path) -> io::Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt as _;
    std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(io::Error::from)
}

#[cfg(unix)]
fn checked(result: libc::c_int) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// The bytes that the file system holding `path` can still give to this user.
#[cfg(unix)]
#[allow(unsafe_code)]
// The fields differ in width between the supported targets, so a conversion is needed on some and idle on others.
#[allow(clippy::useless_conversion, clippy::unnecessary_cast)]
pub(crate) fn free_space(path: &Path) -> io::Result<u64> {
    let path = path_text(path)?;
    // SAFETY: `statvfs` is plain numbers, for which all zeroes is a value.
    let mut found: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path` ends in a zero byte, and `found` is writable and as large as the call expects.
    checked(unsafe { libc::statvfs(path.as_ptr(), &raw mut found) })?;
    Ok((found.f_bavail as u64).saturating_mul(found.f_frsize as u64))
}

/// Gives a file `size` bytes of physical space without changing its length.
#[cfg(any(target_os = "linux", target_os = "android"))]
#[allow(unsafe_code)]
pub(crate) fn preallocate(file: &File, size: u64) -> io::Result<()> {
    use std::os::fd::AsRawFd as _;
    let size = libc::off64_t::try_from(size).map_err(io::Error::other)?;
    // SAFETY: the descriptor is open for as long as `file` is borrowed.
    checked(unsafe { libc::fallocate64(file.as_raw_fd(), libc::FALLOC_FL_KEEP_SIZE, 0, size) })
}

/// Gives a file `size` bytes of physical space without changing its length.
#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
pub(crate) fn preallocate(file: &File, size: u64) -> io::Result<()> {
    use std::os::fd::AsRawFd as _;
    let mut store = libc::fstore_t {
        fst_flags: libc::F_ALLOCATEALL,
        fst_posmode: libc::F_PEOFPOSMODE,
        fst_offset: 0,
        fst_length: libc::off_t::try_from(size).map_err(io::Error::other)?,
        fst_bytesalloc: 0,
    };
    // SAFETY: the descriptor is open for as long as `file` is borrowed, and `store` is the structure that this command reads and writes.
    let result = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PREALLOCATE, &raw mut store) };
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// The physical space of a file in bytes.
#[cfg(unix)]
pub(crate) fn allocated(file: &File) -> io::Result<u64> {
    use std::os::unix::fs::MetadataExt as _;
    /// The unit of `st_blocks`, whatever the file system's own block size is.
    const BLOCK: u64 = 512;
    Ok(file.metadata()?.blocks() * BLOCK)
}

/// Renames a file unless something has the new name.
#[cfg(any(target_os = "linux", target_os = "android"))]
#[allow(unsafe_code)]
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let (old, new) = (path_text(from)?, path_text(to)?);
    // SAFETY: both paths end in a zero byte and outlive the call, which takes exactly these five arguments.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            old.as_ptr(),
            libc::AT_FDCWD,
            new.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        rename_checked(from, to, io::Error::last_os_error())
    }
}

/// Renames a file unless something has the new name.
#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let (old, new) = (path_text(from)?, path_text(to)?);
    // SAFETY: both paths end in a zero byte and outlive the call.
    let result = unsafe { libc::renamex_np(old.as_ptr(), new.as_ptr(), libc::RENAME_EXCL) };
    if result == 0 {
        Ok(())
    } else {
        rename_checked(from, to, io::Error::last_os_error())
    }
}

/// Renames on a file system that cannot refuse a taken name by itself. Two writers of one blob then write equal bytes, and a manifest's writer holds the job's lock.
#[cfg(unix)]
fn rename_checked(from: &Path, to: &Path, refused: io::Error) -> io::Result<()> {
    if !is_unsupported(&refused) {
        return Err(refused);
    }
    if to.try_exists()? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    std::fs::rename(from, to)
}

/// Hands the entries of a folder to the device, so that a rename in it survives a loss of power.
#[cfg(unix)]
pub(crate) fn flush_folder(folder: &Path) -> io::Result<()> {
    File::open(folder)?.sync_all()
}

/// Whether nobody but the owner of the path can open it.
#[cfg(unix)]
pub(crate) fn is_private(path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::PermissionsExt as _;
    const OTHERS: u32 = 0o077;
    Ok(std::fs::metadata(path)?.permissions().mode() & OTHERS == 0)
}

/// The class of the storage under `path`.
#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
// The flags are signed constants of an unsigned field.
#[allow(clippy::cast_sign_loss)]
pub(crate) fn storage_class(path: &Path) -> io::Result<StorageClass> {
    /// `MNT_REMOVABLE` of `sys/mount.h`.
    const REMOVABLE: u32 = 0x0000_0200;
    let path = path_text(path)?;
    // SAFETY: `statfs` is plain numbers and byte arrays, for which all zeroes is a value.
    let mut found: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path` ends in a zero byte, and `found` is writable and as large as the call expects.
    checked(unsafe { libc::statfs(path.as_ptr(), &raw mut found) })?;
    Ok(if found.f_flags & libc::MNT_LOCAL as u32 == 0 {
        StorageClass::Networked
    } else if found.f_flags & REMOVABLE != 0 {
        StorageClass::Removable
    } else {
        StorageClass::Fixed
    })
}

/// The class of the storage under `path`.
#[cfg(any(target_os = "linux", target_os = "android"))]
#[allow(unsafe_code)]
// The field's type differs between the supported targets.
#[allow(clippy::unnecessary_cast)]
pub(crate) fn storage_class(path: &Path) -> io::Result<StorageClass> {
    use std::os::unix::fs::MetadataExt as _;
    /// The file systems that hold their files on this machine, by the magic numbers of `linux/magic.h`: ext, XFS, Btrfs, F2FS, tmpfs, overlay, and ZFS.
    const LOCAL: [u32; 7] = [
        0xEF53,
        0x5846_5342,
        0x9123_683E,
        0xF2F5_2010,
        0x0102_1994,
        0x794C_7630,
        0x2FC1_2FC1,
    ];
    /// NFS, SMB 1 and 2, CIFS, FUSE (through which most user-space network file systems are mounted), Ceph, AFS, Lustre, and 9P.
    const NETWORKED: [u32; 9] = [
        0x6969,
        0x517B,
        0xFE53_4D42,
        0xFF53_4D42,
        0x6573_5546,
        0x00C3_6400,
        0x5346_414F,
        0x0BD0_0BD0,
        0x0102_1997,
    ];
    let text = path_text(path)?;
    // SAFETY: `statfs` is plain numbers, for which all zeroes is a value.
    let mut found: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `text` ends in a zero byte, and `found` is writable and as large as the call expects.
    checked(unsafe { libc::statfs(text.as_ptr(), &raw mut found) })?;
    let magic = found.f_type as u32;
    if NETWORKED.contains(&magic) {
        return Ok(StorageClass::Networked);
    }
    if !LOCAL.contains(&magic) {
        return Ok(StorageClass::Unknown);
    }
    let device = std::fs::metadata(path)?.dev();
    let (major, minor) = (libc::major(device), libc::minor(device));
    // A partition's flag is in the folder of its disk. A file system without a disk of its own, such as tmpfs, has no entry.
    let entry = Path::new("/sys/dev/block").join(format!("{major}:{minor}"));
    for flag in [entry.join("removable"), entry.join("../removable")] {
        if let Ok(text) = std::fs::read_to_string(flag) {
            let removable = text.trim() == "1";
            return Ok(if removable {
                StorageClass::Removable
            } else {
                StorageClass::Fixed
            });
        }
    }
    Ok(StorageClass::Fixed)
}

#[cfg(windows)]
mod windows {
    use super::{File, Path, StorageClass, io};
    use std::os::windows::ffi::OsStrExt as _;
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem as fs;

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    fn checked(result: i32) -> io::Result<()> {
        if result == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    fn size_of<T>() -> u32 {
        // Each structure given here is a few dozen bytes.
        std::mem::size_of::<T>() as u32
    }

    #[allow(unsafe_code)]
    pub(crate) fn free_space(path: &Path) -> io::Result<u64> {
        // The call takes a folder only, and refuses the path of a file.
        let folder = path.parent().filter(|_| !path.is_dir()).unwrap_or(path);
        let path = wide(folder);
        let mut free = 0;
        let none = std::ptr::null_mut();
        // SAFETY: `path` ends in a zero, `free` is writable, and the call accepts null for the figures that are not wanted.
        checked(unsafe { fs::GetDiskFreeSpaceExW(path.as_ptr(), &raw mut free, none, none) })?;
        Ok(free)
    }

    #[allow(unsafe_code)]
    pub(crate) fn preallocate(file: &File, size: u64) -> io::Result<()> {
        let size = i64::try_from(size).map_err(io::Error::other)?;
        let info = fs::FILE_ALLOCATION_INFO {
            AllocationSize: size,
        };
        let length = size_of::<fs::FILE_ALLOCATION_INFO>();
        // SAFETY: the handle is open for as long as `file` is borrowed, and `info` is the structure of the class that is named, with its size.
        checked(unsafe {
            fs::SetFileInformationByHandle(
                file.as_raw_handle(),
                fs::FileAllocationInfo,
                (&raw const info).cast(),
                length,
            )
        })
    }

    #[allow(unsafe_code)]
    pub(crate) fn allocated(file: &File) -> io::Result<u64> {
        // SAFETY: the structure is plain numbers, for which all zeroes is a value.
        let mut info: fs::FILE_STANDARD_INFO = unsafe { std::mem::zeroed() };
        let length = size_of::<fs::FILE_STANDARD_INFO>();
        // SAFETY: the handle is open for as long as `file` is borrowed, and `info` is the structure of the class that is named, with its size.
        checked(unsafe {
            fs::GetFileInformationByHandleEx(
                file.as_raw_handle(),
                fs::FileStandardInfo,
                (&raw mut info).cast(),
                length,
            )
        })?;
        Ok(info.AllocationSize.cast_unsigned())
    }

    #[allow(unsafe_code)]
    pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
        let (from, to) = (wide(from), wide(to));
        // SAFETY: both paths end in a zero and outlive the call. Without the flag to replace, the call fails on a taken name.
        checked(unsafe { fs::MoveFileExW(from.as_ptr(), to.as_ptr(), fs::MOVEFILE_WRITE_THROUGH) })
    }

    #[allow(unsafe_code)]
    pub(crate) fn storage_class(path: &Path) -> io::Result<StorageClass> {
        const MOST: usize = 261;
        /// The values that `GetDriveTypeW` gives for these kinds.
        const REMOVABLE: u32 = 2;
        const FIXED: u32 = 3;
        const REMOTE: u32 = 4;
        let path = wide(path);
        let mut root = [0_u16; MOST];
        // SAFETY: `path` ends in a zero, and `root` is writable for the length that is given.
        checked(unsafe { fs::GetVolumePathNameW(path.as_ptr(), root.as_mut_ptr(), MOST as u32) })?;
        // SAFETY: `root` ends in a zero, which the call above has written.
        Ok(match unsafe { fs::GetDriveTypeW(root.as_ptr()) } {
            REMOVABLE => StorageClass::Removable,
            FIXED => StorageClass::Fixed,
            REMOTE => StorageClass::Networked,
            _ => StorageClass::Unknown,
        })
    }

    /// A rename with `MOVEFILE_WRITE_THROUGH` has reached the device when it returns.
    pub(crate) fn flush_folder(_: &Path) -> io::Result<()> {
        Ok(())
    }

    /// Whether the path lies in the profile of the current user, whose access list the system closes to other users.
    pub(crate) fn is_private(path: &Path) -> io::Result<bool> {
        let Some(profile) = std::env::var_os("USERPROFILE") else {
            return Ok(false);
        };
        let profile = std::fs::canonicalize(profile)?;
        Ok(std::fs::canonicalize(path)?.starts_with(profile))
    }
}

#[cfg(windows)]
pub(crate) use windows::{
    allocated, flush_folder, free_space, is_private, preallocate, rename_new, storage_class,
};

/// Maps a whole file for reading. The mapping is private and read-only.
#[allow(unsafe_code)]
pub(crate) fn map(file: &File) -> io::Result<memmap2::Mmap> {
    // SAFETY: a mapped slice is sound only while nobody changes the file. The store never writes to a published file, whose folder is closed to other users, and unlinks a file instead of truncating it. `A-132` accepts what another program of the same user can still do: a truncation ends the process that reads, and an overwrite is caught when the chunk is next opened.
    unsafe { memmap2::Mmap::map(file) }
}
