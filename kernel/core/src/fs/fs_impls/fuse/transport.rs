// SPDX-License-Identifier: MPL-2.0

//! The transport abstraction of the FUSE client.
//!
//! A [`FuseTransport`] carries requests from the client to a FUSE server and
//! brings the replies back. The client above it, from [`FuseSession`] to the
//! inodes, is the same for every transport.
//!
//! Linux separates the two in the same place, as its file system layer and
//! its transport layer. A `FuseTransport` takes the role of a `fuse_chan`.
//!
//! Reference: <https://elixir.bootlin.com/linux/v7.3/source/fs/fuse/dev.h#L21-L45>
//!
//! [`FuseSession`]: super::session::FuseSession

use aster_fuse::{FuseCompleteFn, FuseCompletion, FuseNodeId, FuseOperation, FuseResult};
use io_util::batch::IoCompletion;
use ostd::mm::{
    USegment,
    io::util::{HasVmReaderWriter, VmReaderWriterResult},
};
use smallvec::SmallVec;

use crate::prelude::*;

/// A transport that carries FUSE requests to a server and returns its replies.
///
/// Data buffers are transport-specific. For example, a virtio-fs device needs
/// DMA buffers, which a server in user space must never be given. Associated
/// types keep the buffers of different transports apart at compile time.
pub(super) trait FuseTransport: Sized + Send + Sync + 'static {
    /// A buffer of data sent to the server, such as a `FUSE_WRITE` payload.
    type RequestBuf: FuseBuf;
    /// A buffer of data returned by the server, such as a `FUSE_READ` payload.
    type ReplyBuf: FuseBuf;
    /// A handle to one submitted request.
    type Waiter: FuseWaiter;

    /// The maximum number of data pages in one `FUSE_READ` request.
    const MAX_READ_PAGES: usize;
    /// The maximum number of data pages in one `FUSE_WRITE` request.
    const MAX_WRITE_PAGES: usize;

    /// Allocates a buffer for data sent to the server.
    fn alloc_request_buf(&self, len: usize) -> FuseResult<Self::RequestBuf>;

    /// Allocates a buffer for data returned by the server.
    fn alloc_reply_buf(&self, len: usize) -> FuseResult<Self::ReplyBuf>;

    /// Wraps `segment` so that the server's reply data is stored in it.
    fn map_reply_buf(segment: USegment) -> Result<Self::ReplyBuf>;

    /// Submits a FUSE operation without waiting for its completion.
    ///
    /// If `complete_fn` is provided, it is called once when the request
    /// completes, before the waiter is woken.
    fn submit<Op: FuseOperation>(
        &self,
        nodeid: FuseNodeId,
        operation: &mut Op,
        data_bufs: Option<FuseDataBufs<Self>>,
        complete_fn: Option<FuseCompleteFn>,
    ) -> FuseResult<Arc<Self::Waiter>>;

    /// Submits a `FUSE_FORGET` request, which has no reply.
    fn submit_forget(&self, nodeid: FuseNodeId, nlookup: u64) -> FuseResult<()>;
}

/// A data buffer that accompanies a FUSE request or its reply.
pub(super) trait FuseBuf:
    HasVmReaderWriter<Types = VmReaderWriterResult> + Clone + Send + Sync + 'static
{
}

impl<B> FuseBuf for B where
    B: HasVmReaderWriter<Types = VmReaderWriterResult> + Clone + Send + Sync + 'static
{
}

/// A handle to one submitted FUSE request.
pub(super) trait FuseWaiter: IoCompletion {
    /// Waits until the request completes.
    ///
    /// This method may sleep. Callers must not hold a spinlock across it.
    fn wait(&self) -> FuseCompletion;

    /// Parses the reply payload of a completed request.
    fn parse_reply<Op: FuseOperation>(&self, payload_len: usize) -> FuseResult<Op::Output>;
}

/// Request buffers of a transport.
pub(super) type RequestBufs<T> = SmallVec<[<T as FuseTransport>::RequestBuf; 1]>;

/// Reply buffers of a transport.
pub(super) type ReplyBufs<T> = SmallVec<[<T as FuseTransport>::ReplyBuf; 1]>;

/// The data buffers of one FUSE request.
pub(super) enum FuseDataBufs<T: FuseTransport> {
    /// Buffers that the server fills with reply data.
    Read(ReplyBufs<T>),
    /// Buffers that hold data for the server.
    Write(RequestBufs<T>),
}
