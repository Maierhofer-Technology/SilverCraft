//! The app chooses a recipe. A worker only accepts one measured device configuration.
use super::{Carrier, Driver, ScanArea, ScanOptions, ScannerSelection, driver_packages::Installed};
use epson_v850::controls as epson;
use reflecta_rps10m::controls as reflecta;
use semver::Version;
use serde::Serialize;
use std::io;

pub use reflecta::MOUNTED_RESOLUTIONS as SLIDE_RESOLUTIONS;

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "model", content = "controls", rename_all = "snake_case")]
pub enum Controls {
    Reflecta(reflecta::Capabilities),
    Epson(epson::Capabilities),
}

impl Controls {
    pub(super) fn query(worker: &Installed) -> io::Result<Option<Self>> {
        let minimum = match worker.driver {
            Driver::ReflectaRps10m => "0.1.1-dev.6",
            Driver::EpsonV850 => "0.2.0-dev.2",
        };
        if Version::parse(&worker.package.version).map_err(io::Error::other)?
            < Version::parse(minimum).expect("minimum controls version")
        {
            return Ok(None);
        }
        let bytes = super::worker_process::controls(worker.verified_executable()?)?;
        Self::decode(worker.driver, &bytes).map(Some)
    }

    fn decode(driver: Driver, bytes: &[u8]) -> io::Result<Self> {
        // Only accept the independently checked profile set for this contract.
        // No package metadata can unlock arbitrary parameters.
        match driver {
            Driver::ReflectaRps10m => {
                let profile: reflecta::Capabilities =
                    serde_json::from_slice(bytes).map_err(io::Error::other)?;
                if profile == reflecta::capabilities() {
                    return Ok(Self::Reflecta(profile));
                }
            }
            Driver::EpsonV850 => {
                let profile: epson::Capabilities =
                    serde_json::from_slice(bytes).map_err(io::Error::other)?;
                if profile == epson::capabilities()
                    || profile == epson::holder_capabilities()
                    || profile == epson::legacy_capabilities()
                {
                    return Ok(Self::Epson(profile));
                }
            }
        }
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "The installed scanner profile differs from this version of SilverCraft. Check for an app or driver update.",
        ))
    }
}

#[derive(Clone, Copy, Debug, Serialize, serde::Deserialize)]
#[serde(tag = "model", content = "settings", rename_all = "snake_case")]
pub enum DeviceSettings {
    Reflecta(reflecta::Settings),
    ReflectaInfrared(reflecta::InfraredCapabilities),
    ReflectaHighResolutionStrip(reflecta::HighResolutionStripCapabilities),
    Epson(epson::Settings),
    EpsonOverview(epson::Profile),
}

pub(super) fn high_resolution_profile(
    worker: &Installed,
) -> io::Result<Option<reflecta::HighResolutionStripCapabilities>> {
    if worker.driver != Driver::ReflectaRps10m
        || Version::parse(&worker.package.version).map_err(io::Error::other)?
            < Version::parse("0.3.0-dev.1").expect("known version")
    {
        return Ok(None);
    }
    let bytes =
        super::worker_process::high_resolution_strip_controls(worker.verified_executable()?)?;
    let profile: reflecta::HighResolutionStripCapabilities =
        serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if profile != reflecta::high_resolution_strip_capabilities() {
        return Err(super::unsupported_scanner_operation());
    }
    Ok(Some(profile))
}

pub(super) fn overview_profiles(worker: &Installed) -> io::Result<Vec<epson::Profile>> {
    if worker.driver != Driver::EpsonV850
        || Version::parse(&worker.package.version).map_err(io::Error::other)?
            < Version::parse("0.3.0-dev.1").expect("known version")
    {
        return Ok(Vec::new());
    }
    let bytes = super::worker_process::overview_controls(worker.verified_executable()?)?;
    let profiles: Vec<epson::Profile> = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if profiles != epson::holder_overview_profiles() {
        return Err(super::unsupported_scanner_operation());
    }
    Ok(profiles)
}

pub(super) fn infrared_profile(
    worker: &Installed,
) -> io::Result<Option<reflecta::InfraredCapabilities>> {
    if worker.driver != Driver::ReflectaRps10m
        || Version::parse(&worker.package.version).map_err(io::Error::other)?
            < Version::new(0, 2, 0)
    {
        return Ok(None);
    }
    let bytes = super::worker_process::infrared_controls(worker.verified_executable()?)?;
    let profile: reflecta::InfraredCapabilities =
        serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if profile != reflecta::infrared_capabilities() {
        return Err(super::unsupported_scanner_operation());
    }
    Ok(Some(profile))
}

impl ScanOptions {
    pub(super) fn validate_infrared(self, carrier: Carrier, focus: Option<u8>) -> io::Result<()> {
        if self.infrared
            && (carrier != Carrier::FilmStrip
                || self.resolution_ppi != 1250
                || self.area.is_some()
                || self.slide_exposure_percent.is_some()
                || focus.is_some_and(|position| position != 1))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Infrared requires a full strip frame at 1250 ppi, standard exposure and focus 1.",
            ));
        }
        Ok(())
    }
}

/// A record of requested settings. It is distinct from device readbacks.
#[derive(Clone, Debug, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub driver_version: String,
    pub firmware: String,
    pub carrier: Carrier,
    pub resolution_ppi: u32,
    pub width: u32,
    pub height: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strip_focus: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crop_um: Option<ScanArea>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceSettings>,
}

const REQUEST: &str = "SilverCraft capture request: ";

impl Recipe {
    pub fn native_infrared(&self) -> bool {
        matches!(self.device, Some(DeviceSettings::ReflectaInfrared(_)))
    }
}

/// Read archival metadata for display only. Never apply settings from an image.
pub fn read_tiff_request(path: &std::path::Path) -> Option<Recipe> {
    let mut decoder = tiff::decoder::Decoder::new(std::fs::File::open(path).ok()?).ok()?;
    let text = super::image_description(&mut decoder)?;
    parse_request(&text)
}

pub(super) fn parse_request(text: &str) -> Option<Recipe> {
    let mut lines = text.lines();
    if lines.next() != Some(super::GENERATED_BY) {
        return None;
    }
    let mut requests = lines.filter_map(|line| line.strip_prefix(REQUEST));
    let recipe: Recipe = serde_json::from_str(requests.next()?).ok()?;
    if requests.next().is_some()
        || !recipe
            .firmware
            .bytes()
            .all(|v| v.is_ascii_digit() || v == b'.')
        || recipe.firmware.len() > 16
        || recipe.driver_version.len() > 64
        || Version::parse(&recipe.driver_version).is_err()
        || recipe.resolution_ppi == 0
        || recipe.width == 0
        || recipe.height == 0
    {
        return None;
    }
    Some(recipe)
}

pub(super) fn append_request(description: &mut String, recipe: &Recipe) -> io::Result<()> {
    description.push('\n');
    description.push_str(REQUEST);
    description.push_str(&serde_json::to_string(recipe).map_err(io::Error::other)?);
    Ok(())
}

impl Carrier {
    pub(super) fn epson_settings(self, resolution_ppi: u32) -> io::Result<epson::Settings> {
        let source = match self {
            Self::EpsonHolder => epson::Source::DryHolder,
            Self::EpsonReflective => epson::Source::Reflective,
            _ => return Err(super::unsupported_scanner_operation()),
        };
        let settings = epson::Settings {
            source,
            resolution_ppi,
            ..Default::default()
        };
        settings.validate()?;
        Ok(settings)
    }
}

impl ScannerSelection {
    pub fn supports_infrared(&self) -> bool {
        self.carrier == Carrier::FilmStrip
            && self.firmware == "1.70"
            && self.infrared_profile.is_some()
            && self.supports_series()
    }

    pub fn slide_exposures(&self) -> &[u8] {
        match &self.controls {
            Some(Controls::Reflecta(c)) if self.is_mounted_slide() => &c.mounted_exposure_percent,
            _ => &[],
        }
    }

    /// Standard desktop recipe. Preview and explicit CLI choices are independent.
    pub fn standard_ppi(&self) -> u32 {
        if self.carrier == Carrier::EpsonReflective {
            300
        } else if self.carrier == Carrier::EpsonHolder {
            1200
        } else if self.is_mounted_slide() && self.capture_resolutions().contains(&2500) {
            2500
        } else {
            1250
        }
    }

    pub fn recipe(&self, options: ScanOptions, focus: Option<u8>) -> io::Result<Recipe> {
        options.validate_infrared(self.carrier, focus)?;
        if options.infrared && !self.supports_infrared() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "This connection has no verified infrared strip profile. Check Settings → Drivers and reconnect.",
            ));
        }
        let focus = if options.infrared { Some(1) } else { focus };
        if let Some(value) = options.slide_exposure_percent
            && !self.slide_exposures().contains(&value)
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "The installed driver and loaded medium do not support this relative exposure.",
            ));
        }
        let ppi = options.resolution_ppi;
        let epson = matches!(
            self.carrier,
            Carrier::EpsonHolder | Carrier::EpsonReflective
        );
        let (width, height) = if epson {
            if focus.is_some() || !self.capture_resolutions().contains(&ppi) {
                return Err(super::unsupported_scanner_operation());
            }
            let area = self.carrier.epson_settings(ppi)?.profile()?.geometry;
            (area.width, area.height)
        } else {
            self.carrier.rps_capture(focus)?;
            if !self.capture_resolutions().contains(&ppi)
                || focus.is_some_and(|position| !(1..=30).contains(&position))
            {
                return Err(super::unsupported_scanner_operation());
            }
            reflecta::geometry(ppi)?
        };
        if let Some(area) = options.area {
            super::pixel_area(area, ppi, width, height)?;
        }
        let device = match &self.controls {
            Some(Controls::Reflecta(_)) if self.carrier == Carrier::FilmStrip && ppi == 5000 => {
                let profile = self
                    .high_resolution_strip_profile
                    .ok_or_else(super::unsupported_scanner_operation)?;
                if options.infrared
                    || options.slide_exposure_percent.is_some()
                    || !focus.is_some_and(|v| profile.focus_positions.contains(&v))
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "A 5000 ppi strip frame requires explicit focus 1 or 8, RGB and 100% exposure.",
                    ));
                }
                Some(DeviceSettings::ReflectaHighResolutionStrip(profile))
            }
            Some(Controls::Reflecta(_)) if options.infrared => {
                Some(DeviceSettings::ReflectaInfrared(
                    self.infrared_profile
                        .ok_or_else(super::unsupported_scanner_operation)?,
                ))
            }
            Some(Controls::Reflecta(c)) if !epson => {
                let settings = reflecta::Settings {
                    resolution_ppi: ppi,
                    relative_exposure_percent: options
                        .slide_exposure_percent
                        .unwrap_or(c.defaults.relative_exposure_percent),
                    ..c.defaults
                };
                settings.validate(self.is_mounted_slide(), focus)?;
                Some(DeviceSettings::Reflecta(settings))
            }
            Some(Controls::Epson(_)) if epson => {
                Some(DeviceSettings::Epson(self.carrier.epson_settings(ppi)?))
            }
            None if self.carrier != Carrier::EpsonReflective => None,
            _ => return Err(super::unsupported_scanner_operation()),
        };
        Ok(Recipe {
            driver_version: self.driver_version.clone(),
            firmware: self.firmware.clone(),
            carrier: self.carrier,
            resolution_ppi: ppi,
            width,
            height,
            strip_focus: focus,
            crop_um: options.area,
            device,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_requests_are_read_only_and_unambiguous() {
        let mut description = format!("{}\nSynthetic metadata fixture", super::super::GENERATED_BY);
        let request = Recipe {
            driver_version: "0.1.1-dev.6".into(),
            firmware: "1.70".into(),
            carrier: Carrier::MountedSlide,
            resolution_ppi: 1250,
            width: 1775,
            height: 1196,
            strip_focus: None,
            crop_um: None,
            device: Some(DeviceSettings::Reflecta(reflecta::Settings {
                relative_exposure_percent: 125,
                ..Default::default()
            })),
        };
        append_request(&mut description, &request).unwrap();
        let saved = parse_request(&description).unwrap();
        assert_eq!(
            serde_json::to_value(&saved).unwrap(),
            serde_json::to_value(&request).unwrap()
        );
        assert!(parse_request(&format!("Other provenance\n{description}")).is_none());
        assert!(parse_request(&description.replace("1.70", "bogus")).is_none());
        assert!(parse_request(&description.replace("1250", "0")).is_none());
        append_request(&mut description, &request).unwrap();
        assert!(parse_request(&description).is_none());
    }

    #[test]
    fn unverified_recipes_fail_before_destination_or_usb_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("unclaimed.tiff");
        for (mounted, resolution_ppi, exposure) in [
            (false, 2500, None),
            (false, 1250, Some(125)),
            (true, 1250, Some(110)),
            (true, 2500, Some(125)),
            (true, 10000, None),
        ] {
            let err = crate::scan_reflecta(
                Some("invalid-location"),
                &output,
                mounted,
                None,
                ScanOptions {
                    resolution_ppi,
                    slide_exposure_percent: exposure,
                    area: None,
                    infrared: false,
                },
            )
            .unwrap_err();
            assert!(!err.to_string().contains("USB location"));
            assert!(matches!(
                err.kind(),
                io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
            ));
        }
        assert!(!output.exists());
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn host_verifies_driver_control_reports() {
        let rps = serde_json::to_vec(&reflecta::capabilities()).unwrap();
        let ep = serde_json::to_vec(&epson::capabilities()).unwrap();
        assert!(Controls::decode(Driver::ReflectaRps10m, &rps).is_ok());
        assert!(Controls::decode(Driver::EpsonV850, &ep).is_ok());
        assert!(Controls::decode(Driver::EpsonV850, &rps).is_err());
        assert!(Controls::decode(Driver::ReflectaRps10m, &ep).is_err());
        let mut changed = epson::capabilities();
        changed.resolutions_ppi.push(9600);
        assert!(
            Controls::decode(Driver::EpsonV850, &serde_json::to_vec(&changed).unwrap()).is_err()
        );
        let mut changed = reflecta::capabilities();
        changed.strip_focus_max = 80;
        assert!(
            Controls::decode(
                Driver::ReflectaRps10m,
                &serde_json::to_vec(&changed).unwrap()
            )
            .is_err()
        );
    }
}
