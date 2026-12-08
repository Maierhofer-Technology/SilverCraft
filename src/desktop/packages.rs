use super::app_update::{self, StagedUpdate};
use eframe::egui;
use silvercraft::driver_packages::{
    self, AppUpdate, Available, Driver, EpsonCapabilities, Installed, Store,
};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, TryRecvError},
    },
};

pub(super) fn data_folder() -> io::Result<PathBuf> {
    super::settings::preferences_path()?
        .parent()
        .map(Path::to_owned)
        .ok_or_else(|| io::Error::other("Missing SilverCraft user data folder."))
}

pub(super) fn driver_store(driver: Driver) -> io::Result<Store> {
    data_folder().map(|directory| Store::for_driver(&directory, driver))
}

pub(super) struct Packages {
    open: Option<Page>,
    query: String,
    drivers: HashMap<Driver, DriverPackage>,
    checked_drivers: bool,
    app_release: Option<AppUpdate>,
    prepared_installer: Option<PathBuf>,
    staged_update: Option<StagedUpdate>,
    install_on_exit: Arc<Mutex<Option<StagedUpdate>>>,
    task: Option<Receiver<io::Result<ResultValue>>>,
    background_check: bool,
    driver_message: String,
    app_message: String,
    checking_driver: bool,
}

#[derive(Default)]
struct DriverPackage {
    installed: Option<Installed>,
    available: Option<Available>,
    message: String,
}

struct DriverRelease {
    driver: Driver,
    available: io::Result<Option<Available>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Drivers,
    Updates,
}

enum ResultValue {
    DriverReleases([DriverRelease; Driver::ALL.len()]),
    Installed(Installed),
    EpsonCapabilities(EpsonCapabilities),
    AppRelease(Option<AppUpdate>),
    Installer(PathBuf),
    Staged(StagedUpdate),
}

impl Packages {
    pub fn new(
        ctx: &egui::Context,
        auto_check_updates: bool,
        install_on_exit: Arc<Mutex<Option<StagedUpdate>>>,
    ) -> Self {
        let drivers = Driver::ALL
            .into_iter()
            .map(|driver| {
                let mut entry = DriverPackage::default();
                match driver_store(driver).and_then(|store| store.installed()) {
                    Ok(installed) => entry.installed = installed,
                    Err(error) => entry.message = error.to_string(),
                }
                (driver, entry)
            })
            .collect();
        let mut packages = Self {
            open: None,
            query: String::new(),
            drivers,
            checked_drivers: false,
            app_release: None,
            prepared_installer: None,
            staged_update: None,
            install_on_exit,
            task: None,
            background_check: false,
            driver_message: String::new(),
            app_message: String::new(),
            checking_driver: false,
        };
        if auto_check_updates {
            packages.check_app(ctx, true);
        }
        packages
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn has_app_update(&self) -> bool {
        self.app_release.is_some()
    }

    pub fn installed(&self, driver: Driver) -> Option<&Installed> {
        self.drivers.get(&driver)?.installed.as_ref()
    }

    pub fn open_drivers(&mut self, ctx: &egui::Context) {
        self.open = Some(Page::Drivers);
        if self.task.is_none() && !self.checked_drivers {
            self.check_drivers(ctx);
        }
    }

    pub fn open_driver(&mut self, ctx: &egui::Context, driver: Driver) {
        self.query = driver.model().into();
        self.open_drivers(ctx);
    }

    pub fn open_updates(&mut self, ctx: &egui::Context) {
        self.open = Some(Page::Updates);
        if self.task.is_none() && self.app_release.is_none() {
            self.check_app(ctx, false);
        }
    }

    fn start(
        &mut self,
        ctx: &egui::Context,
        job: impl FnOnce() -> io::Result<ResultValue> + Send + 'static,
    ) {
        let (sender, receiver) = mpsc::channel();
        self.task = Some(receiver);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(job());
            ctx.request_repaint();
        });
    }

    fn check_drivers(&mut self, ctx: &egui::Context) {
        self.checking_driver = true;
        self.background_check = false;
        self.driver_message = "Checking driver releases…".into();
        self.start(ctx, || {
            Ok(ResultValue::DriverReleases(Driver::ALL.map(|driver| {
                DriverRelease {
                    driver,
                    available: driver_store(driver).and_then(|store| store.check()),
                }
            })))
        });
    }

    fn check_app(&mut self, ctx: &egui::Context, background: bool) {
        self.checking_driver = false;
        self.background_check = background;
        self.prepared_installer = None;
        self.staged_update = None;
        self.app_message = "Checking app releases…".into();
        self.start(ctx, || {
            AppUpdate::check(env!("CARGO_PKG_VERSION")).map(ResultValue::AppRelease)
        });
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(task) = &self.task else {
            return;
        };
        let value = match task.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err(io::Error::other("The package operation stopped."))
            }
            Ok(value) => value,
        };
        self.task = None;
        match value {
            Ok(ResultValue::DriverReleases(releases)) => {
                self.checked_drivers = true;
                self.driver_message.clear();
                for release in releases {
                    let entry = self.drivers.entry(release.driver).or_default();
                    match release.available {
                        Ok(available) => {
                            entry.message = if available.is_some() {
                                String::new()
                            } else {
                                "No compatible driver package is published yet.".into()
                            };
                            entry.available = available;
                        }
                        Err(error) => entry.message = error.to_string(),
                    }
                }
            }
            Ok(ResultValue::Installed(installed)) => {
                let driver = installed.driver;
                self.driver_message = format!(
                    "{} driver v{} installed.",
                    driver.model(),
                    installed.package.version
                );
                self.drivers.entry(driver).or_default().installed = Some(installed);
            }
            Ok(ResultValue::EpsonCapabilities(capabilities)) => {
                self.driver_message.clear();
                let message = format!(
                    "Offline planning: {}. Capture: {}. Infrared: {}.",
                    if capabilities.offline_planning {
                        "available"
                    } else {
                        "unavailable"
                    },
                    if capabilities.capture_verified {
                        "verified by the worker"
                    } else {
                        "unverified"
                    },
                    if capabilities.infrared_verified {
                        "verified by the worker"
                    } else {
                        "unverified"
                    },
                );
                self.drivers.entry(Driver::EpsonV850).or_default().message = message;
            }
            Ok(ResultValue::AppRelease(release)) => {
                self.app_message = match &release {
                    Some(update) => format!("SilverCraft v{} is available.", update.version),
                    None => "SilverCraft is up to date.".into(),
                };
                self.app_release = release;
            }
            Ok(ResultValue::Installer(path)) => {
                self.app_message = "Installer downloaded and verified.".into();
                self.prepared_installer = Some(path);
            }
            Ok(ResultValue::Staged(staged)) => {
                self.app_message = "Update verified. Restart SilverCraft to install it.".into();
                self.staged_update = Some(staged);
            }
            Err(error) if self.checking_driver => {
                self.driver_message = error.to_string();
            }
            Err(_) if self.background_check => self.app_message.clear(),
            Err(error) => {
                self.app_message = error.to_string();
            }
        }
        if self.open == Some(Page::Drivers) && !self.checked_drivers && self.background_check {
            self.check_drivers(ctx);
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, can_update: bool) {
        let Some(page) = self.open else {
            return;
        };
        let mut close = false;
        let response = egui::Modal::new(egui::Id::new("silvercraft-packages")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 45.0).clamp(260.0, 480.0));
            match page {
                Page::Drivers => self.show_drivers(ui),
                Page::Updates => self.show_updates(ui, can_update),
            }
            ui.separator();
            close = ui.button("Close").clicked();
        });
        if close || response.should_close() {
            self.open = None;
        }
    }

    fn show_drivers(&mut self, ui: &mut egui::Ui) {
        ui.heading("Scanner drivers");
        ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .hint_text("Search model, alias, or USB ID")
                .desired_width(f32::INFINITY),
        );
        ui.add_space(5.0);
        let visible: Vec<_> = Driver::ALL
            .into_iter()
            .filter(|driver| driver.matches_query(&self.query))
            .collect();
        if visible.is_empty() {
            ui.weak("No drivers match your search.");
        }
        for driver in visible {
            self.show_driver(ui, driver);
            ui.add_space(6.0);
        }
        if ui
            .add_enabled(
                self.task.is_none(),
                egui::Button::new("Check for driver updates"),
            )
            .clicked()
        {
            self.check_drivers(ui.ctx());
        }
        if !self.driver_message.is_empty() {
            ui.label(&self.driver_message);
        }
    }

    fn show_driver(&mut self, ui: &mut egui::Ui, driver: Driver) {
        let Some(entry) = self.drivers.get(&driver) else {
            return;
        };
        let installed = entry.installed.clone();
        let available = entry.available.clone();
        let message = entry.message.clone();
        super::ribbon::floating_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.strong(driver.model());
            ui.small(match driver {
                Driver::ReflectaRps10m => "Also listed as PrimeFilm XAs · USB 05e3:0144",
                Driver::EpsonV850 => "Offline planning · Capture pending · USB 04b8:0151",
            });
            if let Some(installed) = &installed {
                ui.label(format!("Installed v{}", installed.package.version));
            }
            if let Some(available) = available {
                ui.label(format!(
                    "Available v{} · {:.1} MB",
                    available.package.version,
                    available.package.size as f64 / 1_000_000.0
                ));
                let can_install = installed.as_ref().is_none_or(|installed| {
                    driver_packages::update_available(&installed.package, &available)
                });
                let label = if installed.is_some() {
                    "Update driver"
                } else {
                    "Install driver"
                };
                if ui
                    .add_enabled(self.task.is_none() && can_install, egui::Button::new(label))
                    .clicked()
                {
                    self.checking_driver = true;
                    self.driver_message =
                        format!("Downloading and verifying the {} driver…", driver.model());
                    self.start(ui.ctx(), move || {
                        driver_store(driver)?
                            .install(available)
                            .map(ResultValue::Installed)
                    });
                }
            }
            if let Some(installed) = installed
                && driver == Driver::EpsonV850
                && ui
                    .add_enabled(
                        self.task.is_none(),
                        egui::Button::new("Inspect capabilities"),
                    )
                    .clicked()
            {
                self.checking_driver = true;
                self.driver_message = "Checking the installed Epson worker…".into();
                self.start(ui.ctx(), move || {
                    installed
                        .epson_capabilities()
                        .map(ResultValue::EpsonCapabilities)
                });
            }
            if !message.is_empty() {
                ui.label(message);
            }
        });
    }

    fn show_updates(&mut self, ui: &mut egui::Ui, can_update: bool) {
        ui.heading("SilverCraft updates");
        ui.label(concat!("Installed v", env!("CARGO_PKG_VERSION")));
        let idle = self.task.is_none();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(idle, egui::Button::new("Search for Updates"))
                .clicked()
            {
                self.check_app(ui.ctx(), false);
            }
            if self.staged_update.is_some() {
                if ui
                    .add_enabled(idle && can_update, egui::Button::new("Restart to Update"))
                    .clicked()
                {
                    *self
                        .install_on_exit
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()) = self.staged_update.take();
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            } else if let Some(update) = self.app_release.clone()
                && app_update::can_stage()
                && ui
                    .add_enabled(
                        idle && can_update,
                        egui::Button::new("Prepare In-Place Update"),
                    )
                    .clicked()
            {
                self.checking_driver = false;
                self.background_check = false;
                self.app_message = "Downloading, verifying, and staging the app update…".into();
                self.start(ui.ctx(), move || {
                    StagedUpdate::prepare(&update).map(ResultValue::Staged)
                });
            }
            if let Some(path) = self.prepared_installer.clone()
                && let Some(update) = &self.app_release
            {
                if ui
                    .add_enabled(idle && can_update, egui::Button::new("Open installer"))
                    .clicked()
                {
                    self.app_message =
                        match update.verify(&path).and_then(|()| open_installer(&path)) {
                            Ok(()) => {
                                if cfg!(windows) {
                                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                                }
                                format!("Installer opened. {}", path.display())
                            }
                            Err(error) => format!("Could not open {}: {error}", path.display()),
                        };
                }
            } else if let Some(update) = self.app_release.clone()
                && ui
                    .add_enabled(idle && can_update, egui::Button::new("Download installer"))
                    .clicked()
            {
                self.checking_driver = false;
                self.background_check = false;
                self.app_message = "Downloading and verifying the app installer…".into();
                self.start(ui.ctx(), move || {
                    update.prepare(&data_folder()?).map(ResultValue::Installer)
                });
            }
        });
        if !self.app_message.is_empty() {
            ui.label(&self.app_message);
        }
    }
}

fn open_installer(path: &Path) -> io::Result<()> {
    let mut command = if cfg!(windows) {
        std::process::Command::new(path)
    } else {
        let mut open = std::process::Command::new(if cfg!(target_os = "macos") {
            "/usr/bin/open"
        } else {
            "xdg-open"
        });
        open.arg(path);
        open
    };
    let mut child = command.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
