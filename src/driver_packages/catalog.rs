//! Independently refreshed first-party scanner listing.
use super::{Driver, matches_query, request_download};
use serde::Deserialize;
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
};

const BUNDLED: &str = include_str!("../../catalog/scanner-drivers-v1.json");
const CATALOG_URL: &str = "https://raw.githubusercontent.com/Maierhofer-Technology/SilverCraft/main/catalog/scanner-drivers-v1.json";
const CACHE_FILE: &str = "catalog-v1.json";
const MAX_BYTES: u64 = 256 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    schema_version: u32,
    revision: u32,
    drivers: Vec<CatalogEntry>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CatalogEntry {
    id: String,
    model: String,
    aliases: Vec<String>,
    usb_ids: Vec<String>,
}

impl Catalog {
    pub fn bundled() -> Self {
        Self::parse(BUNDLED.as_bytes()).expect("The bundled scanner catalog must be valid.")
    }

    pub fn load(data_folder: &Path) -> Self {
        let bundled = Self::bundled();
        let path = Self::cache_folder(data_folder).join(CACHE_FILE);
        let cached = fs::symlink_metadata(&path)
            .is_ok_and(|metadata| metadata.is_file())
            .then(|| File::open(path).and_then(Self::read));
        match cached {
            Some(Ok(catalog)) if catalog.revision > bundled.revision => catalog,
            _ => bundled,
        }
    }

    pub fn refresh(&self, data_folder: &Path) -> io::Result<Self> {
        let directory = Self::cache_folder(data_folder);
        fs::create_dir_all(&directory)?;
        let staged = tempfile::NamedTempFile::new_in(&directory)?;
        request_download(CATALOG_URL, MAX_BYTES, staged.path(), &["--max-time", "15"])?;
        self.accept(data_folder, staged)
    }

    pub fn revision(&self) -> u32 {
        self.revision
    }

    pub fn entries(&self) -> &[CatalogEntry] {
        &self.drivers
    }

    fn accept(&self, data_folder: &Path, staged: tempfile::NamedTempFile) -> io::Result<Self> {
        let catalog = Self::read(staged.reopen()?)?;
        let directory = Self::cache_folder(data_folder);
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join(".catalog-v1.lock"))?;
        lock.lock()?;
        // Compare with disk under the lock so older refreshes from other
        // SilverCraft instances cannot overwrite a more recent catalog.
        let cached = Self::load(data_folder);
        for known in [self, &cached] {
            if catalog.revision < known.revision
                || (catalog.revision == known.revision && catalog != *known)
            {
                return Err(invalid(
                    "The server returned a stale or conflicting catalog revision.",
                ));
            }
        }
        if catalog.revision > cached.revision {
            staged.as_file().sync_all()?;
            staged
                .persist(directory.join(CACHE_FILE))
                .map_err(|error| error.error)?;
        }
        Ok(catalog)
    }

    fn cache_folder(data_folder: &Path) -> PathBuf {
        data_folder.join("drivers")
    }

    fn read(file: File) -> io::Result<Self> {
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        Self::parse(&bytes)
    }

    fn parse(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() as u64 > MAX_BYTES {
            return Err(invalid("The scanner catalog exceeds 256 KiB."));
        }
        let catalog: Self = serde_json::from_slice(bytes)
            .map_err(|error| invalid(format!("Invalid scanner catalog: {error}")))?;
        if catalog.schema_version != 1 || catalog.revision == 0 {
            return Err(invalid("Unsupported scanner catalog version."));
        }
        let mut ids = HashSet::new();
        let mut usb_ids = HashSet::new();
        for entry in &catalog.drivers {
            if !valid_id(&entry.id)
                || !valid_label(&entry.model)
                || entry.aliases.iter().any(|label| !valid_label(label))
                || !ids.insert(entry.id.as_str())
                || entry
                    .usb_ids
                    .iter()
                    .any(|id| !valid_usb_id(id) || !usb_ids.insert(id.as_str()))
            {
                return Err(invalid(
                    "The scanner catalog contains an invalid or duplicate entry.",
                ));
            }
        }
        for driver in Driver::ALL {
            if !catalog.drivers.iter().any(|entry| {
                entry.id == driver.id()
                    && entry.model == driver.model()
                    && entry.usb_ids == [driver.usb_id()]
            }) {
                return Err(invalid(
                    "The scanner catalog omits or changes a built-in driver identity.",
                ));
            }
        }
        Ok(catalog)
    }
}

impl CatalogEntry {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn aliases(&self) -> &[String] {
        &self.aliases
    }

    pub fn usb_ids(&self) -> &[String] {
        &self.usb_ids
    }

    pub fn driver(&self) -> Option<Driver> {
        Driver::ALL
            .into_iter()
            .find(|driver| self.id == driver.id())
    }

    pub fn matches_query(&self, query: &str) -> bool {
        let searchable = std::iter::once(self.model.as_str())
            .chain(std::iter::once(self.id.as_str()))
            .chain(self.aliases.iter().chain(&self.usb_ids).map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        matches_query(&searchable, query)
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.split('-').all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 120
        && label.trim() == label
        && !label.chars().any(char::is_control)
}

fn valid_usb_id(id: &str) -> bool {
    id.split_once(':').is_some_and(|(vendor, product)| {
        [vendor, product].into_iter().all(|part| {
            part.len() == 4
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
    })
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn fixture(revision: u32) -> Value {
        let mut document: Value = serde_json::from_str(BUNDLED).unwrap();
        document["revision"] = json!(revision);
        document
    }

    fn stage(path: &Path, document: &Value) -> tempfile::NamedTempFile {
        let path = Catalog::cache_folder(path);
        fs::create_dir_all(&path).unwrap();
        let file = tempfile::NamedTempFile::new_in(&path).unwrap();
        serde_json::to_writer(file.as_file(), document).unwrap();
        file
    }

    #[test]
    fn bundled_catalog_lists_and_searches_both_supported_workers() {
        let catalog = Catalog::bundled();
        let entry_for = |driver| {
            catalog
                .entries()
                .iter()
                .find(|entry| entry.driver() == Some(driver))
                .unwrap()
        };
        let reflecta = entry_for(Driver::ReflectaRps10m);
        let epson = entry_for(Driver::EpsonV850);
        for query in ["rps10", "ref rps", "PrimeFilm XAs", "05e3:0144", "rps1m"] {
            assert!(reflecta.matches_query(query), "{query}");
        }
        for query in ["eps", "Epson V850", "GT-X980", "04b8:0151"] {
            assert!(epson.matches_query(query), "{query}");
            assert!(!reflecta.matches_query(query), "{query}");
        }
    }

    #[test]
    fn newer_catalog_is_cached_offline_and_unknown_models_are_listing_only() {
        let temp = tempfile::tempdir().unwrap();
        assert_eq!(Catalog::load(temp.path()), Catalog::bundled());
        let mut newer = fixture(Catalog::bundled().revision() + 1);
        newer["drivers"].as_array_mut().unwrap().push(json!({
            "id": "example-v1", "model": "Example V1", "aliases": ["Example"], "usb_ids": ["1234:abcd"]
        }));
        let received = Catalog::bundled()
            .accept(temp.path(), stage(temp.path(), &newer))
            .unwrap();
        assert_eq!(Catalog::load(temp.path()), received);
        let new_model = received
            .entries()
            .iter()
            .find(|entry| entry.id() == "example-v1")
            .unwrap();
        assert!(new_model.matches_query("1234:abcd"));
        assert_eq!(new_model.model(), "Example V1");
        assert!(new_model.driver().is_none());
    }

    #[test]
    fn poisoned_stale_or_conflicting_download_cannot_rewrite_offline_catalog() {
        let temp = tempfile::tempdir().unwrap();
        let bundled = Catalog::bundled();
        let revision = bundled.revision();
        let reflecta = bundled
            .entries()
            .iter()
            .position(|entry| entry.driver() == Some(Driver::ReflectaRps10m))
            .unwrap();
        let kept = bundled
            .accept(temp.path(), stage(temp.path(), &fixture(revision + 2)))
            .unwrap();
        let mut poisoned = fixture(revision + 3);
        poisoned["drivers"][reflecta]["url"] = json!("https://example.com/worker");
        let mut conflict = fixture(revision + 2);
        conflict["drivers"][reflecta]["aliases"] = json!(["A different alias"]);
        let mut remapped = fixture(revision + 3);
        remapped["drivers"][reflecta]["usb_ids"] = json!(["1234:abcd"]);
        let mut future_schema = fixture(revision + 3);
        future_schema["schema_version"] = json!(2);
        for invalid in [
            poisoned,
            fixture(revision + 1),
            conflict,
            remapped,
            future_schema,
        ] {
            assert!(
                bundled
                    .accept(temp.path(), stage(temp.path(), &invalid))
                    .is_err()
            );
            assert_eq!(Catalog::load(temp.path()), kept);
        }
        fs::write(
            Catalog::cache_folder(temp.path()).join(CACHE_FILE),
            b"corrupt",
        )
        .unwrap();
        assert_eq!(Catalog::load(temp.path()), bundled);
    }
}
