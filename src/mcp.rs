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
        description = "List attached USB devices matching known scanner families. Hardware capture is unavailable.",
        annotations(read_only_hint = true)
    )]
    fn list_devices(&self) -> Result<CallToolResult, ErrorData> {
        tool_result(crate::scanner_candidates())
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
            .with_instructions("Discover USB scanner families and export synthetic replay TIFFs. Exports are verified and never replace files.")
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
