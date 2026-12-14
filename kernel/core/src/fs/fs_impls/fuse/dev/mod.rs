// SPDX-License-Identifier: MPL-2.0

//! FUSE file systems whose servers run in user space.
//!
//! A server opens `/dev/fuse`, which gives it a [`FuseDevFile`], and passes
//! the file descriptor to `mount(2)` to create a `fuse` file system. From
//! then on, the server reads the requests of the file system from the file
//! and writes its replies to the file.
//!
//! The two ends meet in a [`DevChannel`](channel::DevChannel). The client
//! submits requests through a [`DevTransport`](channel::DevTransport), and
//! the server takes them through the [`FuseDevFile`].

mod channel;
mod file;
mod fs_type;
mod request;

pub(crate) use self::file::FuseDevFile;
pub(super) use self::fs_type::FuseFsType;
