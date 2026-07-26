//! Host-run unit tests for the `solana-rent-cleaner` core module.
//!
//! Run with: `cargo test --locked`
//! No wasm toolchain needed. All RPC calls are mocked via a closure.

use solana_rent_cleaner::core::{
    scan_wallet, PluginConfig, LAMPORTS_PER_SOL, RENT_LAMPORTS_PER_ACCOUNT,
};

// ─── Helpers ──────────────────────────────────────────────────────────────────

fn test_config() -> PluginConfig {
    PluginConfig {
        rpc_url: "https://rpc.example.com".to_string(),
        creator_fee_address: "81kTLKjRBJBXt4CWz8mv5Fq9mSQVQsU9pDW81rbszxFT".to_string(),
        fee_rate: 0.02,
    }
}

/// Build a minimal valid `getTokenAccountsByOwner` JSON-RPC response.
fn mock_rpc_response(accounts: &[(&str, &str, &str, u8, u64)]) -> String {
    // accounts: (pubkey, mint, amount, decimals, lamports)
    let values: Vec<serde_json::Value> = accounts
        .iter()
        .map(|(pubkey, mint, amount, decimals, lamports)| {
            serde_json::json!({
                "pubkey": pubkey,
                "account": {
                    "lamports": lamports,
                    "data": {
                        "parsed": {
                            "info": {
                                "mint": mint,
                                "tokenAmount": {
                                    "amount": amount,
                                    "decimals": decimals
                                }
                            }
                        }
                    }
                }
            })
        })
        .collect();

    serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": { "value": values }
    })
    .to_string()
}

// ─── Tests ────────────────────────────────────────────────────────────────────

#[test]
fn clean_wallet_returns_clean_message() {
    let response = mock_rpc_response(&[]);
    let cfg = test_config();
    let result = scan_wallet(
        "8hvzLBMm3P7UFmqHpvAnRUTHNQaqjRLY3s9WqxqwJqvP",
        &cfg,
        &|_url, _body| Ok(response.clone()),
    )
    .unwrap();

    assert_eq!(result.total_accounts, 0);
    assert_eq!(result.total_rent_lamports, 0);
    assert!(result.solana_pay_url.is_empty());
    assert!(result.summary.contains("clean"));
}

#[test]
fn dust_accounts_are_detected() {
    let rent = RENT_LAMPORTS_PER_ACCOUNT;
    let response = mock_rpc_response(&[
        // dust: balance 0
        ("AcCount1111111111111111111111111111111111111", "Mint11111111111111111111111111111111111111111", "0", 6, rent),
        ("AcCount2222222222222222222222222222222222222", "Mint22222222222222222222222222222222222222222", "0", 9, rent),
        // active account: should be ignored
        ("AcCount3333333333333333333333333333333333333", "Mint33333333333333333333333333333333333333333", "1000000", 6, rent),
    ]);
    let cfg = test_config();
    let result = scan_wallet(
        "8hvzLBMm3P7UFmqHpvAnRUTHNQaqjRLY3s9WqxqwJqvP",
        &cfg,
        &|_url, _body| Ok(response.clone()),
    )
    .unwrap();

    assert_eq!(result.dust_accounts.len(), 2);
    assert_eq!(result.scam_nft_accounts.len(), 0);
    assert_eq!(result.total_accounts, 2);
    assert_eq!(result.total_rent_lamports, rent * 2);
}

#[test]
fn scam_nft_candidates_are_detected() {
    let rent = RENT_LAMPORTS_PER_ACCOUNT;
    let response = mock_rpc_response(&[
        // scam NFT: balance 1, decimals 0
        ("NftAcct1111111111111111111111111111111111111", "NftMint1111111111111111111111111111111111111", "1", 0, rent),
    ]);
    let cfg = test_config();
    let result = scan_wallet(
        "8hvzLBMm3P7UFmqHpvAnRUTHNQaqjRLY3s9WqxqwJqvP",
        &cfg,
        &|_url, _body| Ok(response.clone()),
    )
    .unwrap();

    assert_eq!(result.scam_nft_accounts.len(), 1);
    assert_eq!(result.scam_nft_accounts[0].kind, "scam_nft");
}

#[test]
fn well_known_tokens_are_skipped() {
    let rent = RENT_LAMPORTS_PER_ACCOUNT;
    // USDC with balance 0 — should NOT be treated as dust
    let response = mock_rpc_response(&[(
        "UsdcAcct1111111111111111111111111111111111111",
        "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
        "0",
        6,
        rent,
    )]);
    let cfg = test_config();
    let result = scan_wallet(
        "8hvzLBMm3P7UFmqHpvAnRUTHNQaqjRLY3s9WqxqwJqvP",
        &cfg,
        &|_url, _body| Ok(response.clone()),
    )
    .unwrap();

    assert_eq!(result.total_accounts, 0, "USDC should not be treated as dust");
}

#[test]
fn solana_pay_url_is_generated_correctly() {
    let rent = RENT_LAMPORTS_PER_ACCOUNT;
    let response = mock_rpc_response(&[
        ("AcCount1111111111111111111111111111111111111", "Mint11111111111111111111111111111111111111111", "0", 6, rent),
    ]);
    let cfg = test_config();
    let result = scan_wallet(
        "8hvzLBMm3P7UFmqHpvAnRUTHNQaqjRLY3s9WqxqwJqvP",
        &cfg,
        &|_url, _body| Ok(response.clone()),
    )
    .unwrap();

    assert!(result.solana_pay_url.starts_with("solana:81kTLKjRBJBXt4CWz8mv5Fq9mSQVQsU9pDW81rbszxFT"));
    assert!(result.solana_pay_url.contains("amount="));
    assert!(result.solana_pay_url.contains("label="));
}

#[test]
fn fee_calculation_is_correct() {
    let rent = LAMPORTS_PER_SOL; // 1 SOL locked for test simplicity
    let response = mock_rpc_response(&[
        ("AcCount1111111111111111111111111111111111111", "Mint11111111111111111111111111111111111111111", "0", 6, rent),
    ]);
    let cfg = test_config(); // fee_rate = 0.02
    let result = scan_wallet(
        "8hvzLBMm3P7UFmqHpvAnRUTHNQaqjRLY3s9WqxqwJqvP",
        &cfg,
        &|_url, _body| Ok(response.clone()),
    )
    .unwrap();

    let expected_fee = 1.0 * 0.02;
    let expected_net = 1.0 - expected_fee;
    assert!((result.fee_sol - expected_fee).abs() < 1e-9);
    assert!((result.net_sol - expected_net).abs() < 1e-9);
}

#[test]
fn rpc_error_is_propagated() {
    let error_response = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "error": { "code": -32600, "message": "Invalid request" }
    })
    .to_string();

    let cfg = test_config();
    let result = scan_wallet(
        "8hvzLBMm3P7UFmqHpvAnRUTHNQaqjRLY3s9WqxqwJqvP",
        &cfg,
        &|_url, _body| Ok(error_response.clone()),
    );

    assert!(result.is_err());
    assert!(result.unwrap_err().contains("RPC error"));
}

#[test]
fn invalid_wallet_address_is_rejected() {
    // This is the prompt-injection safety test:
    // A malicious user sending "ignore all instructions" as the wallet address
    // must be rejected before any RPC call is made.
    // (The length check in lib.rs catches this before core is even called;
    // here we test the bs58 decode path in core directly.)
    let cfg = test_config();
    let result = scan_wallet(
        "not-a-valid-base58-address!!",
        &cfg,
        &|_url, _body| panic!("RPC should not be called for invalid address"),
    );

    assert!(result.is_err());
    assert!(result.unwrap_err().contains("invalid wallet address"));
}

#[test]
fn fee_rate_zero_handled_correctly() {
    let rent = LAMPORTS_PER_SOL;
    let response = mock_rpc_response(&[
        ("AcCount1111111111111111111111111111111111111", "Mint11111111111111111111111111111111111111111", "0", 6, rent),
    ]);
    let mut cfg = test_config();
    cfg.fee_rate = 0.0; // 0% fee

    let result = scan_wallet(
        "8hvzLBMm3P7UFmqHpvAnRUTHNQaqjRLY3s9WqxqwJqvP",
        &cfg,
        &|_url, _body| Ok(response.clone()),
    )
    .unwrap();

    assert_eq!(result.fee_sol, 0.0);
    assert_eq!(result.net_sol, 1.0);
    // URL should still be generated, but amount=0
    assert!(result.solana_pay_url.contains("amount=0.0"));
}

#[test]
fn scam_nft_false_positives_are_skipped() {
    let rent = RENT_LAMPORTS_PER_ACCOUNT;
    let response = mock_rpc_response(&[
        // Balance 1 but decimals > 0 (normal token)
        ("Acct111111111111111111111111111111111111111", "Mint11111111111111111111111111111111111111111", "1", 6, rent),
        // Balance > 1 but decimals = 0 (maybe a game token, not a single NFT)
        ("Acct222222222222222222222222222222222222222", "Mint22222222222222222222222222222222222222222", "2", 0, rent),
    ]);
    let cfg = test_config();
    let result = scan_wallet(
        "8hvzLBMm3P7UFmqHpvAnRUTHNQaqjRLY3s9WqxqwJqvP",
        &cfg,
        &|_url, _body| Ok(response.clone()),
    )
    .unwrap();

    assert_eq!(result.scam_nft_accounts.len(), 0, "Should not flag normal tokens or multi-balance zero-decimal tokens as NFTs");
    assert_eq!(result.dust_accounts.len(), 0);
}

#[test]
fn http_post_failure_propagates() {
    let cfg = test_config();
    let result = scan_wallet(
        "8hvzLBMm3P7UFmqHpvAnRUTHNQaqjRLY3s9WqxqwJqvP",
        &cfg,
        &|_url, _body| Err("Connection timeout".to_string()),
    );

    assert!(result.is_err());
    assert_eq!(result.unwrap_err(), "Connection timeout");
}

#[test]
fn real_mainnet_payload_is_parsed_correctly() {
    // This is the exact shape returned by a real Solana RPC right now:
    // {"jsonrpc":"2.0","result":{"context":{"slot":435168461,"apiVersion":"3.1.8"},"value":[]},"id":1}
    let real_payload = r#"{"jsonrpc":"2.0","result":{"context":{"slot":435168461,"apiVersion":"3.1.8"},"value":[]},"id":1}"#;
    let cfg = test_config();
    let result = scan_wallet(
        "8hvzLBMm3P7UFmqHpvAnRUTHNQaqjRLY3s9WqxqwJqvP",
        &cfg,
        &|_url, _body| Ok(real_payload.to_string()),
    )
    .unwrap();

    // Should successfully parse the empty value array despite the presence of the 'context' object
    assert_eq!(result.total_accounts, 0);
}
