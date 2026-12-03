//! Absolute focus on the identified RPS 10M family, with a loaded filmstrip.
use std::io;

use crate::{
    acquisition::{wait_until_ready, write_command_data},
    film_transport::{read_film_status, require_loaded_status},
    transport::{IdentifiedScanner, Transport},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FocusStatus {
    /// A newly advanced strip can report zero before focus has been set.
    pub current: u8,
    pub minimum: u8,
    pub maximum: u8,
    pub relative_index: u8,
}

impl FocusStatus {
    pub(crate) fn from_loaded(raw: &[u8; 8]) -> io::Result<Self> {
        require_loaded_status(raw)?;
        Ok(Self {
            current: raw[3],
            minimum: 1,
            maximum: raw[4],
            relative_index: raw[2],
        })
    }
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

impl IdentifiedScanner {
    /// Query focus and its supported range with a single read-only DD transaction.
    pub fn focus_status(self) -> io::Result<FocusStatus> {
        read_status(&mut self.into_scan_transport()?)
    }

    /// Set an absolute position once, then verify the reported focus and frame.
    pub fn set_focus(self, position: u8) -> io::Result<FocusStatus> {
        let mut usb = self.into_scan_transport()?;
        let before = read_status(&mut usb)?;
        set_and_verify(&mut usb, before, position)
    }
}

pub(crate) fn read_status(usb: &mut impl Transport) -> io::Result<FocusStatus> {
    FocusStatus::from_loaded(&read_film_status(usb)?)
}

/// Shared by standalone and capture paths. Exactly one absolute request is issued.
pub(crate) fn set_and_verify(
    usb: &mut impl Transport,
    before: FocusStatus,
    position: u8,
) -> io::Result<FocusStatus> {
    if !(before.minimum..=before.maximum).contains(&position) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Requested focus {position} is outside the supported range {} to {}.",
                before.minimum, before.maximum
            ),
        ));
    }
    let result = (|| {
        write_command_data(usb, 0xd1, &[0x10, position, 0, 0])?;
        wait_until_ready(usb)?;
        let after = read_status(usb)?;
        if after.current != position || before.relative_index != after.relative_index {
            return Err(io::Error::other(format!(
                "Expected focus {position} at strip index {}, observed focus {} at index {}.",
                before.relative_index, after.current, after.relative_index
            )));
        }
        Ok(after)
    })();
    result.map_err(|error| io::Error::new(error.kind(), format!(
        "The focus request may have been applied. Read the current focus before another request. {error}"
    )))
}
