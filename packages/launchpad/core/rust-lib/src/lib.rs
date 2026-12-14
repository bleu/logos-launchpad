pub trait LaunchpadCoreModule: Send + 'static {
    fn get_status(&mut self) -> String;
    fn get_indexed_trade(&mut self, tx_hash: String) -> Result<serde_json::Value, String>;

    fn on_context_ready(&mut self, _ctx: &RustModuleContext) {}
}

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/generated/provider_gen.rs"
));

#[derive(Default)]
struct Core;

impl LaunchpadCoreModule for Core {
    fn get_status(&mut self) -> String {
        launchpad_core_logic::get_status()
    }

    fn get_indexed_trade(&mut self, tx_hash: String) -> Result<serde_json::Value, String> {
        let endpoint = setting("LAUNCHPAD_INDEXER_URL")?;
        let namespace = setting("LAUNCHPAD_INDEXER_NAMESPACE")?;
        let program = setting("LAUNCHPAD_INDEXER_CURVE_PROGRAM")?;
        let reader =
            launchpad_core_logic::indexed_trade::TradeReader::new(&endpoint, &namespace, &program)?;
        serde_json::to_value(reader.read(&tx_hash)?)
            .map_err(|_| "Could not encode the trade".into())
    }
}

fn setting(name: &str) -> Result<String, String> {
    std::env::var(name).map_err(|_| format!("Set {name} in the Basecamp backend environment"))
}

#[no_mangle]
pub extern "Rust" fn logos_module_install() {
    install::<Core>();
}
