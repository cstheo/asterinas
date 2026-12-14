// SPDX-License-Identifier: MPL-2.0

//! The `virtiofs` file system type.
//!
//! A `virtiofs` mount is a FUSE file system whose server is the host,
//! reached through a virtio-fs device.

use aster_fuse::{FuseCompleteFn, FuseCompletion, FuseNodeId, FuseOperation, FuseResult};
use aster_virtio::device::filesystem::{
    device::{
        self, FileSystemDevice, MAX_READ_DATA_PAGES_PER_REQUEST, MAX_WRITE_DATA_PAGES_PER_REQUEST,
    },
    pool::{FuseDataBuf, FuseReplyBuf, FuseRequestBuf},
};
use ostd::mm::USegment;

use super::{
    fs::FuseFs,
    session::FuseSession,
    transport::{FuseDataBufs, FuseTransport, FuseWaiter},
};
use crate::{
    fs::vfs::{
        file_system::FileSystem,
        registry::{FsCache, FsCreationCtx, FsProperties, FsType},
    },
    prelude::*,
};

/// The `virtiofs` file system type.
pub(super) struct VirtioFsType {
    cache: FsCache<String>,
}

pub(super) static VIRTIOFS_TYPE: VirtioFsType = VirtioFsType {
    cache: FsCache::new(),
};

impl FsType for VirtioFsType {
    type Key = String;

    fn name(&self) -> &'static str {
        "virtiofs"
    }

    fn properties(&self) -> FsProperties {
        FsProperties::empty()
    }

    fn create(&self, fs_creation_ctx: &mut FsCreationCtx) -> Result<Arc<dyn FileSystem>> {
        let tag = fs_creation_ctx
            .source()
            .ok_or_else(|| errno!(EINVAL, "virtiofs source(tag) is required"))?
            .to_string();

        let device = device::find_device_by_tag(&tag)
            .ok_or_else(|| errno!(ENODEV, "virtiofs device is not found"))?;
        let session = FuseSession::new(device)
            .and_then(|session| session.wait_init().map(|()| session))
            .map_err(|_| errno!(EIO, "virtiofs FUSE_INIT failed"))?;

        Ok(FuseFs::new(self.name(), tag, session)? as Arc<dyn FileSystem>)
    }

    fn obtain_key_and_cache(
        &self,
        fs_creation_ctx: &mut FsCreationCtx,
    ) -> Option<(String, &FsCache<String>)> {
        let key = fs_creation_ctx.source().map(|tag| tag.to_string())?;

        Some((key, &self.cache))
    }

    fn sysnode(&self) -> Option<Arc<dyn aster_systree::SysNode>> {
        None
    }
}

impl FuseTransport for FileSystemDevice {
    type RequestBuf = FuseRequestBuf;
    type ReplyBuf = FuseReplyBuf;
    type Waiter = device::FuseWaiter;

    const MAX_READ_PAGES: usize = MAX_READ_DATA_PAGES_PER_REQUEST;
    const MAX_WRITE_PAGES: usize = MAX_WRITE_DATA_PAGES_PER_REQUEST;

    fn alloc_request_buf(&self, len: usize) -> FuseResult<FuseRequestBuf> {
        self.alloc_request_buf(len)
    }

    fn alloc_reply_buf(&self, len: usize) -> FuseResult<FuseReplyBuf> {
        self.alloc_reply_buf(len)
    }

    fn map_reply_buf(segment: USegment) -> Result<FuseReplyBuf> {
        Ok(FuseReplyBuf::new_map(segment)?)
    }

    fn submit<Op: FuseOperation>(
        &self,
        nodeid: FuseNodeId,
        operation: &mut Op,
        data_bufs: Option<FuseDataBufs<Self>>,
        complete_fn: Option<FuseCompleteFn>,
    ) -> FuseResult<Arc<device::FuseWaiter>> {
        let data_bufs = data_bufs.map(|data_bufs| match data_bufs {
            FuseDataBufs::Read(reply_bufs) => FuseDataBuf::Read(reply_bufs),
            FuseDataBufs::Write(request_bufs) => FuseDataBuf::Write(request_bufs),
        });

        self.submit_fuse_op(nodeid, operation, data_bufs, complete_fn)
    }

    fn submit_forget(&self, nodeid: FuseNodeId, nlookup: u64) -> FuseResult<()> {
        self.submit_forget(nodeid, nlookup)
    }
}

impl FuseWaiter for device::FuseWaiter {
    fn wait(&self) -> FuseCompletion {
        self.wait()
    }

    fn parse_reply<Op: FuseOperation>(&self, payload_len: usize) -> FuseResult<Op::Output> {
        self.parse_reply::<Op>(payload_len)
    }
}
