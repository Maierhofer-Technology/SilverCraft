//! Discovery, offline planning, and guarded holder acquisition for the Epson V850.
#![forbid(unsafe_code)]

mod native;
mod planning;

use scanner_interface::UsbDevice;

pub use native::{
    HOLDER_150PPI, HOLDER_300PPI, capture_holder_150ppi, capture_holder_300ppi, identify_at,
};
pub use planning::{
    BedRect, CaptureAvailability, FilmMount, FilmPolarity, PixelRect, PlanError, ScanChannels,
    ScanPlan, ScanRequest, ScanSource,
};

/// Version of the Epson worker's command-line interface.
pub const WORKER_PROTOCOL: u32 = 1;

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
