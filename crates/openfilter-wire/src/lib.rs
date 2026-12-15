//! OpenSRO's client-server frame codec, for a program that sits between the
//! two ends.
//!
//! The framing is the one OpenSRO's game connection uses, as written in
//! OpenSRO's `docs/protocol/PACKET_FORMAT.md` and implemented by its server
//! (`server/internal/proto/packet.go`). One frame is a 6-byte header followed
//! by the payload:
//!
//! | offset | size | field |
//! |---:|---:|---|
//! | 0 | 2 | payload length, little endian; the top bit is a flag |
//! | 2 | 2 | opcode, little endian |
//! | 4 | 1 | rolling byte |
//! | 5 | 1 | checksum byte |
//!
//! A filter forwards what it did not write, so a [`Frame`] keeps the bytes it
//! arrived as, the two security bytes included, and [`Frame::as_bytes`] gives
//! them back unchanged. OpenSRO's own connection writes zero for both today;
//! a frame this crate builds itself ([`Frame::new`]) does the same.
//!
//! A frame whose length field has the top bit set is refused
//! ([`WireError::Encrypted`]), as OpenSRO's server refuses it: its payload
//! cannot be read and the stream cannot be followed past it.
//!
//! The codec is sans-I/O: [`FrameReader`] is fed bytes and hands back frames.
//! The caller owns the socket.

use std::fmt;

/// Bytes in a frame header.
pub const HEADER_SIZE: usize = 6;

/// The largest payload one frame carries: the length field's low 15 bits.
pub const MAX_PAYLOAD: usize = 0x7FFF;

/// The length field's top bit. A frame that sets it is refused.
const SIZE_FLAG: u16 = 0x8000;

/// One frame, held as its bytes on the wire.
#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    /// The header and the payload, exactly as received or built.
    bytes: Vec<u8>,
}

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never the payload: it may hold a password.
        f.debug_struct("Frame")
            .field("opcode", &format_args!("0x{:04x}", self.opcode()))
            .field("payload_len", &self.payload().len())
            .finish()
    }
}

/// Why a frame could not be built or read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireError {
    /// The payload is longer than [`MAX_PAYLOAD`].
    PayloadTooLarge {
        /// The payload's length in bytes.
        len: usize,
    },
    /// The frame's length field has its top bit set. The stream cannot be
    /// read past this frame: close the connection.
    Encrypted {
        /// The refused frame's opcode.
        opcode: u16,
    },
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WireError::PayloadTooLarge { len } => write!(
                f,
                "payload of {len} bytes is too large for one frame (the limit is {MAX_PAYLOAD})"
            ),
            WireError::Encrypted { opcode } => write!(
                f,
                "frame with opcode 0x{opcode:04x} has the length field's top bit set; such frames are not supported"
            ),
        }
    }
}

impl std::error::Error for WireError {}

impl Frame {
    /// Builds a frame with this opcode and payload. The rolling byte and the
    /// checksum byte are zero, as OpenSRO's own connection writes them.
    pub fn new(opcode: u16, payload: &[u8]) -> Result<Self, WireError> {
        let len = payload.len();
        if len > MAX_PAYLOAD {
            return Err(WireError::PayloadTooLarge { len });
        }
        let mut bytes = Vec::with_capacity(HEADER_SIZE + len);
        // The check above makes this cast lossless: len <= 0x7FFF.
        bytes.extend_from_slice(&(len as u16).to_le_bytes());
        bytes.extend_from_slice(&opcode.to_le_bytes());
        bytes.extend_from_slice(&[0, 0]);
        bytes.extend_from_slice(payload);
        Ok(Frame { bytes })
    }

    /// The frame's opcode.
    pub fn opcode(&self) -> u16 {
        u16::from_le_bytes([self.bytes[2], self.bytes[3]])
    }

    /// The frame's payload, without the header.
    pub fn payload(&self) -> &[u8] {
        &self.bytes[HEADER_SIZE..]
    }

    /// The frame's bytes on the wire: the header, then the payload. For a
    /// frame that was read, these are the bytes that were read.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The length of [`Frame::as_bytes`].
    pub fn wire_len(&self) -> usize {
        self.bytes.len()
    }
}

/// Splits a byte stream into frames.
///
/// Feed it whatever the socket returned with [`FrameReader::push`], then call
/// [`FrameReader::next_frame`] until it returns `Ok(None)`. A frame may
/// arrive in any number of pieces.
#[derive(Debug, Default)]
pub struct FrameReader {
    buf: Vec<u8>,
    /// Where the next unread byte is in `buf`.
    start: usize,
    /// Set once the stream has been refused; returned on every later call.
    failed: Option<WireError>,
}

impl FrameReader {
    /// An empty reader.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds bytes read from the connection.
    pub fn push(&mut self, bytes: &[u8]) {
        // Drop what has been consumed before growing, so the buffer holds at
        // most one partial frame plus the new bytes.
        if self.start > 0 {
            self.buf.drain(..self.start);
            self.start = 0;
        }
        self.buf.extend_from_slice(bytes);
    }

    /// Bytes received and not yet returned as part of a frame.
    pub fn buffered(&self) -> usize {
        self.buf.len() - self.start
    }

    /// The opcode and declared payload length of the frame now arriving, once
    /// its header is in: what a caller needs to refuse an oversized frame
    /// before its payload has been received.
    pub fn pending_header(&self) -> Option<(u16, usize)> {
        let pending = &self.buf[self.start..];
        if pending.len() < HEADER_SIZE {
            return None;
        }
        let raw_size = u16::from_le_bytes([pending[0], pending[1]]);
        let opcode = u16::from_le_bytes([pending[2], pending[3]]);
        Some((opcode, usize::from(raw_size & !SIZE_FLAG)))
    }

    /// The next whole frame, or `Ok(None)` when more bytes are needed.
    ///
    /// After an error the stream cannot be read any further; the reader
    /// returns the same error on every later call.
    pub fn next_frame(&mut self) -> Result<Option<Frame>, WireError> {
        if let Some(err) = self.failed {
            return Err(err);
        }
        let pending = &self.buf[self.start..];
        if pending.len() < HEADER_SIZE {
            return Ok(None);
        }
        let raw_size = u16::from_le_bytes([pending[0], pending[1]]);
        if raw_size & SIZE_FLAG != 0 {
            let opcode = u16::from_le_bytes([pending[2], pending[3]]);
            let err = WireError::Encrypted { opcode };
            self.failed = Some(err);
            return Err(err);
        }
        let total = HEADER_SIZE + usize::from(raw_size);
        if pending.len() < total {
            return Ok(None);
        }
        let bytes = pending[..total].to_vec();
        self.start += total;
        Ok(Some(Frame { bytes }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_header_then_the_payload() {
        let frame = Frame::new(0x3001, b"hello").unwrap();
        assert_eq!(
            frame.as_bytes(),
            [0x05, 0x00, 0x01, 0x30, 0x00, 0x00, b'h', b'e', b'l', b'l', b'o']
        );
        assert_eq!(frame.opcode(), 0x3001);
        assert_eq!(frame.payload(), b"hello");
        assert_eq!(frame.wire_len(), 11);
    }

    #[test]
    fn round_trips() {
        let want = Frame::new(0x3001, b"hello").unwrap();
        let mut reader = FrameReader::new();
        reader.push(want.as_bytes());
        assert_eq!(reader.next_frame(), Ok(Some(want)));
        assert_eq!(reader.next_frame(), Ok(None));
        assert_eq!(reader.buffered(), 0);
    }

    #[test]
    fn keeps_the_security_bytes_it_read() {
        // A filter forwards what it read: the rolling and checksum bytes of
        // a frame it did not build must come back out unchanged.
        let wire = [0x01, 0x00, 0x34, 0x12, 0xAA, 0xBB, 0x7F];
        let mut reader = FrameReader::new();
        reader.push(&wire);
        let frame = reader.next_frame().unwrap().unwrap();
        assert_eq!(frame.opcode(), 0x1234);
        assert_eq!(frame.payload(), [0x7F]);
        assert_eq!(frame.as_bytes(), wire);
    }

    #[test]
    fn reads_an_empty_payload() {
        let mut reader = FrameReader::new();
        reader.push(Frame::new(0x0009, &[]).unwrap().as_bytes());
        let frame = reader.next_frame().unwrap().unwrap();
        assert_eq!(frame.opcode(), 0x0009);
        assert!(frame.payload().is_empty());
    }

    #[test]
    fn refuses_the_flagged_length_and_stays_refused() {
        // The same bytes OpenSRO's server test uses: length 0x8000.
        let mut reader = FrameReader::new();
        reader.push(&[0x00, 0x80, 0x30, 0x01, 0x00, 0x00]);
        let refused = Err(WireError::Encrypted { opcode: 0x0130 });
        assert_eq!(reader.next_frame(), refused);
        // Even when good bytes follow, the stream stays refused.
        reader.push(Frame::new(1, &[]).unwrap().as_bytes());
        assert_eq!(reader.next_frame(), refused);
    }

    #[test]
    fn refuses_an_oversized_payload() {
        assert_eq!(
            Frame::new(1, &vec![0u8; MAX_PAYLOAD + 1]),
            Err(WireError::PayloadTooLarge {
                len: MAX_PAYLOAD + 1
            })
        );
    }

    #[test]
    fn carries_the_largest_payload() {
        let want = Frame::new(0xB021, &vec![0xABu8; MAX_PAYLOAD]).unwrap();
        let mut reader = FrameReader::new();
        reader.push(want.as_bytes());
        assert_eq!(reader.next_frame(), Ok(Some(want)));
    }

    #[test]
    fn names_the_frame_that_is_arriving() {
        let frame = Frame::new(0x7021, &[1, 2, 3, 4]).unwrap();
        let mut reader = FrameReader::new();
        reader.push(&frame.as_bytes()[..5]);
        assert_eq!(reader.pending_header(), None);
        reader.push(&frame.as_bytes()[5..7]);
        assert_eq!(reader.pending_header(), Some((0x7021, 4)));
        assert_eq!(reader.next_frame(), Ok(None));
        reader.push(&frame.as_bytes()[7..]);
        assert_eq!(reader.next_frame(), Ok(Some(frame)));
        assert_eq!(reader.pending_header(), None);
    }

    #[test]
    fn reassembles_frames_delivered_a_byte_at_a_time() {
        let first = Frame::new(0x7021, &[1, 2, 3]).unwrap();
        let second = Frame::new(0xB021, &[]).unwrap();
        let third = Frame::new(0x3057, &[7u8; 300]).unwrap();
        let mut stream = Vec::new();
        for frame in [&first, &second, &third] {
            stream.extend_from_slice(frame.as_bytes());
        }

        let mut reader = FrameReader::new();
        let mut got = Vec::new();
        for byte in stream {
            reader.push(&[byte]);
            while let Some(frame) = reader.next_frame().unwrap() {
                got.push(frame);
            }
        }
        assert_eq!(got, [first, second, third]);
        assert_eq!(reader.buffered(), 0);
    }

    #[test]
    fn returns_every_frame_of_one_read() {
        let mut stream = Vec::new();
        for opcode in 0..5u16 {
            let payload = vec![opcode as u8; usize::from(opcode)];
            stream.extend_from_slice(Frame::new(opcode, &payload).unwrap().as_bytes());
        }
        // The last frame is cut short: it must wait for the rest.
        let cut = stream.len() - 2;
        let mut reader = FrameReader::new();
        reader.push(&stream[..cut]);
        let mut opcodes = Vec::new();
        while let Some(frame) = reader.next_frame().unwrap() {
            opcodes.push(frame.opcode());
        }
        assert_eq!(opcodes, [0, 1, 2, 3]);
        reader.push(&stream[cut..]);
        assert_eq!(reader.next_frame().unwrap().map(|f| f.opcode()), Some(4));
    }

    #[test]
    fn debug_output_never_shows_the_payload() {
        let frame = Frame::new(0x0001, b"hunter2").unwrap();
        let shown = format!("{frame:?}");
        assert!(shown.contains("0x0001"));
        assert!(!shown.contains("hunter2"));
        assert!(!shown.contains("104")); // 'h' as a number
    }
}
