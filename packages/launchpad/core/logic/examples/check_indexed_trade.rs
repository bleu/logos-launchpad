use std::{
    env,
    fs::File,
    thread,
    time::{Duration, Instant},
};

use launchpad_core_logic::indexed_trade::TradeReader;
use serde::Deserialize;

#[derive(Deserialize)]
struct ExpectedTrade {
    tx_hash: String,
    block_id: u64,
    tx_index: u64,
    curve_program: String,
    namespace: String,
    pool: String,
    amount_in: String,
    amount_out: String,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = env::args_os()
        .nth(1)
        .ok_or("Missing indexed trade expectation path")?;
    let expected: ExpectedTrade = serde_json::from_reader(File::open(path)?)?;
    let endpoint = env::var("LAUNCHPAD_INDEXER_URL")?;
    let reader = TradeReader::new(&endpoint, &expected.namespace, &expected.curve_program)?;
    let deadline = Instant::now() + Duration::from_secs(180);
    while reader
        .finalized_block()?
        .is_none_or(|block| block < expected.block_id)
    {
        if Instant::now() >= deadline {
            return Err(format!("Indexer did not reach block {}", expected.block_id).into());
        }
        thread::sleep(Duration::from_secs(1));
    }
    if !reader.transaction_succeeded(&expected.tx_hash)? {
        return Err("Indexed receipt does not show a successful trade".into());
    }
    let trade = reader.read(&expected.tx_hash)?;
    if trade.block_id != expected.block_id
        || trade.tx_index != expected.tx_index
        || trade.pool != expected.pool
        || !trade.exact_output
        || trade.amount_in != expected.amount_in
        || trade.amount_out != expected.amount_out
    {
        return Err("Indexed trade does not match the fixture".into());
    }
    println!("{}", serde_json::to_string(&trade)?);
    Ok(())
}
