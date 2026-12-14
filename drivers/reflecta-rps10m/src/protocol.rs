//! Shared types and validation available to both the host and the native worker.

pub mod acquisition {
    use crate::{calibration::ShadingCalibration, focus::FocusVerification};
    use scanner_interface::RawFrame;

    /// One complete acquisition with the scanner's literal RGB16 sample values.
    pub struct CurrentFrame {
        pub frame: RawFrame,
        pub dpi: u32,
        pub shading: Option<ShadingCalibration>,
        pub focus: Option<FocusVerification>,
    }
}

pub mod film_nudge {
    /// Nominal mechanical travel requested by one motor step, in millimeters.
    pub const NOMINAL_STEP_MM: f64 = 25.4 / 240.0;
    /// Largest nonzero count representable by one fine-positioning request.
    pub const MAX_NUDGE_STEPS: u8 = u8::MAX;
}

pub mod focus {
    #[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
    pub struct FocusStatus {
        /// A newly advanced strip can report zero before focus has been set.
        pub current: u8,
        pub minimum: u8,
        pub maximum: u8,
        pub relative_index: u8,
    }

    #[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
    pub struct FocusVerification {
        pub requested: u8,
        pub before_scan: FocusStatus,
        /// A failure here preserves the finished image for the caller.
        pub after_scan: Result<FocusStatus, String>,
        pub release_warning: Option<String>,
    }

    impl FocusVerification {
        /// The scanner reported the requested position at both sample times on the same frame.
        pub fn matched_before_and_after(&self) -> bool {
            self.before_scan.current == self.requested
                && self.after_scan.as_ref().is_ok_and(|after| {
                    after.current == self.requested
                        && after.relative_index == self.before_scan.relative_index
                })
        }
    }
}

pub mod transport {
    use std::io;

    /// A location from discovery consists of an opaque host bus ID and a decimal USB address.
    pub fn validate_usb_location(location: &str) -> io::Result<()> {
        let valid = location.rsplit_once(':').is_some_and(|(bus, address)| {
            !bus.is_empty()
                && !address.is_empty()
                && address.bytes().all(|b| b.is_ascii_digit())
                && address.parse::<u8>().is_ok()
        });
        if valid {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Use a USB location from list-devices (bus:address).",
            ))
        }
    }

    #[test]
    fn location_validation_preserves_opaque_host_bus_ids() {
        for location in ["001:7", "controller:port:42", "USBROOT(0):1"] {
            assert!(validate_usb_location(location).is_ok(), "{location}");
        }
        for location in ["", "USB bridge", ":3", "bus:", "bus:-1", "bus:256"] {
            assert_eq!(
                validate_usb_location(location).unwrap_err().kind(),
                io::ErrorKind::InvalidInput,
                "{location}"
            );
        }
    }
}
