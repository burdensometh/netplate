use super::{fingerprint, read_at, Footer, Frame, Header, Kind, FOOTER_LEN, FRAME_HEADER_LEN, HEADER_LEN};
use crate::{NetError, Result};
use std::io::{Read, Seek, SeekFrom};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScanEnd {
    Empty,
    Partial { offset: u64, remaining: u64 },
    Foreign { offset: u64 },
    Directory { offset: u64, footer: Option<Footer>, trailing: u64 },
    Damaged { offset: u64, detail: String },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeaderRecord {
    pub offset: u64,
    pub frame: Frame,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PhysicalScan {
    pub header: Option<Header>,
    pub len: u64,
    pub records: Vec<HeaderRecord>,
    pub ending: ScanEnd,
}

impl PhysicalScan {
    pub fn walk(mut input: impl Read + Seek, validate_data: bool) -> Result<Self> {
        let len = input.seek(SeekFrom::End(0))?;
        let mut report = Self { header: None, len, records: Vec::new(), ending: ScanEnd::Empty };
        if len == 0 {
            return Ok(report);
        }
        if len < HEADER_LEN as u64 {
            report.ending = ScanEnd::Partial { offset: 0, remaining: len };
            return Ok(report);
        }
        let bytes = read_at(&mut input, 0, HEADER_LEN)?;
        let header = match Header::decode(&bytes) {
            Ok(header) => header,
            Err(error) => {
                report.ending = ScanEnd::Damaged { offset: 0, detail: error.to_string() };
                return Ok(report);
            }
        };
        report.header = Some(header);
        report.ending = report.scan_frames(input, header, validate_data)?;
        Ok(report)
    }

    fn scan_frames(&mut self, mut input: impl Read + Seek, header: Header, validate: bool) -> Result<ScanEnd> {
        let mut offset = HEADER_LEN as u64;
        loop {
            let remaining = self.len - offset;
            if remaining < FRAME_HEADER_LEN as u64 {
                return Ok(ScanEnd::Partial { offset, remaining });
            }
            let raw = read_at(&mut input, offset, FRAME_HEADER_LEN)?;
            if !raw.starts_with(b"NPBL") {
                return Ok(ScanEnd::Foreign { offset });
            }
            let frame = match Frame::decode(&raw, offset) {
                Ok(frame) => frame,
                Err(error) => return Ok(ScanEnd::Damaged { offset, detail: error.to_string() }),
            };
            if frame.index as usize != self.records.len() || frame.version != header.version {
                return Ok(ScanEnd::Damaged {
                    offset, detail: "frame order or version disagrees with archive".into(),
                });
            }
            if frame.full_len() > remaining {
                return Ok(ScanEnd::Partial { offset, remaining });
            }
            if validate {
                let payload = read_at(&mut input, offset + FRAME_HEADER_LEN as u64, frame.length as usize)?;
                if fingerprint(&payload) != frame.sum {
                    return Ok(ScanEnd::Damaged { offset, detail: "frame fingerprint mismatch".into() });
                }
            }
            self.records.push(HeaderRecord { offset, frame });
            let end = offset + frame.full_len();
            if frame.kind == Kind::Directory {
                return self.inspect_footer(input, offset, end);
            }
            offset = end;
        }
    }

    fn inspect_footer(&self, mut input: impl Read + Seek, offset: u64, end: u64) -> Result<ScanEnd> {
        let available = self.len - end;
        let footer = if available >= FOOTER_LEN as u64 {
            let bytes = read_at(&mut input, end, FOOTER_LEN)?;
            Footer::decode(&bytes, end).ok().filter(|footer| {
                let frame = self.records.last().expect("directory frame just recorded").frame;
                footer.directory_offset == offset && footer.frame_count == frame.index
                    && footer.directory_sum == frame.sum && u64::from(footer.directory_len) == frame.full_len()
            })
        } else {
            None
        };
        let trailing = if footer.is_some() { available - FOOTER_LEN as u64 } else { available };
        Ok(ScanEnd::Directory { offset, footer, trailing })
    }

    pub fn bytes_in_frames(&self) -> u64 {
        self.records.iter().map(|part| part.frame.full_len()).sum()
    }
}

pub fn parse_frame_header(bytes: &[u8], offset: u64) -> Result<Frame> {
    if bytes.len() != FRAME_HEADER_LEN {
        return Err(NetError::format(offset, "incorrect frame header size"));
    }
    Frame::decode(bytes, offset)
}

