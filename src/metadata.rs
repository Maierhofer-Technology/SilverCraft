use std::{
    fs::{self, File, FileTimes},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::Mutex,
};

use tiff::{decoder::Decoder, tags::Tag};

use crate::repair::{Recipe, SIDECAR_WRITE, read_sidecar, sidecar_path};

const ANALOG_DATE: &str = "Analog capture date (approximate): ";
const DESCRIPTION: u16 = 270;
const EXIF_IFD: u16 = 34665;
const DATE_ORIGINAL: u16 = 36867;
const ORIGINAL_OFFSET: u16 = 36881;
const ORIGINAL_SUBSECOND: u16 = 37521;

static FILE_EDITS: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AnalogDate {
    year: u32,
    month: Option<u32>,
    day: Option<u32>,
    seconds: Option<u32>,
}

impl AnalogDate {
    pub fn parse(date: &str, time: &str) -> io::Result<Self> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Enter YYYY, YYYY-MM, or YYYY-MM-DD. Use HH:MM:SS with a complete date.",
            )
        };
        let mut parts = date.trim().split('-');
        let year = parts
            .next()
            .and_then(|part| digits(part, 4))
            .filter(|year| *year != 0)
            .ok_or_else(invalid)?;
        let month = parts
            .next()
            .map(|part| {
                digits(part, 2)
                    .filter(|m| (1..=12).contains(m))
                    .ok_or_else(invalid)
            })
            .transpose()?;
        let day = parts
            .next()
            .map(|part| {
                digits(part, 2)
                    .filter(|day| (1..=days_in_month(year, month.unwrap_or(1))).contains(day))
                    .ok_or_else(invalid)
            })
            .transpose()?;
        if parts.next().is_some() {
            return Err(invalid());
        }
        let seconds = if time.trim().is_empty() {
            None
        } else {
            let time = time.trim();
            let parts: Vec<_> = time.split(':').filter_map(|part| digits(part, 2)).collect();
            match parts.as_slice() {
                [h, m, s] if time.len() == 8 && day.is_some() && *h < 24 && *m < 60 && *s < 60 => {
                    Some(h * 3600 + m * 60 + s)
                }
                _ => return Err(invalid()),
            }
        };
        Ok(Self {
            year,
            month,
            day,
            seconds,
        })
    }

    pub fn advance(self, seconds: u64) -> io::Result<Self> {
        if seconds == 0 {
            return Ok(self);
        }
        let (Some(mut month), Some(mut day), Some(start)) = (self.month, self.day, self.seconds)
        else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "An interval requires a complete date and time.",
            ));
        };
        let mut year = self.year;
        let total = u64::from(start)
            .checked_add(seconds)
            .filter(|total| *total / 86400 < 3_660_000)
            .ok_or_else(|| io::Error::other("Date is outside the supported range."))?;
        let mut days = (total / 86400) as u32;
        while days > days_in_month(year, month) - day {
            days -= days_in_month(year, month) - day + 1;
            day = 1;
            if month == 12 {
                year += 1;
                if year > 9999 {
                    return Err(io::Error::other("Date is outside the supported range."));
                }
                month = 1;
            } else {
                month += 1;
            }
        }
        Ok(Self {
            year,
            month: Some(month),
            day: Some(day + days),
            seconds: Some((total % 86400) as u32),
        })
    }

    pub fn label(self) -> String {
        let mut result = format!("{:04}", self.year);
        if let Some(month) = self.month {
            result.push_str(&format!("-{month:02}"));
        }
        if let Some(day) = self.day {
            result.push_str(&format!("-{day:02}"));
        }
        if let Some(time) = self.time() {
            result.push_str(&format!(" {time}"));
        }
        result
    }

    fn time(self) -> Option<String> {
        self.seconds
            .map(|s| format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60))
    }

    fn exif(self) -> Option<String> {
        Some(format!(
            "{:04}:{:02}:{:02} {}\0",
            self.year,
            self.month?,
            self.day?,
            self.time()?
        ))
    }
}

fn digits(text: &str, width: usize) -> Option<u32> {
    (text.len() == width && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

pub fn analog_date(path: &Path) -> Option<String> {
    let mut decoder = Decoder::new(File::open(path).ok()?).ok()?;
    let description = decoder.get_tag_ascii_string(Tag::ImageDescription).ok()?;
    description
        .lines()
        .find_map(|line| line.strip_prefix(ANALOG_DATE))
        .map(str::to_owned)
}

/// Updates or renames a SilverCraft-generated classic TIFF without re-encoding its strips.
pub fn edit_archive_frame(
    source: &Path,
    destination: &Path,
    date: Option<AnalogDate>,
) -> io::Result<()> {
    let _edit = FILE_EDITS.lock().unwrap_or_else(|error| error.into_inner());
    if !source.symlink_metadata()?.file_type().is_file() || !super::generated_tiff(source) {
        return Err(io::Error::other(
            "Choose a regular TIFF generated by SilverCraft.",
        ));
    }
    let rename = source != destination;
    let folder = source
        .parent()
        .ok_or_else(|| io::Error::other("The frame has no project folder."))?;
    if destination.parent() != Some(folder) {
        return Err(io::Error::other(
            "Keep the renamed frame in its original folder.",
        ));
    }
    if date.is_none() && !rename {
        return Ok(());
    }

    let mut original = File::open(source)?;
    let before = original.metadata()?;
    let mut staged = tempfile::NamedTempFile::new_in(folder)?;
    io::copy(&mut original, staged.as_file_mut())?;
    if let Some(date) = date {
        write_analog_date(staged.as_file_mut(), date)?;
    }
    let mut times = FileTimes::new();
    if let Ok(accessed) = before.accessed() {
        times = times.set_accessed(accessed);
    }
    if let Ok(modified) = before.modified() {
        times = times.set_modified(modified);
    }
    staged.as_file().set_times(times)?;
    staged.as_file().set_permissions(before.permissions())?;
    staged.as_file().sync_all()?;

    let now = source.symlink_metadata()?;
    if !now.is_file() || now.len() != before.len() || now.modified().ok() != before.modified().ok()
    {
        return Err(io::Error::other(
            "The TIFF changed during editing. Reopen it and try again.",
        ));
    }
    drop(original);
    if rename {
        let _repairs = SIDECAR_WRITE.lock().unwrap_or_else(|e| e.into_inner());
        let old_edits = sidecar_path(source);
        let new_edits = sidecar_path(destination);
        // Even a frame without edits must not inherit an unrelated recipe.
        for path in [destination, new_edits.as_path()] {
            match path.symlink_metadata() {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "The destination TIFF or repair file already exists.",
                    ));
                }
            }
        }
        let edits = read_sidecar(&old_edits)?;
        if let Some(bytes) = &edits {
            // Validate ownership before moving anything with a matching name.
            Recipe::decode(bytes, &crate::open_rgb16_tiff(source)?)?;
            let mut copy = tempfile::NamedTempFile::new_in(folder)?;
            copy.write_all(bytes)?;
            copy.as_file().sync_all()?;
            copy.persist_noclobber(&new_edits)
                .map_err(|error| error.error)?;
        }
        if let Err(error) = staged.persist_noclobber(destination) {
            if edits.is_some() && read_sidecar(&new_edits)? == edits {
                fs::remove_file(&new_edits)?;
            }
            return Err(error.error);
        }
        let current = source.symlink_metadata()?;
        if !current.is_file()
            || current.len() != before.len()
            || current.modified().ok() != before.modified().ok()
            || read_sidecar(&old_edits)? != edits
            || read_sidecar(&new_edits)? != edits
        {
            return Err(io::Error::other(
                "The TIFF or repair file changed during the rename. Both TIFFs were kept.",
            ));
        }
        if let Err(error) = fs::remove_file(source) {
            return Err(io::Error::other(format!(
                "Wrote {}, but could not remove the original: {error}",
                destination.display()
            )));
        }
        if edits.is_some() {
            fs::remove_file(old_edits)?;
        }
    } else {
        staged.persist(destination).map_err(|error| error.error)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Order {
    Little,
    Big,
}

impl Order {
    fn u16(self, bytes: [u8; 2]) -> u16 {
        match self {
            Self::Little => u16::from_le_bytes(bytes),
            Self::Big => u16::from_be_bytes(bytes),
        }
    }
    fn u32(self, bytes: [u8; 4]) -> u32 {
        match self {
            Self::Little => u32::from_le_bytes(bytes),
            Self::Big => u32::from_be_bytes(bytes),
        }
    }
    fn word(self, value: u16) -> [u8; 2] {
        match self {
            Self::Little => value.to_le_bytes(),
            Self::Big => value.to_be_bytes(),
        }
    }
    fn long(self, value: u32) -> [u8; 4] {
        match self {
            Self::Little => value.to_le_bytes(),
            Self::Big => value.to_be_bytes(),
        }
    }
}

struct Directory {
    entries: Vec<[u8; 12]>,
    next: [u8; 4],
}

impl Directory {
    fn read(file: &mut File, offset: u32, order: Order) -> io::Result<Self> {
        if offset < 8 {
            return Err(io::Error::other("Invalid TIFF directory offset."));
        }
        file.seek(SeekFrom::Start(u64::from(offset)))?;
        let mut count = [0; 2];
        file.read_exact(&mut count)?;
        let mut entries = vec![[0; 12]; usize::from(order.u16(count))];
        for entry in &mut entries {
            file.read_exact(entry)?;
        }
        let mut next = [0; 4];
        file.read_exact(&mut next)?;
        Ok(Self { entries, next })
    }

    fn tag(entry: &[u8; 12], order: Order) -> u16 {
        order.u16([entry[0], entry[1]])
    }

    fn remove(&mut self, tag: u16, order: Order) {
        self.entries.retain(|entry| Self::tag(entry, order) != tag);
    }

    fn set(&mut self, tag: u16, kind: u16, count: u32, offset: u32, order: Order) {
        self.remove(tag, order);
        let mut entry = [0; 12];
        entry[..2].copy_from_slice(&order.word(tag));
        entry[2..4].copy_from_slice(&order.word(kind));
        entry[4..8].copy_from_slice(&order.long(count));
        entry[8..].copy_from_slice(&order.long(offset));
        self.entries.push(entry);
    }

    fn append(mut self, file: &mut File, order: Order) -> io::Result<u32> {
        self.entries.sort_by_key(|entry| Self::tag(entry, order));
        let count = u16::try_from(self.entries.len()).map_err(io::Error::other)?;
        let offset = append(file, &order.word(count))?;
        for entry in self.entries {
            file.write_all(&entry)?;
        }
        file.write_all(&self.next)?;
        Ok(offset)
    }
}

fn append(file: &mut File, bytes: &[u8]) -> io::Result<u32> {
    let mut end = file.seek(SeekFrom::End(0))?;
    if end % 2 != 0 {
        file.write_all(&[0])?;
        end += 1;
    }
    let offset = u32::try_from(end).map_err(io::Error::other)?;
    file.write_all(bytes)?;
    Ok(offset)
}

fn write_analog_date(file: &mut File, date: AnalogDate) -> io::Result<()> {
    file.rewind()?;
    let mut header = [0; 8];
    file.read_exact(&mut header)?;
    let order = match &header[..4] {
        b"II*\0" => Order::Little,
        b"MM\0*" => Order::Big,
        _ => return Err(io::Error::other("Date editing requires a classic TIFF.")),
    };
    let mut ifd = Directory::read(file, order.u32(header[4..].try_into().unwrap()), order)?;
    file.rewind()?;
    let mut decoder = Decoder::new(&mut *file).map_err(io::Error::other)?;
    let description = decoder
        .get_tag_ascii_string(Tag::ImageDescription)
        .unwrap_or_default();
    let mut description = description
        .lines()
        .filter(|line| !line.starts_with(ANALOG_DATE))
        .collect::<Vec<_>>()
        .join("\n");
    if !description.is_empty() {
        description.push('\n');
    }
    description.push_str(ANALOG_DATE);
    description.push_str(&date.label());
    description.push('\0');

    let exif = ifd
        .entries
        .iter()
        .find(|entry| Directory::tag(entry, order) == EXIF_IFD);
    if exif.is_some() || date.seconds.is_some() {
        let mut exif = if let Some(entry) = exif {
            if !matches!(order.u16([entry[2], entry[3]]), 4 | 13)
                || order.u32(entry[4..8].try_into().unwrap()) != 1
            {
                return Err(io::Error::other("Unrecognized Exif directory pointer."));
            }
            Directory::read(file, order.u32(entry[8..].try_into().unwrap()), order)?
        } else {
            Directory {
                entries: Vec::new(),
                next: [0; 4],
            }
        };
        for tag in [DATE_ORIGINAL, ORIGINAL_OFFSET, ORIGINAL_SUBSECOND] {
            exif.remove(tag, order);
        }
        if let Some(value) = date.exif() {
            let offset = append(file, value.as_bytes())?;
            exif.set(DATE_ORIGINAL, 2, 20, offset, order);
        }
        if exif.entries.is_empty() && exif.next == [0; 4] {
            ifd.remove(EXIF_IFD, order);
        } else {
            let offset = exif.append(file, order)?;
            ifd.set(EXIF_IFD, 4, 1, offset, order);
        }
    }
    let offset = append(file, description.as_bytes())?;
    let length = u32::try_from(description.len()).map_err(io::Error::other)?;
    ifd.set(DESCRIPTION, 2, length, offset, order);
    let offset = ifd.append(file, order)?;
    file.seek(SeekFrom::Start(4))?;
    file.write_all(&order.long(offset))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{export_replay, open_rgb16_tiff};

    #[test]
    fn date_precision_and_midnight_rollover() {
        assert_eq!(AnalogDate::parse("1987-06", "").unwrap().label(), "1987-06");
        assert!(AnalogDate::parse("1900-02-29", "").is_err());
        assert_eq!(
            AnalogDate::parse("2000-02-28", "23:59:59")
                .unwrap()
                .advance(1)
                .unwrap()
                .label(),
            "2000-02-29 00:00:00"
        );
        assert!(AnalogDate::parse("2000", "").unwrap().advance(1).is_err());
    }

    #[test]
    fn edits_dates_and_renames_without_changing_samples() {
        let dir = tempfile::tempdir().unwrap();
        let before = dir.path().join("before.tiff");
        let after = dir.path().join("after.tiff");
        export_replay(&before).unwrap();
        let frame = open_rgb16_tiff(&before).unwrap();
        let date = AnalogDate::parse("1988-09-10", "15:20:30").unwrap();
        edit_archive_frame(&before, &after, Some(date)).unwrap();
        assert!(!before.exists());
        assert_eq!(analog_date(&after).as_deref(), Some("1988-09-10 15:20:30"));
        assert!(
            fs::read(&after)
                .unwrap()
                .windows(20)
                .any(|window| window == b"1988:09:10 15:20:30\0")
        );
        assert_eq!(frame, open_rgb16_tiff(&after).unwrap());
        edit_archive_frame(
            &after,
            &after,
            Some(AnalogDate::parse("1988-09", "").unwrap()),
        )
        .unwrap();
        assert_eq!(analog_date(&after).as_deref(), Some("1988-09"));
        assert_eq!(crate::project_frames(dir.path()).unwrap(), [after]);
    }

    #[test]
    fn rename_keeps_saved_repairs_attached_and_rejects_late_writes() {
        let dir = tempfile::tempdir().unwrap();
        let before = dir.path().join("before.tiff");
        let after = dir.path().join("after.tiff");
        export_replay(&before).unwrap();
        let frame = open_rgb16_tiff(&before).unwrap();
        let mut recipe = Recipe::default();
        recipe
            .stroke(crate::repair::Brush::Heal, 2, vec![[40, 100]])
            .unwrap();
        recipe.save(&before, &frame).unwrap();
        let saved = fs::read(sidecar_path(&before)).unwrap();
        let date = AnalogDate::parse("1988", "").unwrap();
        edit_archive_frame(&before, &after, Some(date)).unwrap();
        assert_eq!(analog_date(&after).as_deref(), Some("1988"));
        assert_eq!(fs::read(sidecar_path(&after)).unwrap(), saved);
        assert!(!sidecar_path(&before).exists());
        let moved = Recipe::load(&after, &open_rgb16_tiff(&after).unwrap()).unwrap();
        assert_eq!(
            moved.render(&frame).unwrap().mask,
            recipe.render(&frame).unwrap().mask
        );
        assert!(Recipe::default().save(&before, &frame).is_err());
        assert!(!sidecar_path(&before).exists());
    }

    #[test]
    fn rename_refuses_unrelated_or_conflicting_sidecars() {
        let dir = tempfile::tempdir().unwrap();
        let before = dir.path().join("before.tiff");
        let after = dir.path().join("after.tiff");
        export_replay(&before).unwrap();
        let original = fs::read(&before).unwrap();
        fs::write(sidecar_path(&after), b"already exists").unwrap();
        assert_eq!(
            edit_archive_frame(&before, &after, None)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(sidecar_path(&after)).unwrap(), b"already exists");
        assert!(!after.exists());
        fs::write(sidecar_path(&before), b"unrelated").unwrap();
        let other = dir.path().join("other.tiff");
        assert!(edit_archive_frame(&before, &other, None).is_err());
        assert_eq!(fs::read(sidecar_path(&before)).unwrap(), b"unrelated");
        assert_eq!(fs::read(&before).unwrap(), original);
        assert!(!other.exists());
        assert!(!sidecar_path(&other).exists());
    }
}
