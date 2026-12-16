//! Same-kind copies retain their entire range in one idempotent packet.
use super::*;

impl<R: FnMut(u64, &mut [u8]) -> Result<(), Error>> Compiler<'_, '_, R> {
    pub(super) fn copy(
        &mut self,
        source: u64,
        destination: u64,
        bytes: u64,
        system: bool,
    ) -> Result<(), Error> {
        if !system {
            if bytes > self.environment.segment {
                return Err(Error::Invalid);
            }
            let first = self.local(source, false)?;
            let target = self.local(destination, true)?;
            // Physically accessed VidMm allocations occupy contiguous segment
            // ranges. Validate the whole mapping before emitting their COPY.
            for at in (PAGE_BYTES..bytes).step_by(PAGE_BYTES as usize) {
                if self.local(source + at, false)? != first + at
                    || self.local(destination + at, true)? != target + at
                {
                    return Err(Error::Invalid);
                }
            }
            return self.emit(
                Paging {
                    command: PAGING_COPY,
                    offset: target,
                    bytes,
                    ..Paging::default()
                },
                &[first],
                false,
            );
        }
        let count = usize::try_from(bytes / 4096).map_err(|_| Error::Buffer)?;
        let p = Paging {
            command: PAGING_COPY,
            flags: 1,
            bytes,
            ..Paging::default()
        };
        let n = p
            .encode_pages(
                core::iter::repeat_n(0, count.checked_mul(2).ok_or(Error::Buffer)?),
                &mut self.output[self.used..],
            )
            .ok_or(Error::Buffer)?;
        // Fill the unpublished page lists directly; no relay or second
        // address array is needed, even for a multipass-sized transfer.
        for (kind, base) in [source, destination].into_iter().enumerate() {
            for i in 0..count {
                let t = self.translation(base + i as u64 * 4096, kind == 1)?;
                let Pte::System { address, .. } = t.page else {
                    return Err(Error::Invalid);
                };
                if address & 4095 != 0 || t.bytes < 4096 {
                    return Err(Error::Invalid);
                }
                let at = self.used + 32 + (kind * count + i) * 8;
                self.output[at..at + 8].copy_from_slice(&address.to_le_bytes());
            }
        }
        Paging::decode(
            &self.output[self.used..self.used + n],
            self.environment.segment,
        )
        .map_err(|_| Error::Invalid)?;
        self.used += n;
        self.packets += 1;
        Ok(())
    }
}
