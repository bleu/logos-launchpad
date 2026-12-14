use super::*;

const HASH: &str = "ecb49cc8b772c644369c15e4805ee5686a36901e13645edb9581adaf7eeb6c26";
const CURVE: &str = "6nwWVXghdGVydByeMkiVPCu1EiALA2ghU8W8PKUyvZVr";
const NAMESPACE: &str = "9xV3itLcUNafuZBa94tyD3H7EXVmDMiUn6nhutfoQerW";

fn records() -> Vec<EventRecord> {
    rpc_result(
        serde_json::from_str(include_str!("../tests/fixtures/curve-trade-events.json")).unwrap(),
    )
    .unwrap()
}

fn select(records: Vec<EventRecord>) -> Result<IndexedTrade, String> {
    select_trade(records, HASH, account_id(NAMESPACE).unwrap(), CURVE)
}

#[test]
fn decodes_curve_trade_among_other_events() {
    let trade = select(records()).unwrap();
    assert_eq!(trade.tx_hash, HASH);
    assert_eq!((trade.block_id, trade.tx_index), (12535, 0));
    assert_eq!(trade.namespace, NAMESPACE);
    assert_eq!(trade.pool, "DptDrqavBvgJjKmSNMBnubnbc2UApVG8ZUZyRT1GXCje");
    assert_eq!(trade.amount_in, "27");
    assert_eq!(trade.amount_out, "25");
    assert!(trade.exact_output);
}

#[test]
fn requires_one_matching_hash_program_selector_and_namespace() {
    assert!(select(vec![]).is_err());
    let mut duplicate = records();
    duplicate.extend(records());
    assert!(select(duplicate).is_err());
    let mut wrong_hash = records();
    wrong_hash[0].tx_hash = "00".repeat(32);
    assert!(select(wrong_hash).is_err());
    let mut wrong_program = records();
    wrong_program[0].program_account_id = NAMESPACE.into();
    assert!(select(wrong_program).is_err());
    let mut wrong_selector = records();
    wrong_selector[0].selector = "00".repeat(8);
    assert!(select(wrong_selector).is_err());
    assert!(select_trade(records(), HASH, [0; 32], CURVE).is_err());
}

#[test]
fn rejects_wrong_version_and_incomplete_or_extra_payload_bytes() {
    for change in [0, 1, 2] {
        let mut events = records();
        let mut bytes = STANDARD.decode(&events[0].data).unwrap();
        match change {
            0 => bytes[0] = 2,
            1 => bytes.truncate(bytes.len() - 1),
            _ => bytes.push(0),
        }
        events[0].data = STANDARD.encode(bytes);
        assert!(select(events).is_err());
    }
    let mut events = records();
    events[0].data = "!".into();
    assert!(select(events).is_err());
}

#[test]
fn reports_rpc_errors_without_echoing_the_full_reply() {
    let reply = json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32602, "message": "UnknownTransaction"}});
    assert_eq!(
        rpc_result::<Value>(reply).unwrap_err(),
        "Transaction is not indexed"
    );
    let reply = json!({"jsonrpc": "2.0", "id": 2, "result": []});
    assert_eq!(
        rpc_result::<Value>(reply).unwrap_err(),
        "Invalid indexer RPC reply"
    );
}

#[test]
fn requires_loopback_settings_and_a_full_hash() {
    assert!(TradeReader::new("http://127.0.0.1:18779", NAMESPACE, CURVE).is_ok());
    assert!(TradeReader::new("http://[::1]:18779", NAMESPACE, CURVE).is_ok());
    for endpoint in [
        "https://127.0.0.1:18779",
        "http://0.0.0.0:18779",
        "http://127.0.0.1:18779/events",
        "http://user@127.0.0.1:18779",
    ] {
        assert!(TradeReader::new(endpoint, NAMESPACE, CURVE).is_err());
    }
    assert!(TradeReader::new("http://127.0.0.1:18779", "invalid", CURVE).is_err());
    assert!(transaction_hash("not-a-hash").is_err());
    assert_eq!(transaction_hash(&HASH.to_ascii_uppercase()).unwrap(), HASH);
}
