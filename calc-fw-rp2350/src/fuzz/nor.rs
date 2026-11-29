//! `embedded-storage` / `embedded-storage-async` NOR flash traits for `TearFlash`.
//!
//! A thin adapter over the byte-addressed `read`, `erase` and `program` of the model, with the
//! sizes of the RP2350 in embassy-rp 0.10 (blocking `READ_SIZE` 1, async `READ_SIZE` 4,
//! `WRITE_SIZE` 1, `ERASE_SIZE` 4096). Range and alignment errors come from the crate's check
//! helpers, before the model is touched. Used by STR1-T3.
//!
//! The adapter needs a model built with an erase unit of 4096 bytes (`ERASE_SIZE`). It panics at
//! the first `erase` on a model with another erase unit.
#![allow(dead_code)] // STR1-T3 uses this; until then only the tests do.

use super::flash::{Cut, TearFlash};
use embedded_storage::nor_flash::{
    check_erase, check_write, ErrorType, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash,
};

/// A NOR flash error: a bad argument, or a power cut in the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NorError {
    Arg(NorFlashErrorKind),
    Cut,
}

impl NorFlashError for NorError {
    fn kind(&self) -> NorFlashErrorKind {
        match self {
            NorError::Arg(k) => *k,
            NorError::Cut => NorFlashErrorKind::Other,
        }
    }
}

impl NorFlashError for Cut {
    fn kind(&self) -> NorFlashErrorKind {
        NorFlashErrorKind::Other
    }
}

impl From<Cut> for NorError {
    fn from(_: Cut) -> Self {
        NorError::Cut
    }
}

impl From<NorFlashErrorKind> for NorError {
    fn from(k: NorFlashErrorKind) -> Self {
        NorError::Arg(k)
    }
}

const READ_SIZE: usize = 1;
const ASYNC_READ_SIZE: usize = 4;
const WRITE_SIZE: usize = 1;
const ERASE_SIZE: usize = 4096;

fn assert_erase_unit(f: &TearFlash) {
    assert_eq!(
        f.erase_size(),
        ERASE_SIZE,
        "the NOR adapter needs a TearFlash with a 4096-byte erase unit"
    );
}

fn check_slice(
    capacity: usize,
    align: usize,
    offset: u32,
    len: usize,
) -> Result<(), NorFlashErrorKind> {
    let offset = offset as usize;
    if len > capacity || offset > capacity - len {
        return Err(NorFlashErrorKind::OutOfBounds);
    }
    if offset % align != 0 || len % align != 0 {
        return Err(NorFlashErrorKind::NotAligned);
    }
    Ok(())
}

impl ErrorType for TearFlash {
    type Error = NorError;
}

impl ReadNorFlash for TearFlash {
    const READ_SIZE: usize = READ_SIZE;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), NorError> {
        check_slice(self.size(), READ_SIZE, offset, bytes.len())?;
        TearFlash::read(self, offset as usize, bytes)?;
        Ok(())
    }

    fn capacity(&self) -> usize {
        self.size()
    }
}

impl NorFlash for TearFlash {
    const WRITE_SIZE: usize = WRITE_SIZE;
    const ERASE_SIZE: usize = ERASE_SIZE;

    fn erase(&mut self, from: u32, to: u32) -> Result<(), NorError> {
        assert_erase_unit(self);
        check_erase(self, from, to)?;
        TearFlash::erase(self, from as usize, to as usize)?;
        Ok(())
    }

    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), NorError> {
        check_write(self, offset, bytes.len())?;
        self.program(offset as usize, bytes)?;
        Ok(())
    }
}

impl embedded_storage_async::nor_flash::ReadNorFlash for TearFlash {
    const READ_SIZE: usize = ASYNC_READ_SIZE;

    async fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), NorError> {
        check_slice(self.size(), ASYNC_READ_SIZE, offset, bytes.len())?;
        TearFlash::read(self, offset as usize, bytes)?;
        Ok(())
    }

    fn capacity(&self) -> usize {
        self.size()
    }
}

impl embedded_storage_async::nor_flash::NorFlash for TearFlash {
    const WRITE_SIZE: usize = WRITE_SIZE;
    const ERASE_SIZE: usize = ERASE_SIZE;

    async fn erase(&mut self, from: u32, to: u32) -> Result<(), NorError> {
        assert_erase_unit(self);
        check_erase(self, from, to)?;
        TearFlash::erase(self, from as usize, to as usize)?;
        Ok(())
    }

    async fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), NorError> {
        check_write(self, offset, bytes.len())?;
        self.program(offset as usize, bytes)?;
        Ok(())
    }
}

/// A program can clear bits in a byte that is already programmed (new = old AND data), as on
/// real NOR. sequential-storage's queue `pop` needs this: it programs the item's CRC to 0.
impl embedded_storage_async::nor_flash::MultiwriteNorFlash for TearFlash {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fuzz::flash::Profile;
    use embassy_futures::block_on;
    use embedded_storage_async::nor_flash::{
        NorFlash as ANorFlash, ReadNorFlash as AReadNorFlash,
    };

    fn flash() -> TearFlash {
        TearFlash::new(3 * 4096, 4096, Profile::Clean, 1)
    }

    fn snapshot(f: &mut TearFlash) -> Vec<u8> {
        let mut b = vec![0; f.size()];
        TearFlash::read(f, 0, &mut b).unwrap();
        b
    }

    #[test]
    #[should_panic(expected = "4096-byte erase unit")]
    fn a_model_with_another_erase_unit_is_refused() {
        let mut f = TearFlash::new(2 * 8192, 8192, Profile::Clean, 1);
        let _ = NorFlash::erase(&mut f, 0, 8192);
    }

    #[test]
    fn capacity_and_sizes() {
        let f = flash();
        assert_eq!(ReadNorFlash::capacity(&f), 3 * 4096);
        assert_eq!(AReadNorFlash::capacity(&f), 3 * 4096);
        assert_eq!(<TearFlash as ReadNorFlash>::READ_SIZE, 1);
        assert_eq!(<TearFlash as AReadNorFlash>::READ_SIZE, 4);
        assert_eq!(<TearFlash as NorFlash>::WRITE_SIZE, 1);
        assert_eq!(<TearFlash as NorFlash>::ERASE_SIZE, 4096);
    }

    #[test]
    fn blocking_round_trip() {
        let mut f = flash();
        NorFlash::write(&mut f, 5, &[0x12, 0x34]).unwrap();
        let mut b = [0; 3];
        ReadNorFlash::read(&mut f, 4, &mut b).unwrap();
        assert_eq!(b, [0xFF, 0x12, 0x34]);
        NorFlash::erase(&mut f, 0, 4096).unwrap();
        ReadNorFlash::read(&mut f, 4, &mut b).unwrap();
        assert_eq!(b, [0xFF; 3]);
    }

    #[test]
    fn async_round_trip() {
        let mut f = flash();
        block_on(async {
            ANorFlash::write(&mut f, 8, &[1, 2, 3, 4]).await.unwrap();
            let mut b = [0; 4];
            AReadNorFlash::read(&mut f, 8, &mut b).await.unwrap();
            assert_eq!(b, [1, 2, 3, 4]);
            // async reads are 4-aligned
            assert_eq!(
                AReadNorFlash::read(&mut f, 9, &mut b).await,
                Err(NorError::Arg(NorFlashErrorKind::NotAligned))
            );
            ANorFlash::erase(&mut f, 0, 4096).await.unwrap();
            AReadNorFlash::read(&mut f, 8, &mut b).await.unwrap();
            assert_eq!(b, [0xFF; 4]);
        });
    }

    #[test]
    fn bad_erase_errors_and_leaves_the_model_untouched() {
        let mut f = flash();
        NorFlash::write(&mut f, 0, &[0; 16]).unwrap();
        let before = snapshot(&mut f);
        let work = f.work;
        let mis = Err(NorError::Arg(NorFlashErrorKind::NotAligned));
        let oob = Err(NorError::Arg(NorFlashErrorKind::OutOfBounds));
        assert_eq!(NorFlash::erase(&mut f, 1, 4096), mis);
        assert_eq!(NorFlash::erase(&mut f, 0, 100), mis);
        assert_eq!(NorFlash::erase(&mut f, 0, 4 * 4096), oob);
        assert_eq!(NorFlash::erase(&mut f, 4096, 0), oob);
        assert_eq!(block_on(ANorFlash::erase(&mut f, 1, 4096)), mis);
        assert_eq!(block_on(ANorFlash::erase(&mut f, 0, 4 * 4096)), oob);
        assert_eq!(NorFlash::write(&mut f, 3 * 4096, &[0]), oob);
        assert_eq!(ReadNorFlash::read(&mut f, 3 * 4096 - 1, &mut [0; 2]), oob);
        assert_eq!(snapshot(&mut f), before);
        assert_eq!(f.work, work);
    }

    #[test]
    fn a_cut_during_write_errs_and_kills_the_model_until_power_cycle() {
        let mut f = flash();
        f.arm(2);
        let e = NorFlash::write(&mut f, 0, &[0; 8]).unwrap_err();
        assert_eq!(e, NorError::Cut);
        assert_eq!(e.kind(), NorFlashErrorKind::Other);
        assert!(f.is_dead());
        assert_eq!(ReadNorFlash::read(&mut f, 0, &mut [0; 1]), Err(NorError::Cut));
        assert_eq!(NorFlash::erase(&mut f, 0, 4096), Err(NorError::Cut));
        assert_eq!(block_on(ANorFlash::write(&mut f, 0, &[0])), Err(NorError::Cut));
        f.power_cycle();
        let mut b = [0; 2];
        ReadNorFlash::read(&mut f, 0, &mut b).unwrap();
        assert_eq!(b, [0, 0]);
    }
}
