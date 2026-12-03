//! Passive discovery for the Epson Perfection V800/V850/GT-X980 family.
#![forbid(unsafe_code)]

use scanner_interface::UsbDevice;

/// Matches the shared V800/V850 USB identifiers. Product names vary by region.
/// A match does not establish a particular model or its capture capability.
pub fn matches(device: &UsbDevice) -> bool {
    (device.vendor_id, device.product_id) == (0x04b8, 0x0151)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_identifiers_must_match() {
        let mut candidate = UsbDevice {
            vendor_id: 0x04b8,
            product_id: 0x0151,
            product_name: None,
            location: "test".into(),
        };
        assert!(matches(&candidate));
        candidate.product_id = 0x012c;
        candidate.product_name = Some("V850".into());
        assert!(!matches(&candidate));
        candidate.product_id = 0x0151;
        candidate.vendor_id = 0x05e3;
        assert!(!matches(&candidate));
    }
}
