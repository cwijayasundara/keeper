//! Optional web capability pack for Keeper: SSRF-safe HTTP fetching, keyless/web search,
//! page-to-text extraction, and the `fetch_url` / `web_search` / `web_fetch` tools.
//! Core (`keeper-core`) has no URL or web concepts; apps that want web access depend on this crate.
pub mod net;
pub mod paging;
pub mod search;
pub mod tools;

use keeper_core::tools::Tool;
use std::sync::Arc;

/// The web tools contributed by this pack (`fetch_url`, `web_search`, `web_fetch`).
pub fn web_tools() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(tools::FetchUrlTool),
        Arc::new(tools::WebSearchTool),
        Arc::new(tools::WebFetchTool),
    ]
}
