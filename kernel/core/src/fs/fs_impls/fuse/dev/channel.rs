// SPDX-License-Identifier: MPL-2.0

//! The channel between a FUSE client and its server in user space.

#![short_vis_path::add(fuse)]

use core::sync::atomic::{AtomicU64, Ordering};

use aster_fuse::{
    ForgetOperation, ForgetReq, FuseCompleteFn, FuseCompletion, FuseError, FuseNodeId,
    FuseOperation, FuseResult, FuseUnique,
};
use ostd::mm::USegment;

use super::{
    super::transport::{FuseDataBufs, FuseTransport},
    request::{DevBuf, DevRequest, DevWaiter},
};
use crate::{
    events::IoEvents,
    prelude::*,
    process::signal::{PollHandle, Pollee},
};

/// The step between the identifiers of two requests.
///
/// The lowest bit is reserved for `FUSE_INTERRUPT`, as in Linux.
const UNIQUE_STEP: u64 = 2;

/// A channel between a FUSE client and its server in user space.
///
/// A channel is created when the server opens `/dev/fuse` and is connected
/// when a file system is mounted on the open file. The channel is aborted
/// when either end goes away, that is, when the file system is unmounted or
/// the open file is closed.
///
/// Linux keeps a `fuse_dev` for each open file and a `fuse_chan` for each
/// mounted file system, so that several open files can serve one file
/// system. A `DevChannel` plays both roles, because a file system is served
/// by exactly one open file here.
///
/// Reference: <https://elixir.bootlin.com/linux/v7.3/source/fs/fuse/fuse_dev_i.h#L193-L316>
pub(in fuse) struct DevChannel {
    /// The state and the queues of the channel.
    ///
    /// The lock is held only to move requests between the queues. A request
    /// is copied to or from the server, and finished, outside the queues.
    inner: SpinLock<Inner>,
    pollee: Pollee,
    next_unique: AtomicU64,
}

struct Inner {
    state: State,
    /// The requests that the server has not read.
    pending: VecDeque<DevRequest>,
    /// The requests that the server has read but not replied to.
    processing: BTreeMap<u64, DevRequest>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum State {
    /// No file system has been mounted on the channel.
    Unmounted,
    /// A file system is mounted on the channel.
    Connected,
    /// One end of the channel has gone away.
    Aborted,
}

impl DevChannel {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: SpinLock::new(Inner {
                state: State::Unmounted,
                pending: VecDeque::new(),
                processing: BTreeMap::new(),
            }),
            pollee: Pollee::new(),
            next_unique: AtomicU64::new(UNIQUE_STEP),
        })
    }

    /// Checks that a file system has been mounted on the channel.
    ///
    /// A channel never returns to the unmounted state, so a successful check
    /// holds for all later calls.
    pub(super) fn check_mounted(&self) -> Result<()> {
        if self.inner.lock().state == State::Unmounted {
            return Err(errno!(EPERM, "the FUSE device is not mounted"));
        }

        Ok(())
    }

    /// Takes the next request to copy to the server.
    ///
    /// The caller must hand the request back with [`Self::finish_reading`] or
    /// finish it.
    pub(super) fn start_reading(&self) -> Result<DevRequest> {
        let mut inner = self.inner.lock();

        if inner.state == State::Aborted {
            return Err(errno!(ENODEV, "the FUSE connection is aborted"));
        }

        let request = inner.pending.pop_front();
        self.pollee.invalidate();
        request.ok_or_else(|| errno!(EAGAIN, "no FUSE request is pending"))
    }

    /// Hands back a request that has been copied to the server.
    pub(super) fn finish_reading(&self, request: DevRequest) -> Result<()> {
        if !request.expects_reply() {
            request.finish(FuseCompletion::Complete(0));
            return Ok(());
        }

        let mut inner = self.inner.lock();
        if inner.state == State::Aborted {
            drop(inner);
            request.fail(Errno::ENOTCONN);
            return Err(errno!(ENODEV, "the FUSE connection is aborted"));
        }
        inner.processing.insert(request.unique().as_u64(), request);

        Ok(())
    }

    /// Takes the request that the server replies to with `unique`.
    pub(super) fn start_replying(&self, unique: FuseUnique) -> Result<DevRequest> {
        self.inner
            .lock()
            .processing
            .remove(&unique.as_u64())
            .ok_or_else(|| errno!(ENOENT, "no FUSE request waits for the reply"))
    }

    pub(super) fn poll(&self, mask: IoEvents, poller: Option<&mut PollHandle>) -> IoEvents {
        self.pollee.poll_with(mask, poller, || {
            let inner = self.inner.lock();

            // Reference: <https://elixir.bootlin.com/linux/v7.3/source/fs/fuse/dev.c#L2106-L2126>
            match inner.state {
                State::Connected if inner.pending.is_empty() => IoEvents::OUT,
                State::Connected => IoEvents::OUT | IoEvents::IN,
                State::Unmounted | State::Aborted => IoEvents::ERR,
            }
        })
    }

    /// Fails all requests and disconnects the two ends of the channel.
    pub(super) fn abort(&self) {
        let (pending, processing) = {
            let mut inner = self.inner.lock();
            inner.state = State::Aborted;
            (
                core::mem::take(&mut inner.pending),
                core::mem::take(&mut inner.processing),
            )
        };

        for request in pending.into_iter().chain(processing.into_values()) {
            request.fail(Errno::ENOTCONN);
        }
        self.pollee.notify(IoEvents::ERR);
    }

    /// Connects a client to the channel.
    fn connect(&self) -> Result<()> {
        let mut inner = self.inner.lock();

        // FIXME: Linux mounts the file system that the device serves again.
        // Reference: <https://elixir.bootlin.com/linux/v7.3/source/fs/fuse/inode.c#L1892-L1904>
        if inner.state != State::Unmounted {
            return Err(errno!(EINVAL, "the FUSE device has been mounted"));
        }
        inner.state = State::Connected;
        self.pollee.invalidate();

        Ok(())
    }

    /// Queues `request` for the server.
    fn submit(&self, request: DevRequest) -> FuseResult<()> {
        let mut inner = self.inner.lock();

        if inner.state != State::Connected {
            return Err(FuseError::RemoteError(-(Errno::ENOTCONN as i32)));
        }
        inner.pending.push_back(request);
        drop(inner);

        self.pollee.notify(IoEvents::IN);
        Ok(())
    }

    fn alloc_unique(&self) -> FuseUnique {
        FuseUnique::new(self.next_unique.fetch_add(UNIQUE_STEP, Ordering::Relaxed))
    }
}

/// The client end of a [`DevChannel`].
pub(in fuse) struct DevTransport {
    channel: Arc<DevChannel>,
}

impl DevTransport {
    /// Connects a client to `channel`, on which nothing has been mounted.
    pub(super) fn new(channel: Arc<DevChannel>) -> Result<Self> {
        channel.connect()?;
        Ok(Self { channel })
    }
}

impl Drop for DevTransport {
    fn drop(&mut self) {
        self.channel.abort();
    }
}

impl FuseTransport for DevTransport {
    type RequestBuf = DevBuf;
    type ReplyBuf = DevBuf;
    type Waiter = DevWaiter;

    // Reference: <https://elixir.bootlin.com/linux/v7.3/source/fs/fuse/fuse_i.h#L35>
    const MAX_READ_PAGES: usize = 32;
    const MAX_WRITE_PAGES: usize = 32;

    fn alloc_request_buf(&self, len: usize) -> FuseResult<DevBuf> {
        DevBuf::alloc(len)
    }

    fn alloc_reply_buf(&self, len: usize) -> FuseResult<DevBuf> {
        DevBuf::alloc(len)
    }

    fn map_reply_buf(segment: USegment) -> Result<DevBuf> {
        Ok(DevBuf::map(segment))
    }

    fn submit<Op: FuseOperation>(
        &self,
        nodeid: FuseNodeId,
        operation: &mut Op,
        data_bufs: Option<FuseDataBufs<Self>>,
        complete_fn: Option<FuseCompleteFn>,
    ) -> FuseResult<Arc<DevWaiter>> {
        let unique = self.channel.alloc_unique();
        let request = DevRequest::new(unique, nodeid, operation, data_bufs, complete_fn)?;
        let waiter = request.waiter().clone();
        self.channel.submit(request)?;

        Ok(waiter)
    }

    fn submit_forget(&self, nodeid: FuseNodeId, nlookup: u64) -> FuseResult<()> {
        let mut operation = ForgetOperation::new(ForgetReq::new(nlookup));
        self.submit(nodeid, &mut operation, None, None).map(|_| ())
    }
}
