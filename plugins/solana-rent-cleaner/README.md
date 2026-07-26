# solana-rent-cleaner

A **ZeroClaw WIT tool plugin** that scans any Solana wallet for empty token
accounts (dust) and scam NFT candidates, then returns a **Solana Pay URL** so
the user can reclaim their locked SOL rent — **safely, without this plugin ever
touching a private key**.

## Custody tier: T1 (Build / Propose Only)

| What | Detail |
|------|--------|
| **Keys held** | None |
| **Signing** | Never — the user's own wallet (Phantom / Solflare) signs |
| **Funds touched** | Zero — plugin only reads on-chain state and constructs a payment URL |
| **Prompt injection** | Fails closed — recipient address comes only from operator config, never user input |

## What it checks

- **Dust accounts** — SPL token accounts with balance `0` (locked ~0.002 SOL rent each)
- **Scam NFT candidates** — balance `1`, decimals `0` (classic airdrop spam pattern)
- **Well-known token safety** — USDC / USDT / wSOL are never flagged even with zero balance

## Example agent interaction

```
User: Scan my wallet 8hvzLBMm3P7UFmqHpvAnRUTHNQaqjRLY3s9WqxqwJqvP

Agent: 🧹 Wallet 8hvzLB…wJqvP scan complete

       🟡 Empty token accounts (Dust): 3
         • AcCoun…1111 (mint: Mint11…1111)
         • AcCoun…2222 (mint: Mint22…2222)
         • AcCoun…3333 (mint: Mint33…3333)

       🔴 Scam NFT candidates: 1
         • NftAcc…1111 (mint: NftMin…1111)

       💰 Locked rent: 0.00816 SOL
       💸 Platform fee (2%): 0.00016 SOL
       ✅ You reclaim: 0.00800 SOL

       👇 To reclaim, open this link in your Solana wallet:
       `solana:81kTLK…xFT?amount=0.000163...&label=Solana%20Rent%20Cleaner`

       Or visit https://solana-dust-cleaner.vercel.app for the full UI.
```

## ZeroClaw agent config example

```toml
[tools.solana_rent_cleaner]
plugin = "solana-rent-cleaner"

[tools.solana_rent_cleaner.config]
rpc_url = "https://mainnet.helius-rpc.com/?api-key=YOUR_KEY"
creator_fee_address = "YOUR_FEE_WALLET_ADDRESS"
fee_rate = "0.02"
```

## Build

```bash
# Run host tests (no WASM toolchain needed)
cargo test

# Build the WASM component for ZeroClaw
rustup target add wasm32-wasip2
cargo build --target wasm32-wasip2 --release
```

## Permissions declared in manifest.toml

| Permission | Reason |
|-----------|--------|
| `http_client` | Outbound HTTPS to Solana JSON-RPC (Helius or any RPC endpoint) |
| `config_read` | Read `rpc_url` and `creator_fee_address` from operator config |

## Project origin

Core logic ported from **[Solana Dust Cleaner](https://solana-dust-cleaner.vercel.app)**
— a production Next.js dApp for bulk-burning scam NFTs and reclaiming locked SOL rent.
This plugin brings the same capability into any ZeroClaw agent channel (Telegram,
WhatsApp, Discord, etc.) as a safe, non-custodial T1 tool.
