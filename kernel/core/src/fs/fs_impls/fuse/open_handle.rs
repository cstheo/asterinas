// SPDX-License-Identifier: MPL-2.0

//! Server-issued FUSE open handles of FUSE file systems.

use aster_fuse::{FuseFileHandle, FuseNodeId, FuseOpenFlags, ops::release::ReleaseOptions};

use super::{fs::FuseFs, transport::FuseTransport};
use crate::{
    fs::file::{AccessMode, StatusFlags},
    prelude::*,
    thread::work_queue::{self, WorkPriority},
};

/// A server-issued FUSE open handle.
///
/// This object owns `fh` returned by `FUSE_OPEN` or `FUSE_OPENDIR`.
pub(super) struct FuseOpenHandle<T: FuseTransport> {
    fh: FuseFileHandle,
    nodeid: FuseNodeId,
    access_mode: AccessMode,
    status_flags: StatusFlags,
    open_flags: FuseOpenFlags,
    fs: Weak<FuseFs<T>>,
    release_options: ReleaseOptions,
}

impl<T: FuseTransport> FuseOpenHandle<T> {
    pub(super) fn new(
        fh: FuseFileHandle,
        nodeid: FuseNodeId,
        access_mode: AccessMode,
        status_flags: StatusFlags,
        open_flags: FuseOpenFlags,
        fs: Weak<FuseFs<T>>,
        release_options: ReleaseOptions,
    ) -> Arc<Self> {
        Arc::new(Self {
            fh,
            nodeid,
            access_mode,
            status_flags,
            open_flags,
            fs,
            release_options,
        })
    }

    /// Returns the FUSE file handle (`fh`) issued by the server.
    pub(super) fn fh(&self) -> FuseFileHandle {
        self.fh
    }

    /// Returns the composite file flags (access mode | status flags).
    pub(super) fn file_flags(&self) -> u32 {
        self.access_mode as u32 | self.status_flags.bits()
    }

    /// Returns the access mode.
    pub(super) fn access_mode(&self) -> AccessMode {
        self.access_mode
    }

    /// Returns the `FUSE_OPEN` reply flags.
    pub(super) fn open_flags(&self) -> FuseOpenFlags {
        self.open_flags
    }
}

impl<T: FuseTransport> Drop for FuseOpenHandle<T> {
    fn drop(&mut self) {
        let fs = self.fs.clone();
        let nodeid = self.nodeid;
        let fh = self.fh;
        // FIXME: `FUSE_RELEASE` should use the current status flags from the
        // owning file description. `FuseOpenHandle` can outlive that
        // context, so release currently uses the flags captured at open time.
        let file_flags = self.file_flags();
        let release_options = self.release_options;

        work_queue::submit_work_func(
            move || {
                // If the filesystem has been unmounted, the release operation is skipped.
                // Reference: <https://github.com/libfuse/libfuse/blob/master/include/fuse_lowlevel.h#L664>.
                let Some(fs) = fs.upgrade() else {
                    return;
                };

                if let Err(err) = fs
                    .session()
                    .release(nodeid, fh, file_flags, release_options)
                {
                    warn!("FUSE release failed for inode {:?}: {:?}", nodeid, err);
                }
            },
            WorkPriority::Normal,
        );
    }
}

/// Open handles that have been opened on a FUSE inode.
pub(super) struct OpenHandles<T: FuseTransport> {
    handles: Mutex<Vec<Weak<FuseOpenHandle<T>>>>,
}

impl<T: FuseTransport> OpenHandles<T> {
    pub(super) fn new() -> Self {
        Self {
            handles: Mutex::new(Vec::new()),
        }
    }

    /// Registers a handle, pruning dead weak references first.
    pub(super) fn insert(&self, handle: &Arc<FuseOpenHandle<T>>) {
        let mut handles = self.handles.lock();

        handles.retain(|h| h.strong_count() > 0);
        handles.push(Arc::downgrade(handle));
    }

    /// Finds a readable handle, if any.
    pub(super) fn find_readable_handle(&self) -> Option<Arc<FuseOpenHandle<T>>> {
        self.find_handle(AccessMode::is_readable)
    }

    /// Finds a writable handle, if any.
    pub(super) fn find_writable_handle(&self) -> Option<Arc<FuseOpenHandle<T>>> {
        self.find_handle(AccessMode::is_writable)
    }

    fn find_handle(
        &self,
        accepts_fn: impl Fn(&AccessMode) -> bool,
    ) -> Option<Arc<FuseOpenHandle<T>>> {
        let mut handles = self.handles.lock();
        let mut found = None;

        // TODO: Replace this scan-and-fallback scheme with a more direct way
        // to serve inode/page-cache I/O without probing the live open-handle set.
        // Prefer recently inserted handles, which are more likely to have
        // required properties and be valid.
        handles.retain(|handle| {
            let Some(open_handle) = handle.upgrade() else {
                return false;
            };

            if accepts_fn(&open_handle.access_mode) {
                found = Some(open_handle);
            }

            true
        });

        found
    }
}
