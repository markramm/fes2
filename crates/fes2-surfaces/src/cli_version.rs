//! CLI `fes version` subcommand and enriched `--version` banner.

use crate::cli_args::OutputFormat;
use crate::mcp_schemas::tool_definitions;
use fes2_model::{
    HTTP_API_VERSION, INDEX_SCHEMA_VERSION, KB_SCHEMA_VERSION_MAX, KB_SCHEMA_VERSION_MIN,
    MCP_PROTOCOL_VERSION, MCP_TOOL_CONTRACT_VERSION, SUPPORTED_HTTP_API_VERSIONS,
};
use serde::Serialize;

/// Version banner displayed by `fes --version` / `fes -V`.
pub(crate) const CLI_VERSION_BANNER: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("FES2_GIT_SHA"),
    ", api=v2, schema=v2, index=v305)"
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VersionFeatures {
    pub semantic: bool,
    pub assets: bool,
    pub batch_rpc: bool,
    pub sse_replay: bool,
    pub layered_artifacts: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VersionInfo {
    pub binary_version: &'static str,
    pub git_sha: &'static str,
    pub build_target: &'static str,
    pub api_version: &'static str,
    pub supported_api_versions: &'static [&'static str],
    pub mcp_protocol_version: &'static str,
    pub mcp_tool_contract_version: &'static str,
    pub kb_schema_version_min: u32,
    pub kb_schema_version_max: u32,
    pub index_schema_version: i64,
    pub features: VersionFeatures,
    pub mcp_tool_count: usize,
}

pub fn build_version_info() -> VersionInfo {
    VersionInfo {
        binary_version: env!("CARGO_PKG_VERSION"),
        git_sha: env!("FES2_GIT_SHA"),
        build_target: env!("FES2_BUILD_TARGET"),
        api_version: HTTP_API_VERSION,
        supported_api_versions: SUPPORTED_HTTP_API_VERSIONS,
        mcp_protocol_version: MCP_PROTOCOL_VERSION,
        mcp_tool_contract_version: MCP_TOOL_CONTRACT_VERSION,
        kb_schema_version_min: KB_SCHEMA_VERSION_MIN,
        kb_schema_version_max: KB_SCHEMA_VERSION_MAX,
        index_schema_version: INDEX_SCHEMA_VERSION,
        features: VersionFeatures {
            semantic: cfg!(feature = "semantic"),
            assets: true,
            batch_rpc: true,
            sse_replay: true,
            layered_artifacts: true,
        },
        mcp_tool_count: tool_definitions().len(),
    }
}

pub(crate) fn run_version_command(format: OutputFormat) -> i32 {
    let info = build_version_info();
    let rendered = render_version_info(&info, format);
    let _ = crate::write_stdout_line(&rendered);
    0
}

pub fn render_version_info(info: &VersionInfo, format: OutputFormat) -> String {
    match format {
        OutputFormat::Json => {
            serde_json::to_string_pretty(info).unwrap_or_else(|_| "{}".to_owned())
        }
        OutputFormat::Jsonl => serde_json::to_string(info).unwrap_or_else(|_| "{}".to_owned()),
        OutputFormat::Yaml => {
            fes2_model::yaml::to_string(info).unwrap_or_else(|_| "---\n".to_owned())
        }
        OutputFormat::Ids => info.binary_version.to_owned(),
        OutputFormat::Text | OutputFormat::Agent => render_version_text(info),
        OutputFormat::Markdown => render_version_markdown(info),
    }
}

fn render_version_text(info: &VersionInfo) -> String {
    let supported = info.supported_api_versions.join(", ");
    [
        format!(
            "fes2 {} ({}, target={})",
            info.binary_version, info.git_sha, info.build_target
        ),
        format!("api: {} (supported: [{}])", info.api_version, supported),
        format!(
            "mcp: protocol={} contract=v{} tools={}",
            info.mcp_protocol_version, info.mcp_tool_contract_version, info.mcp_tool_count
        ),
        format!(
            "schemas: kb.yaml=v{}..=v{} index=v{}",
            info.kb_schema_version_min, info.kb_schema_version_max, info.index_schema_version
        ),
        format!(
            "features: semantic={} assets={} batch_rpc={} sse_replay={} layered_artifacts={}",
            info.features.semantic,
            info.features.assets,
            info.features.batch_rpc,
            info.features.sse_replay,
            info.features.layered_artifacts
        ),
    ]
    .join("\n")
}

fn render_version_markdown(info: &VersionInfo) -> String {
    let supported = info.supported_api_versions.join(", ");
    [
        "## FeS2 Version".to_owned(),
        String::new(),
        format!("- **Binary:** `{}` (`{}`)", info.binary_version, info.git_sha),
        format!("- **Build Target:** `{}`", info.build_target),
        format!("- **HTTP API:** `{}` (supported: `{}`)", info.api_version, supported),
        format!(
            "- **MCP:** protocol `{}` / contract `v{}` ({} tools)",
            info.mcp_protocol_version, info.mcp_tool_contract_version, info.mcp_tool_count
        ),
        format!(
            "- **Schemas:** `kb.yaml` `v{}..=v{}`, SQLite index `v{}`",
            info.kb_schema_version_min, info.kb_schema_version_max, info.index_schema_version
        ),
        format!(
            "- **Features:** semantic=`{}`, assets=`{}`, batch_rpc=`{}`, sse_replay=`{}`, layered_artifacts=`{}`",
            info.features.semantic,
            info.features.assets,
            info.features.batch_rpc,
            info.features.sse_replay,
            info.features.layered_artifacts
        ),
    ]
    .join("\n")
}

#[cfg(test)]
mod tests {
    use super::{build_version_info, CLI_VERSION_BANNER};
    use fes2_model::{
        HTTP_API_VERSION, INDEX_SCHEMA_VERSION, KB_SCHEMA_VERSION_MAX, MCP_STATIC_TOOL_COUNT,
    };

    #[test]
    fn cli_version_banner_stays_in_sync_with_model_constants() {
        let info = build_version_info();
        assert_eq!(info.mcp_tool_count, MCP_STATIC_TOOL_COUNT);
        assert!(CLI_VERSION_BANNER.contains(&format!("api={HTTP_API_VERSION}")));
        assert!(CLI_VERSION_BANNER.contains(&format!("schema=v{KB_SCHEMA_VERSION_MAX}")));
        assert!(CLI_VERSION_BANNER.contains(&format!("index=v{INDEX_SCHEMA_VERSION}")));
    }
}
