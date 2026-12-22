pub mod graphql;
pub mod mcp_proxy;
pub mod openapi;

use crate::runtime::DiscoveredTool;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "lowercase")]
pub enum McpConnectorConfig {
    Http {
        url: String,
        #[serde(default)]
        headers: HashMap<String, String>,
        #[serde(default)]
        auth_account_requirement: Option<String>,
    },
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: HashMap<String, String>,
        #[serde(default, rename = "processScope")]
        process_scope: serde_json::Value,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenApiConnectorConfig {
    pub base_url: String,
    pub spec_json: String,
    #[serde(default)]
    pub default_headers: HashMap<String, String>,
    #[serde(default)]
    pub auth_header: Option<String>,
    #[serde(default)]
    pub auth_prefix: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphQlConnectorConfig {
    pub endpoint: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub cached_tools: Vec<DiscoveredTool>,
}

// Protocol fields are always supplied by the transport, never the connector.
pub(crate) fn reserve_protocol_headers(headers: &mut reqwest::header::HeaderMap, mcp: bool) {
    headers.remove("accept");
    headers.remove("content-type");
    if mcp {
        for key in headers
            .keys()
            .filter(|k| k.as_str().starts_with("mcp-"))
            .cloned()
            .collect::<Vec<_>>()
        {
            headers.remove(key);
        }
    }
}
fn connector_headers(
    config: &HashMap<String, String>,
    extra: &HashMap<String, String>,
    mcp: bool,
) -> Result<reqwest::header::HeaderMap, String> {
    let mut headers = reqwest::header::HeaderMap::new();
    for (name, value) in config.iter().chain(extra) {
        crate::gateway::sessions::safe_header(&mut headers, name, value)?;
    }
    reserve_protocol_headers(&mut headers, mcp);
    Ok(headers)
}
