use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

pub(super) const FILE_NAME: &str = "SilverCraft.toml";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct FolderSettings {
    format_version: u32,
    pub filename_prefix: String,
    pub next_number: u32,
    pub manual_focus: Option<u8>,
    pub fine_position_steps: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution_ppi: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slide_exposure_percent: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scan_area: Option<silvercraft::ScanArea>,
}

impl Default for FolderSettings {
    fn default() -> Self {
        Self {
            format_version: 1,
            filename_prefix: "Frame".into(),
            next_number: 1,
            manual_focus: None,
            fine_position_steps: 1,
            resolution_ppi: None,
            slide_exposure_percent: None,
            scan_area: None,
        }
    }
}

impl FolderSettings {
    pub fn read(folder: &Path) -> io::Result<Option<Self>> {
        let contents = match fs::read_to_string(folder.join(FILE_NAME)) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let settings: Self = toml::from_str(&contents).map_err(io::Error::other)?;
        settings.validate()?;
        Ok(Some(settings))
    }

    pub fn save(&self, folder: &Path) -> io::Result<()> {
        self.validate()?;
        let contents = toml::to_string_pretty(self).map_err(io::Error::other)?;
        let mut staged = tempfile::NamedTempFile::new_in(folder)?;
        staged.write_all(contents.as_bytes())?;
        staged.as_file().sync_all()?;
        staged
            .persist(folder.join(FILE_NAME))
            .map_err(|error| error.error)?;
        Ok(())
    }

    fn validate(&self) -> io::Result<()> {
        if self.format_version != 1 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Unsupported folder settings version.",
            ));
        }
        super::naming::filename(&self.filename_prefix, self.next_number)?;
        if self
            .slide_exposure_percent
            .is_some_and(|p| !matches!(p, 100 | 125))
            || (self.slide_exposure_percent == Some(125)
                && self.resolution_ppi.is_some_and(|ppi| {
                    ppi != 1250 && silvercraft::recipes::SLIDE_RESOLUTIONS.contains(&ppi)
                }))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Mounted slide exposure must be 100 or 125 percent.",
            ));
        }
        if self.fine_position_steps == 0
            || self
                .manual_focus
                .is_some_and(|position| !(1..=30).contains(&position))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Fine position requires at least one step and manual focus must be in 1–30.",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_folder_settings_round_trip_and_reject_bad_focus() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(FolderSettings::read(folder.path()).unwrap(), None);
        let settings = FolderSettings {
            filename_prefix: "2026-08 Verona Leica M2 FP4".into(),
            next_number: 14,
            manual_focus: Some(15),
            fine_position_steps: 8,
            slide_exposure_percent: Some(125),
            ..FolderSettings::default()
        };
        settings.save(folder.path()).unwrap();
        assert_eq!(
            FolderSettings::read(folder.path()).unwrap(),
            Some(settings.clone())
        );
        assert!(
            FolderSettings {
                slide_exposure_percent: Some(110),
                ..settings.clone()
            }
            .save(folder.path())
            .is_err()
        );
        let invalid = FolderSettings {
            manual_focus: Some(31),
            ..settings
        };
        assert!(invalid.save(folder.path()).is_err());
        assert_eq!(
            FolderSettings::read(folder.path())
                .unwrap()
                .unwrap()
                .manual_focus,
            Some(15)
        );
    }
}
