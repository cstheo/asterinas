// SPDX-License-Identifier: MPL-2.0

//! FUSE requests that are served in user space.

#![short_vis_path::add(fuse)]

use aster_fuse::{
    FuseCompleteFn, FuseCompletion, FuseError, FuseNodeId, FuseOperation, FuseResult, FuseStatus,
    FuseUnique, ReplyExpectation, ReplyHeader, ReqHeader, WriteOperation, WriteReply,
};
use io_util::{IoError, batch::IoCompletion};
use ostd::{
    mm::{
        FrameAllocOptions, HasSize, Infallible, USegment,
        io::util::{HasVmReaderWriter, VmReaderWriterResult},
    },
    sync::WaitQueue,
};
use smallvec::{SmallVec, smallvec};

use super::{
    super::transport::{FuseDataBufs, FuseWaiter},
    channel::DevTransport,
};
use crate::prelude::*;

/// A request that waits in a [`DevChannel`] for the server.
///
/// The channel owns the request until it finishes. The submitter of the
/// request keeps the [`DevWaiter`] to learn the result.
///
/// [`DevChannel`]: super::channel::DevChannel
pub(super) struct DevRequest {
    unique: FuseUnique,
    reply_expectation: ReplyExpectation,
    /// The request header followed by the operation-specific body.
    head: Box<[u8]>,
    /// The data that follows `head`, such as a `FUSE_WRITE` payload.
    data_bufs: DevBufs,
    waiter: Arc<DevWaiter>,
    complete_fn: Option<FuseCompleteFn>,
}

impl DevRequest {
    /// Encodes `operation` on `nodeid` as a request identified by `unique`.
    pub(super) fn new<Op: FuseOperation>(
        unique: FuseUnique,
        nodeid: FuseNodeId,
        operation: &mut Op,
        data_bufs: Option<FuseDataBufs<DevTransport>>,
        complete_fn: Option<FuseCompleteFn>,
    ) -> FuseResult<Self> {
        let reply_expectation = operation.reply_expectation();
        let (data_bufs, reply_bufs) = match data_bufs {
            Some(FuseDataBufs::Read(reply_bufs)) => (DevBufs::new(), reply_bufs),
            Some(FuseDataBufs::Write(data_bufs)) => {
                (data_bufs, alloc_reply_bufs(reply_expectation)?)
            }
            None => (DevBufs::new(), alloc_reply_bufs(reply_expectation)?),
        };

        let head_len = size_of::<ReqHeader>() + operation.body_len();
        let data_len = data_bufs.iter().map(DevBuf::len).sum::<usize>();
        let len = u32::try_from(head_len + data_len).map_err(|_| FuseError::LengthOverflow)?;

        // FIXME: Fill in the credentials of the requesting process.
        // Reference: <https://elixir.bootlin.com/linux/v7.3/source/fs/fuse/req.c#L6-L50>
        let header = ReqHeader::new(len, operation.opcode() as u32, unique, nodeid);
        let mut head = vec![0; head_len].into_boxed_slice();
        let mut writer = VmWriter::from(&mut *head);
        writer.write_val(&header).unwrap();
        operation.write_body(&mut writer)?;

        Ok(Self {
            unique,
            reply_expectation,
            head,
            data_bufs,
            waiter: Arc::new(DevWaiter::new(reply_bufs)),
            complete_fn,
        })
    }

    /// Returns the identifier that the server copies into its reply.
    pub(super) fn unique(&self) -> FuseUnique {
        self.unique
    }

    /// Returns the length of the request in bytes.
    pub(super) fn len(&self) -> usize {
        self.head.len() + self.data_bufs.iter().map(DevBuf::len).sum::<usize>()
    }

    /// Returns whether the server replies to the request.
    pub(super) fn expects_reply(&self) -> bool {
        self.reply_expectation != ReplyExpectation::None
    }

    /// Returns the waiter that learns the result of the request.
    pub(super) fn waiter(&self) -> &Arc<DevWaiter> {
        &self.waiter
    }

    /// Copies the request to the server.
    pub(super) fn write_to(&self, writer: &mut VmWriter) -> Result<()> {
        writer.write_fallible(&mut VmReader::from(&*self.head))?;
        for data_buf in &self.data_bufs {
            writer.write_fallible(&mut data_buf.reader().unwrap())?;
        }

        Ok(())
    }

    /// Finishes the request with the reply of the server.
    ///
    /// `payload` is what follows `reply_header` in the reply. If the reply is
    /// invalid, the request fails and an error is returned for the server.
    pub(super) fn finish_with_reply(
        self,
        reply_header: &ReplyHeader,
        payload: &mut VmReader,
    ) -> Result<()> {
        let result = self.read_reply(reply_header, payload);
        self.finish(
            *result
                .as_ref()
                .unwrap_or(&FuseCompletion::MalformedResponse),
        );

        result.map(|_| ())
    }

    /// Finishes the request with the error `errno`.
    pub(super) fn fail(self, errno: Errno) {
        self.finish(FuseCompletion::RemoteError(-(errno as i32)));
    }

    /// Finishes the request with `completion`.
    pub(super) fn finish(self, completion: FuseCompletion) {
        if let Some(complete_fn) = self.complete_fn {
            complete_fn(completion);
        }

        self.waiter.wake_completed(completion);
    }

    fn read_reply(
        &self,
        reply_header: &ReplyHeader,
        payload: &mut VmReader,
    ) -> Result<FuseCompletion> {
        let payload_len = payload.remain();
        let reply_len = size_of::<ReplyHeader>() + payload_len;
        if !self.reply_expectation.accepts(reply_header, reply_len) {
            return Err(errno!(EINVAL, "the FUSE reply does not match its request"));
        }

        if reply_header.error() != 0 {
            return Ok(FuseCompletion::RemoteError(reply_header.error()));
        }

        for reply_buf in &self.waiter.reply_bufs {
            reply_buf.writer().unwrap().write_fallible(payload)?;
        }

        let ReplyExpectation::WritePayload { requested_size } = self.reply_expectation else {
            return Ok(FuseCompletion::Complete(payload_len));
        };
        let write_reply = self.waiter.parse_reply::<WriteOperation>(payload_len)?;
        Ok(write_reply.completion(payload_len, requested_size))
    }
}

/// Allocates the buffer that receives a typed reply payload, if there is one.
fn alloc_reply_bufs(reply_expectation: ReplyExpectation) -> FuseResult<DevBufs> {
    let payload_len = match reply_expectation {
        ReplyExpectation::None | ReplyExpectation::HeaderOnly => return Ok(DevBufs::new()),
        ReplyExpectation::FixedPayload(len) | ReplyExpectation::VariablePayload(len) => len.get(),
        ReplyExpectation::WritePayload { .. } => size_of::<WriteReply>(),
    };

    Ok(smallvec![DevBuf::alloc(payload_len)?])
}

/// A waiter for one request that is served in user space.
pub(in fuse) struct DevWaiter {
    /// The buffers that receive the reply payload.
    reply_bufs: DevBufs,
    status: SpinLock<FuseStatus>,
    wait_queue: WaitQueue,
}

impl DevWaiter {
    fn new(reply_bufs: DevBufs) -> Self {
        Self {
            reply_bufs,
            status: SpinLock::new(FuseStatus::Pending),
            wait_queue: WaitQueue::new(),
        }
    }

    fn wake_completed(&self, completion: FuseCompletion) {
        *self.status.lock() = FuseStatus::Completed(completion);
        self.wait_queue.wake_all();
    }
}

impl FuseWaiter for DevWaiter {
    fn wait(&self) -> FuseCompletion {
        // FIXME: The wait cannot be interrupted. Linux sends `FUSE_INTERRUPT`
        // to the server when a signal arrives and keeps waiting for the reply.
        // Reference: <https://elixir.bootlin.com/linux/v7.3/source/fs/fuse/dev.c#L702-L750>
        self.wait_queue
            .wait_until(|| self.status.lock().has_completed())
    }

    fn parse_reply<Op: FuseOperation>(&self, payload_len: usize) -> FuseResult<Op::Output> {
        match self.reply_bufs.as_slice() {
            [] => Op::parse_reply(payload_len, &mut VmReader::from([0u8; 0].as_slice())),
            [reply_buf] => Op::parse_reply(payload_len, &mut reply_buf.reader().unwrap()),
            [..] => Err(FuseError::MalformedResponse),
        }
    }
}

impl IoCompletion for DevWaiter {
    fn wait(&self) -> core::result::Result<(), IoError> {
        match FuseWaiter::wait(self) {
            FuseCompletion::Complete(_) | FuseCompletion::ShortWrite { .. } => Ok(()),
            FuseCompletion::MalformedResponse | FuseCompletion::RemoteError(_) => {
                Err(IoError::Failed)
            }
        }
    }
}

/// A buffer of request or reply data.
///
/// The buffer is backed by untyped memory, so the client can share it with
/// the page cache and the server can be given its content.
#[derive(Clone)]
pub(in fuse) struct DevBuf {
    segment: USegment,
    len: usize,
}

impl DevBuf {
    /// Allocates a buffer of `len` bytes.
    ///
    /// The content is uninitialized. The client fills a request buffer before
    /// it submits the request, and reads no more of a reply buffer than the
    /// server has written.
    pub(super) fn alloc(len: usize) -> FuseResult<Self> {
        let segment = FrameAllocOptions::new()
            .zeroed(false)
            .alloc_segment(len.div_ceil(PAGE_SIZE).max(1))
            .map_err(FuseError::ResourceAlloc)?;

        Ok(Self {
            segment: segment.into(),
            len,
        })
    }

    /// Creates a buffer that covers the whole `segment`.
    pub(super) fn map(segment: USegment) -> Self {
        let len = segment.size();
        Self { segment, len }
    }

    fn len(&self) -> usize {
        self.len
    }
}

impl HasVmReaderWriter for DevBuf {
    type Types = VmReaderWriterResult;

    fn reader(&self) -> ostd::Result<VmReader<'_, Infallible>> {
        let mut reader = self.segment.reader();
        reader.limit(self.len);
        Ok(reader)
    }

    fn writer(&self) -> ostd::Result<VmWriter<'_, Infallible>> {
        let mut writer = self.segment.writer();
        writer.limit(self.len);
        Ok(writer)
    }
}

/// Buffers of request or reply data.
type DevBufs = SmallVec<[DevBuf; 1]>;
