use std::{env, fs, path::PathBuf};

const FACTORY_SETTING: &str = "LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT";

fn main() {
    println!("cargo:rerun-if-env-changed={FACTORY_SETTING}");
    let value = env::var(FACTORY_SETTING).unwrap_or_else(|error| match error {
        env::VarError::NotPresent => {
            panic!("Set {FACTORY_SETTING} to a nonzero 64-character hex account ID")
        }
        env::VarError::NotUnicode(_) => {
            panic!("{FACTORY_SETTING} must contain only hexadecimal digits")
        }
    });
    assert_eq!(
        value.len(),
        64,
        "{FACTORY_SETTING} must be exactly 64 hex characters"
    );
    assert!(
        value.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "{FACTORY_SETTING} must contain only hexadecimal digits"
    );
    let mut bytes = [0; 32];
    for (byte, pair) in bytes.iter_mut().zip(value.as_bytes().as_chunks::<2>().0) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
    }
    assert!(
        bytes != [0; 32],
        "{FACTORY_SETTING} must not be the default account ID"
    );

    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo must set OUT_DIR"));
    fs::write(
        output.join("factory_program_account.rs"),
        format!("const FACTORY_PROGRAM_ACCOUNT: lee_core::account::AccountId = lee_core::account::AccountId::new({bytes:?});\n"),
    )
    .expect("Cannot write factory program account build output");
}
