// SPDX-License-Identifier: MPL-2.0

//! Open directory handles of FUSE file systems.

use aster_fuse::{FsyncFlags, FuseOpenFlags};

use super::{inode::FuseInode, open_handle::FuseOpenHandle, transport::FuseTransport};
use crate::{
    events::IoEvents,
    fs::{
        file::{PerOpenFileOps, StatusFlags, SyncMode},
        utils::DirentVisitor,
        vfs::inode::{FileOps, Inode},
    },
    prelude::*,
    process::signal::{PollHandle, Pollable},
};

/// A per-open directory object backed by a FUSE open handle.
///
/// Readdir and release requests carry this handle.
pub(super) struct FuseDir<T: FuseTransport> {
    inode: Arc<FuseInode<T>>,
    open_handle: Arc<FuseOpenHandle<T>>,
}

impl<T: FuseTransport> FuseDir<T> {
    pub(super) fn new(inode: Arc<FuseInode<T>>, open_handle: Arc<FuseOpenHandle<T>>) -> Self {
        Self { inode, open_handle }
    }
}

impl<T: FuseTransport> Pollable for FuseDir<T> {
    fn poll(&self, mask: IoEvents, _poller: Option<&mut PollHandle>) -> IoEvents {
        let events = IoEvents::IN | IoEvents::OUT;
        events & mask
    }
}

impl<T: FuseTransport> FileOps for FuseDir<T> {
    fn read_at(
        &self,
        _offset: usize,
        _writer: &mut VmWriter,
        _status_flags: StatusFlags,
    ) -> Result<usize> {
        Err(errno!(EISDIR, "the inode is a directory"))
    }

    fn write_at(
        &self,
        _offset: usize,
        _reader: &mut VmReader,
        _status_flags: StatusFlags,
    ) -> Result<usize> {
        Err(errno!(EISDIR, "the inode is a directory"))
    }

    fn readdir_at(&self, offset: usize, visitor: &mut dyn DirentVisitor) -> Result<usize> {
        // FIXME: `readdir_at` should pass current status flags to the
        // server, while `FileOps` interface currently does not expose them,
        // so `FUSE_READDIR` uses the flags captured at open time.
        self.inode.readdir(
            self.open_handle.fh(),
            offset,
            self.open_handle.file_flags(),
            visitor,
        )
    }
}

impl<T: FuseTransport> PerOpenFileOps for FuseDir<T> {
    fn check_seekable(&self) -> Result<()> {
        if self
            .open_handle
            .open_flags()
            .intersects(FuseOpenFlags::FOPEN_STREAM | FuseOpenFlags::FOPEN_NONSEEKABLE)
        {
            return Err(errno!(ESPIPE, "the directory is not seekable"));
        }

        Ok(())
    }

    fn is_offset_aware(&self) -> bool {
        true
    }

    fn sync(&self, mode: SyncMode) -> Result<()> {
        self.inode.sync(mode)?;

        let fsync_flags = match mode {
            SyncMode::Data => FsyncFlags::FDATASYNC,
            SyncMode::Full => FsyncFlags::empty(),
        };

        self.inode.fs_ref().session().fsyncdir(
            self.inode.nodeid(),
            self.open_handle.fh(),
            fsync_flags,
        )?;

        Ok(())
    }
}
