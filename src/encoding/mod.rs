mod blocks;
mod directory;
mod frame;
mod reverse;
mod scan;
mod wire;

pub use blocks::{
    decode_observation_row_at, encode_observations_with_offsets, Block, BlockDescription,
    ObservationPage,
};
pub use directory::{Directory, Entry, Lookup};
pub use frame::{Footer, Frame, Header, Kind, Version, FOOTER_LEN, FRAME_HEADER_LEN, HEADER_LEN, MAX_PAYLOAD};
pub use reverse::{ReverseIndexPage, ReverseRecord};
pub use scan::{parse_frame_header, HeaderRecord, PhysicalScan, ScanEnd};
pub use wire::{fingerprint, Fingerprint};

use crate::{NetError, Result};
use std::io::{Read, Seek, SeekFrom};

pub fn read_at(input: &mut (impl Read + Seek), offset: u64, length: usize) -> Result<Vec<u8>> {
    input.seek(SeekFrom::Start(offset))?;
    let mut data = vec![0; length];
    input.read_exact(&mut data).map_err(|error| {
        if error.kind() == std::io::ErrorKind::UnexpectedEof {
            NetError::format(offset, format!("incomplete {length}-byte read"))
        } else {
            error.into()
        }
    })?;
    Ok(data)
}

