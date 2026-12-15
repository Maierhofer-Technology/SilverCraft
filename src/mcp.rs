//! Local Model Context Protocol server. The desktop and server use the same
//! discovery and export functions and never share mutable GUI state.
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig},
    schemars,
    service::RequestContext,
    tool, tool_handler, tool_router,
};
use serde::Deserialize;
use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone)]
struct Server {
    output_dir: PathBuf,
    tool_router: ToolRouter<Self>,
    #[cfg(test)]
    strip_probe: Option<tokio::sync::mpsc::UnboundedSender<tests::PendingCapture>>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ExportArgs {
    /// A new .tif or .tiff filename directly in the output directory.
    filename: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct MoveArgs {
    /// Host USB location returned by list_devices. Omit only for a unique matching scanner.
    location: Option<String>,
    /// A step relative to the current frame index.
    direction: crate::FilmDirection,
}

fn ppi_choices(values: &[u32], default: u32) -> schemars::Schema {
    let mut choices = values.to_vec();
    choices.sort_unstable();
    schemars::json_schema!({"type":"integer","enum":choices,"default":default})
}

fn epson_ppi(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    ppi_choices(epson_v850::HOLDER_RESOLUTIONS, 300)
}

const DEFAULT_OVERVIEW_PPI: u32 = 150;

fn overview_default() -> Option<u32> {
    Some(DEFAULT_OVERVIEW_PPI)
}

fn epson_default() -> Option<u32> {
    Some(300)
}

fn reflecta_default() -> Option<u32> {
    Some(1250)
}

fn overview_ppi(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let values: Vec<_> = epson_v850::controls::holder_overview_profiles()
        .iter()
        .map(|profile| profile.resolution_ppi)
        .collect();
    ppi_choices(&values, DEFAULT_OVERVIEW_PPI)
}

fn slot_selection(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type":"array", "minItems":1, "maxItems":12, "uniqueItems":true,
        "items":{"type":"integer", "minimum":1, "maximum":12}
    })
}

fn reflecta_ppi(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    ppi_choices(crate::recipes::SLIDE_RESOLUTIONS, 1250)
}

fn slide_percent(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let levels = reflecta_rps10m::controls::capabilities().mounted_exposure_percent;
    schemars::json_schema!({"type":"integer","enum":levels})
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ScanArgs {
    /// Host USB location returned by list_devices. Omit only for a unique matching scanner.
    location: Option<String>,
    filename: String,
    /// Require a mounted slide. Disable strip controls and manual focus.
    mounted_slide: Option<bool>,
    /// Strip frames use 1250 ppi. Only a verified high_resolution_strip_profile
    /// also accepts 5000 ppi at the measured starting position with focus 1 or 8.
    #[serde(default = "reflecta_default")]
    #[schemars(schema_with = "reflecta_ppi")]
    resolution_ppi: Option<u32>,
    /// Relative RGB exposure request for a mounted slide at 1250 ppi only.
    #[serde(default)]
    #[schemars(schema_with = "slide_percent")]
    exposure_percent: Option<u8>,
    /// Optional manual focus, 1 through 30 on the measured filmstrip.
    focus: Option<u8>,
    /// Require a separate infrared image in the TIFF. Only for a full 1250 ppi
    /// strip frame at focus 1. Omit exposure_percent and mounted_slide.
    #[serde(default)]
    infrared: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct EpsonScanArgs {
    /// Host USB location returned by list_devices. Omit only for a unique matching scanner.
    location: Option<String>,
    /// A new .tif or .tiff filename in the output directory.
    filename: String,
    /// Dry-holder sampling. At 3200 ppi and above only the 36.58 × 24.38 mm center is captured.
    #[serde(default = "epson_default")]
    #[schemars(schema_with = "epson_ppi")]
    resolution_ppi: Option<u32>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct EpsonPrintArgs {
    /// Host USB location returned by list_devices. Omit only for a unique matching scanner.
    location: Option<String>,
    /// A new .tif or .tiff filename in the output directory.
    filename: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct OverviewArgs {
    /// Host USB location. Omit only for a unique matching scanner.
    location: Option<String>,
    /// A new .tif or .tiff filename directly in the output directory.
    filename: String,
    /// Sampling resolution for the full holder field.
    #[serde(default = "overview_default")]
    #[schemars(schema_with = "overview_ppi")]
    resolution_ppi: Option<u32>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct InspectSlidesArgs {
    /// An original SilverCraft Epson holder overview filename in the output directory.
    filename: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ExportSlidesArgs {
    /// An original SilverCraft Epson holder overview filename in the output directory.
    filename: String,
    /// Portable filename prefix for new RGB16 slide TIFFs in the same directory.
    prefix: String,
    /// Start numbering here. Defaults to 1. Skip occupied filenames and sidecars.
    #[schemars(range(min = 1))]
    first_number: Option<u32>,
    /// Explicit operator choices, in export order. Omit for automatic selection.
    #[serde(default)]
    #[schemars(schema_with = "slot_selection")]
    slots: Option<Vec<u32>>,
}

impl ExportSlidesArgs {
    fn validate(&self, dir: &Path) -> io::Result<u32> {
        let first = self.first_number.unwrap_or(1);
        if first == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Choose a positive first number.",
            ));
        }
        output_path(dir, &crate::naming::filename(&self.prefix, first)?)?;
        if let Some(slots) = &self.slots
            && (slots.is_empty()
                || slots.len() > 12
                || slots
                    .iter()
                    .enumerate()
                    .any(|(i, n)| !(1..=12).contains(n) || slots[..i].contains(n)))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Choose one or more distinct slide positions from 1 through 12.",
            ));
        }
        Ok(first)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct NudgeArgs {
    /// Host USB location returned by list_devices. Omit only for a unique matching scanner.
    location: Option<String>,
    direction: crate::FilmDirection,
    /// A single relative adjustment. Defaults to one nominal 0.106 mm step.
    steps: Option<u8>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct FocusArgs {
    /// Host USB location returned by list_devices. Omit only for a unique matching scanner.
    location: Option<String>,
    /// Omit to read the current position. Specify 1 through 30 to set manual focus.
    position: Option<u8>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct LocationArgs {
    location: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct StripArgs {
    /// Location of the reflecta with a loaded 35 mm filmstrip.
    location: String,
    /// Portable filename prefix in the configured output directory.
    prefix: String,
    /// Choose a positive number of frames, or explicitly set until_stop instead.
    count: Option<u32>,
    /// Continue until transport cannot be confirmed. The film can leave the rollers.
    until_stop: Option<bool>,
    /// Require infrared in every saved TIFF at 1250 ppi and focus 1.
    /// An infrared acquisition failure stops the series.
    #[serde(default)]
    infrared: bool,
}

impl StripArgs {
    fn total(&self) -> io::Result<Option<u32>> {
        crate::naming::filename(&self.prefix, 1)?;
        match (self.count, self.until_stop.unwrap_or(false)) {
            (Some(1..), false) | (None, true) => Ok(self.count),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Choose a positive count or set until_stop to true, exclusively.",
            )),
        }
    }
}

// Still stop on handler drop, for example during server shutdown.
struct StopOnDrop(Arc<crate::series::Control>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.request_stop();
    }
}

fn output_path(dir: &Path, name: &str) -> io::Result<PathBuf> {
    // Use the same portable basename grammar on all operating systems. This
    // also excludes drive letters, device paths, alternate streams, and '..'.
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-');
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    let suffix = Path::new(name)
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default();
    if !(name.len() <= 240
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.chars().all(allowed)
        && !reserved
        && (suffix.eq_ignore_ascii_case("tif") || suffix.eq_ignore_ascii_case("tiff")))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Use a single .tif or .tiff filename starting with a letter or digit.",
        ));
    }
    Ok(dir.join(name))
}

// serve() stores the canonical output directory. Recheck it before accepting
// an overview so a replaced folder cannot redirect a subsequent request.
fn holder_path(dir: &Path, filename: &str) -> io::Result<PathBuf> {
    let path = output_path(dir, filename)?;
    if dir.canonicalize()? != dir || !dir.is_dir() {
        return Err(io::Error::other(
            "The configured output directory changed. Restart the server.",
        ));
    }
    Ok(path)
}

fn overview_input(dir: &Path, filename: &str) -> io::Result<PathBuf> {
    let path = holder_path(dir, filename)?;
    if !path.symlink_metadata()?.file_type().is_file() || path.canonicalize()?.parent() != Some(dir)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a regular overview TIFF in the output directory. Links are not allowed.",
        ));
    }
    Ok(path)
}

// File and worker errors can contain private absolute locations. Report
// logical filenames and never serialize the core's saved PathBuf directly.
fn public_error(message: String) -> String {
    if message.contains(['/', '\\']) {
        "Operation failed. Check the local files, output directory and driver.".into()
    } else {
        message
    }
}

fn slide_payload(outcome: crate::holder::Outcome) -> serde_json::Value {
    let saved: Vec<_> = outcome
        .saved
        .into_iter()
        .map(|file| {
            serde_json::json!({
                "slot": file.slot, "number": file.number,
                "filename": file.path.file_name().and_then(|name| name.to_str()),
                "report": file.report,
            })
        })
        .collect();
    serde_json::json!({"completed": saved.len(), "saved": saved, "stop": outcome.stop.map(public_error)})
}

fn strip_payload(completed: u32, mut outcome: crate::series::Outcome) -> serde_json::Value {
    use crate::series::Stop;
    let message = match &mut outcome.stop {
        Some(Stop::CheckFilm(check)) => Some(format!(
            "{check} Inspect the film gate before any further advance."
        )),
        Some(Stop::Cancelled) => {
            Some("Series canceled. Inspect the film gate before any further advance.".into())
        }
        Some(Stop::Failed(reason)) => {
            *reason = public_error(std::mem::take(reason));
            Some(
                "Series stopped. Check the reported error and the film position before advancing."
                    .into(),
            )
        }
        None => None,
    };
    let last = outcome
        .last_saved
        .as_ref()
        .and_then(|(path, _)| path.file_name())
        .and_then(|name| name.to_str());
    serde_json::json!({
        "completed": completed, "last_filename": last, "stop": outcome.stop, "message": message,
    })
}

// Preserve verified files in partial results while signaling an MCP error.
fn structured_result(result: io::Result<serde_json::Value>) -> CallToolResult {
    match result {
        Ok(payload) if !payload["stop"].is_null() => CallToolResult::structured_error(payload),
        Ok(payload) => CallToolResult::structured(payload),
        Err(error) => CallToolResult::structured_error(serde_json::json!({
            "message": public_error(error.to_string())
        })),
    }
}

async fn run_structured(
    work: impl FnOnce() -> io::Result<serde_json::Value> + Send + 'static,
) -> Result<CallToolResult, ErrorData> {
    let result = tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| ErrorData::internal_error("The operation worker stopped.", None))?;
    Ok(structured_result(result))
}

fn tool_result<T: serde::Serialize>(result: io::Result<T>) -> Result<CallToolResult, ErrorData> {
    Ok(match result {
        Ok(data) => CallToolResult::success(vec![ContentBlock::text(
            serde_json::to_string(&data)
                .map_err(|error| ErrorData::internal_error(error.to_string(), None))?,
        )]),
        Err(error) => CallToolResult::error(vec![ContentBlock::text(error.to_string())]),
    })
}

#[tool_router]
impl Server {
    #[tool(
        description = "List USB candidates without opening a device. Identification and capture require the installed model package.",
        annotations(read_only_hint = true)
    )]
    fn list_devices(&self) -> Result<CallToolResult, ErrorData> {
        tool_result(crate::scanner_candidates())
    }

    #[tool(
        description = "Identify one scanner at the given host USB location and return verified driver capabilities without film transport or optical acquisition.",
        annotations(read_only_hint = true)
    )]
    async fn inspect_scanner(
        &self,
        Parameters(args): Parameters<LocationArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        tool_result(
            tokio::task::spawn_blocking(move || crate::inspect_scanner(&args.location))
                .await
                .map_err(|e| ErrorData::internal_error(e.to_string(), None))?,
        )
    }

    #[tool(
        description = "Scan one stationary reflecta RPS 10M frame into a new verified RGB16 TIFF. Strips default to 1250 ppi with optional infrared at focus 1. A verified high_resolution_strip_profile permits 5000 ppi RGB at the measured initial position with explicit focus 1 or 8. For a mounted slide, set mounted_slide to true and omit focus and infrared. No film transport."
    )]
    async fn scan_current_frame(
        &self,
        Parameters(args): Parameters<ScanArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let path = output_path(&self.output_dir, &args.filename);
        tool_result(
            tokio::task::spawn_blocking(move || {
                path.and_then(|path| {
                    crate::scan_reflecta(
                        args.location.as_deref(),
                        &path,
                        args.mounted_slide.unwrap_or(false),
                        args.focus.or(args.infrared.then_some(1)),
                        crate::ScanOptions {
                            resolution_ppi: args.resolution_ppi.unwrap_or(1250),
                            slide_exposure_percent: args.exposure_percent,
                            area: None,
                            infrared: args.infrared,
                        },
                    )
                })
            })
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?,
        )
    }

    #[tool(
        description = "Save a verified Epson V850 dry-holder RGB16 TIFF. At 150–2400 ppi the field is 70.44 × 86.02 mm. At 3200, 4800 and 6400 ppi only the 36.58 × 24.38 mm center is scanned.",
        annotations(idempotent_hint = false)
    )]
    async fn scan_epson_holder(
        &self,
        Parameters(args): Parameters<EpsonScanArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let path = output_path(&self.output_dir, &args.filename);
        tool_result(
            tokio::task::spawn_blocking(move || {
                crate::scan_epson_v850_at(
                    args.location.as_deref(),
                    &path?,
                    args.resolution_ppi.unwrap_or(300),
                )
            })
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?,
        )
    }

    #[tool(
        description = "Scan a print on the Epson V850 at 300 ppi and save a verified RGB16 TIFF. Remove the film holder, fit the white document mat and place the print face down in portrait orientation at the marked corner of the glass. The field is fixed at 113.79 × 165.27 mm.",
        annotations(idempotent_hint = false)
    )]
    async fn scan_epson_print(
        &self,
        Parameters(args): Parameters<EpsonPrintArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let path = output_path(&self.output_dir, &args.filename);
        tool_result(
            tokio::task::spawn_blocking(move || {
                crate::scan_epson_print_at(args.location.as_deref(), &path?)
            })
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?,
        )
    }

    #[tool(
        description = "Scan the complete Epson V850 holder for twelve mounted 35 mm slides. Remove the white document mat and align the holder before scanning. Saves one uncropped RGB16 overview. Use inspect_slides before exporting individual TIFFs.",
        annotations(idempotent_hint = false)
    )]
    async fn scan_epson_overview(
        &self,
        Parameters(args): Parameters<OverviewArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let dir = self.output_dir.clone();
        run_structured(move || {
            let path = holder_path(&dir, &args.filename)?;
            let report = crate::scan_epson_overview_at(
                args.location.as_deref(),
                &path,
                args.resolution_ppi.unwrap_or(DEFAULT_OVERVIEW_PPI),
            )?;
            Ok(serde_json::json!({"filename": args.filename, "report": report}))
        })
        .await
    }

    #[tool(
        description = "Inspect an original Epson slide holder overview in the configured output directory. Return suggestions for positions 1 through 12, left to right from the top row. Ask the operator to check uncertain positions. No scanner is needed.",
        annotations(read_only_hint = true)
    )]
    async fn inspect_slides(
        &self,
        Parameters(args): Parameters<InspectSlidesArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let dir = self.output_dir.clone();
        run_structured(move || {
            let source = overview_input(&dir, &args.filename)?;
            let positions = crate::holder::inspect_slides(&source)?;
            Ok(serde_json::json!({"filename": args.filename, "positions": positions}))
        })
        .await
    }

    #[tool(
        description = "Export individual verified RGB16 TIFFs from an original Epson slide holder overview. Supply the operator's confirmed slots in filename order. Omitting slots selects occupied positions only and stops if any position needs review. Existing files are preserved. No scanner is needed.",
        annotations(destructive_hint = false, idempotent_hint = false)
    )]
    async fn export_slides(
        &self,
        Parameters(args): Parameters<ExportSlidesArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let dir = self.output_dir.clone();
        run_structured(move || {
            let first = args.validate(&dir)?;
            let source = overview_input(&dir, &args.filename)?;
            crate::holder::export_slides(&source, &dir, &args.prefix, first, args.slots.as_deref())
                .map(slide_payload)
        })
        .await
    }

    #[tool(
        description = "Scan a 35 mm filmstrip at 1250 ppi, save each verified RGB16 frame and advance between frames. Set infrared to true to require an IR image in every TIFF at focus 1. At index 0, optical scans search for the first image from the leader using up to two extra full steps and limited fine adjustments. The run stops on errors or uncertain alignment. Supervise the scanner. The film can leave the rollers, especially with until_stop.",
        annotations(destructive_hint = true, idempotent_hint = false)
    )]
    async fn scan_strip(
        &self,
        Parameters(args): Parameters<StripArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let total = match args.total() {
            Ok(total) => total,
            Err(error) => return tool_result::<()>(Err(error)),
        };
        let folder = self.output_dir.clone();
        // A cancellation notification signals the request token without
        // dropping this handler. Check it at every safe point in the worker.
        let token = context.ct;
        let control = Arc::new(crate::series::Control::with_stop_signal(total, move || {
            token.is_cancelled()
        }));
        let _cancel = StopOnDrop(control.clone());
        #[cfg(test)]
        if let Some(probe) = &self.strip_probe {
            let (finish, pending) = tokio::sync::oneshot::channel();
            probe
                .send(tests::PendingCapture { control, finish })
                .unwrap();
            pending.await.unwrap();
            return tool_result(Ok(()));
        }
        run_structured(move || {
            if control.stop_requested() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Series canceled.",
                ));
            }
            let scanner = crate::inspect_scanner(&args.location)?;
            let plan = crate::series::Plan {
                folder: &folder,
                prefix: &args.prefix,
                first_number: 1,
                focus: args.infrared.then_some(1),
                options: crate::ScanOptions {
                    infrared: args.infrared,
                    ..Default::default()
                },
            };
            let outcome = crate::series::scan_strip(&scanner, plan, &control, || {})?;
            Ok(strip_payload(control.completed(), outcome))
        })
        .await
    }

    #[tool(
        description = "Request one film-transport step to the next or previous frame. The strip can leave the rollers at an end. Check position optically before the next request.",
        annotations(destructive_hint = true, idempotent_hint = false)
    )]
    async fn move_film(
        &self,
        Parameters(args): Parameters<MoveArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        tool_result(
            tokio::task::spawn_blocking(move || {
                crate::move_rps_at(args.location.as_deref(), args.direction)
            })
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?,
        )
    }

    #[tool(
        description = "Read the focus range, or set and read back a manual focus position on the loaded strip."
    )]
    async fn focus(
        &self,
        Parameters(args): Parameters<FocusArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        tool_result(
            tokio::task::spawn_blocking(move || {
                crate::focus_rps_at(args.location.as_deref(), args.position)
            })
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?,
        )
    }

    #[tool(
        description = "Shift film by a small number of relative motor steps to align the frame border. Check the result optically.",
        annotations(destructive_hint = true, idempotent_hint = false)
    )]
    async fn nudge_film(
        &self,
        Parameters(args): Parameters<NudgeArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        tool_result(
            tokio::task::spawn_blocking(move || {
                crate::nudge_rps_at(
                    args.location.as_deref(),
                    args.direction,
                    args.steps.unwrap_or(1),
                )
            })
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?,
        )
    }

    #[tool(
        description = "Export the deterministic software replay as a new verified RGB16 TIFF in the configured output directory.",
        annotations(destructive_hint = false)
    )]
    fn export_replay(
        &self,
        Parameters(args): Parameters<ExportArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        tool_result(
            output_path(&self.output_dir, &args.filename)
                .and_then(|path| crate::export_replay(&path)),
        )
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("silvercraft", env!("CARGO_PKG_VERSION")))
            .with_instructions("Use list_devices to find USB candidates and inspect_scanner to check a location's model, firmware, and driver capabilities. Supply that location to scan, focus, and film movement tools. Each hardware action rechecks identity. Use export_replay for a software-only frame. Each TIFF requires a new filename.")
    }
}

pub fn serve(dir: &Path) -> io::Result<()> {
    let output_dir = dir.canonicalize()?;
    if !output_dir.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose an existing output directory.",
        ));
    }
    let server = Server {
        output_dir,
        tool_router: Server::tool_router(),
        #[cfg(test)]
        strip_probe: None,
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let service = server
                .serve(rmcp::transport::stdio())
                .await
                .map_err(io::Error::other)?;
            service.waiting().await.map_err(io::Error::other)?;
            Ok(())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    pub(super) struct PendingCapture {
        pub control: Arc<crate::series::Control>,
        pub finish: tokio::sync::oneshot::Sender<()>,
    }

    fn local_server(dir: &Path) -> Server {
        Server {
            output_dir: dir.canonicalize().unwrap(),
            tool_router: Server::tool_router(),
            strip_probe: None,
        }
    }

    #[test]
    fn slide_tool_schemas_advertise_only_confirmed_resolutions_and_basename_arguments() {
        let router = Server::tool_router();
        let spec = |name| serde_json::to_value(router.get(name).unwrap()).unwrap();
        let scan = spec("scan_epson_overview");
        let schema = &scan["inputSchema"];
        assert_eq!(schema["required"], json!(["filename"]));
        assert_eq!(
            schema["properties"]["resolution_ppi"]["enum"],
            json!([150, 300])
        );
        assert_eq!(schema["properties"]["resolution_ppi"]["default"], 150);
        assert_eq!(schema["additionalProperties"], false);
        let inspect = spec("inspect_slides");
        assert_eq!(inspect["annotations"]["readOnlyHint"], true);
        assert_eq!(
            inspect["inputSchema"]["properties"]
                .as_object()
                .unwrap()
                .len(),
            1
        );
        let export = spec("export_slides");
        let schema = &export["inputSchema"];
        assert_eq!(schema["required"], json!(["filename", "prefix"]));
        assert_eq!(schema["additionalProperties"], false);
        let slots = &schema["properties"]["slots"];
        assert_eq!(slots["uniqueItems"], true);
        assert_eq!(slots["minItems"], 1);
        assert_eq!(slots["maxItems"], 12);
        assert_eq!(slots["items"]["minimum"], 1);
        assert_eq!(slots["items"]["maximum"], 12);
        assert!(
            serde_json::from_value::<ExportSlidesArgs>(
                json!({"filename":"test.tiff","folder":"elsewhere","prefix":"Slide"})
            )
            .is_err()
        );
    }

    #[test]
    fn slide_export_validates_the_whole_selection_before_opening_a_file() {
        let dir = Path::new("captures");
        let mut args: ExportSlidesArgs =
            serde_json::from_value(json!({"filename":"fixture.tiff","prefix":"Slide"})).unwrap();
        assert_eq!(args.validate(dir).unwrap(), 1);
        assert!(args.slots.is_none());
        for slots in [vec![], vec![0], vec![13], vec![1, 2, 1], (1..=13).collect()] {
            args.slots = Some(slots);
            assert!(args.validate(dir).is_err());
        }
        args.slots = Some(vec![12, 3]);
        args.first_number = Some(0);
        assert!(args.validate(dir).is_err());
        args.first_number = Some(27);
        assert_eq!(args.validate(dir).unwrap(), 27);
        for prefix in [
            "../other",
            "other/sub",
            "C:\\other",
            "test:stream",
            ".hidden",
        ] {
            args.prefix = prefix.into();
            assert!(args.validate(dir).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn overview_input_rejects_all_symlinks_and_replaced_directories() {
        use std::{fs, os::unix::fs::symlink};
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().canonicalize().unwrap().join("authorized");
        fs::create_dir(&folder).unwrap();
        let file = folder.join("original.tif");
        fs::write(&file, b"synthetic").unwrap();
        symlink(&file, folder.join("link.tif")).unwrap();
        assert!(overview_input(&folder, "link.tif").is_err());
        assert_eq!(overview_input(&folder, "original.tif").unwrap(), file);
        let moved = tmp.path().join("moved");
        fs::rename(&folder, &moved).unwrap();
        symlink(&moved, &folder).unwrap();
        assert!(overview_input(&folder, "original.tif").is_err());
        assert!(holder_path(&folder, "new.tif").is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn holder_tools_reject_non_originals_and_forbidden_paths_offline() {
        let tmp = tempfile::tempdir().unwrap();
        let server = local_server(tmp.path());
        std::fs::create_dir(tmp.path().join("directory.tif")).unwrap();
        crate::export_replay(&tmp.path().join("replay.tiff")).unwrap();
        for name in [
            "replay.tiff",
            "directory.tif",
            "../outside.tiff",
            "C:\\outside.tif",
        ] {
            let reply = server
                .inspect_slides(Parameters(InspectSlidesArgs {
                    filename: name.into(),
                }))
                .await
                .unwrap();
            assert_eq!(reply.is_error, Some(true));
        }
        let reply = server
            .scan_epson_overview(Parameters(OverviewArgs {
                location: None,
                filename: "../outside.tiff".into(),
                resolution_ppi: Some(150),
            }))
            .await
            .unwrap();
        assert_eq!(reply.is_error, Some(true));
        let reply = server
            .export_slides(Parameters(ExportSlidesArgs {
                filename: "replay.tiff".into(),
                prefix: "Slide".into(),
                first_number: None,
                slots: Some(vec![1]),
            }))
            .await
            .unwrap();
        assert_eq!(reply.is_error, Some(true));
        assert_eq!(tmp.path().read_dir().unwrap().count(), 2);
    }

    fn synthetic_overview(path: &Path) {
        let profile = epson_v850::controls::holder_overview_profiles()[0];
        let recipe = crate::recipes::Recipe {
            driver_version: "0.3.0-dev.1".into(),
            firmware: "1.11".into(),
            carrier: crate::Carrier::EpsonHolder,
            resolution_ppi: profile.resolution_ppi,
            width: profile.geometry.width,
            height: profile.geometry.height,
            strip_focus: None,
            crop_um: None,
            device: Some(crate::recipes::DeviceSettings::EpsonOverview(profile)),
        };
        let mut description = "Synthetic Epson holder fixture. No scanner was used.".to_owned();
        crate::recipes::append_request(&mut description, &recipe).unwrap();
        let samples = vec![0; (recipe.width * recipe.height * 3) as usize];
        let frame = scanner_interface::RawFrame::new(recipe.width, recipe.height, samples).unwrap();
        crate::write_verified_tiff(
            &frame,
            path,
            crate::FrameOrigin::Derived {
                kind: "synthetic-holder",
                description: &description,
                dpi: Some(recipe.resolution_ppi),
                shading: None,
            },
        )
        .unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn slide_inspection_and_partial_export_keep_only_filenames_in_mcp_results() {
        let tmp = tempfile::tempdir().unwrap();
        let server = local_server(tmp.path());
        synthetic_overview(&tmp.path().join("original.tif"));
        let result = server
            .inspect_slides(Parameters(InspectSlidesArgs {
                filename: "original.tif".into(),
            }))
            .await
            .unwrap();
        assert_eq!(result.is_error, Some(false));
        let positions = &result.structured_content.unwrap()["positions"];
        assert_eq!(positions.as_array().unwrap().len(), 12);
        assert_eq!(positions[0]["occupancy"], "review");
        let args = |slots| {
            Parameters(ExportSlidesArgs {
                filename: "original.tif".into(),
                prefix: "Slides".into(),
                first_number: Some(u32::MAX),
                slots,
            })
        };
        let automatic = server.export_slides(args(None)).await.unwrap();
        assert_eq!(automatic.is_error, Some(true));
        assert_eq!(tmp.path().read_dir().unwrap().count(), 1);
        let partial = server.export_slides(args(Some(vec![9, 2]))).await.unwrap();
        assert_eq!(partial.is_error, Some(true));
        let payload = partial.structured_content.unwrap();
        assert_eq!(payload["completed"], 1);
        assert_eq!(payload["saved"][0]["slot"], 9);
        assert_eq!(payload["saved"][0]["filename"], "Slides - 4294967295.tiff");
        assert!(payload["saved"][0].get("path").is_none());
        assert!(payload["stop"].as_str().unwrap().contains("slot 2"));
        assert_eq!(tmp.path().read_dir().unwrap().count(), 2);
    }

    #[test]
    fn strip_messages_distinguish_operator_checks_from_ordinary_stops() {
        use crate::series::{FilmCheck, Outcome, Stop};
        let reply = |stop| {
            structured_result(Ok(strip_payload(
                3,
                Outcome {
                    last_saved: Some(("private-folder/Slide - 003.tiff".into(), 3)),
                    stop,
                },
            )))
        };
        let result = reply(Some(Stop::CheckFilm(FilmCheck::ClearFilm { index: 4 })));
        assert_eq!(result.is_error, Some(true));
        let payload = result.structured_content.unwrap();
        assert_eq!(payload["last_filename"], "Slide - 003.tiff");
        assert_eq!(payload["stop"]["check_film"]["reason"], "clear_film");
        let message = payload["message"].as_str().unwrap();
        assert!(message.contains("index 4") && message.contains("before any further advance"));
        for stop in [
            Stop::Cancelled,
            Stop::Failed("Cannot open /private/file".into()),
        ] {
            let result = reply(Some(stop));
            assert_eq!(result.is_error, Some(true));
            assert!(!serde_json::to_string(&result).unwrap().contains("private"));
        }
        let complete = reply(None);
        assert_eq!(complete.is_error, Some(false));
        assert!(complete.structured_content.unwrap()["message"].is_null());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancellation_reaches_a_live_request_before_the_handler_returns() {
        use tokio::{
            io::AsyncWriteExt,
            time::{Duration, timeout},
        };
        let (probe, mut captures) = tokio::sync::mpsc::unbounded_channel();
        let server = Server {
            output_dir: PathBuf::new(),
            tool_router: Server::tool_router(),
            strip_probe: Some(probe),
        };
        let (mut client, transport) = tokio::io::duplex(16 * 1024);
        let serving = tokio::spawn(async move {
            server
                .serve(transport)
                .await
                .unwrap()
                .waiting()
                .await
                .unwrap()
        });
        timeout(Duration::from_secs(5), async {
            client.write_all(br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"synthetic","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"scan_strip","arguments":{"location":"synthetic","prefix":"Frame","until_stop":true}}}
"#).await.unwrap();
            let pending = captures.recv().await.unwrap();
            assert!(!pending.control.stop_requested());
            client.write_all(br#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2,"reason":"Operator stop"}}
"#).await.unwrap();
            while !pending.control.stop_requested() {
                tokio::task::yield_now().await;
            }
            // The drop guard cannot have caused this stop. The same request
            // still owns the other end of the pending capture.
            pending.finish.send(()).unwrap();
            drop(client);
            serving.await.unwrap();
        }).await.expect("MCP cancellation did not reach the active series");
    }

    #[test]
    fn output_is_a_portable_child_filename() {
        let dir = Path::new("captures");
        for name in [
            "/output.tif",
            "../output.tif",
            "..\\output.tif",
            "C:out.tif",
            "COM1.tif",
            "aux .capture.tif",
            "NUL.tiff",
            ".hidden.tif",
            "image.tiff:stream",
            "image.png",
        ] {
            assert!(output_path(dir, name).is_err(), "{name}");
        }
        assert_eq!(
            output_path(dir, "Replay 001.TIFF").unwrap(),
            dir.join("Replay 001.TIFF")
        );
    }
}
