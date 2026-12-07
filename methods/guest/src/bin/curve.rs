//! Curve guest entry point; domain handlers live in `curve-core`.

use lee_core::program::{ReceiveInput, Response};

include!(concat!(env!("OUT_DIR"), "/factory_program_account.rs"));

lee_core::actor_entrypoint!(raw handle);

fn handle(input: &ReceiveInput) -> Response {
    curve_core::handle(input, FACTORY_PROGRAM_ACCOUNT).expect("curve operation failed")
}
