const fs = require('fs');

async function main() {
  const url = 'https://api.mainnet-beta.solana.com';
  const body = {
    jsonrpc: '2.0',
    id: 1,
    method: 'getTokenAccountsByOwner',
    params: [
      '8hvzLBMm3P7UFmqHpvAnRUTHNQaqjRLY3s9WqxqwJqvP',
      { programId: 'TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA' },
      { encoding: 'jsonParsed' }
    ]
  };

  try {
    const res = await fetch(url, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body)
    });
    
    const text = await res.text();
    fs.writeFileSync('mainnet_resp.json', text);
    console.log('Saved to mainnet_resp.json');
  } catch (e) {
    console.error(e);
    process.exit(1);
  }
}

main();
