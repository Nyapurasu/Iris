//! Framing for native plugins using their standard input and output.

use std::io::{self, Read, Write};

/// Manifest and handshake version of the native executable protocol.
pub const VERSION: u32 = 1;
/// Host: protocol version as a little-endian u32.
pub const HELLO: u8 = 1;
/// Host: event u32 followed by JSON or bytes.
pub const EVENT: u8 = 2;
/// Host: queued request status as a little-endian i32.
pub const REQUEST_STATUS: u8 = 3;
/// Child: agreed version as a little-endian u32.
pub const READY: u8 = 1;
/// Child: UTF-8 JSON request.
pub const REQUEST: u8 = 2;
/// Child: event completion status as a little-endian i32.
pub const DONE: u8 = 3;

/// Maximum host frame body, including tag and event code.
pub const MAX_EVENT: usize = 1024 * 1024;
/// Maximum child frame body, including tag.
pub const MAX_REPLY: usize = crate::MAX_REQUEST_BYTES + 1;

/// Read one frame, checking the size before allocating its body.
pub fn read_frame(mut reader: impl Read, limit: usize) -> io::Result<(u8, Vec<u8>)> {
    let mut header = [0; 4];
    reader.read_exact(&mut header)?;
    let length = u32::from_le_bytes(header) as usize;
    if !(1..=limit).contains(&length) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid plugin frame length",
        ));
    }
    let mut tag = [0];
    reader.read_exact(&mut tag)?;
    let mut body = vec![0; length - 1];
    reader.read_exact(&mut body)?;
    Ok((tag[0], body))
}

/// Write one frame. Stdout of the child is reserved for these frames.
pub fn write_frame(mut writer: impl Write, tag: u8, body: &[u8], limit: usize) -> io::Result<()> {
    let length = u32::try_from(body.len())
        .ok()
        .and_then(|len| len.checked_add(1))
        .filter(|len| (*len as usize) <= limit)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "plugin frame exceeds limit"))?;
    writer.write_all(&length.to_le_bytes())?;
    writer.write_all(&[tag])?;
    writer.write_all(body)?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_wire_format_and_rejects_invalid_lengths() -> io::Result<()> {
        let mut encoded = Vec::new();
        write_frame(&mut encoded, HELLO, &VERSION.to_le_bytes(), 5)?;
        assert_eq!(encoded, [5, 0, 0, 0, HELLO, 1, 0, 0, 0]);
        assert_eq!(
            read_frame(encoded.as_slice(), 5)?,
            (HELLO, VERSION.to_le_bytes().to_vec())
        );
        for invalid in [[0, 0, 0, 0], [6, 0, 0, 0]] {
            assert!(matches!(
                read_frame(&invalid[..], 5),
                Err(error) if error.kind() == io::ErrorKind::InvalidData
            ));
        }
        assert!(write_frame(&mut encoded, EVENT, &[0; 5], 5).is_err());
        Ok(())
    }
}
