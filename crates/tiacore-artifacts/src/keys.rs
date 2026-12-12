use base64::{
    alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
    Engine,
};
use ed25519_dalek::{SigningKey, VerifyingKey};
use pkcs8::{Document, ObjectIdentifier, PrivateKeyInfo, SecretDocument, SubjectPublicKeyInfoRef};

const ED25519: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.101.112");
const BASE64_DER: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyError {
    Invalid,
    WrongAlgorithm,
}

fn decode_der(text: &str) -> Result<Vec<u8>, KeyError> {
    let normalized: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            other => other,
        })
        .collect();
    BASE64_DER.decode(normalized).map_err(|_| KeyError::Invalid)
}

pub fn parse_private_key(text: &str) -> Result<SigningKey, KeyError> {
    let text = text.trim();
    let der = if text.contains("-----BEGIN") {
        let pem = text.replace("\\n", "\n");
        let (label, der) = SecretDocument::from_pem(&pem).map_err(|_| KeyError::Invalid)?;
        if label != "PRIVATE KEY" {
            return Err(KeyError::Invalid);
        }
        der
    } else {
        SecretDocument::try_from(decode_der(text)?).map_err(|_| KeyError::Invalid)?
    };
    let info = PrivateKeyInfo::try_from(der.as_bytes()).map_err(|_| KeyError::Invalid)?;
    if info.algorithm.oid != ED25519 {
        return Err(KeyError::WrongAlgorithm);
    }
    SigningKey::try_from(info).map_err(|_| KeyError::Invalid)
}

pub fn parse_public_key(text: &str) -> Result<VerifyingKey, KeyError> {
    let text = text.trim();
    let der = if text.contains("-----BEGIN") {
        let pem = text.replace("\\n", "\n");
        let (label, der) = Document::from_pem(&pem).map_err(|_| KeyError::Invalid)?;
        if label != "PUBLIC KEY" {
            return Err(KeyError::Invalid);
        }
        der
    } else {
        Document::try_from(decode_der(text)?).map_err(|_| KeyError::Invalid)?
    };
    let info = SubjectPublicKeyInfoRef::try_from(der.as_bytes()).map_err(|_| KeyError::Invalid)?;
    if info.algorithm.oid != ED25519 {
        return Err(KeyError::WrongAlgorithm);
    }
    VerifyingKey::try_from(info).map_err(|_| KeyError::Invalid)
}
