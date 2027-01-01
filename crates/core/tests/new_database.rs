//! What the app gives a new database. An integration test, because the core's
//! own tests make databases with a cheap key derivation (`NEW_ENCRYPTION` in
//! vault/mod.rs); this one sees the core as the apps do.

use pswm_core::{encryption, vault::Vault};

#[test]
fn a_new_database_gets_the_default_encryption() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Passwords.kdbx");
    Vault::create(&path, "Passwords", Some("pw"), None).unwrap();
    let vault = Vault::open(&path, Some("pw"), None).unwrap();
    assert_eq!(vault.settings().encryption, encryption::DEFAULT);
}
