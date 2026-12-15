//! Capture controls for measured GT-X980 dry-holder and print profiles.
use crate::{
    HOLDER_RESOLUTIONS, HolderField, PixelRect, REFLECTIVE_RESOLUTIONS,
    STANDARD_HOLDER_RESOLUTIONS, geometry,
};
use serde::{Deserialize, Serialize};
use std::io;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum Source {
    Reflective = 0,
    DryHolder = 1,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum Channels {
    InterleavedRgb = 0x13,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub resolution_ppi: u32,
    pub source: Source,
    pub channels: Channels,
    pub bits_per_channel: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            resolution_ppi: 300,
            source: Source::DryHolder,
            channels: Channels::InterleavedRgb,
            bits_per_channel: 16,
        }
    }
}

impl Settings {
    /// Resolve the complete measured combination before opening a device.
    pub fn profile(&self) -> io::Result<Profile> {
        if self.channels != Channels::InterleavedRgb || self.bits_per_channel != 16 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Only interleaved Epson RGB16 profiles have been verified.",
            ));
        }
        match self.source {
            Source::DryHolder => geometry::profile(self.resolution_ppi),
            Source::Reflective
                if self.resolution_ppi == geometry::REFLECTIVE_PROFILE.resolution_ppi =>
            {
                Ok(geometry::REFLECTIVE_PROFILE)
            }
            Source::Reflective => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Only the 300 ppi Epson print profile has been verified on glass.",
            )),
        }
    }

    pub fn validate(&self) -> io::Result<()> {
        self.profile().map(|_| ())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub resolution_ppi: u32,
    /// Version 0.2.0-dev.2 supported only the standard holder field.
    #[serde(default)]
    pub field: HolderField,
    /// Coordinates and extents in device pixels at the selected resolution.
    pub geometry: PixelRect,
    pub rows_per_block: u8,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    Source,
    ResolutionPpi,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    /// Every field not in `selectable` must match this value exactly.
    pub defaults: Settings,
    pub selectable: Vec<Control>,
    /// Existing dry-holder report fields retain their original meaning.
    pub resolutions_ppi: Vec<u32>,
    pub profiles: Vec<Profile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reflective_resolutions_ppi: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reflective_profiles: Vec<Profile>,
}

/// Describe the package's capture contract offline. Live identity checks still apply.
pub fn capabilities() -> Capabilities {
    Capabilities {
        selectable: vec![Control::Source, Control::ResolutionPpi],
        reflective_resolutions_ppi: REFLECTIVE_RESOLUTIONS.to_vec(),
        reflective_profiles: vec![geometry::REFLECTIVE_PROFILE],
        ..holder_capabilities()
    }
}

/// Optional RGB16 dry-holder overviews. These use a dedicated worker command
/// and never change the area selected by an existing Settings value.
pub fn holder_overview_profiles() -> Vec<Profile> {
    geometry::OVERVIEW_PROFILES.to_vec()
}

/// Version 0.2.0-dev.3 supports both holder fields and no other source.
pub fn holder_capabilities() -> Capabilities {
    Capabilities {
        defaults: Settings::default(),
        selectable: vec![Control::ResolutionPpi],
        resolutions_ppi: HOLDER_RESOLUTIONS.to_vec(),
        profiles: geometry::PROFILES.to_vec(),
        reflective_resolutions_ppi: Vec::new(),
        reflective_profiles: Vec::new(),
    }
}

/// Exact profile set for older packages that predate the center crop.
pub fn legacy_capabilities() -> Capabilities {
    let mut legacy = holder_capabilities();
    legacy.resolutions_ppi = STANDARD_HOLDER_RESOLUTIONS.to_vec();
    legacy.profiles.retain(|p| p.field == HolderField::Standard);
    legacy
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn offline_controls_list_exactly_the_profiles_that_validate() {
        let caps = capabilities();
        assert_eq!(caps.selectable, [Control::Source, Control::ResolutionPpi]);
        assert_eq!(caps.defaults.resolution_ppi, 300);
        assert_eq!(
            caps.resolutions_ppi,
            [300, 150, 600, 1200, 2400, 3200, 4800, 6400]
        );
        assert_eq!(caps.profiles.len(), caps.resolutions_ppi.len());
        for (&resolution_ppi, profile) in caps.resolutions_ppi.iter().zip(&caps.profiles) {
            let settings = Settings {
                resolution_ppi,
                ..caps.defaults
            };
            assert_eq!(settings.profile().unwrap(), *profile);
            assert_eq!(
                profile.geometry,
                crate::holder_geometry(resolution_ppi).unwrap()
            );
            assert_eq!(profile.resolution_ppi, resolution_ppi);
            assert_eq!(profile.field, crate::holder_field(resolution_ppi).unwrap());
        }
        let bytes = serde_json::to_vec(&caps).unwrap();
        assert_eq!(
            serde_json::from_slice::<Capabilities>(&bytes).unwrap(),
            caps
        );
        let mut malformed = serde_json::to_value(&caps).unwrap();
        malformed["profiles"][0]["geometry"]["extra"] = json!(1);
        assert!(serde_json::from_value::<Capabilities>(malformed).is_err());
    }

    #[test]
    fn only_a_single_300_ppi_print_area_is_selectable_on_glass() {
        let caps = capabilities();
        assert_eq!(caps.defaults.source, Source::DryHolder);
        assert_eq!(caps.reflective_resolutions_ppi, [300]);
        let print = Settings {
            source: Source::Reflective,
            ..caps.defaults
        };
        let profile = print.profile().unwrap();
        assert_eq!(caps.reflective_profiles, [profile]);
        assert_eq!(profile.field, HolderField::ReflectivePrint);
        assert_eq!(profile.geometry, crate::REFLECTIVE_300PPI);
        assert_eq!(profile.rows_per_block, 8);
        assert_ne!(profile.geometry, caps.defaults.profile().unwrap().geometry);
        assert_eq!(serde_json::to_value(print).unwrap()["source"], "reflective");
        for &ppi in HOLDER_RESOLUTIONS.iter().filter(|&&ppi| ppi != 300) {
            assert!(
                Settings {
                    resolution_ppi: ppi,
                    ..print
                }
                .validate()
                .is_err()
            );
        }
    }

    #[test]
    fn older_packages_cannot_select_reflective_acquisition() {
        for caps in [holder_capabilities(), legacy_capabilities()] {
            assert_eq!(caps.selectable, [Control::ResolutionPpi]);
            assert!(caps.reflective_resolutions_ppi.is_empty());
            assert!(caps.reflective_profiles.is_empty());
            let report = serde_json::to_value(&caps).unwrap();
            assert_eq!(report.as_object().unwrap().len(), 4);
            assert_eq!(
                serde_json::from_value::<Capabilities>(report).unwrap(),
                caps
            );
        }
        assert_eq!(holder_capabilities().profiles, capabilities().profiles);
    }

    #[test]
    fn previous_reports_without_a_field_describe_only_the_standard_area() {
        let previous = legacy_capabilities();
        assert_eq!(previous.resolutions_ppi, [300, 150, 600, 1200, 2400]);
        assert_eq!(previous.profiles.len(), 5);
        let mut old = serde_json::to_value(&previous).unwrap();
        for profile in old["profiles"].as_array_mut().unwrap() {
            profile.as_object_mut().unwrap().remove("field");
        }
        assert_eq!(
            serde_json::from_value::<Capabilities>(old).unwrap(),
            previous
        );
        let mut current = serde_json::to_value(capabilities()).unwrap();
        let last = current["profiles"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap();
        assert_eq!(last["field"], "center_35mm");
        last.as_object_mut().unwrap().remove("field");
        assert_ne!(
            serde_json::from_value::<Capabilities>(current).unwrap(),
            capabilities()
        );
    }

    #[test]
    fn reject_every_unverified_setting_and_unknown_fields() {
        let default = serde_json::to_value(Settings::default()).unwrap();
        for (field, value) in [
            ("resolution_ppi", json!(9600)),
            ("field", json!("center_35mm")),
            ("source", json!("film_guide")),
            ("channels", json!("rgbi")),
            ("bits_per_channel", json!(8)),
            ("gamma_selector", json!(2)),
            ("brightness", json!(0)),
            ("holder_focus_selector", json!(89)),
            ("gain", json!(1)),
            ("exposure_time", json!(100)),
        ] {
            let mut changed = default.clone();
            changed[field] = value;
            let accepted = serde_json::from_value::<Settings>(changed)
                .is_ok_and(|settings| settings.validate().is_ok());
            assert!(!accepted, "accepted {field}");
        }
    }
}
