// SPDX-License-Identifier: MPL-2.0

//! The FUSE session of a mount.
//!
//! [`FuseSession`] is a mount-scoped FUSE session. It performs
//! `FUSE_INIT` negotiation, and exposes typed request helpers.

use core::sync::atomic::{AtomicU64, Ordering};

use aster_fuse::{
    FUSE_KERNEL_MINOR_VERSION, FUSE_KERNEL_VERSION, FUSE_ROOT_ID, FuseCompleteFn, FuseDirEntry,
    FuseError, FuseFileHandle, FuseNodeId, FuseOperation, MIN_MAX_WRITE,
    ops::{
        fsync::{FsyncFlags, FsyncOperation, FsyncdirOperation},
        init::{FuseInitFlags, FuseInitFlags2, InitOperation, InitReq},
        read::{ReadOperation, ReadReq},
        readdir::ReaddirOperation,
        readlink::{MAX_READLINK_LEN, ReadlinkOperation},
        release::{ReleaseOperation, ReleaseOptions},
        write::{WriteOperation, WriteReq},
    },
};
use ostd::mm::io::util::HasVmReaderWriter;
use smallvec::smallvec;
use spin::Once;

use super::transport::{FuseDataBufs, FuseTransport, FuseWaiter, ReplyBufs, RequestBufs};
use crate::prelude::*;

/// A mount-scoped FUSE session.
///
/// One `FuseSession` corresponds to one `mount(2)` call. It holds the
/// negotiated FUSE protocol state and forwards typed requests to the
/// underlying [`FuseTransport`].
pub(super) struct FuseSession<T: FuseTransport> {
    /// The transport used to submit FUSE requests for this session.
    transport: Arc<T>,
    /// Attribute cache version shared by all inodes in this session.
    attr_version: AtomicU64,
    /// The `FUSE_INIT` request whose reply has not been handled yet.
    init_waiter: Mutex<Option<Arc<T::Waiter>>>,
    /// The protocol state negotiated by `FUSE_INIT`.
    negotiated: Once<Negotiated>,
}

/// The protocol state negotiated by `FUSE_INIT`.
struct Negotiated {
    /// The maximum write size accepted by the server.
    max_write: u32,
    /// The feature flags selected by `FUSE_INIT`.
    flags: FuseInitFlags,
    /// The extended feature flags selected by `FUSE_INIT`.
    flags2: FuseInitFlags2,
}

impl<T: FuseTransport> FuseSession<T> {
    /// Creates a new FUSE session by sending `FUSE_INIT` to the server.
    ///
    /// This method does not wait for the reply, because a server may call
    /// `mount(2)` before it starts to serve requests. The negotiation is
    /// finished by [`Self::wait_init`] or by the first request that follows.
    pub(super) fn new(transport: Arc<T>) -> Result<Arc<Self>, FuseError> {
        let mut operation = InitOperation::new(InitReq::new(
            FUSE_KERNEL_VERSION,
            FUSE_KERNEL_MINOR_VERSION,
            0,
            INIT_FLAGS,
            FuseInitFlags2::empty(),
        ));
        let init_waiter = transport.submit(FUSE_ROOT_ID, &mut operation, None, None)?;

        Ok(Arc::new(Self {
            transport,
            attr_version: AtomicU64::new(1),
            init_waiter: Mutex::new(Some(init_waiter)),
            negotiated: Once::new(),
        }))
    }

    /// Waits until the `FUSE_INIT` negotiation has finished.
    ///
    /// If the negotiation fails, this method and all later requests fail.
    pub(super) fn wait_init(&self) -> Result<(), FuseError> {
        if self.negotiated.is_completed() {
            return Ok(());
        }

        // Holding the mutex makes concurrent callers wait for the negotiation.
        let mut init_waiter = self.init_waiter.lock();
        if self.negotiated.is_completed() {
            return Ok(());
        }
        // FIXME: Linux fails the requests with `ECONNREFUSED` after the server
        // refuses the connection in its `FUSE_INIT` reply.
        // Reference: <https://elixir.bootlin.com/linux/v7.3/source/fs/fuse/req.c#L52-L58>
        let waiter = init_waiter.take().ok_or(NOT_CONNECTED)?;

        let payload_len = waiter.wait().payload_len()?;
        let init_reply = waiter.parse_reply::<InitOperation>(payload_len)?;
        if init_reply.major() != FUSE_KERNEL_VERSION {
            return Err(FuseError::MalformedResponse);
        }

        let negotiated = self.negotiated.call_once(|| Negotiated {
            max_write: init_reply.max_write().max(MIN_MAX_WRITE),
            flags: init_reply.flags(),
            flags2: init_reply.flags2(),
        });

        info!(
            "FUSE session started: protocol {}.{} -> {}.{}, \
             req_flags=0x{:x}, rsp_flags=0x{:x}, flags2=0x{:x}, \
             max_write={}, max_readahead={}, time_gran={}, max_pages={}, map_alignment={}",
            FUSE_KERNEL_VERSION,
            FUSE_KERNEL_MINOR_VERSION,
            init_reply.major(),
            init_reply.minor(),
            INIT_FLAGS.bits(),
            negotiated.flags.bits(),
            negotiated.flags2.bits(),
            negotiated.max_write,
            init_reply.max_readahead(),
            init_reply.time_gran(),
            init_reply.max_pages(),
            init_reply.map_alignment(),
        );

        Ok(())
    }

    /// Sends one FUSE operation and waits for the typed reply.
    ///
    /// # Locking
    ///
    /// This method may sleep after submission. Callers but must
    /// not hold spinlocks, or IRQ-disabled guards across this call.
    pub(super) fn do_fuse_op<Op: FuseOperation>(
        &self,
        nodeid: FuseNodeId,
        mut operation: Op,
    ) -> Result<Op::Output, FuseError> {
        let waiter = self.submit(nodeid, &mut operation, None, None)?;
        let payload_len = waiter.wait().payload_len()?;
        waiter.parse_reply::<Op>(payload_len)
    }

    /// Submits one FUSE operation after the `FUSE_INIT` negotiation.
    fn submit<Op: FuseOperation>(
        &self,
        nodeid: FuseNodeId,
        operation: &mut Op,
        data_bufs: Option<FuseDataBufs<T>>,
        complete_fn: Option<FuseCompleteFn>,
    ) -> Result<Arc<T::Waiter>, FuseError> {
        self.wait_init()?;
        self.transport
            .submit(nodeid, operation, data_bufs, complete_fn)
    }

    /// Returns the current attribute version for a request snapshot.
    pub(super) fn snapshot_attr_version(&self) -> AttrVersion {
        // The snapshot is only a comparable timestamp for stale-reply detection.
        // It does not publish or consume inode attributes, so no acquire/release
        // ordering is needed.
        AttrVersion::new(self.attr_version.load(Ordering::Relaxed))
    }

    /// Commits a new attribute version and returns it.
    pub(super) fn bump_attr_version(&self) -> AttrVersion {
        // FIXME: Handle potential overflow of the version counter, which may cause stale.
        AttrVersion::new(self.attr_version.fetch_add(1, Ordering::Relaxed) + 1)
    }

    /// Allocates a buffer for `FUSE_READ` data.
    pub(super) fn alloc_read_buf(&self, size: usize) -> Result<T::ReplyBuf, FuseError> {
        self.transport.alloc_reply_buf(size)
    }

    /// Allocates a buffer for `FUSE_WRITE` data.
    pub(super) fn alloc_write_buf(&self, size: usize) -> Result<T::RequestBuf, FuseError> {
        self.transport.alloc_request_buf(size)
    }

    /// Returns the FUSE feature flags selected after negotiation.
    ///
    /// No flag is selected before the negotiation finishes.
    pub(super) fn negotiated_flags(&self) -> FuseInitFlags {
        self.negotiated
            .get()
            .map_or(FuseInitFlags::empty(), |negotiated| negotiated.flags)
    }

    /// Returns the extended FUSE feature flags selected after negotiation.
    ///
    /// No flag is selected before the negotiation finishes.
    pub(super) fn negotiated_flags2(&self) -> FuseInitFlags2 {
        self.negotiated
            .get()
            .map_or(FuseInitFlags2::empty(), |negotiated| negotiated.flags2)
    }

    /// Returns the maximum write size accepted by the server.
    ///
    /// The size is [`MIN_MAX_WRITE`] before the negotiation finishes.
    pub(super) fn max_write(&self) -> u32 {
        self.negotiated
            .get()
            .map_or(MIN_MAX_WRITE, |negotiated| negotiated.max_write)
    }

    /// Sends a `FUSE_READ` request and waits for the reply.
    pub(super) fn read(
        &self,
        nodeid: FuseNodeId,
        read_request: ReadReq,
        data_buf: T::ReplyBuf,
    ) -> Result<usize, FuseError> {
        let waiter = self.read_async(nodeid, read_request, smallvec![data_buf], None)?;
        let read_len = waiter.wait().payload_len()?;
        if read_len > read_request.size() as usize {
            return Err(FuseError::MalformedResponse);
        }

        Ok(read_len)
    }

    /// Submits a `FUSE_READ` request without waiting for completion.
    ///
    /// Returns a waiter that the caller can await to obtain the reply.
    /// If `complete_fn` is provided, it is invoked after the
    /// server replies in a non-sleepable completion context.
    pub(super) fn read_async(
        &self,
        nodeid: FuseNodeId,
        read_request: ReadReq,
        data_bufs: ReplyBufs<T>,
        complete_fn: Option<FuseCompleteFn>,
    ) -> Result<Arc<T::Waiter>, FuseError> {
        let mut operation = ReadOperation::new(read_request);
        self.submit(
            nodeid,
            &mut operation,
            Some(FuseDataBufs::Read(data_bufs)),
            complete_fn,
        )
    }

    /// Sends a `FUSE_READDIR` request and waits for the reply.
    pub(super) fn readdir(
        &self,
        nodeid: FuseNodeId,
        read_request: ReadReq,
        data_buf: T::ReplyBuf,
    ) -> Result<Vec<FuseDirEntry>, FuseError> {
        let mut operation = ReaddirOperation::new(read_request);
        let waiter = self.submit(
            nodeid,
            &mut operation,
            Some(FuseDataBufs::Read(smallvec![data_buf.clone()])),
            None,
        )?;
        let payload_len = waiter.wait().payload_len()?;
        if payload_len > read_request.size() as usize {
            return Err(FuseError::MalformedResponse);
        }

        ReaddirOperation::parse_entries(payload_len, &mut data_buf.reader().unwrap())
    }

    /// Sends a `FUSE_READLINK` request and waits for the reply.
    pub(super) fn readlink(&self, nodeid: FuseNodeId) -> Result<String, FuseError> {
        let data_buf = self.alloc_read_buf(MAX_READLINK_LEN)?;
        let mut operation = ReadlinkOperation;
        let waiter = self.submit(
            nodeid,
            &mut operation,
            Some(FuseDataBufs::Read(smallvec![data_buf.clone()])),
            None,
        )?;
        let payload_len = waiter.wait().payload_len()?;
        if payload_len > MAX_READLINK_LEN {
            return Err(FuseError::MalformedResponse);
        }

        ReadlinkOperation::parse_reply(payload_len, &mut data_buf.reader().unwrap())
    }

    /// Sends a `FUSE_WRITE` request and waits for the reply.
    pub(super) fn write(
        &self,
        nodeid: FuseNodeId,
        write_request: WriteReq,
        data_buf: T::RequestBuf,
    ) -> Result<usize, FuseError> {
        let waiter = self.write_async(nodeid, write_request, smallvec![data_buf], None)?;
        let payload_len = waiter.wait().payload_len()?;

        let write_reply = waiter.parse_reply::<WriteOperation>(payload_len)?;
        if write_reply.size() > write_request.size() as usize {
            return Err(FuseError::MalformedResponse);
        }

        Ok(write_reply.size())
    }

    /// Submits a `FUSE_WRITE` request without waiting for completion.
    ///
    /// Returns a waiter that the caller can await to obtain the reply.
    /// If `complete_fn` is provided, it is invoked after the
    /// server replies in a non-sleepable completion context.
    pub(super) fn write_async(
        &self,
        nodeid: FuseNodeId,
        write_request: WriteReq,
        data_bufs: RequestBufs<T>,
        complete_fn: Option<FuseCompleteFn>,
    ) -> Result<Arc<T::Waiter>, FuseError> {
        let mut operation = WriteOperation::new(write_request);
        self.submit(
            nodeid,
            &mut operation,
            Some(FuseDataBufs::Write(data_bufs)),
            complete_fn,
        )
    }

    /// Sends a `FUSE_FORGET` request on the high-priority queue.
    ///
    /// `FUSE_FORGET` is a no-reply request. The server must not send a
    /// response, so this method only submits the request and never waits for
    /// completion.
    pub(super) fn forget(&self, nodeid: FuseNodeId, nlookup: u64) -> Result<(), FuseError> {
        if nodeid == FUSE_ROOT_ID || nlookup == 0 {
            return Ok(());
        }

        self.transport.submit_forget(nodeid, nlookup)
    }

    /// Releases the file or directory handle `fh` on `nodeid`.
    ///
    /// Returns request submission errors and server-reported release errors.
    /// If the filesystem has been unmounted, the release operation is skipped.
    pub(super) fn release(
        &self,
        nodeid: FuseNodeId,
        fh: FuseFileHandle,
        flags: u32,
        release_options: ReleaseOptions,
    ) -> Result<(), FuseError> {
        self.do_fuse_op(nodeid, ReleaseOperation::new(fh, flags, release_options))
    }

    /// Requests that the FUSE server synchronize an open file.
    pub(super) fn fsync(
        &self,
        nodeid: FuseNodeId,
        fh: FuseFileHandle,
        fsync_flags: FsyncFlags,
    ) -> Result<(), FuseError> {
        self.do_fuse_op(nodeid, FsyncOperation::new(fh, fsync_flags))
    }

    /// Requests that the FUSE server synchronize an open directory.
    pub(super) fn fsyncdir(
        &self,
        nodeid: FuseNodeId,
        fh: FuseFileHandle,
        fsync_flags: FsyncFlags,
    ) -> Result<(), FuseError> {
        self.do_fuse_op(nodeid, FsyncdirOperation::new(fh, fsync_flags))
    }
}

/// The feature flags that the client requests in `FUSE_INIT`.
const INIT_FLAGS: FuseInitFlags = FuseInitFlags::ASYNC_READ
    .union(FuseInitFlags::ATOMIC_O_TRUNC)
    .union(FuseInitFlags::AUTO_INVAL_DATA)
    .union(FuseInitFlags::BIG_WRITES)
    .union(FuseInitFlags::HANDLE_KILLPRIV)
    .union(FuseInitFlags::MAX_PAGES)
    .union(FuseInitFlags::PARALLEL_DIROPS)
    .union(FuseInitFlags::INIT_EXT);

/// The error of requests on a session whose server cannot be reached.
const NOT_CONNECTED: FuseError = FuseError::RemoteError(-(Errno::ENOTCONN as i32));

/// Monotonically increasing token for FUSE client attribute-cache updates.
///
/// This is client-side session state used to reject stale attribute replies.
/// It is not part of the FUSE wire format.
///
/// Each FUSE request that may return attributes snapshots the current session
/// version before the request is sent. When the reply arrives, the snapshot is
/// compared against the inode's committed version: if the inode version is
/// strictly greater, a newer update has already committed and the stale reply
/// is discarded. Local metadata changes also bump the version.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct AttrVersion(u64);

impl AttrVersion {
    const fn new(version: u64) -> Self {
        Self(version)
    }
}
