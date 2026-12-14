// SPDX-License-Identifier: MPL-2.0

//! The mounted FUSE file system.

use aster_fuse::{
    EntryReply, FUSE_ROOT_ID, Kstatfs, StatfsOperation, ops::lookup::LookupOperation,
};
use device_id::DeviceId;

use super::{
    inode::{FuseInode, InodeCache},
    session::{AttrVersion, FuseSession},
    transport::FuseTransport,
};
use crate::{
    fs::{
        file::InodeMode,
        pseudofs::AnonDeviceId,
        utils::NAME_MAX,
        vfs::{
            file_system::{FileSystem, FsEventSubscriberStats, SuperBlock},
            inode::Inode,
        },
    },
    prelude::*,
    vm::page_cache::ErrorRecord,
};

/// The magic number that `statfs` reports for FUSE file systems.
const FUSE_SUPER_MAGIC: u64 = 0x6573_5546;

/// The block size of FUSE file systems, unless the server reports another.
pub(super) const BLOCK_SIZE: usize = 4096;

/// A mounted FUSE file system whose server is reached through `T`.
pub(super) struct FuseFs<T: FuseTransport> {
    name: &'static str,
    source: String,
    sb: SuperBlock,
    root: Arc<FuseInode<T>>,
    session: Arc<FuseSession<T>>,
    inode_cache: InodeCache<T>,
    /// Writeback errors shared by all inode page caches on this instance.
    fs_error_record: Arc<ErrorRecord>,
    fs_event_subscriber_stats: FsEventSubscriberStats,
}

impl<T: FuseTransport> FuseFs<T> {
    /// Creates a file system of type `name` that is served through `session`.
    ///
    /// The statistics and the root inode are queried from the server.
    pub(super) fn new(
        name: &'static str,
        source: String,
        session: Arc<FuseSession<T>>,
    ) -> Result<Arc<Self>> {
        let container_dev_id = alloc_device_id();
        let statfs = session.do_fuse_op(FUSE_ROOT_ID, StatfsOperation)?.st();

        // TODO: Update the super block fields based on `statfs` reply.
        // For now, we set only the fields required by VFS when mounting the filesystem.
        // No update is made for these fields later.
        let sb = SuperBlock::from((container_dev_id, statfs));

        let root_entry = session.do_fuse_op(FUSE_ROOT_ID, LookupOperation::new("."))?;
        let attr_version = session.bump_attr_version();

        Ok(Self::new_with_root(
            name,
            source,
            session,
            sb,
            |weak_fs, fs_error_record| {
                FuseInode::new_root(
                    root_entry,
                    weak_fs,
                    container_dev_id,
                    attr_version,
                    fs_error_record,
                )
            },
        ))
    }

    /// Creates a file system of type `name` that is served through `session`.
    ///
    /// The root is a directory of the given mode. No request is sent, so the
    /// server does not have to be running yet.
    pub(super) fn new_with_root_mode(
        name: &'static str,
        source: String,
        session: Arc<FuseSession<T>>,
        root_mode: InodeMode,
    ) -> Arc<Self> {
        let container_dev_id = alloc_device_id();
        // FIXME: Report the statistics of the server in `statfs`.
        let sb = SuperBlock::new(FUSE_SUPER_MAGIC, BLOCK_SIZE, NAME_MAX, container_dev_id);
        let attr_version = session.bump_attr_version();

        Self::new_with_root(name, source, session, sb, |weak_fs, fs_error_record| {
            FuseInode::new_root_dir(
                root_mode,
                weak_fs,
                container_dev_id,
                attr_version,
                fs_error_record,
            )
        })
    }

    fn new_with_root(
        name: &'static str,
        source: String,
        session: Arc<FuseSession<T>>,
        sb: SuperBlock,
        new_root_fn: impl FnOnce(Weak<Self>, &Arc<ErrorRecord>) -> Arc<FuseInode<T>>,
    ) -> Arc<Self> {
        let fs_error_record = Arc::new(ErrorRecord::default());

        Arc::new_cyclic(|weak_fs| {
            let root = new_root_fn(weak_fs.clone(), &fs_error_record);
            let inode_cache = InodeCache::new(&root);

            Self {
                name,
                source,
                sb,
                root,
                session,
                inode_cache,
                fs_error_record,
                fs_event_subscriber_stats: FsEventSubscriberStats::new(),
            }
        })
    }

    pub(super) fn session(&self) -> &Arc<FuseSession<T>> {
        &self.session
    }

    pub(super) fn fs_error_record(&self) -> &Arc<ErrorRecord> {
        &self.fs_error_record
    }

    /// Returns the device ID of this mount.
    pub(super) fn container_device_id(&self) -> DeviceId {
        self.sb.container_dev_id
    }

    /// Reads an inode from a FUSE entry reply via the inode cache.
    pub(super) fn lookup_inode_from_cache(
        self: &Arc<Self>,
        lookup_reply: EntryReply,
        request_attr_version: AttrVersion,
    ) -> Result<Arc<FuseInode<T>>> {
        self.inode_cache
            .lookup_inode(lookup_reply, request_attr_version, self)
    }

    /// Inserts a newly created inode into the inode cache.
    pub(super) fn insert_inode_to_cache(&self, inode: &Arc<FuseInode<T>>) {
        self.inode_cache.insert_inode(inode);
    }

    /// Removes an inode from the cache if it is still the cached entry.
    pub(super) fn remove_inode_from_cache(
        &self,
        inode: &FuseInode<T>,
    ) -> Option<Weak<FuseInode<T>>> {
        self.inode_cache.remove_inode(inode)
    }
}

fn alloc_device_id() -> DeviceId {
    AnonDeviceId::acquire()
        .expect("no device ID is available for FUSE")
        .id()
}

impl From<(DeviceId, Kstatfs)> for SuperBlock {
    fn from((container_dev_id, statfs): (DeviceId, Kstatfs)) -> Self {
        let mut sb = SuperBlock::new(FUSE_SUPER_MAGIC, BLOCK_SIZE, NAME_MAX, container_dev_id);

        sb.blocks = statfs.blocks() as usize;
        sb.bfree = statfs.bfree() as usize;
        sb.bavail = statfs.bavail() as usize;
        sb.files = statfs.files() as usize;
        sb.ffree = statfs.ffree() as usize;
        sb.bsize = statfs.bsize() as usize;
        sb.namelen = statfs.namelen() as usize;
        sb.frsize = statfs.frsize() as usize;
        sb
    }
}

impl<T: FuseTransport> FileSystem for FuseFs<T> {
    fn name(&self) -> &'static str {
        self.name
    }

    fn source(&self) -> Option<&str> {
        Some(&self.source)
    }

    // TODO: Implement `sync` by issuing `fsync` to open files and syncing the device if supported.
    fn sync(&self) -> Result<()> {
        Ok(())
    }

    fn root_inode(&self) -> Arc<dyn Inode> {
        self.root.clone()
    }

    fn sb(&self) -> SuperBlock {
        self.sb.clone()
    }

    fn max_name_len(&self) -> usize {
        self.sb.namelen
    }

    fn fs_event_subscriber_stats(&self) -> &FsEventSubscriberStats {
        &self.fs_event_subscriber_stats
    }
}
