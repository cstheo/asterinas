// SPDX-License-Identifier: MPL-2.0

//! Defines the core trait for FUSE protocol operations.

use core::num::NonZeroUsize;

use int_to_c_enum::TryFromInt;
use ostd::mm::{Infallible, VmReader, VmWriter};

use crate::{FuseResult, ReplyHeader, WriteReply};

/// A FUSE protocol operation with typed request and reply bodies.
///
/// Each implementer represents one request/reply pair defined by the FUSE protocol.
pub trait FuseOperation {
    /// Describes the successful reply produced by that operation.
    type Output;

    /// Returns the opcode identifying this operation's wire format.
    fn opcode(&self) -> FuseOpcode;

    /// Returns the request body length, excluding the `ReqHeader`.
    fn body_len(&self) -> usize {
        0
    }

    /// Writes the request body bytes into the transport buffer.
    ///
    /// The writer is positioned immediately after the `ReqHeader`.
    fn write_body(&mut self, _writer: &mut VmWriter<'_, Infallible>) -> FuseResult<()> {
        Ok(())
    }

    /// Returns the reply shape expected for this operation.
    fn reply_expectation(&self) -> ReplyExpectation;

    /// Parses the reply payload into [`Self::Output`].
    ///
    /// The reader is positioned at the start of the typed reply payload, after
    /// the `ReplyHeader`. Implementations must use `payload_len` to bound the
    /// bytes accepted from the server.
    fn parse_reply(
        payload_len: usize,
        reader: &mut VmReader<'_, Infallible>,
    ) -> FuseResult<Self::Output>;
}

/// A reply shape expected for a FUSE operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplyExpectation {
    /// No reply is expected for a one-way request.
    None,
    /// A reply contains only a `ReplyHeader` and no payload bytes.
    HeaderOnly,
    /// A reply contains a `ReplyHeader` and a fixed-size payload.
    FixedPayload(NonZeroUsize),
    /// A reply contains a `ReplyHeader` and up to the given payload bytes.
    VariablePayload(NonZeroUsize),
    /// A write-specific reply expectation that enables short-write reporting.
    ///
    /// The requested size is compared with the accepted byte count in
    /// [`crate::ops::write::WriteReply`] before a completion is reported.
    WritePayload { requested_size: usize },
}

impl ReplyExpectation {
    /// Returns a fixed-size payload reply expectation.
    ///
    /// A zero payload size is returned as [`Self::HeaderOnly`] so
    /// [`Self::FixedPayload`] cannot encode the same wire shape.
    pub fn payload(payload_size: usize) -> Self {
        let Some(payload_size) = NonZeroUsize::new(payload_size) else {
            return Self::HeaderOnly;
        };
        Self::FixedPayload(payload_size)
    }

    /// Returns a variable-size payload reply expectation.
    ///
    /// A zero maximum payload size is returned as [`Self::HeaderOnly`] so
    /// [`Self::VariablePayload`] cannot encode the same wire shape.
    pub fn variable_payload(max_payload_size: usize) -> Self {
        let Some(max_payload_size) = NonZeroUsize::new(max_payload_size) else {
            return Self::HeaderOnly;
        };
        Self::VariablePayload(max_payload_size)
    }

    /// Returns whether a reply of `reply_len` bytes that starts with
    /// `reply_header` has the expected shape.
    pub fn accepts(self, reply_header: &ReplyHeader, reply_len: usize) -> bool {
        let reply_header_len = reply_header.len() as usize;

        if reply_header_len != reply_len || reply_len < size_of::<ReplyHeader>() {
            return false;
        }

        let declared_payload_len = reply_header_len - size_of::<ReplyHeader>();

        // A request error reply contains only the common reply header.
        // Reference: <https://elixir.bootlin.com/linux/v6.18/source/fs/fuse/dev.c#L2250-L2253>
        if reply_header.error() != 0 {
            return declared_payload_len == 0;
        }

        match self {
            // A one-way request must not be answered.
            Self::None => false,
            Self::HeaderOnly => declared_payload_len == 0,
            Self::FixedPayload(expected_payload_len) => {
                declared_payload_len == expected_payload_len.get()
            }
            Self::VariablePayload(max_payload_len) => declared_payload_len <= max_payload_len.get(),
            Self::WritePayload { .. } => declared_payload_len == size_of::<WriteReply>(),
        }
    }
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq, TryFromInt)]
pub enum FuseOpcode {
    Lookup = 1,
    Forget = 2,
    Getattr = 3,
    Setattr = 4,
    Readlink = 5,
    Symlink = 6,
    Mknod = 8,
    Mkdir = 9,
    Unlink = 10,
    Rmdir = 11,
    Rename = 12,
    Link = 13,
    Open = 14,
    Read = 15,
    Write = 16,
    Statfs = 17,
    Release = 18,
    Fsync = 20,
    Setxattr = 21,
    Getxattr = 22,
    Listxattr = 23,
    Removexattr = 24,
    Flush = 25,
    Init = 26,
    Opendir = 27,
    Readdir = 28,
    Releasedir = 29,
    Fsyncdir = 30,
    Getlk = 31,
    Setlk = 32,
    Setlkw = 33,
    Access = 34,
    Create = 35,
    Interrupt = 36,
    Bmap = 37,
    Destroy = 38,
    Ioctl = 39,
    Poll = 40,
    NotifyReply = 41,
    BatchForget = 42,
    Fallocate = 43,
    Readdirplus = 44,
    Rename2 = 45,
    Lseek = 46,
    CopyFileRange = 47,
    SetupMapping = 48,
    RemoveMapping = 49,
    SyncFs = 50,
    Tmpfile = 51,
}
