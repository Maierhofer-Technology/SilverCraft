//! Acquisition types shared by scanner backends, desktop clients, and MCP.
#![forbid(unsafe_code)]

use nusb::MaybeFuture;
use std::io;

/// USB metadata available through the operating system without opening a device.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UsbDevice {
    pub vendor_id: u16,
    pub product_id: u16,
    pub product_name: Option<String>,
    /// Host bus and current address. Renew the inventory after reconnection.
    pub location: String,
}

/// Lists attached USB devices without opening or claiming their interfaces.
pub fn list_usb_devices() -> io::Result<Vec<UsbDevice>> {
    let devices = nusb::list_devices().wait().map_err(io::Error::other)?;
    let mut inventory: Vec<_> = devices
        .map(|device| UsbDevice {
            vendor_id: device.vendor_id(),
            product_id: device.product_id(),
            product_name: device.product_string().map(str::to_owned),
            location: format!("{}:{}", device.bus_id(), device.device_address()),
        })
        .collect();
    inventory.sort_by(|left, right| left.location.cmp(&right.location));
    Ok(inventory)
}

/// A row-major, top-to-bottom RGB scan with one native-value u16 per channel.
/// The first three samples are the upper-left pixel in red, green, blue order.
/// Polarity and scanner-native channel values are preserved.
/// The optional infrared plane shares the RGB dimensions and row order.
/// Check [Self::infrared_requires_alignment] before using pixel correspondences.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawFrame {
    width: u32,
    height: u32,
    samples: Vec<u16>,
    infrared: Option<InfraredPlane>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum InfraredPlane {
    Native(Vec<u16>),
    Registered(Vec<u16>),
}

impl InfraredPlane {
    fn samples(&self) -> &[u16] {
        match self {
            Self::Native(samples) | Self::Registered(samples) => samples,
        }
    }
}

fn sample_count(width: u32, height: u32) -> io::Result<usize> {
    if width == 0 || height == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Empty frame"));
    }
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(3))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Frame size overflow"))
}

impl RawFrame {
    pub fn new(width: u32, height: u32, samples: Vec<u16>) -> io::Result<Self> {
        if samples.len() != sample_count(width, height)? {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "RGB16 sample count mismatch",
            ));
        }
        Ok(Self {
            width,
            height,
            samples,
            infrared: None,
        })
    }

    /// Replays an independently recorded, packed RGB16LE plane of known dimensions.
    /// Padding, additional channels, truncated rows, and trailing data are rejected.
    pub fn from_le_rgb16(width: u32, height: u32, bytes: &[u8]) -> io::Result<Self> {
        let count = sample_count(width, height)?;
        if count.checked_mul(2) != Some(bytes.len()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "RGB16 byte count mismatch",
            ));
        }
        let samples = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        Ok(Self {
            width,
            height,
            samples,
            infrared: None,
        })
    }

    /// Attach or replace native infrared samples in top-down row order.
    /// Every call requires a fresh alignment check before pixel-wise processing.
    pub fn with_infrared(self, samples: Vec<u16>) -> io::Result<Self> {
        self.attach_infrared(InfraredPlane::Native(samples))
    }

    /// Attach or replace an infrared plane the caller has registered to RGB.
    /// The caller confirms the alignment. This method checks the sample count.
    pub fn with_registered_infrared(self, samples: Vec<u16>) -> io::Result<Self> {
        self.attach_infrared(InfraredPlane::Registered(samples))
    }

    fn attach_infrared(mut self, plane: InfraredPlane) -> io::Result<Self> {
        if plane.samples().len() != self.samples.len() / 3 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Infrared sample count mismatch",
            ));
        }
        self.infrared = Some(plane);
        Ok(self)
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn samples(&self) -> &[u16] {
        &self.samples
    }

    /// Return the original infrared samples in the order supplied.
    pub fn infrared_samples(&self) -> Option<&[u16]> {
        self.infrared.as_ref().map(InfraredPlane::samples)
    }

    /// True only when an infrared plane is present and registration is unconfirmed.
    pub fn infrared_requires_alignment(&self) -> bool {
        matches!(self.infrared, Some(InfraredPlane::Native(_)))
    }
}

/// Source of one complete frame. A hardware implementation belongs to its model
/// crate and can own an opened, identified scanner and capture settings.
pub trait FrameSource {
    fn capture(&mut self) -> io::Result<RawFrame>;
}

/// Deterministic negative-film test target. Independent channel ramps reveal
/// row order, channel swaps, byte swapping, and accidental exposure adjustments.
pub struct ReplaySource;

impl FrameSource for ReplaySource {
    fn capture(&mut self) -> io::Result<RawFrame> {
        Ok(replay_frame())
    }
}

/// Generates an orange-mask transmission target with eight density steps.
pub fn replay_frame() -> RawFrame {
    const WIDTH: u32 = 384;
    const HEIGHT: u32 = 256;
    let mut samples = Vec::with_capacity((WIDTH * HEIGHT * 3) as usize);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let step = (x * 8 / WIDTH) * 5_000;
            let ramp = y * 14_000 / (HEIGHT - 1);
            let cross = x * 2_500 / (WIDTH - 1);
            samples.extend([
                (62_000 - step - ramp) as u16,
                (42_000 - step * 3 / 4 - ramp / 2 + cross) as u16,
                (26_000 - step / 2 - ramp / 3 + cross) as u16,
            ]);
        }
    }
    RawFrame {
        width: WIDTH,
        height: HEIGHT,
        samples,
        infrared: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_replay_preserves_byte_order_and_all_bits() {
        let bytes = [
            0x34, 0x12, 0xff, 0xff, 0x01, 0x00, 0xcd, 0xab, 0, 0, 0xff, 0x00,
        ];
        let frame = RawFrame::from_le_rgb16(1, 2, &bytes).unwrap();
        assert_eq!(frame.samples(), &[0x1234, 65535, 1, 0xabcd, 0, 255]);
        assert_eq!((frame.width(), frame.height()), (1, 2));
    }

    #[test]
    fn inconsistent_frames_are_rejected() {
        assert!(RawFrame::new(0, 1, vec![]).is_err());
        assert!(RawFrame::new(1, 1, vec![1, 2, 3, 4]).is_err());
        assert!(RawFrame::new(u32::MAX, u32::MAX, vec![]).is_err());
        assert!(RawFrame::from_le_rgb16(1, 1, &[1; 5]).is_err());
        assert!(RawFrame::from_le_rgb16(1, 1, &[1; 7]).is_err());
    }

    #[test]
    fn rgb_sources_have_no_infrared_plane() {
        for frame in [
            RawFrame::new(1, 1, vec![0; 3]).unwrap(),
            RawFrame::from_le_rgb16(1, 1, &[0; 6]).unwrap(),
            replay_frame(),
        ] {
            assert!(frame.infrared_samples().is_none());
            assert!(!frame.infrared_requires_alignment());
        }
    }

    #[test]
    fn both_infrared_modes_require_exactly_one_sample_per_pixel() {
        let frame = RawFrame::new(1, 2, vec![1; 6]).unwrap();
        for len in [0, 1, 3] {
            for result in [
                frame.clone().with_infrared(vec![1; len]),
                frame.clone().with_registered_infrared(vec![1; len]),
            ] {
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
            }
        }
    }

    #[test]
    fn replacing_infrared_updates_registration_and_preserves_rgb() {
        let rgb = [0, 1, 2, 0xabcd, 4, u16::MAX];
        let frame = RawFrame::new(1, 2, rgb.to_vec()).unwrap();
        let native = [1, u16::MAX];
        let frame = frame.with_infrared(native.to_vec()).unwrap();
        assert!(frame.infrared_requires_alignment());
        assert_eq!(frame.infrared_samples(), Some(native.as_slice()));

        let registered = [0x1234, 0];
        let frame = frame.with_registered_infrared(registered.to_vec()).unwrap();
        assert!(!frame.infrared_requires_alignment());
        assert_eq!(frame.infrared_samples(), Some(registered.as_slice()));

        let frame = frame.with_infrared(native.to_vec()).unwrap();
        assert!(frame.infrared_requires_alignment());
        assert_eq!(frame.infrared_samples(), Some(native.as_slice()));
        assert_eq!(frame.samples(), rgb);
        assert_eq!((frame.width(), frame.height()), (1, 2));
    }

    #[test]
    fn replay_target_is_repeatable_and_oriented() {
        let frame = ReplaySource.capture().unwrap();
        assert_eq!(frame, replay_frame());
        assert_eq!(
            frame.samples().len(),
            (frame.width() * frame.height() * 3) as usize
        );
        assert_eq!(&frame.samples()[..3], &[62_000, 42_000, 26_000]);
        assert_eq!(
            &frame.samples()[frame.samples().len() - 3..],
            &[13_000, 11_250, 6_334]
        );
    }
}
