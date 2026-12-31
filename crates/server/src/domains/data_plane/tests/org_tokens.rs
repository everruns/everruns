//! Org token signing keys: made on first use, replaced, revoked.

use super::*;

#[tokio::test]
async fn an_org_token_verifies_with_the_published_keys() {
    let (cp, _, _) = control_plane().await;
    let (token, exp) = tokens::issue(&cp, ORG, "user-1").await.unwrap();
    assert!(exp > chrono::Utc::now().timestamp());
    let jwks: jsonwebtoken::jwk::JwkSet =
        serde_json::from_value(tokens::jwks(&cp).await.unwrap()).unwrap();
    let kid = jsonwebtoken::decode_header(&token).unwrap().kid.unwrap();
    let key = jsonwebtoken::DecodingKey::from_jwk(jwks.find(&kid).unwrap()).unwrap();
    let mut validation = jsonwebtoken::Validation::new(jsonwebtoken::Algorithm::ES384);
    validation.validate_aud = false;
    let claims = jsonwebtoken::decode::<dp::OrgTokenClaims>(&token, &key, &validation)
        .unwrap()
        .claims;
    assert_eq!(claims.org, org_public(ORG));
    assert_eq!(claims.dp, "dp-1");
    assert_eq!(claims.scope, tokens::SESSIONS_SCOPE);
    // One key, however many tokens.
    tokens::issue(&cp, ORG, "user-2").await.unwrap();
    assert_eq!(cp.db.dp_signing_keys().await.unwrap().len(), 1);
    // An org that is not on a data plane gets none.
    assert!(tokens::issue(&cp, 3, "user-1").await.is_err());
}

#[tokio::test]
async fn a_signing_key_of_an_older_algorithm_is_retired_and_stays_published_for_its_tokens() {
    let (cp, _, _) = control_plane().await;
    let old = crate::storage::DpSigningKeyRow {
        kid: "dpk_old".into(),
        private_key_encrypted: cp.encryption().unwrap().encrypt(b"unused").unwrap(),
        public_jwk: json!({"kty": "OKP", "crv": "Ed25519", "alg": "EdDSA", "use": "sig",
            "kid": "dpk_old", "x": "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo"}),
        retired_at: None,
        revoked_at: None,
    };
    cp.db.dp_insert_signing_key(&old, "EdDSA").await.unwrap();

    let (first, second) = tokio::join!(
        tokens::issue(&cp, ORG, "user-1"),
        tokens::issue(&cp, ORG, "user-2")
    );
    let headers = [first.unwrap().0, second.unwrap().0]
        .map(|token| jsonwebtoken::decode_header(&token).unwrap());
    assert_eq!(headers[0].alg, jsonwebtoken::Algorithm::ES384);
    assert_eq!(headers[0].kid, headers[1].kid, "one replacement");
    let jwks: jsonwebtoken::jwk::JwkSet =
        serde_json::from_value(tokens::jwks(&cp).await.unwrap()).unwrap();
    assert_eq!(jwks.keys.len(), 2);
    assert!(jwks.find("dpk_old").is_some());
    let keys = cp.db.dp_signing_keys().await.unwrap();
    let old = keys.iter().find(|key| key.kid == "dpk_old").unwrap();
    assert!(old.retired_at.is_some() && old.revoked_at.is_none());
}

#[tokio::test]
async fn revoking_an_org_signing_key_removes_it_and_creates_one_replacement() {
    let (cp, _, _) = control_plane().await;
    let (token, _) = tokens::issue(&cp, ORG, "user-1").await.unwrap();
    let kid = jsonwebtoken::decode_header(&token).unwrap().kid.unwrap();
    assert!(!cp.db.dp_revoke_signing_key("unknown").await.unwrap());
    assert!(cp.db.dp_revoke_signing_key(&kid).await.unwrap());
    assert!(cp.db.dp_revoke_signing_key(&kid).await.unwrap());

    let (published, issued) = tokio::join!(tokens::jwks(&cp), tokens::issue(&cp, ORG, "user-1"));
    let jwks: jsonwebtoken::jwk::JwkSet = serde_json::from_value(published.unwrap()).unwrap();
    let (replacement, _) = issued.unwrap();
    let replacement_kid = jsonwebtoken::decode_header(&replacement)
        .unwrap()
        .kid
        .unwrap();
    assert_ne!(replacement_kid, kid);
    assert_eq!(jwks.keys.len(), 1);
    assert!(jwks.find(&replacement_kid).is_some());
    assert!(jwks.find(&kid).is_none());
    assert_eq!(cp.db.dp_signing_keys().await.unwrap().len(), 2);
}
