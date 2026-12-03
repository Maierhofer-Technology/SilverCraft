//! Offline decoders for a standard SCSI INQUIRY header and format-2 identity fields.
//! The caller must establish that the reply belongs to a standard INQUIRY
//! command (EVPD clear). A VPD page has a different layout.
use std::io;

/// Prefix measured on the RPS-family bridge with USB revision 0x0302.
pub const OBSERVED_HEADER: [u8; 5] = [0x06, 0x00, 0x02, 0x01, 0xb4];

#[derive(Debug, Eq, PartialEq)]
pub struct ReferenceDiscriminator {
    pub code: u16,
    pub family: Option<&'static str>,
}

/// Interprets only the reference classification observed on synthetic replies
/// with this specific header. A family match does not distinguish retail models.
pub fn reference_discriminator(prefix: &[u8]) -> Option<ReferenceDiscriminator> {
    if !prefix.starts_with(&OBSERVED_HEADER) {
        return None;
    }
    let code = u16::from_le_bytes(prefix.get(116..118)?.try_into().ok()?);
    Some(ReferenceDiscriminator {
        code,
        family: (code == 0x0048).then_some("reflecta RPS 10M / PrimeFilm XAs"),
    })
}

#[derive(Debug, Eq, PartialEq)]
pub struct VendorPrefix<'a> {
    pub identity: InquiryIdentity<'a>,
    pub discriminator: ReferenceDiscriminator,
}

/// Decodes the 184 received bytes for the measured 05e3:0144 / bcdDevice 0302
/// layout. The caller must establish the USB identity independently. This
/// format-1 observation applies only to the matching header and allocation.
pub fn decode_vendor_prefix_0302(prefix: &[u8]) -> io::Result<VendorPrefix<'_>> {
    if prefix.len() != 184 || !prefix.starts_with(&OBSERVED_HEADER) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected the measured 184-byte format-1 vendor prefix",
        ));
    }
    fn padded_field(bytes: &[u8]) -> io::Result<&str> {
        let length = bytes
            .iter()
            .rposition(|b| !matches!(b, b' ' | 0))
            .map_or(0, |i| i + 1);
        text_field(&bytes[..length])
    }
    Ok(VendorPrefix {
        identity: InquiryIdentity {
            vendor: padded_field(&prefix[8..16])?,
            product: padded_field(&prefix[16..32])?,
            revision: padded_field(&prefix[32..36])?,
        },
        discriminator: reference_discriminator(prefix)
            .expect("validated vendor prefix length and header"),
    })
}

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

    #[test]
    fn vendor_text_accepts_trailing_padding_but_rejects_embedded_control_bytes() {
        let mut bytes = [0u8; 184];
        bytes[..5].copy_from_slice(&OBSERVED_HEADER);
        bytes[8..16].copy_from_slice(b"PIE \0 \0 ");
        bytes[16..26].copy_from_slice(b"MF Scanner");
        bytes[32..36].copy_from_slice(b"1.70");
        bytes[116] = 0x48;
        let parsed = decode_vendor_prefix_0302(&bytes).unwrap();
        assert_eq!(
            parsed.identity,
            InquiryIdentity {
                vendor: "PIE",
                product: "MF Scanner",
                revision: "1.70"
            }
        );
        assert!(parsed.discriminator.family.is_some());
        assert!(decode_vendor_prefix_0302(&bytes[..183]).is_err());
        bytes[17] = 0;
        assert!(decode_vendor_prefix_0302(&bytes).is_err());
        bytes[17] = 0x7f;
        assert!(decode_vendor_prefix_0302(&bytes).is_err());
    }

    #[test]
    fn reference_family_requires_matching_header_and_both_little_endian_bytes() {
        let mut reply = [0u8; 184];
        reply[..5].copy_from_slice(&OBSERVED_HEADER);
        reply[116..118].copy_from_slice(&[0x48, 0]);
        assert!(reference_discriminator(&reply[..117]).is_none());
        assert!(reference_discriminator(&reply).unwrap().family.is_some());
        reply[116..118].copy_from_slice(&[0, 0x48]);
        assert_eq!(
            reference_discriminator(&reply).unwrap(),
            ReferenceDiscriminator {
                code: 0x4800,
                family: None
            }
        );
        reply[3] = 2;
        assert!(reference_discriminator(&reply).is_none());
    }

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
