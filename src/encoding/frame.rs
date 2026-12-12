use super::wire::{fingerprint, Pack, Unpack};
use crate::{NetError, Result};
use std::fmt;
use std::str::FromStr;

pub const HEADER_LEN: usize = 24;
pub const FRAME_HEADER_LEN: usize = 24;
pub const FOOTER_LEN: usize = 32;
pub const MAX_PAYLOAD: usize = 16 * 1024 * 1024;

const HEAD: &[u8; 4] = b"NPAR";
const BLOCK: &[u8; 4] = b"NPBL";
const END: &[u8; 4] = b"NPFT";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Version {
    V1,
    V2,
}

impl Version {
    pub fn code(self) -> u8 {
        match self {
            Self::V1 => 1,
            Self::V2 => 2,
        }
    }

    pub fn decode(code: u8, pos: u64) -> Result<Self> {
        match code {
            1 => Ok(Self::V1),
            2 => Ok(Self::V2),
            _ => Err(NetError::format(pos, format!("unsupported version {code}"))),
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v{}", self.code())
    }
}

impl FromStr for Version {
    type Err = NetError;

    fn from_str(text: &str) -> Result<Self> {
        match text {
            "v1" => Ok(Self::V1),
            "v2" => Ok(Self::V2),
            _ => Err(NetError::invalid(format!("unknown version {text}"))),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Kind {
    Dictionary,
    Reporters,
    Inventory,
    Observations,
    Gaps,
    Directory,
    /// Per-epoch reverse index from incoming `(target node, target port)`
    /// coordinates back to observation row positions.
    ReverseIndex,
}

impl Kind {
    pub fn code(self) -> u8 {
        match self {
            Self::Dictionary => 1,
            Self::Reporters => 2,
            Self::Inventory => 3,
            Self::Observations => 4,
            Self::Gaps => 5,
            Self::Directory => 6,
            Self::ReverseIndex => 7,
        }
    }

    pub fn decode(code: u8, pos: u64) -> Result<Self> {
        match code {
            1 => Ok(Self::Dictionary),
            2 => Ok(Self::Reporters),
            3 => Ok(Self::Inventory),
            4 => Ok(Self::Observations),
            5 => Ok(Self::Gaps),
            6 => Ok(Self::Directory),
            7 => Ok(Self::ReverseIndex),
            _ => Err(NetError::format(pos, format!("unknown frame kind {code}"))),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Dictionary => "dictionary",
            Self::Reporters => "reporters",
            Self::Inventory => "inventory",
            Self::Observations => "observations",
            Self::Gaps => "gaps",
            Self::Directory => "directory",
            Self::ReverseIndex => "reverse-index",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Header {
    pub version: Version,
    pub serial: u64,
}

fn expect_magic(input: &mut Unpack<'_>, magic: &[u8; 4]) -> Result<()> {
    let position = input.position();
    if input.bytes(4)? != magic {
        return Err(NetError::format(position, "unrecognized archive marker"));
    }
    Ok(())
}

fn reserved16(input: &mut Unpack<'_>) -> Result<()> {
    if input.u16()? != 0 {
        return Err(input.error("unsupported header flags"));
    }
    Ok(())
}

impl Header {
    pub fn encode(self) -> Vec<u8> {
        let mut buf = Pack::default();
        buf.bytes(HEAD);
        buf.u8(self.version.code());
        buf.u8(0);
        buf.u16(0);
        buf.u64(self.serial);
        let mut bytes = buf.take();
        bytes.extend_from_slice(&fingerprint(&bytes).to_le_bytes());
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut input = Unpack::new(bytes, 0);
        expect_magic(&mut input, HEAD)?;
        let version = Version::decode(input.u8()?, 4)?;
        if input.u8()? != 0 {
            return Err(input.error("unsupported header kind"));
        }
        reserved16(&mut input)?;
        let serial = input.u64()?;
        if input.u64()? != fingerprint(&bytes[..16]) {
            return Err(NetError::format(16, "header fingerprint mismatch"));
        }
        input.finish()?;
        if serial == 0 {
            return Err(NetError::format(8, "zero archive serial"));
        }
        Ok(Self { version, serial })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Frame {
    pub kind: Kind,
    pub version: Version,
    pub index: u32,
    pub length: u32,
    pub sum: u64,
}

impl Frame {
    pub fn new(kind: Kind, version: Version, index: u32, payload: &[u8]) -> Result<Self> {
        if payload.len() > MAX_PAYLOAD {
            return Err(NetError::Limit("frame payload exceeds maximum".into()));
        }
        Ok(Self {
            kind,
            version,
            index,
            length: payload.len() as u32,
            sum: fingerprint(payload),
        })
    }

    pub fn full_len(self) -> u64 {
        FRAME_HEADER_LEN as u64 + u64::from(self.length)
    }

    pub fn encode(self) -> Vec<u8> {
        let mut buf = Pack::default();
        buf.bytes(BLOCK);
        buf.u8(self.kind.code());
        buf.u8(self.version.code());
        buf.u16(0);
        buf.u32(self.index);
        buf.u32(self.length);
        buf.u64(self.sum);
        buf.take()
    }

    pub fn decode(bytes: &[u8], origin: u64) -> Result<Self> {
        let mut input = Unpack::new(bytes, origin);
        expect_magic(&mut input, BLOCK)?;
        let kind = Kind::decode(input.u8()?, input.position() - 1)?;
        let version = Version::decode(input.u8()?, input.position() - 1)?;
        reserved16(&mut input)?;
        let index = input.u32()?;
        let length = input.u32()?;
        let sum = input.u64()?;
        input.finish()?;
        if length as usize > MAX_PAYLOAD {
            return Err(NetError::format(origin, "frame payload exceeds maximum"));
        }
        Ok(Self { kind, version, index, length, sum })
    }

    pub fn verify(self, payload: &[u8], offset: u64) -> Result<()> {
        if payload.len() != self.length as usize || fingerprint(payload) != self.sum {
            return Err(NetError::format(offset, format!("frame {} fingerprint or length mismatch", self.index)));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Footer {
    pub directory_offset: u64,
    pub directory_len: u32,
    pub frame_count: u32,
    pub directory_sum: u64,
}

impl Footer {
    pub fn encode(self) -> Vec<u8> {
        let mut buf = Pack::default();
        buf.bytes(END);
        buf.u64(self.directory_offset);
        buf.u32(self.directory_len);
        buf.u32(self.frame_count);
        buf.u64(self.directory_sum);
        let mut bytes = buf.take();
        bytes.extend_from_slice(&(fingerprint(&bytes) as u32).to_le_bytes());
        bytes
    }

    pub fn decode(bytes: &[u8], origin: u64) -> Result<Self> {
        let mut input = Unpack::new(bytes, origin);
        expect_magic(&mut input, END)?;
        let directory_offset = input.u64()?;
        let directory_len = input.u32()?;
        let frame_count = input.u32()?;
        let directory_sum = input.u64()?;
        if input.u32()? != fingerprint(&bytes[..28]) as u32 {
            return Err(NetError::format(origin, "footer fingerprint mismatch"));
        }
        input.finish()?;
        if directory_offset < HEADER_LEN as u64
            || directory_offset.checked_add(u64::from(directory_len)) != Some(origin)
            || (directory_len as usize) < FRAME_HEADER_LEN
            || directory_len as usize > FRAME_HEADER_LEN + MAX_PAYLOAD
        {
            return Err(NetError::format(origin, "invalid terminal directory location"));
        }
        Ok(Self { directory_offset, directory_len, frame_count, directory_sum })
    }
}

