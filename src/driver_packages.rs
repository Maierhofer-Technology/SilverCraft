//! First-party scanner workers distributed as GitHub release assets.
mod catalog;

pub use catalog::{Catalog, CatalogEntry};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const APP_REPO: &str = "Maierhofer-Technology/SilverCraft";
const LIMIT: u64 = 16 * 1024 * 1024;
const APP_LIMIT: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Driver {
    ReflectaRps10m,
    EpsonV850,
}

impl Driver {
    pub const ALL: [Self; 2] = [Self::ReflectaRps10m, Self::EpsonV850];

    pub fn model(self) -> &'static str {
        match self {
            Self::ReflectaRps10m => "reflecta RPS 10M",
            Self::EpsonV850 => "Epson Perfection V850 Pro",
        }
    }

    pub fn usb_id(self) -> &'static str {
        match self {
            Self::ReflectaRps10m => "05e3:0144",
            Self::EpsonV850 => "04b8:0151",
        }
    }

    /// Earlier Epson packages could only prepare offline scan plans.
    pub fn supports_capture(self, package: &Package) -> bool {
        Version::parse(&package.version).is_ok_and(|v| match self {
            Self::EpsonV850 => (v.major, v.minor) >= (0, 2),
            Self::ReflectaRps10m => (v.major, v.minor, v.patch) >= (0, 1, 0),
        })
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::ReflectaRps10m => "reflecta-rps10m",
            Self::EpsonV850 => "epson-v850",
        }
    }

    fn protocol(self) -> u32 {
        match self {
            Self::ReflectaRps10m => reflecta_rps10m::worker::PROTOCOL,
            Self::EpsonV850 => epson_v850::WORKER_PROTOCOL,
        }
    }

    fn repo(self) -> String {
        format!("Maierhofer-Technology/{}", self.id())
    }
}

#[derive(Clone, Debug)]
pub struct Store {
    folder: PathBuf,
    driver: Driver,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Package {
    pub version: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug)]
pub struct Installed {
    pub package: Package,
    pub driver: Driver,
    executable: PathBuf,
}

#[derive(Debug, Deserialize)]
pub struct EpsonCapabilities {
    pub offline_planning: bool,
    pub capture_verified: bool,
    pub infrared_verified: bool,
}

#[derive(Clone, Debug)]
pub struct Available {
    pub package: Package,
    driver: Driver,
    url: String,
}

#[derive(Clone, Debug)]
pub struct AppUpdate {
    pub version: String,
    filename: String,
    size: u64,
    sha256: String,
    url: String,
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<GitHubAsset>,
}

#[derive(Deserialize)]
struct GitHubAsset {
    name: String,
    size: u64,
    digest: Option<String>,
    state: String,
}

pub fn data_folder() -> io::Result<PathBuf> {
    let absolute = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    #[cfg(target_os = "macos")]
    let base = absolute("HOME").map(|home| home.join("Library/Application Support"));
    #[cfg(target_os = "windows")]
    let base = absolute("APPDATA");
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let base =
        absolute("XDG_CONFIG_HOME").or_else(|| absolute("HOME").map(|home| home.join(".config")));
    base.map(|path| path.join("Maierhofer-Technology/SilverCraft"))
        .ok_or_else(|| io::Error::other("Cannot locate the user configuration directory."))
}

impl Store {
    pub fn for_user(driver: Driver) -> io::Result<Self> {
        data_folder().map(|directory| Self::for_driver(&directory, driver))
    }

    pub fn capture_driver(&self) -> io::Result<Installed> {
        self.installed()?
            .filter(|entry| self.driver.supports_capture(&entry.package))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!(
                        "Install the {} capture driver in Settings → Drivers before connecting.",
                        self.driver.model()
                    ),
                )
            })
    }

    pub fn for_driver(folder: &Path, driver: Driver) -> Self {
        Self {
            folder: folder.join("drivers").join(driver.id()),
            driver,
        }
    }

    pub fn installed(&self) -> io::Result<Option<Installed>> {
        let input = match File::open(self.folder.join("active.json")) {
            Ok(input) => input,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let package: Package = serde_json::from_reader(input).map_err(io::Error::other)?;
        let installed = Installed {
            executable: self.worker_path(&package)?,
            package,
            driver: self.driver,
        };
        installed.verified_executable()?;
        Ok(Some(installed))
    }

    pub fn check(&self) -> io::Result<Option<Available>> {
        Ok(
            newest(self.driver, releases(&self.driver.repo())?, platform()?)
                .filter(|entry| self.driver.supports_capture(&entry.package)),
        )
    }

    /// Downloads a worker to an immutable version path. Activation is an atomic pointer update.
    pub fn install(&self, available: Available) -> io::Result<Installed> {
        if available.driver != self.driver {
            return Err(io::Error::other(
                "The selected package belongs to a different scanner driver.",
            ));
        }
        fs::create_dir_all(&self.folder)?;
        let staging = tempfile::NamedTempFile::new_in(&self.folder)?;
        download(&available.url, available.package.size, staging.path())?;
        self.activate(staging, available.package)
    }

    /// Install a locally built worker with a separately supplied expected hash.
    /// This is used by the developer installer and never runs during app startup.
    pub fn install_local(&self, source: &Path, package: Package) -> io::Result<Installed> {
        if !self.driver.supports_capture(&package) {
            return Err(io::Error::other("This package does not support capture."));
        }
        let expected = format!("silvercraft-{}{}", self.driver.id(), extension());
        if source.file_name().and_then(|s| s.to_str()) != Some(&expected) {
            return Err(io::Error::other(
                "The file name does not match the scanner model.",
            ));
        }
        verify_file(source, package.size, &package.sha256, LIMIT)?;
        fs::create_dir_all(&self.folder)?;
        let mut staging = tempfile::NamedTempFile::new_in(&self.folder)?;
        io::copy(&mut File::open(source)?.take(LIMIT + 1), &mut staging)?;
        self.activate(staging, package)
    }

    fn activate(
        &self,
        mut staging: tempfile::NamedTempFile,
        package: Package,
    ) -> io::Result<Installed> {
        let worker = self.worker_path(&package)?;
        verify_file(staging.path(), package.size, &package.sha256, LIMIT)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(staging.path(), fs::Permissions::from_mode(0o755))?;
        }
        staging.as_file_mut().sync_all()?;
        if worker.exists() {
            if verify_file(&worker, package.size, &package.sha256, LIMIT).is_err() {
                staging.persist(&worker).map_err(|error| error.error)?;
            }
        } else {
            staging
                .persist_noclobber(&worker)
                .map_err(|error| error.error)?;
        }
        let installed = Installed {
            package,
            driver: self.driver,
            executable: worker,
        };
        installed.verify_protocol()?;
        let mut pointer = tempfile::NamedTempFile::new_in(&self.folder)?;
        serde_json::to_writer(&mut pointer, &installed.package).map_err(io::Error::other)?;
        pointer.as_file_mut().sync_all()?;
        pointer
            .persist(self.folder.join("active.json"))
            .map_err(|error| error.error)?;
        Ok(installed)
    }

    fn worker_path(&self, package: &Package) -> io::Result<PathBuf> {
        let version = Version::parse(&package.version).map_err(io::Error::other)?;
        if !valid_digest(&package.sha256) {
            return Err(io::Error::other("The driver checksum is invalid."));
        }
        let name = format!(
            "silvercraft-{}-v{version}-p{}-{}-{}{}",
            self.driver.id(),
            self.driver.protocol(),
            platform()?,
            &package.sha256[..12],
            extension()
        );
        Ok(self.folder.join(name))
    }
}

impl Installed {
    pub(crate) fn supports_mounted_slide(&self) -> bool {
        self.driver == Driver::ReflectaRps10m
            && Version::parse(&self.package.version).is_ok_and(|version| {
                version >= Version::parse("0.1.1-dev.3").expect("known driver version")
            })
    }

    pub fn verified_executable(&self) -> io::Result<&Path> {
        verify_file(
            &self.executable,
            self.package.size,
            &self.package.sha256,
            LIMIT,
        )?;
        Ok(&self.executable)
    }

    pub fn epson_capabilities(&self) -> io::Result<EpsonCapabilities> {
        if self.driver != Driver::EpsonV850 {
            return Err(io::Error::other(
                "The selected worker is not the Epson driver.",
            ));
        }
        let output = Command::new(self.verified_executable()?)
            .arg("--capabilities")
            .stdin(Stdio::null())
            .output()?;
        if !output.status.success() {
            return Err(io::Error::other(
                "The Epson worker did not report its capabilities.",
            ));
        }
        serde_json::from_slice(&output.stdout).map_err(io::Error::other)
    }

    fn verify_protocol(&self) -> io::Result<()> {
        let executable = self.verified_executable()?;
        let output = Command::new(executable)
            .arg("--protocol")
            .stdin(Stdio::null())
            .output()?;
        if !output.status.success()
            || String::from_utf8_lossy(&output.stdout)
                .trim()
                .parse::<u32>()
                .ok()
                != Some(self.driver.protocol())
        {
            return Err(io::Error::other(
                "The driver worker did not report a compatible protocol.",
            ));
        }
        let version = Command::new(executable)
            .arg("--version")
            .stdin(Stdio::null())
            .output()?;
        if !version.status.success()
            || String::from_utf8_lossy(&version.stdout).trim() != self.package.version
        {
            return Err(io::Error::other(
                "The worker version differs from the release.",
            ));
        }
        Ok(())
    }
}

impl AppUpdate {
    pub fn check(current: &str) -> io::Result<Option<Self>> {
        let current = Version::parse(current).map_err(io::Error::other)?;
        let target = platform()?;
        let filename = if cfg!(target_os = "macos") {
            format!("silvercraft-{target}.dmg")
        } else if cfg!(windows) {
            format!("silvercraft-{target}-setup.exe")
        } else {
            format!("silvercraft-{target}.deb")
        };
        let mut best = None;
        for release in releases(APP_REPO)?
            .into_iter()
            .filter(|release| !release.draft && !release.prerelease)
        {
            let Some(version) = release
                .tag_name
                .strip_prefix('v')
                .and_then(|tag| Version::parse(tag).ok())
                .filter(|version| version.pre.is_empty() && *version > current)
            else {
                continue;
            };
            if best.as_ref().is_some_and(|(chosen, _)| version <= *chosen) {
                continue;
            }
            if let Some(asset) = release.assets.into_iter().find(|asset| {
                asset.name == filename
                    && asset.state == "uploaded"
                    && (1..=APP_LIMIT).contains(&asset.size)
            }) && let Some(digest) = asset
                .digest
                .as_deref()
                .and_then(|digest| digest.strip_prefix("sha256:"))
                .filter(|digest| valid_digest(digest))
            {
                let url = format!(
                    "https://github.com/{APP_REPO}/releases/download/{}/{}",
                    release.tag_name, filename
                );
                best = Some((
                    version.clone(),
                    Self {
                        version: version.to_string(),
                        filename: filename.clone(),
                        size: asset.size,
                        sha256: digest.to_owned(),
                        url,
                    },
                ));
            }
        }
        Ok(best.map(|(_, update)| update))
    }

    pub fn prepare(&self, cache: &Path) -> io::Result<PathBuf> {
        let directory = cache.join("updates").join(&self.version);
        fs::create_dir_all(&directory)?;
        let output = directory.join(&self.filename);
        if verify_file(&output, self.size, &self.sha256, APP_LIMIT).is_ok() {
            return Ok(output);
        }
        let staged = tempfile::NamedTempFile::new_in(&directory)?;
        download(&self.url, self.size, staged.path())?;
        verify_file(staged.path(), self.size, &self.sha256, APP_LIMIT)?;
        staged.as_file().sync_all()?;
        staged.persist(&output).map_err(|error| error.error)?;
        Ok(output)
    }

    pub fn verify(&self, path: &Path) -> io::Result<()> {
        verify_file(path, self.size, &self.sha256, APP_LIMIT)
    }
}

fn releases(repo: &str) -> io::Result<Vec<GitHubRelease>> {
    let response = tempfile::NamedTempFile::new()?;
    download(
        &format!("https://api.github.com/repos/{repo}/releases?per_page=30"),
        LIMIT,
        response.path(),
    )?;
    serde_json::from_reader(response.reopen()?).map_err(io::Error::other)
}

fn matches_query(aliases: &str, query: &str) -> bool {
    fn compact(value: &str) -> String {
        value
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect()
    }
    let haystack = compact(aliases);
    query
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|term| !term.is_empty())
        .all(|term| {
            let term = compact(term);
            if haystack.contains(&term) {
                return true;
            }
            if term.len() <= 3 {
                return false;
            }
            let mut letters = haystack.bytes();
            term.bytes().all(|wanted| letters.any(|b| b == wanted))
        })
}

pub fn update_available(installed: &Package, available: &Available) -> bool {
    match (
        Version::parse(&installed.version),
        Version::parse(&available.package.version),
    ) {
        (Ok(current), Ok(next)) => next > current,
        _ => false,
    }
}

fn newest(driver: Driver, releases: Vec<GitHubRelease>, target: &str) -> Option<Available> {
    let driver_id = driver.id();
    let protocol = driver.protocol();
    let extension = if target.ends_with("-pc-windows-msvc") {
        ".exe"
    } else {
        ""
    };
    let mut newest: Option<(Version, Available)> = None;
    for release in releases
        .into_iter()
        .filter(|release| !release.draft && !release.prerelease)
    {
        let tag = release.tag_name;
        let Some(version) = tag
            .strip_prefix('v')
            .and_then(|version| Version::parse(version).ok())
            .filter(|version| version.pre.is_empty() && version.build.is_empty())
        else {
            continue;
        };
        if newest
            .as_ref()
            .is_some_and(|(current, _)| version <= *current)
        {
            continue;
        }
        let filename =
            format!("silvercraft-{driver_id}-v{version}-p{protocol}-{target}{extension}");
        if let Some(asset) = release.assets.into_iter().find(|asset| {
            asset.name == filename && asset.state == "uploaded" && (1..=LIMIT).contains(&asset.size)
        }) && let Some(sha256) = asset
            .digest
            .as_deref()
            .and_then(|value| value.strip_prefix("sha256:"))
            .filter(|value| valid_digest(value))
        {
            let package = Package {
                version: version.to_string(),
                size: asset.size,
                sha256: sha256.to_owned(),
            };
            let url = format!(
                "https://github.com/{}/releases/download/{tag}/{filename}",
                driver.repo()
            );
            newest = Some((
                version,
                Available {
                    package,
                    driver,
                    url,
                },
            ));
        }
    }
    newest.map(|(_, package)| package)
}

fn valid_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn verify_file(path: &Path, size: u64, digest: &str, limit: u64) -> io::Result<()> {
    let mut file = File::open(path)?;
    if file.metadata()?.len() != size || !(1..=limit).contains(&size) {
        return Err(io::Error::other(
            "The download size differs from the release.",
        ));
    }
    let mut sha = Sha256::new();
    let mut buffer = [0; 32 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        sha.update(&buffer[..count]);
    }
    let hex = b"0123456789abcdef";
    let computed: Vec<u8> = sha
        .finalize()
        .iter()
        .flat_map(|byte| [hex[usize::from(byte >> 4)], hex[usize::from(byte & 0x0f)]])
        .collect();
    if computed != digest.as_bytes() {
        return Err(io::Error::other(
            "The SHA-256 digest differs from the release.",
        ));
    }
    Ok(())
}

fn platform() -> io::Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "x86_64") => Ok("x86_64-apple-darwin"),
        ("macos", "aarch64") => Ok("aarch64-apple-darwin"),
        ("windows", "x86_64") => Ok("x86_64-pc-windows-msvc"),
        ("windows", "aarch64") => Ok("aarch64-pc-windows-msvc"),
        ("linux", "x86_64") => Ok("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64") => Ok("aarch64-unknown-linux-gnu"),
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "No scanner package for this platform.",
        )),
    }
}

fn extension() -> &'static str {
    if cfg!(windows) { ".exe" } else { "" }
}

fn download(url: &str, max_bytes: u64, destination: &Path) -> io::Result<()> {
    request_download(
        url,
        max_bytes,
        destination,
        &["--location", "--max-time", "90"],
    )
}

fn request_download(
    url: &str,
    max_bytes: u64,
    destination: &Path,
    options: &[&str],
) -> io::Result<()> {
    let curl = if cfg!(target_os = "macos") {
        "/usr/bin/curl"
    } else if cfg!(windows) {
        "curl.exe"
    } else {
        "curl"
    };
    let status = Command::new(curl)
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--show-error",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-filesize",
            &max_bytes.to_string(),
            "--user-agent",
            "SilverCraft-Driver-Manager",
        ])
        .args(options)
        .arg("--output")
        .arg(destination)
        .arg(url)
        .stdin(Stdio::null())
        .status()
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("Could not run curl for the GitHub download: {error}"),
            )
        })?;
    if !status.success() {
        return Err(io::Error::other(
            "Could not download from GitHub. Check the connection and try again.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slide_capture_needs_a_worker_that_recognizes_both_occupied_states() {
        let mut installed = Installed {
            driver: Driver::ReflectaRps10m,
            executable: PathBuf::new(),
            package: Package {
                version: String::new(),
                size: 0,
                sha256: String::new(),
            },
        };
        for (version, expected) in [
            ("0.1.0", false),
            ("0.1.1-dev.2", false),
            ("0.1.1-dev.3", true),
            ("0.1.1", true),
            ("0.2.0", true),
            ("invalid", false),
        ] {
            installed.package.version = version.into();
            assert_eq!(installed.supports_mounted_slide(), expected, "{version}");
        }
        installed.package.version = "0.2.0".into();
        installed.driver = Driver::EpsonV850;
        assert!(!installed.supports_mounted_slide());
    }

    #[test]
    fn empty_store_and_planning_packages_never_provide_capture() {
        let dir = tempfile::tempdir().unwrap();
        for driver in Driver::ALL {
            let store = Store::for_driver(dir.path(), driver);
            assert_eq!(
                store.capture_driver().unwrap_err().kind(),
                io::ErrorKind::NotFound
            );
            assert!(!store.folder.exists());
        }
        let mut package = Package {
            version: "0.1.1".into(),
            size: 12,
            sha256: "ab".repeat(32),
        };
        assert!(!Driver::EpsonV850.supports_capture(&package));
        assert!(Driver::ReflectaRps10m.supports_capture(&package));
        package.version = "0.2.0-dev.1".into();
        assert!(Driver::EpsonV850.supports_capture(&package));
        let store = Store::for_driver(dir.path(), Driver::EpsonV850);
        let source = dir
            .path()
            .join(format!("silvercraft-epson-v850{}", extension()));
        fs::write(&source, b"wrong digest").unwrap();
        assert!(store.install_local(&source, package).is_err());
        assert!(!store.folder.exists());
    }

    #[test]
    fn selects_only_newest_compatible_hashed_worker() {
        let target = platform().unwrap();
        for driver in Driver::ALL {
            assert_release_selection(driver, target);
        }
    }

    fn assert_release_selection(driver: Driver, target: &str) {
        let protocol = driver.protocol();
        let id = driver.id();
        let release =
            |tag: &str, version: &str, digest: bool, protocol, prerelease| GitHubRelease {
                tag_name: tag.into(),
                draft: false,
                prerelease,
                assets: vec![GitHubAsset {
                    name: format!(
                        "silvercraft-{id}-v{version}-p{protocol}-{target}{}",
                        extension()
                    ),
                    size: 10,
                    digest: digest.then(|| format!("sha256:{}", "ab".repeat(32))),
                    state: "uploaded".into(),
                }],
            };
        let best = newest(
            driver,
            vec![
                release("v0.1.0", "0.1.0", true, protocol, false),
                release("v0.1.1", "0.1.1", true, protocol, false),
                release("v0.2.0", "0.2.0", false, protocol, false),
                release("v0.3.0", "0.3.0", true, protocol + 1, false),
                release("v0.4.0", "0.4.0", true, protocol, true),
                release("v0.5.0", "0.5.1", true, protocol, false),
                release("reflecta-rps10m-v0.6.0", "0.6.0", true, protocol, false),
            ],
            target,
        )
        .unwrap();
        assert_eq!(best.package.version, "0.1.1");
        assert_eq!(
            best.url,
            format!(
                "https://github.com/Maierhofer-Technology/{id}/releases/download/v0.1.1/silvercraft-{id}-v0.1.1-p{protocol}-{target}{}",
                extension()
            )
        );
        assert!(update_available(
            &Package {
                version: "0.1.0".into(),
                ..best.package.clone()
            },
            &best
        ));
        assert!(!update_available(&best.package, &best));
    }

    #[test]
    fn worker_locations_are_separate_and_keep_the_existing_reflecta_path() {
        let folder = tempfile::tempdir().unwrap();
        for driver in Driver::ALL {
            let store = Store::for_driver(folder.path(), driver);
            let package = Package {
                version: "0.1.0".into(),
                size: 10,
                sha256: "ab".repeat(32),
            };
            let id = driver.id();
            assert_eq!(
                store.worker_path(&package).unwrap(),
                folder.path().join("drivers").join(id).join(format!(
                    "silvercraft-{id}-v0.1.0-p{}-{}-abababababab{}",
                    driver.protocol(),
                    platform().unwrap(),
                    extension(),
                ))
            );
            let wrong_driver = Driver::ALL
                .into_iter()
                .find(|other| *other != driver)
                .unwrap();
            assert!(
                store
                    .install(Available {
                        package,
                        driver: wrong_driver,
                        url: String::new()
                    })
                    .is_err()
            );
            assert!(!store.folder.exists());
        }
    }
}
