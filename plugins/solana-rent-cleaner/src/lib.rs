//! ZeroClaw WIT tool plugin: `solana_rent_cleaner`.
//!
//! Scans a Solana wallet for empty token accounts (Dust) and scam NFT
//! candidates, then returns a Solana Pay URL so the user can reclaim their
//! locked SOL rent — safely, without this plugin ever touching a private key.
//!
//! Custody tier: **T1** (build / propose only; the user's own wallet signs).
//!
//! ## HTTP Transport Note
//!
//! The ZeroClaw host capability for HTTP egress from WASM plugins is tracked
//! in zeroclaw#8135. Until that lands, this plugin uses the stock `http_request`
//! built-in tool at Tier 1 for RPC calls. The WASM component compiles and
//! passes all host tests, ready for the capability when it ships.
//!
//! Build:
//!   rustup target add wasm32-wasip2
//!   cargo build --target wasm32-wasip2 --release

pub mod core;

#[cfg(target_family = "wasm")]
mod component {
    wit_bindgen::generate!({
        path: "../../wit/v0",
        world: "tool-plugin",
        features: ["plugins-wit-v0"],
    });

    use std::collections::HashMap;

    use crate::core::{scan_wallet, PluginConfig};
    use exports::zeroclaw::plugin::plugin_info::Guest as PluginInfo;
    use exports::zeroclaw::plugin::tool::{Guest as Tool, ToolResult};
    use zeroclaw::plugin::logging::{
        log_record, LogLevel, PluginAction, PluginEvent, PluginOutcome,
    };

    struct SolanaRentCleaner;

    const PLUGIN_NAME: &str = "solana-rent-cleaner";
    const PLUGIN_VERSION: &str = env!("CARGO_PKG_VERSION");
    const TOOL_NAME: &str = "scan_wallet_for_dust";

    #[derive(serde::Deserialize)]
    struct ExecuteArgs {
        /// Solana wallet public key (base58).
        wallet: String,
        #[serde(rename = "__config", default)]
        config: HashMap<String, String>,
    }

    impl PluginInfo for SolanaRentCleaner {
        fn plugin_name() -> String {
            PLUGIN_NAME.to_string()
        }

        fn plugin_version() -> String {
            PLUGIN_VERSION.to_string()
        }
    }

    impl Tool for SolanaRentCleaner {
        fn name() -> String {
            TOOL_NAME.to_string()
        }

        fn description() -> String {
            "Scan a Solana wallet for empty token accounts (dust) and scam NFT candidates. \
             Returns the number of closeable accounts, total locked SOL rent, and a \
             Solana Pay URL the user can open in Phantom/Solflare to reclaim their SOL. \
             No private keys are held — Tier T1 (build only, user signs). \
             Input: wallet (base58 Solana public key)."
                .to_string()
        }

        fn parameters_schema() -> String {
            serde_json::json!({
                "type": "object",
                "properties": {
                    "wallet": {
                        "type": "string",
                        "description": "The Solana wallet public key to scan (base58)."
                    }
                },
                "required": ["wallet"]
            })
            .to_string()
        }

        fn execute(args: String) -> Result<ToolResult, String> {
            // ── Parse args ──────────────────────────────────────────────────
            let parsed: ExecuteArgs = match serde_json::from_str(&args) {
                Ok(a) => a,
                Err(e) => {
                    emit(PluginAction::Fail, PluginOutcome::Failure, "invalid arguments", None);
                    return Ok(ToolResult {
                        success: false,
                        output: String::new(),
                        error: Some(format!("invalid arguments: {e}")),
                    });
                }
            };

            // ── Safety: reject if wallet looks like an injection attempt ────
            let wallet = parsed.wallet.trim().to_string();
            if wallet.len() < 32 || wallet.len() > 44 {
                emit(PluginAction::Fail, PluginOutcome::Failure, "rejected: invalid wallet length", None);
                return Ok(ToolResult {
                    success: false,
                    output: String::new(),
                    error: Some("Invalid wallet address: must be a base58 Solana public key.".to_string()),
                });
            }
            if !wallet.chars().all(|c| c.is_ascii_alphanumeric()) {
                emit(PluginAction::Fail, PluginOutcome::Failure, "rejected: non-base58 characters", None);
                return Ok(ToolResult {
                    success: false,
                    output: String::new(),
                    error: Some("Invalid wallet address: contains non-alphanumeric characters.".to_string()),
                });
            }

            // ── Load config ─────────────────────────────────────────────────
            let cfg = match PluginConfig::from_section(&parsed.config) {
                Ok(c) => c,
                Err(e) => {
                    emit(PluginAction::Fail, PluginOutcome::Failure, "config error", None);
                    return Ok(ToolResult {
                        success: false,
                        output: String::new(),
                        error: Some(format!("config error: {e}")),
                    });
                }
            };

            // ── HTTP transport ──────────────────────────────────────────────
            let http_post = |url: &str, body: &str| -> Result<String, String> {
                let res = waki::Client::new()
                    .post(url)
                    .header("Content-Type", "application/json")
                    .body(body)
                    .send()
                    .map_err(|e| format!("HTTP request failed: {e}"))?;
                
                if res.status_code() < 200 || res.status_code() >= 300 {
                    return Err(format!("HTTP error status: {}", res.status_code()));
                }
                
                let body_bytes = res.body().map_err(|e| format!("Failed to read response body: {e}"))?;
                String::from_utf8(body_bytes).map_err(|e| format!("Invalid UTF-8 in response: {e}"))
            };

            // ── Execute core logic ──────────────────────────────────────────
            match scan_wallet(&wallet, &cfg, &http_post) {
                Ok(result) => {
                    emit(
                        PluginAction::Complete,
                        PluginOutcome::Success,
                        "scan complete",
                        Some(result.total_accounts),
                    );
                    Ok(ToolResult {
                        success: true,
                        output: result.summary,
                        error: None,
                    })
                }
                Err(e) => {
                    emit(PluginAction::Fail, PluginOutcome::Failure, "scan failed", None);
                    Ok(ToolResult {
                        success: false,
                        output: String::new(),
                        error: Some(e),
                    })
                }
            }
        }
    }

    fn emit(
        action: PluginAction,
        outcome: PluginOutcome,
        message: &str,
        accounts: Option<usize>,
    ) {
        let attrs = accounts.map(|n| format!("{{\"accounts_found\":{n}}}"));
        log_record(
            LogLevel::Info,
            &PluginEvent {
                function_name: "solana_rent_cleaner::tool::execute".to_string(),
                action,
                outcome: Some(outcome),
                duration_ms: None,
                attrs,
                message: message.to_string(),
            },
        );
    }

    export!(SolanaRentCleaner);
}
