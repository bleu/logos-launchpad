use std::{borrow::Cow, env, fs};

use eyre::{Result, eyre};
use lee::{AccountId, program::Program};

fn main() -> Result<()> {
    let path = env::args_os()
        .nth(1)
        .ok_or_else(|| eyre!("missing guest path"))?;
    let guest = Program::new(Cow::Owned(fs::read(path)?))
        .map_err(|_| eyre!("cannot load private payment guest"))?;
    let account = AccountId::for_shadow_program(&guest.id());
    println!("{}", hex::encode(account.value()));
    Ok(())
}
