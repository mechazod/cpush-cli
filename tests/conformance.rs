//! Fixtures are produced by the Python reference implementation (see ../gen_vectors.py).
use cpush::core::*;
use std::path::{Path, PathBuf};

fn fx(name: &str) -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name) }
fn read(name: &str) -> String { std::fs::read_to_string(fx(name)).unwrap() }
fn vectors() -> serde_json::Value { serde_json::from_str(&read("vectors.json")).unwrap() }
fn hash_of(name: &str) -> anyhow::Result<String> { package_hash(&mut open_zip(&fx(name))?, &Limits::from_env()) }

#[test]
fn hashes_match_python() {
    let v = vectors();
    for case in ["basic", "ignored", "unicode", "sorting"] {
        assert_eq!(hash_of(&format!("{}.zip", case)).unwrap(), v[case]["hash"].as_str().unwrap(), "case {}", case);
    }
}

#[test]
fn unsafe_packages_rejected() {
    let v = vectors();
    for case in v["_bad"].as_array().unwrap() {
        let name = format!("bad_{}.zip", case.as_str().unwrap());
        let err = hash_of(&name).expect_err(&name);
        assert!(err.downcast_ref::<PackageError>().is_some(), "{}: {}", name, err);
    }
}

#[test]
fn python_signed_zip_verifies() {
    let v = vectors();
    let key = load_public_key(&read("pub.pem")).unwrap();
    assert_eq!(fingerprint(&key).unwrap(), v["_signed"]["fingerprint"].as_str().unwrap());
    let h = verify_package(&mut open_zip(&fx("signed.zip")).unwrap(), &key, &Limits::from_env()).unwrap();
    assert_eq!(h, v["_signed"]["hash"].as_str().unwrap());
}

#[test]
fn wrong_key_tampered_and_unsigned_rejected() {
    let lim = Limits::from_env();
    let pub_key = load_public_key(&read("pub.pem")).unwrap();
    let other = load_public_key(&read("other_pub.pem")).unwrap();
    let e = verify_package(&mut open_zip(&fx("signed.zip")).unwrap(), &other, &lim).unwrap_err();
    assert!(e.to_string().contains("not signed by"), "{}", e);
    let e = verify_package(&mut open_zip(&fx("tampered.zip")).unwrap(), &pub_key, &lim).unwrap_err();
    assert!(e.to_string().contains("hash differs"), "{}", e);
    let e = verify_package(&mut open_zip(&fx("unsigned.zip")).unwrap(), &pub_key, &lim).unwrap_err();
    assert!(e.to_string().contains("not signed (missing"), "{}", e);
}

#[test]
fn rust_signs_and_roundtrips() {
    let lim = Limits::from_env();
    let (priv_pem, pub_pem) = generate_keypair(None).unwrap();
    let key = load_private_key(&priv_pem, None).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.zip");
    let h = sign_zip(&fx("unsigned.zip"), &out, &key, &lim).unwrap();
    assert_eq!(h, hash_of("unsigned.zip").unwrap());
    let pubkey = load_public_key(&pub_pem).unwrap();
    assert_eq!(verify_package(&mut open_zip(&out).unwrap(), &pubkey, &lim).unwrap(), h);
    // signing is deterministic in content: hash with signature file present is unchanged
    assert_eq!(package_hash(&mut open_zip(&out).unwrap(), &lim).unwrap(), h);
    // zips without CodePush/ cannot be signed
    assert!(sign_zip(&fx("bad_dupe.zip"), &out, &key, &lim).is_err());
}

#[test]
fn encrypted_private_key() {
    let (priv_pem, _) = generate_keypair(Some("pw")).unwrap();
    assert!(is_encrypted_pem(&priv_pem));
    assert!(load_private_key(&priv_pem, None).is_err());
    assert!(load_private_key(&priv_pem, Some("wrong")).is_err());
    load_private_key(&priv_pem, Some("pw")).unwrap();
    // key encrypted by Python's cryptography
    load_private_key(&read("priv_enc.pem"), Some("s3cret")).unwrap();
    load_private_key(&read("priv.pem"), None).unwrap();
}

#[test]
fn limits_enforced() {
    let mut lim = Limits::from_env();
    lim.max_files = 1;
    assert!(package_hash(&mut open_zip(&fx("basic.zip")).unwrap(), &lim).is_err());
    let mut lim = Limits::from_env();
    lim.max_uncompressed = 5;
    assert!(package_hash(&mut open_zip(&fx("basic.zip")).unwrap(), &lim).is_err());
}
