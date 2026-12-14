// SPDX-License-Identifier: MPL-2.0

//! The `fuse` file system type.

#![short_vis_path::add(fuse)]

use super::{
    super::{fs::FuseFs, session::FuseSession},
    channel::{DevChannel, DevTransport},
    file::FuseDevFile,
};
use crate::{
    fs::{
        file::{
            InodeHandle, InodeMode, InodeType,
            file_table::{FileDesc, RawFileDesc},
        },
        vfs::{
            file_system::FileSystem,
            registry::{FsCreationCtx, FsProperties, FsType},
        },
    },
    prelude::*,
};

/// The `fuse` file system type.
///
/// A `fuse` file system is served by the process that holds the open file of
/// `/dev/fuse` named by the `fd` mount option.
pub(in fuse) struct FuseFsType;

impl FsType for FuseFsType {
    type Key = ();

    fn name(&self) -> &'static str {
        "fuse"
    }

    fn properties(&self) -> FsProperties {
        FsProperties::empty()
    }

    fn create(&self, fs_creation_ctx: &mut FsCreationCtx) -> Result<Arc<dyn FileSystem>> {
        let options = MountOptions::parse(fs_creation_ctx.args())?;
        let channel = find_channel(fs_creation_ctx, options.fd)?;

        let transport = Arc::new(DevTransport::new(channel)?);
        let session = FuseSession::new(transport)?;
        let source = fs_creation_ctx.source().unwrap_or_default().to_string();

        Ok(FuseFs::new_with_root_mode(
            self.name(),
            source,
            session,
            options.root_mode,
        ))
    }

    fn sysnode(&self) -> Option<Arc<dyn aster_systree::SysNode>> {
        None
    }
}

/// Finds the channel of the open file of `/dev/fuse` that `fd` refers to.
fn find_channel(fs_creation_ctx: &FsCreationCtx, fd: FileDesc) -> Result<Arc<DevChannel>> {
    let task_ctx = fs_creation_ctx
        .ctx()
        .ok_or_else(|| errno!(EINVAL, "a FUSE mount needs the file table of a task"))?;
    let file_table = task_ctx.thread_local.borrow_file_table();
    let file_table = file_table.read();

    file_table
        .get_file(fd)
        .ok()
        .and_then(|file| file.downcast_ref::<InodeHandle>())
        .and_then(|inode_handle| {
            inode_handle
                .downcast_open_file::<FuseDevFile>()
                .ok()
                .flatten()
        })
        .map(|dev_file| dev_file.channel().clone())
        .ok_or_else(|| errno!(EINVAL, "the `fd` mount option is not a FUSE device"))
}

/// The mount options of a `fuse` file system.
struct MountOptions {
    /// The file descriptor of the open file of `/dev/fuse`.
    fd: FileDesc,
    /// The permission bits of the root directory.
    root_mode: InodeMode,
}

impl MountOptions {
    /// Parses the comma-separated options given to `mount(2)`.
    ///
    /// Reference: <https://elixir.bootlin.com/linux/v6.18/source/fs/fuse/inode.c#L789-L900>
    fn parse(args: Option<&str>) -> Result<Self> {
        let mut fd = None;
        let mut root_mode = None;
        let mut has_user_id = false;
        let mut has_group_id = false;

        for option in args.unwrap_or_default().split(',') {
            let (key, value) = option.split_once('=').unwrap_or((option, ""));
            match key {
                "" => {}
                "fd" => fd = Some(parse_fd(value)?),
                "rootmode" => root_mode = Some(parse_u32(value, 8)?),
                // FIXME: Restrict the access to the user that mounts the file
                // system, unless `allow_other` is specified.
                "user_id" => {
                    parse_u32(value, 10)?;
                    has_user_id = true;
                }
                "group_id" => {
                    parse_u32(value, 10)?;
                    has_group_id = true;
                }
                "allow_other" => {}
                // The VFS checks permissions against the cached attributes
                // whether or not `default_permissions` is specified.
                "default_permissions" => {}
                _ => return Err(errno!(EINVAL, "unknown FUSE mount option")),
            }
        }

        let (Some(fd), Some(root_mode), true, true) = (fd, root_mode, has_user_id, has_group_id)
        else {
            return Err(errno!(
                EINVAL,
                "the `fd`, `rootmode`, `user_id` and `group_id` mount options are required"
            ));
        };

        // FIXME: Linux also accepts roots that are not directories.
        if InodeType::from_raw_mode(root_mode as u16)? != InodeType::Dir {
            return Err(errno!(EINVAL, "the FUSE root is not a directory"));
        }

        Ok(Self {
            fd,
            root_mode: InodeMode::from_bits_truncate(root_mode as u16),
        })
    }
}

fn parse_fd(value: &str) -> Result<FileDesc> {
    value
        .parse::<RawFileDesc>()
        .ok()
        .and_then(|raw_fd| FileDesc::try_from(raw_fd).ok())
        .ok_or_else(|| errno!(EINVAL, "invalid `fd` of a FUSE mount"))
}

fn parse_u32(value: &str, radix: u32) -> Result<u32> {
    u32::from_str_radix(value, radix)
        .map_err(|_| errno!(EINVAL, "invalid value of a FUSE mount option"))
}
