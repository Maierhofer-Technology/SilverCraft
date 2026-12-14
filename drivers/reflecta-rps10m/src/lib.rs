//! USB discovery, identity checks, and bounded acquisition for the measured
//! reflecta RPS 10M / PrimeFilm XAs family bridge.
#![forbid(unsafe_code)]

use scanner_interface::UsbDevice;

#[cfg(feature = "device")]
pub mod acquisition;
pub mod calibration;
pub mod controls;
#[cfg(feature = "device")]
pub mod film_nudge;
#[cfg(feature = "device")]
pub mod film_transport;
#[cfg(feature = "device")]
pub mod focus;
#[cfg(feature = "device")]
mod identity_transaction;
#[cfg(feature = "device")]
pub mod inquiry;
#[cfg(feature = "device")]
pub mod transport;
pub mod worker;

mod protocol;
#[cfg(not(feature = "device"))]
pub use protocol::{acquisition, film_nudge, focus, transport};

/// Published identifier pair for the RPS 10M / PrimeFilm XAs USB bridge.
pub const USB_ID: (u16, u16) = (0x05e3, 0x0144);

/// Matches the published USB identifiers of an RPS 10M candidate.
/// A match does not establish a model, firmware revision, or capture capability.
pub fn matches(device: &UsbDevice) -> bool {
    (device.vendor_id, device.product_id) == USB_ID
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_identifiers_must_match() {
        let mut candidate = UsbDevice {
            vendor_id: 0x05e3,
            product_id: 0x0144,
            product_name: None,
            location: "test".into(),
        };
        assert!(matches(&candidate));
        candidate.product_id = 0x0145;
        candidate.product_name = Some("RPS 10M".into());
        assert!(!matches(&candidate));
        candidate.product_id = 0x0144;
        candidate.vendor_id = 0x04b8;
        assert!(!matches(&candidate));
    }
}
