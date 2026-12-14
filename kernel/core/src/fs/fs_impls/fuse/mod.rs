// SPDX-License-Identifier: MPL-2.0

//! FUSE file systems.
//!
//! The FUSE client translates VFS operations into FUSE requests and keeps the
//! inode, attribute and page caches. It is generic over a
//! [`FuseTransport`](transport::FuseTransport), which delivers the requests
//! to the server:
//!
//! - `virtiofs` sends them to the host through a virtio-fs device.
//! - `fuse` sends them to a process that reads `/dev/fuse`.

mod dev;
mod dir;
mod file;
mod fs;
mod inode;
mod open_handle;
mod session;
mod transport;
mod virtiofs;

use core::time::Duration;

use aster_fuse::FuseError;

pub(crate) use self::dev::FuseDevFile;
use crate::{
    errno,
    prelude::{Errno, Error},
    time::{Clock, clocks::MonotonicCoarseClock},
};

pub(super) fn init() {
    crate::fs::vfs::registry::register(&virtiofs::VIRTIOFS_TYPE).unwrap();
    crate::fs::vfs::registry::register(&dev::FuseFsType).unwrap();
}

impl From<FuseError> for Error {
    #[track_caller]
    fn from(error: FuseError) -> Self {
        match error {
            FuseError::ResourceAlloc(error) => Error::from(error),
            FuseError::MalformedResponse => {
                errno!(EIO, "malformed FUSE response")
            }
            FuseError::PageFault => errno!(EFAULT, "page fault in FUSE"),
            FuseError::RemoteError(code) => {
                let errno = code
                    .checked_neg()
                    .and_then(|code| Errno::try_from(code).ok())
                    .unwrap_or(Errno::EIO);
                // The filesystem request failed.
                Error::new(errno)
            }
            FuseError::BufferTooSmall | FuseError::LengthOverflow => {
                errno!(EIO, "FUSE protocol encoding error")
            }
        }
    }
}

/// Computes the absolute monotonic deadline when a FUSE cache entry expires.
fn valid_until(secs: u64, nsecs: u32) -> Duration {
    let extra_secs = (nsecs / 1_000_000_000) as u64;
    let nanos = (nsecs % 1_000_000_000) as u64;
    let valid_duration = Duration::from_secs(secs.saturating_add(extra_secs))
        .saturating_add(Duration::from_nanos(nanos));

    MonotonicCoarseClock::get()
        .read_time()
        .saturating_add(valid_duration)
}
