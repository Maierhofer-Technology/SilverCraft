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
    /// Scanner sampling resolution. Use 1250 ppi for a strip frame.
    #[schemars(schema_with = "reflecta_ppi")]
    resolution_ppi: Option<u32>,
    /// Relative RGB exposure request for a mounted slide at 1250 ppi only.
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
        description = "Scan a strip frame on the reflecta RPS 10M at 1250 ppi. Set infrared to true to require an additional IR image at focus 1. For a mounted slide, set mounted_slide to true and omit focus and infrared. Starts one optical scan without film transport and saves a verified new RGB16 TIFF."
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
        let result = tokio::task::spawn_blocking(move || {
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
            let last = outcome
                .last_saved
                .as_ref()
                .and_then(|(path, _)| path.file_name())
                .and_then(|name| name.to_str());
            Ok(serde_json::json!({
                "completed": control.completed(),
                "last_filename": last,
                "stop": outcome.stop
            }))
        })
        .await
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        let stopped = result
            .as_ref()
            .is_ok_and(|payload| !payload["stop"].is_null());
        let mut reply = tool_result(result)?;
        if stopped {
            reply.is_error = Some(true);
        }
        Ok(reply)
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

    pub(super) struct PendingCapture {
        pub control: Arc<crate::series::Control>,
        pub finish: tokio::sync::oneshot::Sender<()>,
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
