//! Fixed-price and weighted sale guest entry point.
use lee_core::program::{ReceiveInput, Response};

include!(concat!(env!("OUT_DIR"), "/factory_program_account.rs"));

lee_core::actor_entrypoint!(raw handle);

fn handle(input: &ReceiveInput) -> Response {
    lbp_core::handle(input, FACTORY_PROGRAM_ACCOUNT).expect("LBP operation failed")
}
