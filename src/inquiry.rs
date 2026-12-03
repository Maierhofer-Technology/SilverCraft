//! Offline decoder for the identity fields of a standard format-2 SCSI INQUIRY.
//! The caller must establish that the reply belongs to a standard INQUIRY
//! command (EVPD clear). A VPD page has a different layout.
use std::io;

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
    if reply.len() < 36 || reply[4] < 31 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Incomplete standard INQUIRY prefix",
        ));
    }
    if reply[3] & 0x0f != 2 {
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
