use std::io::{self, Write};

use common::HashType;
use wallet::WalletSequencerClient;

pub(super) async fn show(
    client: &impl WalletSequencerClient,
    hash: HashType,
    json: bool,
    output: &mut impl Write,
) -> io::Result<u8> {
    let mut lookup_errors = Vec::new();
    let inclusion_block = match client.get_transaction(hash).await {
        Ok(Some((tx, block))) if tx.hash() == hash => Some(block),
        Ok(Some(_)) => {
            lookup_errors.push("node returned a different transaction hash");
            None
        }
        Ok(None) => None,
        Err(_) => {
            lookup_errors.push("transaction lookup failed");
            None
        }
    };
    let receipt = match client.get_transaction_receipt(hash).await {
        Ok(receipt) => receipt,
        Err(_) => {
            lookup_errors.push("receipt lookup failed");
            None
        }
    };
    let (status, code) = match receipt {
        Some(receipt) if receipt.success => ("executed", 0),
        Some(_) => ("reverted", 1),
        None if inclusion_block.is_some() => ("included", 3),
        None => ("unknown", 3),
    };
    if json {
        let result = serde_json::json!({
            "status": status,
            "transaction_hash": hash,
            "inclusion_block": inclusion_block,
            "base_chain_finality": "not_verified",
            "lookup_errors": lookup_errors,
        });
        writeln!(output, "{result}")?;
    } else {
        write!(output, "{status} tx_hash={hash}")?;
        if let Some(block) = inclusion_block {
            write!(output, " inclusion_block={block}")?;
        }
        write!(output, " base_chain_finality=not_verified")?;
        if !lookup_errors.is_empty() {
            write!(output, ": {}", lookup_errors.join("; "))?;
        }
        writeln!(output)?;
    }
    Ok(code)
}
