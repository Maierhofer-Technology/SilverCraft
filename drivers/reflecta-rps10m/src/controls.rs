//! Physical capture controls shared by the host and the independently installed worker.
use serde::{Deserialize, Serialize};
use std::io;

/// One measured RGB16 + IR16 profile for a stationary loaded filmstrip.
/// Kept separate so existing clients can still decode the RGB capabilities.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InfraredCapabilities {
    pub resolution_ppi: u32,
    pub bits_per_channel: u8,
    pub focus: u8,
    pub relative_exposure_percent: u8,
    pub optical_registration_verified: bool,
}

pub const fn infrared_capabilities() -> InfraredCapabilities {
    InfraredCapabilities {
        resolution_ppi: 1250,
        bits_per_channel: 16,
        focus: 1,
        relative_exposure_percent: 100,
        optical_registration_verified: false,
    }
}

/// A distinct profile keeps the strict legacy RGB and infrared queries stable.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HighResolutionStripCapabilities {
    pub profile_version: u8,
    pub settings: Settings,
    pub focus_positions: [u8; 2],
}

pub fn high_resolution_strip_capabilities() -> HighResolutionStripCapabilities {
    HighResolutionStripCapabilities {
        profile_version: 1,
        settings: Settings {
            resolution_ppi: 5000,
            ..Settings::default()
        },
        focus_positions: [1, 8],
    }
}

/// Measured resolutions for a front-mounted slide at 100% relative exposure.
pub const MOUNTED_RESOLUTIONS: &[u32] = &[1250, 2500, 5000];

/// Exact output geometry observed at each supported resolution.
pub fn geometry(ppi: u32) -> io::Result<(u32, u32)> {
    match ppi {
        1250 => Ok((1775, 1196)),
        2500 => Ok((3550, 2392)),
        5000 => Ok((7101, 4784)),
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "The reflecta driver has no measured geometry at this resolution.",
        )),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Channels {
    Rgb,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub resolution_ppi: u32,
    pub channels: Channels,
    pub bits_per_channel: u8,
    /// One shared percentage for all RGB channels. Earlier requests used 100.
    #[serde(default = "default_relative_exposure")]
    pub relative_exposure_percent: u8,
}

fn default_relative_exposure() -> u8 {
    100
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            resolution_ppi: 1250,
            channels: Channels::Rgb,
            bits_per_channel: 16,
            relative_exposure_percent: default_relative_exposure(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    pub defaults: Settings,
    /// Available at the default 100% relative exposure.
    pub mounted_resolutions_ppi: Vec<u32>,
    /// Discrete RGB exposure choices at the default mounted slide resolution only.
    pub mounted_exposure_percent: Vec<u8>,
    pub strip_focus_min: u8,
    pub strip_focus_max: u8,
    pub strip_focus_default: u8,
    pub mounted_focus: bool,
}

/// Describe the worker's supported controls without opening a device.
pub fn capabilities() -> Capabilities {
    Capabilities {
        defaults: Settings::default(),
        mounted_resolutions_ppi: MOUNTED_RESOLUTIONS.to_vec(),
        mounted_exposure_percent: vec![default_relative_exposure(), 125],
        strip_focus_min: 1,
        strip_focus_max: 30,
        strip_focus_default: 1,
        mounted_focus: false,
    }
}

impl Settings {
    /// Check every control before USB discovery. The worker independently verifies
    /// identity, film state, and the reported focus limits during capture.
    pub fn validate(&self, mounted_slide: bool, focus: Option<u8>) -> io::Result<()> {
        let supported = capabilities();
        let mut allowed = supported.defaults;
        if mounted_slide
            && supported
                .mounted_resolutions_ppi
                .contains(&self.resolution_ppi)
        {
            allowed.resolution_ppi = self.resolution_ppi;
        }
        if mounted_slide
            && self.resolution_ppi == supported.defaults.resolution_ppi
            && supported
                .mounted_exposure_percent
                .contains(&self.relative_exposure_percent)
        {
            allowed.relative_exposure_percent = self.relative_exposure_percent;
        }
        if *self != allowed {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Unverified reflecta capture settings. Use --capture-controls to check the supported values for this medium.",
            ));
        }
        if let Some(position) = focus {
            if mounted_slide {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "The mounted slide profile does not support a focus setting.",
                ));
            }
            if !(supported.strip_focus_min..=supported.strip_focus_max).contains(&position) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "Choose a strip focus position from {} through {}.",
                        supported.strip_focus_min, supported.strip_focus_max,
                    ),
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn offline_description_round_trips_with_named_physical_controls() {
        let caps = capabilities();
        let data = serde_json::to_value(&caps).unwrap();
        assert_eq!(
            data,
            json!({
                "defaults": {
                    "resolution_ppi": 1250,
                    "channels": "rgb",
                    "bits_per_channel": 16,
                    "relative_exposure_percent": 100
                },
                "mounted_resolutions_ppi": [1250, 2500, 5000],
                "mounted_exposure_percent": [100, 125],
                "strip_focus_min": 1,
                "strip_focus_max": 30,
                "strip_focus_default": 1,
                "mounted_focus": false
            })
        );
        assert_eq!(serde_json::from_value::<Capabilities>(data).unwrap(), caps);
    }

    #[test]
    fn only_observed_shared_exposures_are_accepted_for_each_medium() {
        for relative_exposure_percent in 0..=u8::MAX {
            let settings = Settings {
                relative_exposure_percent,
                ..Settings::default()
            };
            assert_eq!(
                settings.validate(false, None).is_ok(),
                relative_exposure_percent == 100
            );
            assert_eq!(
                settings.validate(false, Some(15)).is_ok(),
                relative_exposure_percent == 100
            );
            assert_eq!(
                settings.validate(true, None).is_ok(),
                matches!(relative_exposure_percent, 100 | 125)
            );
            assert!(settings.validate(true, Some(1)).is_err());
        }
        let previous = json!({"resolution_ppi":1250,"channels":"rgb","bits_per_channel":16});
        assert_eq!(
            serde_json::from_value::<Settings>(previous).unwrap(),
            Settings::default()
        );
    }

    #[test]
    fn higher_resolution_requires_mounted_slide_with_default_exposure_and_no_focus() {
        for &ppi in MOUNTED_RESOLUTIONS {
            assert!(geometry(ppi).is_ok());
            if ppi == 1250 {
                continue;
            }
            for percent in 0..=u8::MAX {
                let profile = Settings {
                    resolution_ppi: ppi,
                    relative_exposure_percent: percent,
                    ..Settings::default()
                };
                assert_eq!(profile.validate(true, None).is_ok(), percent == 100);
                assert!(profile.validate(false, None).is_err());
                assert!(profile.validate(false, Some(12)).is_err());
                assert!(profile.validate(true, Some(1)).is_err());
            }
        }
        for ppi in [0, 1251, 2499, 2501, 4999, 5001, 10000] {
            assert!(geometry(ppi).is_err());
            assert!(
                Settings {
                    resolution_ppi: ppi,
                    ..Settings::default()
                }
                .validate(true, None)
                .is_err()
            );
        }
    }

    #[test]
    fn every_unverified_parameter_is_rejected_for_both_media() {
        let base = Settings::default();
        for mounted in [false, true] {
            assert!(base.validate(mounted, None).is_ok());
            for setting in [
                Settings {
                    resolution_ppi: 2501,
                    ..base
                },
                Settings {
                    bits_per_channel: 8,
                    ..base
                },
            ] {
                assert!(setting.validate(mounted, None).is_err());
            }
        }
        for position in 0..=u8::MAX {
            assert_eq!(
                base.validate(false, Some(position)).is_ok(),
                (1..=30).contains(&position)
            );
            assert!(base.validate(true, Some(position)).is_err());
        }
    }

    #[test]
    fn malformed_settings_and_overrides_are_never_silently_ignored() {
        for (field, value) in [
            ("channels", json!("rgbi")),
            ("relative_exposure_percent", json!([100, 125, 125])),
            ("relative_exposure_percent", json!(256)),
            ("relative_exposure_rgb", json!([125, 125, 125])),
            ("gain_rgb", json!([19, 19, 19])),
            ("light", json!(4)),
            ("offset_rgb", json!([0, 0, 0])),
            ("exposure_time_rgb", json!([2937, 2937, 2937])),
            ("register", json!(1)),
        ] {
            let mut data = serde_json::to_value(Settings::default()).unwrap();
            data[field] = value;
            assert!(serde_json::from_value::<Settings>(data).is_err());
        }
        let mut data = serde_json::to_value(capabilities()).unwrap();
        data["raw"] = json!(true);
        assert!(serde_json::from_value::<Capabilities>(data).is_err());
    }
}
