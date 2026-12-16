//! Native two-level OTable backing avoids multi-megabyte contiguous RAM.
use super::*;
use crate::protocol::svga::OTABLE_MAX_BYTES;

const CHUNK_BYTES: usize = 65536;
const CHUNKS: usize = OTABLE_MAX_BYTES / CHUNK_BYTES;
const PAGE: usize = 4096;
const LEAF_ENTRIES: usize = PAGE / 8;
const LEAVES: usize = (OTABLE_MAX_BYTES / PAGE).div_ceil(LEAF_ENTRIES);

pub(super) struct ObjectTable {
    chunks: NonNull<Memory>,
    initialized: usize,
    pages: Memory,
}

impl ObjectTable {
    pub(super) fn new(owner: &Owner) -> Result<Self, NTSTATUS> {
        let pages = owner.memory((1 + LEAVES) * PAGE)?;
        // SAFETY: PASSIVE storage for owned Memory values, initialized one at
        // a time. No table is visible to the device until construction ends.
        let chunks = unsafe {
            NonNull::new(
                ExAllocatePool2(THUFUR_NONPAGED, (CHUNKS * size_of::<Memory>()) as u64, TAG)
                    .cast::<Memory>(),
            )
            .ok_or(THUFUR_NO_MEMORY)?
        };
        let mut table = Self {
            chunks,
            initialized: 0,
            pages,
        };
        for leaf in 0..LEAVES {
            let ppn = (table.pages.physical + ((leaf + 1) * PAGE) as u64) / PAGE as u64;
            table.pages.write(leaf * 8, &ppn.to_le_bytes());
        }
        for index in 0..CHUNKS {
            let chunk = owner.memory(CHUNK_BYTES)?;
            let physical = chunk.physical;
            // SAFETY: This array slot is unpublished and previously unused;
            // the initialized count makes partial construction reversible.
            unsafe { table.chunks.as_ptr().add(index).write(chunk) };
            table.initialized += 1;
            for page in 0..CHUNK_BYTES / PAGE {
                let n = index * (CHUNK_BYTES / PAGE) + page;
                let at = (1 + n / LEAF_ENTRIES) * PAGE + (n % LEAF_ENTRIES) * 8;
                let ppn = physical / PAGE as u64 + page as u64;
                table.pages.write(at, &ppn.to_le_bytes());
            }
        }
        Ok(table)
    }

    pub(super) fn physical(&self) -> u64 {
        self.pages.physical
    }
}

impl Drop for ObjectTable {
    fn drop(&mut self) {
        // SAFETY: Failed construction has never published a table. Runtime
        // field order drains the adapter before destroying published tables.
        unsafe {
            for index in 0..self.initialized {
                ptr::drop_in_place(self.chunks.as_ptr().add(index));
            }
            ExFreePoolWithTag(self.chunks.as_ptr().cast(), TAG);
        }
    }
}
