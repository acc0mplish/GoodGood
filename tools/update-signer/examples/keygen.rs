//! Generates a release key pair for in-app updates.
//! Prints the public key box (base64) first and the secret key box (base64)
//! second, one per line; the password is empty.
//! Usage: cargo run -p update-signer --example keygen

use base64::{Engine, engine::general_purpose::STANDARD};

fn main() -> anyhow::Result<()> {
    let keys = minisign::KeyPair::generate_encrypted_keypair(Some(String::new()))?;
    let pk = keys.pk.to_box()?.to_string();
    let sk = keys.sk.to_box(None)?.to_string();
    println!("{}", STANDARD.encode(pk));
    println!("{}", STANDARD.encode(sk));
    Ok(())
}
