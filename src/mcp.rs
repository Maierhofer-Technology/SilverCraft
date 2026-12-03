//! Local Model Context Protocol server. The desktop and server use the same
//! discovery and export functions and never share mutable GUI state.
use rmcp::{
    ErrorData, ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router,
};
use serde::Deserialize;
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Clone)]
struct Server {
    output_dir: PathBuf,
    tool_router: ToolRouter<Self>,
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

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ScanArgs {
    /// Host USB location returned by list_devices. Omit only for a unique matching scanner.
    location: Option<String>,
    filename: String,
    /// Optional manual focus, 1 through 30 on the measured scanner.
    focus: Option<u8>,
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
        description = "List matching USB scanner families without opening a device. Native reflecta capture requires a separate identity check.",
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
        description = "Scan the film currently in the reflecta RPS 10M gate at 1250 ppi. Starts one optical scan, leaves the film position unchanged and saves a verified new RGB16 TIFF."
    )]
    async fn scan_current_frame(
        &self,
        Parameters(args): Parameters<ScanArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let path = output_path(&self.output_dir, &args.filename);
        tool_result(
            tokio::task::spawn_blocking(move || {
                path.and_then(|path| {
                    crate::scan_rps_at(args.location.as_deref(), &path, args.focus)
                })
            })
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?,
        )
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
