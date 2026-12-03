//! Offline decoders for a standard SCSI INQUIRY header and format-2 identity fields.
//! The caller must establish that the reply belongs to a standard INQUIRY
//! command (EVPD clear). A VPD page has a different layout.
use std::io;

/// Values reported by the five-byte standard INQUIRY header.
#[derive(Debug, Eq, PartialEq)]
pub struct InquiryHeader {
    pub peripheral_type: u8,
    /// Raw version byte, without inferring which command sets the device implements.
    pub version: u8,
    pub response_format: u8,
    /// Includes the five-byte header. The host may have requested fewer bytes.
    pub advertised_total_length: u16,
}

pub fn decode_header(reply: &[u8]) -> io::Result<InquiryHeader> {
    let header = reply.first_chunk::<5>().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Incomplete five-byte INQUIRY header",
        )
    })?;
    Ok(InquiryHeader {
        peripheral_type: header[0] & 0x1f,
        version: header[2],
        response_format: header[3] & 0x0f,
        advertised_total_length: 5 + u16::from(header[4]),
    })
}

#[derive(Debug, Eq, PartialEq)]
pub struct InquiryIdentity<'a> {
    pub vendor: &'a str,
    pub product: &'a str,
    pub revision: &'a str,
}

fn text_field(field: &[u8]) -> io::Result<&str> {
    if !field.iter().all(|byte| (0x20..=0x7e).contains(byte)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Nonprintable identity field",
        ));
    }
    Ok(std::str::from_utf8(field)
        .expect("printable ASCII")
        .trim_end_matches(' '))
}

/// Decodes the standard 36-byte prefix and ignores any optional vendor data.
/// A short allocation can truncate the optional part advertised by byte 4.
pub fn decode(reply: &[u8]) -> io::Result<InquiryIdentity<'_>> {
    let header = decode_header(reply)?;
    if reply.len() < 36 || header.advertised_total_length < 36 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Incomplete standard INQUIRY prefix",
        ));
    }
    if header.response_format != 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsupported INQUIRY response format",
        ));
    }
    Ok(InquiryIdentity {
        vendor: text_field(&reply[8..16])?,
        product: text_field(&reply[16..32])?,
        revision: text_field(&reply[32..36])?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_reply() -> [u8; 36] {
        let mut bytes = [0; 36];
        bytes[3] = 2;
        bytes[4] = 31;
        bytes[8..].copy_from_slice(b"LAB     Example target  TEST");
        bytes
    }

    #[test]
    fn observed_short_allocation_describes_the_advertised_response() {
        let reply = [0x06, 0x00, 0x02, 0x01, 0xb4];
        assert_eq!(
            decode_header(&reply).unwrap(),
            InquiryHeader {
                peripheral_type: 6,
                version: 2,
                response_format: 1,
                advertised_total_length: 185,
            }
        );
        for n in 0..5 {
            assert_eq!(
                decode_header(&reply[..n]).unwrap_err().kind(),
                io::ErrorKind::UnexpectedEof
            );
        }
        assert!(decode(&reply).is_err());
    }

    #[test]
    fn header_ignores_flag_bits_and_represents_the_largest_advertised_length() {
        let header = decode_header(&[0xa6, 0x80, 2, 0xf1, 0xff]).unwrap();
        assert_eq!(header.peripheral_type, 6);
        assert_eq!(header.response_format, 1);
        assert_eq!(header.advertised_total_length, 260);
    }

    #[test]
    fn decodes_the_standard_prefix_and_ignores_extensions() {
        let mut reply = synthetic_reply();
        reply[4] = 100;
        assert_eq!(
            decode(&reply).unwrap(),
            InquiryIdentity {
                vendor: "LAB",
                product: "Example target",
                revision: "TEST"
            }
        );
    }

    #[test]
    fn rejects_bad_lengths_formats_and_nonprintable_fields() {
        let mut reply = synthetic_reply();
        assert!(decode(&reply[..35]).is_err());
        reply[4] = 30;
        assert!(decode(&reply).is_err());
        reply[4] = 31;
        reply[3] = 1;
        assert!(decode(&reply).is_err());
        reply[3] = 2;
        reply[16] = 0xff;
        assert!(decode(&reply).is_err());
    }
}
