//! Stage the verified macOS release and replace the bundle after the window closes.
use silvercraft::driver_packages::AppUpdate;
use std::io;

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::{
        ffi::OsStr,
        fs::{self, File},
        path::{Path, PathBuf},
        process::{Command, Output},
    };

    const BUNDLE_ID: &str = "de.maierhofer-technology.silvercraft";
    const APP: &str = "SilverCraft.app";
    const INSTALLED_VERSION: &str = env!("CARGO_PKG_VERSION");

    pub(in crate::desktop) struct StagedUpdate {
        staging: tempfile::TempDir,
        installed: PathBuf,
        version: String,
    }

    pub(in crate::desktop) fn can_stage() -> bool {
        installed_bundle().is_ok()
    }

    impl StagedUpdate {
        pub(in crate::desktop) fn prepare(update: &AppUpdate) -> io::Result<Self> {
            let installed = installed_bundle()?;
            let parent = installed.parent().expect("a bundle has a parent directory");
            let staging = tempfile::Builder::new()
                .prefix(".silvercraft-update-")
                .tempdir_in(parent)?;
            let disk_image = update.prepare(staging.path())?;
            let payload = staging.path().join(APP);
            copy_from_image(&disk_image, &payload)?;
            fs::remove_file(disk_image)?;
            validate_bundle(&payload, &update.version, &installed)?;
            Ok(Self {
                staging,
                installed,
                version: update.version.clone(),
            })
        }

        pub(in crate::desktop) fn apply(self) -> io::Result<()> {
            let Self {
                staging,
                installed,
                version,
            } = self;
            let parent = installed.parent().expect("a bundle has a parent directory");
            // Serialize swaps by multiple SilverCraft windows in the same folder.
            let directory = File::open(parent)?;
            directory.try_lock().map_err(io::Error::other)?;
            validate_identity(&installed, INSTALLED_VERSION)?;
            let payload = staging.path().join(APP);
            validate_bundle(&payload, &version, &installed)?;
            swap_bundle(staging, &installed, relaunch)
        }
    }

    fn installed_bundle() -> io::Result<PathBuf> {
        let executable = std::env::current_exe()?.canonicalize()?;
        let bundle = executable
            .ancestors()
            .nth(3)
            .filter(|path| path.extension() == Some(OsStr::new("app")))
            .filter(|path| {
                executable.strip_prefix(path).ok() == Some(Path::new("Contents/MacOS/silvercraft"))
            })
            .filter(|path| {
                !path.starts_with("/Volumes")
                    && !path
                        .components()
                        .any(|part| part.as_os_str() == "AppTranslocation")
            })
            .ok_or_else(|| {
                io::Error::other("Run SilverCraft from an installed app bundle to update in place.")
            })?;
        Ok(bundle.to_path_buf())
    }

    fn copy_from_image(disk_image: &Path, payload: &Path) -> io::Result<()> {
        let mount = tempfile::Builder::new()
            .prefix("silvercraft-update-mount-")
            .tempdir()?;
        let mounted = mount.path().as_os_str();
        run(
            "/usr/bin/hdiutil",
            &[
                "attach".as_ref(),
                "-nobrowse".as_ref(),
                "-readonly".as_ref(),
                "-noautoopen".as_ref(),
                "-mountpoint".as_ref(),
                mounted,
                disk_image.as_os_str(),
            ],
        )?;
        let copied = run(
            "/usr/bin/ditto",
            &[mount.path().join(APP).as_os_str(), payload.as_os_str()],
        );
        if run("/usr/bin/hdiutil", &["detach".as_ref(), mounted]).is_err()
            && let Err(error) = run(
                "/usr/bin/hdiutil",
                &["detach".as_ref(), "-force".as_ref(), mounted],
            )
        {
            let path = mount.keep();
            return Err(io::Error::other(format!(
                "Could not eject the update disk image at {}. {error}",
                path.display()
            )));
        }
        copied.map(|_| ())
    }

    fn validate_identity(bundle: &Path, version: &str) -> io::Result<()> {
        let plist = bundle.join("Contents/Info.plist");
        let get = |key: &str| {
            run(
                "/usr/bin/plutil",
                &[
                    "-extract".as_ref(),
                    key.as_ref(),
                    "raw".as_ref(),
                    "-o".as_ref(),
                    "-".as_ref(),
                    plist.as_os_str(),
                ],
            )
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        };
        if get("CFBundleIdentifier")? != BUNDLE_ID
            || get("CFBundleExecutable")? != "silvercraft"
            || get("CFBundleShortVersionString")? != version
        {
            return Err(io::Error::other(
                "The SilverCraft bundle identity or version differs from the expected release.",
            ));
        }
        Ok(())
    }

    fn validate_bundle(payload: &Path, version: &str, installed: &Path) -> io::Result<()> {
        run(
            "/usr/bin/codesign",
            &[
                "--verify".as_ref(),
                "--deep".as_ref(),
                "--strict".as_ref(),
                payload.as_os_str(),
            ],
        )?;
        validate_identity(payload, version)?;
        if let Some(team) = signature_team(installed)?
            && signature_team(payload)?.as_deref() != Some(&team)
        {
            return Err(io::Error::other(
                "The update is signed by a different team.",
            ));
        }
        let assess = |path: &Path| {
            run(
                "/usr/sbin/spctl",
                &[
                    "--assess".as_ref(),
                    "--type".as_ref(),
                    "execute".as_ref(),
                    path.as_os_str(),
                ],
            )
        };
        if assess(installed).is_ok() {
            assess(payload)?;
        }
        Ok(())
    }

    fn signature_team(bundle: &Path) -> io::Result<Option<String>> {
        let output = run(
            "/usr/bin/codesign",
            &["-d".as_ref(), "--verbose=2".as_ref(), bundle.as_os_str()],
        )?;
        Ok(String::from_utf8_lossy(&output.stderr)
            .lines()
            .find_map(|line| line.trim().strip_prefix("TeamIdentifier="))
            .filter(|team| *team != "not set" && !team.is_empty())
            .map(str::to_owned))
    }

    fn swap_bundle(
        staging: tempfile::TempDir,
        installed: &Path,
        launch: impl Fn(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        let payload = staging.path().join(APP);
        let backup = staging.path().join("Previous SilverCraft.app");
        fs::rename(installed, &backup)?;
        let rollback = |staging: tempfile::TempDir, cause: io::Error, restored: io::Result<()>| {
            match restored {
                Ok(()) => cause,
                Err(error) => {
                    let recovery = staging.keep();
                    io::Error::other(format!(
                        "{cause} Restoring the previous version failed: {error}. The previous bundle is at {}.",
                        recovery.join("Previous SilverCraft.app").display()
                    ))
                }
            }
        };
        if let Err(error) = fs::rename(&payload, installed) {
            return Err(rollback(staging, error, fs::rename(&backup, installed)));
        }
        if let Err(error) = launch(installed) {
            let restored =
                fs::rename(installed, &payload).and_then(|()| fs::rename(&backup, installed));
            if restored.is_ok() {
                let _ = launch(installed);
            }
            return Err(rollback(staging, error, restored));
        }
        Ok(())
    }

    fn relaunch(path: &Path) -> io::Result<()> {
        run("/usr/bin/open", &["-n".as_ref(), path.as_os_str()]).map(|_| ())
    }

    fn run(program: &str, arguments: &[&OsStr]) -> io::Result<Output> {
        let output = Command::new(program).args(arguments).output()?;
        if output.status.success() {
            return Ok(output);
        }
        Err(io::Error::other(format!(
            "{} failed. {}",
            Path::new(program)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy(),
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }

    pub(in crate::desktop) fn show_failure(error: &io::Error) {
        let script = "on run argv\n display alert \"SilverCraft update failed\" message (item 1 of argv)\nend run";
        let message = error.to_string();
        eprintln!("SilverCraft update failed. {message}");
        let _ = run(
            "/usr/bin/osascript",
            &["-e".as_ref(), script.as_ref(), message.as_ref()],
        );
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn swaps_bundles_and_restores_old_bundle_when_relaunch_fails() -> io::Result<()> {
            let root = tempfile::tempdir()?;
            let installed = root.path().join(APP);
            fs::create_dir(&installed)?;
            fs::write(installed.join("old"), b"original")?;

            let make_staging = || -> io::Result<tempfile::TempDir> {
                let stage = tempfile::tempdir_in(root.path())?;
                let new = stage.path().join(APP);
                fs::create_dir(&new)?;
                fs::write(new.join("new"), b"updated")?;
                Ok(stage)
            };
            let failure = swap_bundle(make_staging()?, &installed, |bundle| {
                if bundle.join("new").is_file() {
                    Err(io::Error::other("Test launch failure."))
                } else {
                    Ok(())
                }
            });
            assert!(failure.is_err());
            assert_eq!(fs::read(installed.join("old"))?, b"original");
            assert!(!installed.join("new").exists());

            swap_bundle(make_staging()?, &installed, |bundle| {
                assert_eq!(fs::read(bundle.join("new"))?, b"updated");
                Ok(())
            })?;
            assert!(!installed.join("old").exists());
            assert_eq!(fs::read_dir(root.path())?.count(), 1);
            Ok(())
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) use macos::{StagedUpdate, can_stage, show_failure};

#[cfg(not(target_os = "macos"))]
pub(super) enum StagedUpdate {}

#[cfg(not(target_os = "macos"))]
impl StagedUpdate {
    pub(super) fn prepare(_: &AppUpdate) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Open the platform installer to update SilverCraft.",
        ))
    }

    pub(super) fn apply(self) -> io::Result<()> {
        match self {}
    }
}

#[cfg(not(target_os = "macos"))]
pub(super) fn can_stage() -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
pub(super) fn show_failure(_: &io::Error) {}
