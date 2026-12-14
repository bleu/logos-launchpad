use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine};
use sale_policy::events::{
    EventSubjectV1, PricingEngineV1, SaleEventKindV1, SaleEventV1, TradeFormV1,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use ureq::{http::Uri, Agent};

const SALE_EVENT_SELECTOR: &str = "e1961d35ac82206c";

pub struct TradeReader {
    agent: Agent,
    endpoint: Uri,
    namespace: [u8; 32],
    curve_program: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct IndexedTrade {
    pub tx_hash: String,
    pub block_id: u64,
    pub tx_index: u64,
    pub namespace: String,
    pub pool: String,
    pub exact_output: bool,
    pub amount_in: String,
    pub amount_out: String,
}

#[derive(Deserialize)]
struct EventRecord {
    tx_hash: String,
    block_id: u64,
    tx_index: u64,
    program_account_id: String,
    selector: String,
    data: String,
}

impl TradeReader {
    pub fn new(endpoint: &str, namespace: &str, curve_program: &str) -> Result<Self, String> {
        let endpoint: Uri = endpoint.parse().map_err(|_| "Invalid indexer URL")?;
        if endpoint.scheme_str() != Some("http")
            || !matches!(endpoint.host(), Some("127.0.0.1" | "[::1]"))
            || endpoint
                .authority()
                .is_some_and(|value| value.as_str().contains('@'))
            || endpoint.port_u16().is_none()
            || endpoint.path() != "/"
            || endpoint.query().is_some()
        {
            return Err("Use a loopback HTTP indexer URL with a port".into());
        }
        let namespace = account_id(namespace).map_err(|_| "Invalid configured namespace")?;
        account_id(curve_program).map_err(|_| "Invalid configured Curve program")?;
        let agent = Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .max_redirects_will_error(true)
            .timeout_connect(Some(Duration::from_secs(1)))
            .timeout_global(Some(Duration::from_secs(3)))
            .build()
            .into();
        Ok(Self {
            agent,
            endpoint,
            namespace,
            curve_program: curve_program.to_owned(),
        })
    }

    pub fn read(&self, tx_hash: &str) -> Result<IndexedTrade, String> {
        let hash = transaction_hash(tx_hash)?;
        let records = self.rpc(
            "getEvents",
            json!([{"tx_hash": hash, "program_account_id": self.curve_program, "selector": SALE_EVENT_SELECTOR}]),
        )?;
        select_trade(records, &hash, self.namespace, &self.curve_program)
    }

    pub fn finalized_block(&self) -> Result<Option<u64>, String> {
        self.rpc("getLastFinalizedBlockId", json!([]))
    }

    pub fn transaction_succeeded(&self, tx_hash: &str) -> Result<bool, String> {
        #[derive(Deserialize)]
        struct Receipt {
            success: bool,
        }

        self.rpc::<Receipt>("getTransactionReceipt", json!([transaction_hash(tx_hash)?]))
            .map(|receipt| receipt.success)
    }

    fn rpc<T: DeserializeOwned>(&self, method: &str, params: Value) -> Result<T, String> {
        let payload = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let mut response = self
            .agent
            .post(self.endpoint.clone())
            .header("Content-Type", "application/json")
            .send(payload.to_string().as_bytes())
            .map_err(|error| match error {
                ureq::Error::StatusCode(code) => format!("Indexer returned HTTP {code}"),
                ureq::Error::Timeout(_) => "Indexer request timed out".into(),
                _ => "Could not reach the indexer".into(),
            })?;
        let body = response
            .body_mut()
            .with_config()
            .limit(256 * 1024)
            .read_to_vec()
            .map_err(|_| "Could not read the indexer reply")?;
        rpc_result(serde_json::from_slice(&body).map_err(|_| "Invalid indexer RPC reply")?)
    }
}

fn account_id(value: &str) -> Result<[u8; 32], ()> {
    if value.len() > 44 {
        return Err(());
    }
    bs58::decode(value)
        .into_vec()
        .map_err(|_| ())?
        .try_into()
        .map_err(|_| ())
}

fn transaction_hash(value: &str) -> Result<String, String> {
    if value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(value.to_ascii_lowercase())
    } else {
        Err("Enter a 64-digit hexadecimal transaction hash".into())
    }
}

fn rpc_result<T: DeserializeOwned>(mut reply: Value) -> Result<T, String> {
    if reply["jsonrpc"] != "2.0" || reply["id"] != 1 {
        return Err("Invalid indexer RPC reply".into());
    }
    match (reply.get("error"), reply.get("result")) {
        (Some(error), None) => {
            if error["message"] == "UnknownTransaction" {
                return Err("Transaction is not indexed".into());
            }
            if let Some(code) = error["code"].as_i64() {
                return Err(format!("Indexer RPC error {code}"));
            }
        }
        (None, Some(_)) => {
            return serde_json::from_value(reply["result"].take())
                .map_err(|_| "Invalid indexer RPC result".into());
        }
        _ => {}
    }
    Err("Invalid indexer RPC reply".into())
}

fn select_trade(
    records: Vec<EventRecord>,
    hash: &str,
    namespace: [u8; 32],
    curve_program: &str,
) -> Result<IndexedTrade, String> {
    let mut trade = None;
    for record in records {
        if record.tx_hash != hash
            || record.program_account_id != curve_program
            || record.selector != SALE_EVENT_SELECTOR
        {
            continue;
        }
        let bytes = STANDARD
            .decode(record.data)
            .map_err(|_| "Invalid sale event data")?;
        if bytes.first() != Some(&SaleEventV1::VERSION) {
            return Err("Unsupported sale event version".into());
        }
        let event: SaleEventV1 =
            borsh::from_slice(&bytes).map_err(|_| "Invalid sale event data")?;
        if event.namespace != namespace || event.engine != PricingEngineV1::Curve {
            continue;
        }
        let (
            EventSubjectV1::Pool { pool },
            SaleEventKindV1::Trade {
                form,
                amount_in,
                amount_out,
                ..
            },
        ) = (event.subject, event.kind)
        else {
            continue;
        };
        if trade.is_some() {
            return Err("More than one matching Curve trade".into());
        }
        trade = Some(IndexedTrade {
            tx_hash: record.tx_hash,
            block_id: record.block_id,
            tx_index: record.tx_index,
            namespace: bs58::encode(namespace).into_string(),
            pool: bs58::encode(pool).into_string(),
            exact_output: form == TradeFormV1::ExactOutput,
            amount_in: amount_in.to_string(),
            amount_out: amount_out.to_string(),
        });
    }
    trade.ok_or_else(|| "No Curve trade found for the configured namespace".into())
}

#[cfg(test)]
#[path = "indexed_trade_tests.rs"]
mod tests;
