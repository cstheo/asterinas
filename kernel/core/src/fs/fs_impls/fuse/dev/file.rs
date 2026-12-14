// SPDX-License-Identifier: MPL-2.0

//! Open files of the `/dev/fuse` device.

use aster_fuse::ReplyHeader;

use super::channel::DevChannel;
use crate::{
    events::IoEvents,
    fs::{
        file::{PerOpenFileOps, StatusFlags},
        vfs::inode::FileOps,
    },
    prelude::*,
    process::signal::{PollHandle, Pollable},
};

/// The smallest buffer that a server may read requests with.
///
/// Reference: <https://elixir.bootlin.com/linux/v7.3/source/include/uapi/linux/fuse.h#L705>
const MIN_READ_BUFFER_LEN: usize = 8192;

/// An open file of the `/dev/fuse` device.
///
/// A FUSE server reads requests from the file and writes replies to it. Each
/// open file serves at most one file system, which is the one mounted with
/// the file descriptor of the open file.
pub(crate) struct FuseDevFile {
    channel: Arc<DevChannel>,
}

impl FuseDevFile {
    /// Creates an open file that no file system is mounted on.
    pub(crate) fn new() -> Self {
        Self {
            channel: DevChannel::new(),
        }
    }

    /// Returns the channel to the file system that the open file serves.
    pub(super) fn channel(&self) -> &Arc<DevChannel> {
        &self.channel
    }

    fn try_read(&self, writer: &mut VmWriter) -> Result<usize> {
        loop {
            let request = self.channel.start_reading()?;

            // A request that does not fit in the buffer fails.
            // Reference: <https://elixir.bootlin.com/linux/v7.3/source/fs/fuse/dev.c#L1614-L1622>
            let len = request.len();
            if len > writer.avail() {
                request.fail(Errno::EIO);
                continue;
            }

            if let Err(err) = request.write_to(writer) {
                request.fail(Errno::EIO);
                return Err(err);
            }
            self.channel.finish_reading(request)?;

            return Ok(len);
        }
    }
}

impl Drop for FuseDevFile {
    fn drop(&mut self) {
        self.channel.abort();
    }
}

impl Pollable for FuseDevFile {
    fn poll(&self, mask: IoEvents, poller: Option<&mut PollHandle>) -> IoEvents {
        self.channel.poll(mask, poller)
    }
}

impl FileOps for FuseDevFile {
    fn read_at(
        &self,
        _offset: usize,
        writer: &mut VmWriter,
        status_flags: StatusFlags,
    ) -> Result<usize> {
        self.channel.check_mounted()?;
        // FIXME: Linux also requires room for a `FUSE_WRITE` request of the
        // negotiated maximum size.
        // Reference: <https://elixir.bootlin.com/linux/v7.3/source/fs/fuse/dev.c#L1557-L1573>
        if writer.avail() < MIN_READ_BUFFER_LEN {
            return Err(errno!(EINVAL, "the FUSE read buffer is too small"));
        }

        if status_flags.contains(StatusFlags::O_NONBLOCK) {
            self.try_read(writer)
        } else {
            self.wait_events(IoEvents::IN, None, || self.try_read(writer))
        }
    }

    fn write_at(
        &self,
        _offset: usize,
        reader: &mut VmReader,
        _status_flags: StatusFlags,
    ) -> Result<usize> {
        self.channel.check_mounted()?;

        let reply_len = reader.remain();
        if reply_len < size_of::<ReplyHeader>() {
            return Err(errno!(EINVAL, "the FUSE reply is too short"));
        }
        let reply_header = reader.read_val::<ReplyHeader>()?;

        // Reference: <https://elixir.bootlin.com/linux/v7.3/source/fs/fuse/dev.c#L1906-L1933>
        const MAX_ERRNO: i32 = 512;
        if reply_header.len() as usize != reply_len {
            return Err(errno!(EINVAL, "the FUSE reply length is invalid"));
        }
        if reply_header.unique().as_u64() == 0 {
            // TODO: Support notifications from the server.
            return Err(errno!(EINVAL, "FUSE notifications are not supported"));
        }
        if !(1 - MAX_ERRNO..=0).contains(&reply_header.error()) {
            return Err(errno!(EINVAL, "the FUSE reply error is invalid"));
        }

        let request = self.channel.start_replying(reply_header.unique())?;
        request.finish_with_reply(&reply_header, reader)?;

        Ok(reply_len)
    }
}

impl PerOpenFileOps for FuseDevFile {
    fn check_seekable(&self) -> Result<()> {
        Err(errno!(ESPIPE, "the FUSE device is not seekable"))
    }

    fn is_offset_aware(&self) -> bool {
        false
    }
}
