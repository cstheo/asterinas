// SPDX-License-Identifier: MPL-2.0

//! Inode cache of FUSE file systems.

#![short_vis_path::add(fuse)]

use aster_fuse::{EntryReply, FuseNodeId};
use hashbrown::HashMap;

use super::{
    super::{session::AttrVersion, transport::FuseTransport},
    FuseFs, FuseInode,
};
use crate::prelude::*;

/// In-memory inode cache keyed by FUSE node ID.
pub(in fuse) struct InodeCache<T: FuseTransport> {
    inodes: RwMutex<HashMap<FuseNodeId, Weak<FuseInode<T>>>>,
}

impl<T: FuseTransport> InodeCache<T> {
    pub(in fuse) fn new(root: &Arc<FuseInode<T>>) -> Self {
        let inodes = RwMutex::new(HashMap::from_iter([(root.nodeid(), Arc::downgrade(root))]));
        Self { inodes }
    }

    /// Looks up an inode by FUSE node ID and validates its generation.
    pub(in fuse) fn lookup_inode(
        &self,
        lookup_reply: EntryReply,
        request_attr_version: AttrVersion,
        fs: &Arc<FuseFs<T>>,
    ) -> Result<Arc<FuseInode<T>>> {
        let nodeid = lookup_reply.nodeid();

        // An `EntryReply` carries a new lookup reference even when the inode is
        // already cached, so cache hits still need to commit the reply.
        if let Some(inode) = self
            .inodes
            .read()
            .get(&nodeid)
            .and_then(Weak::upgrade)
            .filter(|inode| inode.generation() == lookup_reply.generation())
        {
            // Reusing a cached inode can still fail while committing the
            // returned attributes, because a size or mtime change may require
            // page-cache resize or invalidation. There is no local recovery
            // path for those page-cache errors, so propagate them to the
            // lookup caller.
            inode.update_from_entry_reply(&lookup_reply, request_attr_version)?;
            return Ok(inode);
        }

        // Recheck after taking the write lock because another thread may have
        // inserted the inode while this lookup waited for exclusive access.
        let mut inode_cache = self.inodes.write();
        if let Some(inode) = inode_cache
            .get(&nodeid)
            .and_then(Weak::upgrade)
            .filter(|inode| inode.generation() == lookup_reply.generation())
        {
            drop(inode_cache);
            // See the first cache-hit path above for why committing a fresh
            // `EntryReply` to a cached inode may still fail.
            inode.update_from_entry_reply(&lookup_reply, request_attr_version)?;
            return Ok(inode);
        }

        let inode = FuseInode::new_from_entry_reply(lookup_reply, fs);
        inode_cache.insert(nodeid, Arc::downgrade(&inode));

        Ok(inode)
    }

    /// Inserts an inode by FUSE node ID.
    pub(in fuse) fn insert_inode(&self, inode: &Arc<FuseInode<T>>) {
        self.inodes
            .write()
            .insert(inode.nodeid(), Arc::downgrade(inode));
    }

    pub(in fuse) fn remove_inode(&self, inode: &FuseInode<T>) -> Option<Weak<FuseInode<T>>> {
        let nodeid = inode.nodeid();
        let mut inodes = self.inodes.write();

        if inodes
            .get(&nodeid)
            .is_some_and(|cached_inode| cached_inode.ptr_eq(&inode.weak_self))
        {
            return inodes.remove(&nodeid);
        }

        None
    }
}
