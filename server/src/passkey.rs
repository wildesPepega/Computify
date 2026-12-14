//! Passkeys (WebAuthn) without OpenSSL: registration ("none" attestation, the statement is
//! not checked) and sign-in assertions with ES256, EdDSA (Ed25519) and RS256 keys.
//!
//! Checked: the client data type, challenge and origin, the hash of the relying party id,
//! the user-present flag, the signature over authData || SHA-256(clientDataJSON) and the
//! signature counter (must grow, unless the authenticator keeps none: 0).

use anyhow::{anyhow, bail, Result};
use ciborium::value::Value as Cbor;
use sha2::{Digest, Sha256};

/// A passkey as stored in the database.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredPasskey {
    pub cred_id: Vec<u8>,
    pub player: String,
    pub name: String,
    pub alg: i64,
    /// the COSE public key, CBOR encoded
    pub key: Vec<u8>,
    pub counter: u32,
    pub created: u64,
    pub used: u64,
}

/// What a registration yields.
#[derive(Debug, PartialEq)]
pub struct NewCredential {
    pub cred_id: Vec<u8>,
    pub alg: i64,
    pub key: Vec<u8>,
    pub counter: u32,
}

/// Checks the client data: type, challenge and origin.
fn check_client_data(client_data_json: &[u8], kind: &str, challenge: &[u8], origin: &str) -> Result<()> {
    use base64::Engine;
    let v: serde_json::Value = serde_json::from_slice(client_data_json).map_err(|_| anyhow!("invalid client data"))?;
    if v["type"].as_str() != Some(kind) {
        bail!("wrong client data type");
    }
    let got = v["challenge"]
        .as_str()
        .and_then(|c| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(c.trim_end_matches('=')).ok())
        .ok_or_else(|| anyhow!("invalid challenge"))?;
    if got != challenge {
        bail!("wrong challenge");
    }
    if v["origin"].as_str() != Some(origin) {
        bail!("wrong origin {:?} (expected {origin})", v["origin"].as_str().unwrap_or(""));
    }
    Ok(())
}

/// Checks the fixed part of authenticator data; returns (flags, counter).
fn check_auth_data(auth_data: &[u8], rp_id: &str) -> Result<(u8, u32)> {
    if auth_data.len() < 37 {
        bail!("authenticator data too short");
    }
    if auth_data[..32] != Sha256::digest(rp_id.as_bytes())[..] {
        bail!("wrong relying party");
    }
    let flags = auth_data[32];
    if flags & 0x01 == 0 {
        bail!("user not present");
    }
    Ok((flags, u32::from_be_bytes(auth_data[33..37].try_into().unwrap())))
}

fn cose_get(map: &[(Cbor, Cbor)], key: i64) -> Option<&Cbor> {
    map.iter().find(|(k, _)| k.as_integer().is_some_and(|i| i128::from(i) == i128::from(key))).map(|(_, v)| v)
}
fn cose_int(map: &[(Cbor, Cbor)], key: i64) -> Option<i64> {
    cose_get(map, key)?.as_integer().and_then(|i| i64::try_from(i).ok())
}
fn cose_bytes(map: &[(Cbor, Cbor)], key: i64) -> Option<&[u8]> {
    cose_get(map, key)?.as_bytes().map(Vec::as_slice)
}

/// Verifies `sig` over `msg` with the COSE key; returns its algorithm.
fn verify_cose(key: &[u8], msg: &[u8], sig: &[u8]) -> Result<i64> {
    let v: Cbor = ciborium::de::from_reader(key).map_err(|_| anyhow!("invalid key"))?;
    let map = v.as_map().ok_or_else(|| anyhow!("invalid key"))?;
    let alg = cose_int(map, 3).ok_or_else(|| anyhow!("key without algorithm"))?;
    match alg {
        -7 => {
            use p256::ecdsa::{signature::Verifier, Signature, VerifyingKey};
            let (x, y) = (cose_bytes(map, -2), cose_bytes(map, -3));
            let (Some(x), Some(y)) = (x, y) else { bail!("invalid EC2 key") };
            if x.len() != 32 || y.len() != 32 || cose_int(map, -1) != Some(1) {
                bail!("invalid EC2 key");
            }
            let pt = p256::EncodedPoint::from_affine_coordinates(x.into(), y.into(), false);
            let vk = VerifyingKey::from_encoded_point(&pt).map_err(|_| anyhow!("invalid EC2 key"))?;
            if msg.is_empty() {
                return Ok(alg); // only the key was checked (registration)
            }
            let s = Signature::from_der(sig).map_err(|_| anyhow!("invalid signature"))?;
            vk.verify(msg, &s).map_err(|_| anyhow!("wrong signature"))?;
        }
        -8 => {
            use ed25519_dalek::{Signature, Verifier, VerifyingKey};
            let x: [u8; 32] = cose_bytes(map, -2).and_then(|x| x.try_into().ok()).ok_or_else(|| anyhow!("invalid OKP key"))?;
            if cose_int(map, -1) != Some(6) {
                bail!("only Ed25519 is supported");
            }
            let vk = VerifyingKey::from_bytes(&x).map_err(|_| anyhow!("invalid OKP key"))?;
            if msg.is_empty() {
                return Ok(alg);
            }
            let s = Signature::from_slice(sig).map_err(|_| anyhow!("invalid signature"))?;
            vk.verify(msg, &s).map_err(|_| anyhow!("wrong signature"))?;
        }
        -257 => {
            use rsa::signature::Verifier;
            let (Some(n), Some(e)) = (cose_bytes(map, -1), cose_bytes(map, -2)) else { bail!("invalid RSA key") };
            let pk = rsa::RsaPublicKey::new(rsa::BigUint::from_bytes_be(n), rsa::BigUint::from_bytes_be(e))
                .map_err(|_| anyhow!("invalid RSA key"))?;
            if msg.is_empty() {
                return Ok(alg);
            }
            let vk = rsa::pkcs1v15::VerifyingKey::<Sha256>::new(pk);
            let s = rsa::pkcs1v15::Signature::try_from(sig).map_err(|_| anyhow!("invalid signature"))?;
            vk.verify(msg, &s).map_err(|_| anyhow!("wrong signature"))?;
        }
        _ => bail!("unsupported key algorithm {alg}"),
    }
    Ok(alg)
}

pub fn parse_registration(
    attestation_object: &[u8],
    client_data_json: &[u8],
    challenge: &[u8],
    origin: &str,
    rp_id: &str,
) -> Result<NewCredential> {
    check_client_data(client_data_json, "webauthn.create", challenge, origin)?;
    let att: Cbor = ciborium::de::from_reader(attestation_object).map_err(|_| anyhow!("invalid attestation"))?;
    let auth = att
        .as_map()
        .and_then(|m| m.iter().find(|(k, _)| k.as_text() == Some("authData")))
        .and_then(|(_, v)| v.as_bytes())
        .ok_or_else(|| anyhow!("attestation without authData"))?;
    let (flags, counter) = check_auth_data(auth, rp_id)?;
    if flags & 0x40 == 0 || auth.len() < 55 {
        bail!("no credential in the attestation");
    }
    let len = u16::from_be_bytes([auth[53], auth[54]]) as usize;
    if len == 0 || len > 1023 || auth.len() < 55 + len {
        bail!("invalid credential id");
    }
    let cred_id = auth[55..55 + len].to_vec();
    // the COSE key is the next CBOR item; extensions may follow it
    let mut rest = &auth[55 + len..];
    let before = rest.len();
    let _: Cbor = ciborium::de::from_reader(&mut rest).map_err(|_| anyhow!("invalid key"))?;
    let key = auth[55 + len..55 + len + (before - rest.len())].to_vec();
    let alg = verify_cose(&key, &[], &[])?;
    Ok(NewCredential { cred_id, alg, key, counter })
}

/// Returns the new signature counter.
pub fn verify_assertion(
    pk: &StoredPasskey,
    auth_data: &[u8],
    client_data_json: &[u8],
    signature: &[u8],
    challenge: &[u8],
    origin: &str,
    rp_id: &str,
) -> Result<u32> {
    check_client_data(client_data_json, "webauthn.get", challenge, origin)?;
    let (_, counter) = check_auth_data(auth_data, rp_id)?;
    if (counter != 0 || pk.counter != 0) && counter <= pk.counter {
        bail!("signature counter did not grow (cloned authenticator?)");
    }
    let mut msg = auth_data.to_vec();
    msg.extend_from_slice(&Sha256::digest(client_data_json));
    verify_cose(&pk.key, &msg, signature)?;
    Ok(counter)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use ciborium::value::Value as Cbor;
    use sha2::{Digest, Sha256};

    const ORIGIN: &str = "https://music.example.com";
    const RP: &str = "music.example.com";

    fn b64(b: &[u8]) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
    }
    fn cbor(v: &Cbor) -> Vec<u8> {
        let mut out = Vec::new();
        ciborium::ser::into_writer(v, &mut out).unwrap();
        out
    }
    fn client_data(kind: &str, challenge: &[u8], origin: &str) -> Vec<u8> {
        format!(r#"{{"type":"{kind}","challenge":"{}","origin":"{origin}","crossOrigin":false}}"#, b64(challenge)).into_bytes()
    }
    fn auth_data(flags: u8, counter: u32, attested: Option<(&[u8], &[u8])>) -> Vec<u8> {
        let mut a = Sha256::digest(RP.as_bytes()).to_vec();
        a.push(flags);
        a.extend_from_slice(&counter.to_be_bytes());
        if let Some((cred, key)) = attested {
            a.extend_from_slice(&[0u8; 16]); // aaguid
            a.extend_from_slice(&(cred.len() as u16).to_be_bytes());
            a.extend_from_slice(cred);
            a.extend_from_slice(key);
        }
        a
    }
    fn attestation(auth: &[u8]) -> Vec<u8> {
        cbor(&Cbor::Map(vec![
            (Cbor::Text("fmt".into()), Cbor::Text("none".into())),
            (Cbor::Text("attStmt".into()), Cbor::Map(vec![])),
            (Cbor::Text("authData".into()), Cbor::Bytes(auth.to_vec())),
        ]))
    }
    fn int(i: i64) -> Cbor {
        Cbor::Integer(i.into())
    }

    /// registers `cose` and returns the stored passkey
    fn register(cose: &[u8], alg: i64) -> StoredPasskey {
        let cred = b"credential-id-1".to_vec();
        let ch = b"register-challenge-0123456789abc".to_vec();
        let att = attestation(&auth_data(0x45, 0, Some((&cred, cose))));
        let cd = client_data("webauthn.create", &ch, ORIGIN);
        let got = parse_registration(&att, &cd, &ch, ORIGIN, RP).expect("registration");
        assert_eq!(got.cred_id, cred);
        assert_eq!(got.alg, alg);
        assert_eq!(got.counter, 0);
        // a wrong challenge or origin is refused
        assert!(parse_registration(&att, &cd, b"other-challenge", ORIGIN, RP).is_err());
        assert!(parse_registration(&att, &client_data("webauthn.create", &ch, "https://evil.example"), &ch, ORIGIN, RP).is_err());
        assert!(parse_registration(&att, &client_data("webauthn.get", &ch, ORIGIN), &ch, ORIGIN, RP).is_err());
        StoredPasskey { cred_id: got.cred_id, player: "Steve".into(), name: "test".into(), alg: got.alg, key: got.key, counter: 0, created: 0, used: 0 }
    }

    /// signs an assertion with `sign` and checks every refusal case
    fn check_assertions(pk: &mut StoredPasskey, sign: &dyn Fn(&[u8]) -> Vec<u8>) {
        let ch = b"login-challenge-0123456789abcdef".to_vec();
        let ad = auth_data(0x05, 1, None);
        let cd = client_data("webauthn.get", &ch, ORIGIN);
        let mut msg = ad.clone();
        msg.extend_from_slice(&Sha256::digest(&cd));
        let sig = sign(&msg);
        assert_eq!(verify_assertion(pk, &ad, &cd, &sig, &ch, ORIGIN, RP).unwrap(), 1);
        // wrong origin (the browser reports where the page really was)
        let cd_evil = client_data("webauthn.get", &ch, "https://evil.example");
        let mut msg2 = ad.clone();
        msg2.extend_from_slice(&Sha256::digest(&cd_evil));
        assert!(verify_assertion(pk, &ad, &cd_evil, &sign(&msg2), &ch, ORIGIN, RP).is_err());
        // wrong challenge
        assert!(verify_assertion(pk, &ad, &cd, &sig, b"another-challenge", ORIGIN, RP).is_err());
        // wrong rp id
        assert!(verify_assertion(pk, &ad, &cd, &sig, &ch, ORIGIN, "other.example.com").is_err());
        // a broken signature
        let mut bad = sig.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert!(verify_assertion(pk, &ad, &cd, &bad, &ch, ORIGIN, RP).is_err());
        // user not present
        let ad_np = auth_data(0x04, 2, None);
        let mut msg3 = ad_np.clone();
        msg3.extend_from_slice(&Sha256::digest(&cd));
        assert!(verify_assertion(pk, &ad_np, &cd, &sign(&msg3), &ch, ORIGIN, RP).is_err());
        // the counter must grow: stored 1, the same assertion again is refused
        pk.counter = 1;
        assert!(verify_assertion(pk, &ad, &cd, &sig, &ch, ORIGIN, RP).is_err());
    }

    #[test]
    fn es256_roundtrip() {
        use p256::ecdsa::{signature::Signer, Signature, SigningKey};
        let sk = SigningKey::from_bytes(&[7u8; 32].into()).unwrap();
        let pt = sk.verifying_key().to_encoded_point(false);
        let cose = cbor(&Cbor::Map(vec![
            (int(1), int(2)),
            (int(3), int(-7)),
            (int(-1), int(1)),
            (int(-2), Cbor::Bytes(pt.x().unwrap().to_vec())),
            (int(-3), Cbor::Bytes(pt.y().unwrap().to_vec())),
        ]));
        let mut pk = register(&cose, -7);
        check_assertions(&mut pk, &|m| {
            let s: Signature = sk.sign(m);
            s.to_der().as_bytes().to_vec()
        });
    }

    #[test]
    fn ed25519_roundtrip() {
        use ed25519_dalek::{Signer, SigningKey};
        let sk = SigningKey::from_bytes(&[9u8; 32]);
        let cose = cbor(&Cbor::Map(vec![
            (int(1), int(1)),
            (int(3), int(-8)),
            (int(-1), int(6)),
            (int(-2), Cbor::Bytes(sk.verifying_key().to_bytes().to_vec())),
        ]));
        let mut pk = register(&cose, -8);
        check_assertions(&mut pk, &|m| sk.sign(m).to_bytes().to_vec());
    }

    #[test]
    fn counter_zero_means_no_counter() {
        use ed25519_dalek::{Signer, SigningKey};
        let sk = SigningKey::from_bytes(&[3u8; 32]);
        let cose = cbor(&Cbor::Map(vec![
            (int(1), int(1)),
            (int(3), int(-8)),
            (int(-1), int(6)),
            (int(-2), Cbor::Bytes(sk.verifying_key().to_bytes().to_vec())),
        ]));
        let pk = register(&cose, -8);
        let ch = b"login-challenge-0123456789abcdef".to_vec();
        let ad = auth_data(0x05, 0, None);
        let cd = client_data("webauthn.get", &ch, ORIGIN);
        let mut msg = ad.clone();
        msg.extend_from_slice(&Sha256::digest(&cd));
        let sig = sk.sign(&msg).to_bytes().to_vec();
        assert_eq!(verify_assertion(&pk, &ad, &cd, &sig, &ch, ORIGIN, RP).unwrap(), 0);
        assert_eq!(verify_assertion(&pk, &ad, &cd, &sig, &ch, ORIGIN, RP).unwrap(), 0, "authenticators without a counter always send 0");
    }
}
