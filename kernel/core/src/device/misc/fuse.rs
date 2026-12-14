// SPDX-License-Identifier: MPL-2.0

//! The `/dev/fuse` misc device.
//!
//! FUSE servers open this device to exchange messages with the file systems
//! that they serve.

use device_id::{DeviceId, MinorId};

use crate::{
    device::{Device, DeviceType, registry::char},
    fs::{devtmpfs::DevtmpfsNodeMeta, file::PerOpenFileOps, fuse::FuseDevFile},
    prelude::*,
};

// Reference: <https://elixir.bootlin.com/linux/v6.18/source/include/linux/miscdevice.h#L62>
const FUSE_MINOR: u32 = 229;

/// The `/dev/fuse` device.
#[derive(Debug)]
struct FuseDevice {
    id: DeviceId,
}

impl FuseDevice {
    fn new() -> Arc<Self> {
        let major = super::MISC_MAJOR.get().unwrap().get();
        let minor = MinorId::new(FUSE_MINOR);

        let id = DeviceId::new(major, minor);
        Arc::new(Self { id })
    }
}

impl Device for FuseDevice {
    fn type_(&self) -> DeviceType {
        DeviceType::Char
    }

    fn id(&self) -> DeviceId {
        self.id
    }

    fn devtmpfs_meta(&self) -> Option<DevtmpfsNodeMeta> {
        Some(DevtmpfsNodeMeta::new("fuse").unwrap())
    }

    fn open(&self) -> Result<Box<dyn PerOpenFileOps>> {
        Ok(Box::new(FuseDevFile::new()))
    }
}

pub(super) fn init_in_first_kthread() {
    char::register(FuseDevice::new()).unwrap();
}
