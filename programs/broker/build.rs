//! Emits `ID` (the program's own address) and `DEPLOYABLE`.
//! `BROKER_PROGRAM_ID` (base58) overrides the placeholder, so a deployable
//! build is `BROKER_PROGRAM_ID=<id> cargo build-sbf ...`. Copy this file
//! into a product program and change the variable name and the default.
use std::{env, fs, path::PathBuf};

/// Not a deployable address: nobody holds a key for it. LiteSVM loads the
/// program at any address, so the tests need nothing else.
const PLACEHOLDER_ID: [u8; 32] = *b"broker-program-placeholder-00000";

fn base58_decode(text: &str) -> [u8; 32] {
    const ALPHABET: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut bytes: Vec<u8> = Vec::new(); // little endian
    for ch in text.bytes() {
        let mut carry = ALPHABET.iter().position(|&a| a == ch).unwrap_or_else(|| {
            panic!(
                "BROKER_PROGRAM_ID: invalid base58 character {:?}",
                ch as char
            )
        }) as u32;
        for byte in bytes.iter_mut() {
            carry += u32::from(*byte) * 58;
            *byte = (carry & 0xff) as u8;
            carry >>= 8;
        }
        while carry > 0 {
            bytes.push((carry & 0xff) as u8);
            carry >>= 8;
        }
    }
    bytes.extend(std::iter::repeat_n(
        0,
        text.bytes().take_while(|&c| c == b'1').count(),
    ));
    bytes.reverse();
    bytes.try_into().unwrap_or_else(|v: Vec<u8>| {
        panic!(
            "BROKER_PROGRAM_ID must decode to 32 bytes, got {}",
            v.len()
        )
    })
}

fn main() {
    println!("cargo:rerun-if-env-changed=BROKER_PROGRAM_ID");
    println!("cargo:rerun-if-env-changed=BROKER_LOCAL_CUSTODY_TESTS");
    // Deliberately outside the feature set so --all-features cannot opt in.
    let local_custody_tests = env::var("BROKER_LOCAL_CUSTODY_TESTS").as_deref() == Ok("1");
    if local_custody_tests {
        println!("cargo:warning=Broker ephemeral custody enabled for disposable test assets only");
    }
    println!("cargo:rerun-if-changed=build.rs");
    let id = env::var("BROKER_PROGRAM_ID")
        .map(|text| base58_decode(text.trim()))
        .unwrap_or(PLACEHOLDER_ID);
    let deployable = id != PLACEHOLDER_ID;
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR")).join("program_id.rs");
    fs::write(
        out,
        format!(
            "pub const ID: Address = Address::new_from_array({id:?});\n\
             /// Built for a real address (`BROKER_PROGRAM_ID`), not the placeholder nobody can deploy.\n\
             pub const DEPLOYABLE: bool = {deployable};\n\
             pub const LOCAL_CUSTODY_TESTS: bool = {local_custody_tests};\n"
        ),
    )
    .expect("write program_id.rs");
}
