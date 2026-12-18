use std::{env, fs, path::PathBuf};

const ROLE_AUTHORITY_SETTING: &str = "LAUNCHPAD_AUTHORITY_PROGRAM_ACCOUNT";
const DEFAULT_ROLE_AUTHORITY: [u8; 32] = [
    37, 202, 245, 229, 45, 13, 43, 255, 89, 98, 75, 131, 139, 226, 61, 14, 91, 12, 16, 142, 183,
    159, 124, 79, 240, 117, 131, 193, 184, 219, 233, 122,
];

fn parse_account_id(setting: &str, value: &str) -> [u8; 32] {
    assert_eq!(
        value.len(),
        64,
        "{setting} must be exactly 64 hex characters"
    );
    assert!(
        value.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "{setting} must contain only hexadecimal digits"
    );
    let mut bytes = [0; 32];
    for (byte, pair) in bytes.iter_mut().zip(value.as_bytes().as_chunks::<2>().0) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
    }
    assert!(
        bytes.iter().any(|byte| *byte != 0),
        "{setting} must not be the default account ID"
    );
    bytes
}

fn role_authority() -> [u8; 32] {
    if !cfg!(feature = "standalone-test") {
        return DEFAULT_ROLE_AUTHORITY;
    }
    println!("cargo:rerun-if-env-changed={ROLE_AUTHORITY_SETTING}");
    match env::var(ROLE_AUTHORITY_SETTING) {
        Ok(address) => parse_account_id(ROLE_AUTHORITY_SETTING, &address),
        Err(env::VarError::NotPresent) => DEFAULT_ROLE_AUTHORITY,
        Err(env::VarError::NotUnicode(_)) => panic!("{ROLE_AUTHORITY_SETTING} must be ASCII hex"),
    }
}

fn program_account(setting: &str) -> [u8; 32] {
    println!("cargo:rerun-if-env-changed={setting}");
    let value = env::var(setting)
        .unwrap_or_else(|_| panic!("Set {setting} to a nonzero 64-character hex account ID"));
    parse_account_id(setting, &value)
}

fn main() {
    println!("cargo:rerun-if-env-changed=CURVE_EMERGENCY_AUTHORITY");
    let emergency = env::var("CURVE_EMERGENCY_AUTHORITY")
        .expect("Set CURVE_EMERGENCY_AUTHORITY to a nonzero 64-character hex account ID");
    let emergency = parse_account_id("CURVE_EMERGENCY_AUTHORITY", &emergency);
    let role_authority = role_authority();
    let setting = "LAUNCHPAD_PRIVATE_PAYMENT_PROGRAM_ACCOUNT";
    println!("cargo:rerun-if-env-changed={setting}");
    let payment = if cfg!(feature = "standalone-test") && env::var_os(setting).is_some() {
        program_account(setting)
    } else {
        [0; 32]
    };
    let token = program_account("LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT");
    let ata = program_account("LAUNCHPAD_ATA_PROGRAM_ACCOUNT");
    assert_ne!(
        token, ata,
        "Token and ATA must use different program accounts"
    );
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo must set OUT_DIR"));
    fs::write(
        output.join("private_payment.rs"),
        format!(
            "#[cfg(not(test))] pub const PRIVATE_PAYMENT_PROGRAM_ACCOUNT_ID: AccountId = AccountId::new({payment:?});\n\
             #[cfg(test)] pub const PRIVATE_PAYMENT_PROGRAM_ACCOUNT_ID: AccountId = AccountId::new([189; 32]);\n"
        ),
    )
    .expect("Cannot write private payment account build output");
    fs::write(
        output.join("authority_accounts.rs"),
        format!(
            "pub const INITIAL_EMERGENCY_AUTHORITY: AccountId = AccountId::new({emergency:?});\n\
             pub const AUTHORITY_PROGRAM_ACCOUNT_ID: AccountId = AccountId::new({role_authority:?});\n"
        ),
    )
    .expect("Cannot write authority account build output");
    fs::write(
        output.join("token_accounts.rs"),
        format!(
            "pub const TOKEN_PROGRAM_ACCOUNT_ID: AccountId = AccountId::new({token:?});\n\
             pub const ATA_PROGRAM_ACCOUNT_ID: AccountId = AccountId::new({ata:?});\n"
        ),
    )
    .expect("Cannot write token account build output");
}
