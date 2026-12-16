//! PASSIVE object transactions never retain the interrupt state lock while waiting.
use super::*;

pub(in crate::bindings) struct Transaction<'a>(&'a ExecutionNode);

impl Owner {
    pub(in crate::bindings) fn transaction(&self, node: Node) -> Result<Transaction<'_>, NTSTATUS> {
        let engine = &self.runtime().nodes[node.ordinal() as usize];
        // SAFETY: The runtime pins this initialized mutex. Only PASSIVE object
        // DDIs acquire it; the ISR, DPC and reset entry never wait on it.
        let status = unsafe {
            KeWaitForSingleObject(
                engine.transaction.get().cast(),
                THUFUR_EXECUTIVE,
                THUFUR_KERNEL_MODE,
                0,
                ptr::null_mut(),
            )
        };
        if status == THUFUR_SUCCESS {
            Ok(Transaction(engine))
        } else {
            Err(status)
        }
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        // SAFETY: This thread owns one successful mutex acquisition.
        unsafe { KeReleaseMutex(self.0.transaction.get(), 0) };
    }
}
