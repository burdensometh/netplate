use crate::{NetError, Result};

const BASIS: u64 = 0xcbf29ce484222325;
const PRIME: u64 = 0x100000001b3;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Fingerprint(u64);

impl Default for Fingerprint {
    fn default() -> Self {
        Self(BASIS)
    }
}

impl Fingerprint {
    pub fn update(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(PRIME);
        }
    }

    pub fn finish(self) -> u64 {
        self.0
    }
}

pub fn fingerprint(bytes: &[u8]) -> u64 {
    let mut hash = Fingerprint::default();
    hash.update(bytes);
    hash.finish()
}

#[derive(Default)]
pub(super) struct Pack {
    data: Vec<u8>,
}

impl Pack {
    pub(super) fn u8(&mut self, point: u8) {
        self.data.push(point);
    }

    pub(super) fn u16(&mut self, word: u16) {
        self.bytes(&word.to_le_bytes());
    }

    pub(super) fn u32(&mut self, word: u32) {
        self.bytes(&word.to_le_bytes());
    }

    pub(super) fn u64(&mut self, word: u64) {
        self.bytes(&word.to_le_bytes());
    }

    pub(super) fn var(&mut self, mut value: u64) {
        while value >= 128 {
            self.u8((value & 127) as u8 | 128);
            value >>= 7;
        }
        self.u8(value as u8);
    }

    pub(super) fn bytes(&mut self, bytes: &[u8]) {
        self.data.extend_from_slice(bytes);
    }

    pub(super) fn text(&mut self, text: &str) {
        self.var(text.len() as u64);
        self.bytes(text.as_bytes());
    }

    pub(super) fn take(self) -> Vec<u8> {
        self.data
    }

    pub(super) fn len(&self) -> usize {
        self.data.len()
    }
}

pub(super) struct Unpack<'a> {
    data: &'a [u8],
    next: usize,
    origin: u64,
}

impl<'a> Unpack<'a> {
    pub(super) fn new(data: &'a [u8], origin: u64) -> Self {
        Self { data, next: 0, origin }
    }

    pub(super) fn position(&self) -> u64 {
        self.origin.saturating_add(self.next as u64)
    }

    pub(super) fn remaining(&self) -> usize {
        self.data.len() - self.next
    }

    pub(super) fn error(&self, message: impl Into<String>) -> NetError {
        NetError::format(self.position(), message)
    }

    pub(super) fn bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        if len > self.remaining() {
            return Err(self.error(format!("expected {len} bytes, have {}", self.remaining())));
        }
        let bytes = &self.data[self.next..self.next + len];
        self.next += len;
        Ok(bytes)
    }

    pub(super) fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes(1)?[0])
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut word = [0; N];
        word.copy_from_slice(self.bytes(N)?);
        Ok(word)
    }

    pub(super) fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    pub(super) fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    pub(super) fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    pub(super) fn var(&mut self) -> Result<u64> {
        let start = self.position();
        let mut value = 0_u64;
        for shift in (0..=63).step_by(7) {
            let byte = self.u8()?;
            let digit = u64::from(byte & 127);
            if shift == 63 && (digit > 1 || byte & 128 != 0) {
                return Err(NetError::format(start, "integer exceeds 64 bits"));
            }
            value |= digit << shift;
            if byte & 128 == 0 {
                if digit == 0 && shift != 0 {
                    return Err(NetError::format(start, "non-canonical integer"));
                }
                return Ok(value);
            }
        }
        Err(NetError::format(start, "invalid integer"))
    }

    pub(super) fn v16(&mut self) -> Result<u16> {
        u16::try_from(self.var()?).map_err(|_| self.error("port exceeds 16 bits"))
    }

    pub(super) fn v32(&mut self) -> Result<u32> {
        u32::try_from(self.var()?).map_err(|_| self.error("number exceeds 32 bits"))
    }

    pub(super) fn string(&mut self) -> Result<String> {
        let count = self.limited_count(1024, 1)?;
        let start = self.position();
        let bytes = self.bytes(count)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| NetError::format(start, "invalid UTF-8"))
    }

    pub(super) fn limited_count(&mut self, count_limit: usize, row_floor: usize) -> Result<usize> {
        let count = usize::try_from(self.var()?).map_err(|_| self.error("count does not fit"))?;
        if count > count_limit || count > self.remaining() / row_floor {
            return Err(self.error(format!("count {count} exceeds block bounds")));
        }
        Ok(count)
    }

    pub(super) fn finish(&self) -> Result<()> {
        if self.remaining() != 0 {
            return Err(self.error(format!("{} unexpected bytes", self.remaining())));
        }
        Ok(())
    }
}

