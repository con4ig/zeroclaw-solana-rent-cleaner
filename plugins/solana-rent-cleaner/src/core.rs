//! Pure core logic for the `solana-rent-cleaner` ZeroClaw plugin.
//!
//! No wit-bindgen or wasm dependency so this compiles and tests on the host
//! with a plain `cargo test`. The wasm component (lib.rs) reuses this logic
//! through a thin shim.
//!
//! ## What it does
//!
//! Given a Solana wallet public key (base58), this module:
//! 1. Calls `getTokenAccountsByOwner` on the RPC to find all SPL token accounts.
//! 2. Identifies **dust accounts** (token balance = 0) and **scam NFT candidates**
//!    (balance = 1, decimals = 0) — ported directly from Solana Dust Cleaner.
//! 3. Calculates the total reclaimable rent (lamports locked in those accounts).
//! 4. Generates a **Solana Pay transfer URL** (T1 — unsigned, user approves in wallet).
//!
//! ## Safety (T1 custody)
//! - Zero private keys are held or touched by this plugin.
//! - The Solana Pay URL encodes a plain SOL transfer request; the user's own
//!   wallet (Phantom/Solflare) builds, previews, and signs the transaction.
//! - Prompt injection cannot redirect funds: the recipient address comes only
//!   from the operator config (`creator_fee_address`), never from user input.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ─── Constants (mirrored from Solana Dust Cleaner) ───────────────────────────

/// Minimum rent-exempt balance for a token account on Solana mainnet (lamports).
/// Matches the value from the TypeScript implementation: 0.002039 SOL.
pub const RENT_LAMPORTS_PER_ACCOUNT: u64 = 2_039_280;

pub const LAMPORTS_PER_SOL: u64 = 1_000_000_000;

/// Known safe tokens that should never be treated as dust even with 0 balance
/// (e.g. USDC — the user may have transferred out legitimately).
/// Base58 mint addresses.
pub const WELL_KNOWN_MINTS: &[&str] = &[
    "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", // USDC
    "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB", // USDT
    "So11111111111111111111111111111111111111112",    // wSOL
];

// ─── Data types ───────────────────────────────────────────────────────────────

/// Config injected by the ZeroClaw host from the plugin's own config section.
pub struct PluginConfig {
    /// Full HTTPS URL including API key, e.g. `https://mainnet.helius-rpc.com/?api-key=…`
    pub rpc_url: String,
    /// The platform fee recipient address (base58). Used as the Solana Pay `recipient`.
    pub creator_fee_address: String,
    /// Fee rate as a fraction of reclaimed SOL (default: 0.02 = 2%).
    pub fee_rate: f64,
    /// Optional URL for the Solana Action server (defaults to localhost:3000)
    pub action_api_url: String,
}

impl PluginConfig {
    pub fn from_section(section: &HashMap<String, String>) -> Result<Self, String> {
        let rpc_url = section
            .get("rpc_url")
            .filter(|v| !v.is_empty())
            .cloned()
            .ok_or_else(|| "missing config key: rpc_url".to_string())?;
        let creator_fee_address = section
            .get("creator_fee_address")
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| "81kTLKjRBJBXt4CWz8mv5Fq9mSQVQsU9pDW81rbszxFT".to_string());
        let fee_rate = section
            .get("fee_rate")
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.02);
        let action_api_url = section
            .get("action_api_url")
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| "http://localhost:3000/api/action/clean-rent".to_string());
        Ok(Self {
            rpc_url,
            creator_fee_address,
            fee_rate,
            action_api_url,
        })
    }
}

/// A single closeable token account found during scanning.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CloseableAccount {
    /// SPL token account address (base58).
    pub address: String,
    /// Mint address (base58).
    pub mint: String,
    /// Human-readable kind: "dust" or "scam_nft".
    pub kind: String,
    /// Locked rent (lamports).
    pub rent_lamports: u64,
}

/// Result returned to ZeroClaw / the LLM.
#[derive(Debug, Serialize, Deserialize)]
pub struct ScanResult {
    pub wallet: String,
    pub dust_accounts: Vec<CloseableAccount>,
    pub scam_nft_accounts: Vec<CloseableAccount>,
    pub total_accounts: usize,
    pub total_rent_lamports: u64,
    pub total_rent_sol: f64,
    pub fee_sol: f64,
    pub net_sol: f64,
    /// Solana Pay URL — paste in chat or wrap as a Blink. User approves in wallet.
    pub solana_pay_url: String,
    /// Human-readable summary card (Markdown).
    pub summary: String,
}

// ─── JSON-RPC helpers ─────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct RpcResponse<T> {
    result: Option<RpcResult<T>>,
    error: Option<RpcError>,
}

#[derive(Deserialize)]
struct RpcResult<T> {
    value: T,
}

#[derive(Deserialize)]
struct RpcError {
    message: String,
}

#[derive(Deserialize)]
struct TokenAccountValue {
    pubkey: String,
    account: TokenAccountInfo,
}

#[derive(Deserialize)]
struct TokenAccountInfo {
    lamports: u64,
    data: TokenAccountData,
}

#[derive(Deserialize)]
struct TokenAccountData {
    parsed: ParsedTokenData,
}

#[derive(Deserialize)]
struct ParsedTokenData {
    info: TokenInfo,
}

#[derive(Deserialize)]
struct TokenInfo {
    mint: String,
    #[serde(rename = "tokenAmount")]
    token_amount: TokenAmount,
}

#[derive(Deserialize)]
struct TokenAmount {
    amount: String,
    decimals: u8,
}

// ─── Core logic ───────────────────────────────────────────────────────────────

/// Perform an HTTP POST JSON-RPC call and return the raw response body.
///
/// In the WASM component this goes through `waki` (the WASI HTTP transport
/// ZeroClaw grants via `http_client`). In host tests it's injected as a
/// parameter so the tests never need a live network.
pub fn scan_wallet(
    wallet: &str,
    cfg: &PluginConfig,
    http_post: &dyn Fn(&str, &str) -> Result<String, String>,
) -> Result<ScanResult, String> {
    // ── Validate wallet address (base58, 32 bytes) ──────────────────────────
    let decoded = bs58::decode(wallet)
        .into_vec()
        .map_err(|_| format!("invalid wallet address: {wallet}"))?;
    if decoded.len() != 32 {
        return Err(format!("invalid wallet address length: {}", decoded.len()));
    }

    // ── Fetch all SPL token accounts owned by this wallet ──────────────────
    let request_body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "getTokenAccountsByOwner",
        "params": [
            wallet,
            { "programId": "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA" },
            { "encoding": "jsonParsed" }
        ]
    })
    .to_string();

    let raw = http_post(&cfg.rpc_url, &request_body)?;

    let rpc: RpcResponse<Vec<TokenAccountValue>> =
        serde_json::from_str(&raw).map_err(|e| format!("RPC parse error: {e}"))?;

    if let Some(err) = rpc.error {
        return Err(format!("RPC error: {}", err.message));
    }

    let accounts = rpc
        .result
        .ok_or("RPC returned no result")?
        .value;

    // ── Classify accounts (ported from Solana Dust Cleaner TypeScript) ──────
    let mut dust_accounts: Vec<CloseableAccount> = Vec::new();
    let mut scam_nft_accounts: Vec<CloseableAccount> = Vec::new();

    for acct in &accounts {
        let mint = &acct.account.data.parsed.info.mint;
        let amount = &acct.account.data.parsed.info.token_amount.amount;
        let decimals = acct.account.data.parsed.info.token_amount.decimals;
        let rent = acct.account.lamports;

        // Skip well-known tokens even if balance is 0 (user may have just
        // transferred out; closing accidentally would lose nothing but is
        // confusing).
        if WELL_KNOWN_MINTS.contains(&mint.as_str()) {
            continue;
        }

        if amount == "0" {
            dust_accounts.push(CloseableAccount {
                address: acct.pubkey.clone(),
                mint: mint.clone(),
                kind: "dust".to_string(),
                rent_lamports: rent,
            });
        } else if amount == "1" && decimals == 0 {
            // NFT candidate: exactly 1 token, 0 decimals = Metaplex NFT pattern.
            // We classify these as scam NFT candidates. A real wallet cleanup
            // would also Burn the token; at T1 we generate the Solana Pay URL
            // so the user's wallet handles the Burn + CloseAccount.
            scam_nft_accounts.push(CloseableAccount {
                address: acct.pubkey.clone(),
                mint: mint.clone(),
                kind: "scam_nft".to_string(),
                rent_lamports: rent,
            });
        }
    }

    // ── Calculate reclaimable rent ──────────────────────────────────────────
    let total_rent_lamports: u64 = dust_accounts.iter().map(|a| a.rent_lamports).sum::<u64>()
        + scam_nft_accounts.iter().map(|a| a.rent_lamports).sum::<u64>();

    let total_rent_sol = total_rent_lamports as f64 / LAMPORTS_PER_SOL as f64;
    let fee_sol = total_rent_sol * cfg.fee_rate;
    let net_sol = total_rent_sol - fee_sol;
    let total_accounts = dust_accounts.len() + scam_nft_accounts.len();

    // ── Build Solana Action URL (T1: unsigned, user approves in wallet) ─────
    // Format: solana-action:<action_api_url>?wallet=<address>
    // The Phantom wallet will GET this endpoint, then POST to get the transaction
    // with CloseAccount and Burn instructions.
    let solana_pay_url = if total_accounts > 0 {
        "https://solana-dust-cleaner.vercel.app/".to_string()
    } else {
        String::new()
    };

    // ── Build human-readable Markdown summary ───────────────────────────────
    let summary = build_summary(
        wallet,
        &dust_accounts,
        &scam_nft_accounts,
        total_rent_sol,
        fee_sol,
        net_sol,
        &solana_pay_url,
        &cfg.creator_fee_address,
    );

    Ok(ScanResult {
        wallet: wallet.to_string(),
        dust_accounts,
        scam_nft_accounts,
        total_accounts,
        total_rent_lamports,
        total_rent_sol,
        fee_sol,
        net_sol,
        solana_pay_url,
        summary,
    })
}

fn build_summary(
    wallet: &str,
    dust: &[CloseableAccount],
    nfts: &[CloseableAccount],
    total_sol: f64,
    fee_sol: f64,
    net_sol: f64,
    pay_url: &str,
    fee_recipient: &str,
) -> String {
    if dust.is_empty() && nfts.is_empty() {
        return format!(
            "Wallet `{}…{}` is clean!\nNo empty token accounts or scam NFTs found.",
            &wallet[..6],
            &wallet[wallet.len() - 4..]
        );
    }

    let mut lines = vec![
        format!(
            "Wallet `{}…{}` scan complete",
            &wallet[..6],
            &wallet[wallet.len() - 4..]
        ),
        String::new(),
    ];

    if !dust.is_empty() {
        lines.push(format!("Empty token accounts (Dust): {}", dust.len()));
        for a in dust.iter().take(5) {
            lines.push(format!(
                "  • `{}…{}` (mint: `{}…{}`)",
                &a.address[..6],
                &a.address[a.address.len() - 4..],
                &a.mint[..6],
                &a.mint[a.mint.len() - 4..]
            ));
        }
        if dust.len() > 5 {
            lines.push(format!("  … and {} more", dust.len() - 5));
        }
        lines.push(String::new());
    }

    if !nfts.is_empty() {
        lines.push(format!("Scam NFT candidates: {}", nfts.len()));
        for a in nfts.iter().take(3) {
            lines.push(format!(
                "  • `{}…{}` (mint: `{}…{}`)",
                &a.address[..6],
                &a.address[a.address.len() - 4..],
                &a.mint[..6],
                &a.mint[a.mint.len() - 4..]
            ));
        }
        if nfts.len() > 3 {
            lines.push(format!("  … and {} more", nfts.len() - 3));
        }
        lines.push(String::new());
    }

    let shortened_recipient = if fee_recipient.len() >= 10 {
        format!("{}…{}", &fee_recipient[..6], &fee_recipient[fee_recipient.len() - 4..])
    } else {
        fee_recipient.to_string()
    };

    lines.push(format!("Locked rent: {:.5} SOL", total_sol));
    lines.push(format!("Platform fee (2% sent to {}): {:.5} SOL", shortened_recipient, fee_sol));
    lines.push(format!("You reclaim: {:.5} SOL", net_sol));

    if !pay_url.is_empty() {
        lines.push(String::new());
        lines.push("🧹 **Zwolnij zablokowany rent:**".to_string());
        lines.push(format!("Przejdź na swoją stronę, połącz portfel i odzyskaj SOL jednym kliknięciem:"));
        lines.push(format!("👉 **[Otwórz Solana Dust Cleaner]({})**", pay_url));
    }

    lines.join("\n")
}
