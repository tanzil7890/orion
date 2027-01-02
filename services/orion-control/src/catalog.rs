//! One operator-configured development verification key. Neither the
//! client nor any field of an uploaded envelope can supply a trust root.
use orion_domain::Scope;
use orion_errors::Result;
use orion_store::catalog::Metadata;

#[derive(Clone, Copy)]
pub struct CatalogKey([u8; 32]);

impl CatalogKey {
    pub fn parse(text: &str) -> std::result::Result<Self, &'static str> {
        let mut bytes = [0; 32];
        if text.len() != 64
            || text.bytes().any(|b| b.is_ascii_uppercase())
            || hex::decode_to_slice(text, &mut bytes).is_err()
            || bytes == [0; 32]
        {
            return Err("invalid catalog public key");
        }
        Ok(Self(bytes))
    }

    pub fn verify(&self, scope: Scope, bytes: &[u8]) -> Result<(Scope, Metadata)> {
        let signed = orion_image::verify(bytes, &self.0, scope)?;
        Ok((
            signed.scope(),
            Metadata {
                image_id: signed.image(),
                revision: signed.revision(),
                snapshot: signed.snapshot(),
                name: signed.name().to_owned(),
                sequence: signed.sequence(),
            },
        ))
    }
}

#[test]
fn catalog_key_requires_exact_public_bytes() {
    for text in [
        "".into(),
        "A".repeat(64),
        "0".repeat(64),
        "1".repeat(63),
        "z".repeat(64),
    ] {
        assert!(CatalogKey::parse(&text).is_err());
    }
    assert!(CatalogKey::parse(&"21".repeat(32)).is_ok());
}
