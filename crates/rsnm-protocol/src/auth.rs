//! Ed25519 node identity, self-signed X.509 mTLS certificates, and pairing-token proofs.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use ed25519_dalek::pkcs8::EncodePrivateKey;
use ed25519_dalek::{SigningKey, VerifyingKey};
use rand::rngs::OsRng;
use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, SanType};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName as RustlsDn, Error as TlsError, SignatureScheme};
use serde::{Deserialize, Serialize};

use crate::error::ProtocolError;

/// Stable 32-char hex node identifier derived from the node's Ed25519 public key.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeId(String);

impl NodeId {
    /// Creates a `NodeId` directly from a string identifier (e.g. preset slot IDs or hex IDs).
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// Derives a deterministic `NodeId` from an Ed25519 verifying key via BLAKE3.
    #[must_use]
    pub fn from_verifying_key(key: &VerifyingKey) -> Self {
        let hash = blake3::hash(key.as_bytes());
        let bytes = &hash.as_bytes()[..16];
        Self(hex::encode(bytes))
    }

    /// Returns the underlying string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for NodeId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<String> for NodeId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for NodeId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

/// Persistent Ed25519 cryptographic identity for an R.S.N.M node.
pub struct NodeIdentity {
    signing_key: SigningKey,
    node_id: NodeId,
}

impl fmt::Debug for NodeIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeIdentity")
            .field("node_id", &self.node_id)
            .field("public_key", &hex::encode(self.public_key_bytes()))
            .finish_non_exhaustive()
    }
}

impl NodeIdentity {
    /// Generates a fresh Ed25519 identity using the OS CSPRNG.
    #[must_use]
    pub fn generate() -> Self {
        let signing_key = SigningKey::generate(&mut OsRng);
        let node_id = NodeId::from_verifying_key(&signing_key.verifying_key());
        Self {
            signing_key,
            node_id,
        }
    }

    /// Loads an existing 32-byte Ed25519 seed from `path`, or creates and saves a new one.
    pub fn load_or_create(path: &Path) -> Result<Self, ProtocolError> {
        if path.exists() {
            let bytes = std::fs::read(path)?;
            let seed: [u8; 32] = bytes.try_into().map_err(|_| {
                ProtocolError::Crypto("identity key file must be exactly 32 bytes".to_owned())
            })?;
            let signing_key = SigningKey::from_bytes(&seed);
            let node_id = NodeId::from_verifying_key(&signing_key.verifying_key());
            return Ok(Self {
                signing_key,
                node_id,
            });
        }

        let identity = Self::generate();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, identity.signing_key.to_bytes())?;
        Ok(identity)
    }

    /// Returns the derived [`NodeId`].
    #[must_use]
    pub fn node_id(&self) -> &NodeId {
        &self.node_id
    }

    /// Returns the raw 32-byte Ed25519 public key.
    #[must_use]
    pub fn public_key_bytes(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }

    /// Generates a self-signed Ed25519 X.509 certificate and PKCS#8 DER key for QUIC mTLS.
    pub fn build_mtls_credentials(
        &self,
    ) -> Result<(CertificateDer<'static>, PrivateKeyDer<'static>), ProtocolError> {
        let pkcs8 = self
            .signing_key
            .to_pkcs8_der()
            .map_err(|e| ProtocolError::Crypto(format!("pkcs8 encoding failed: {e}")))?;

        let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pkcs8.as_bytes().to_vec()));
        let key_pair = KeyPair::from_der_and_sign_algo(&key_der, &rcgen::PKCS_ED25519)
            .map_err(|e| ProtocolError::Crypto(format!("rcgen keypair failed: {e}")))?;

        let san_host = format!("{}.rsnm.local", self.node_id.as_str());
        let mut params = CertificateParams::new(vec![san_host, "localhost".to_owned()])
            .map_err(|e| ProtocolError::Crypto(format!("cert params failed: {e}")))?;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, self.node_id.as_str());
        params.distinguished_name = dn;
        params
            .subject_alt_names
            .push(SanType::IpAddress(std::net::IpAddr::V4(
                std::net::Ipv4Addr::LOCALHOST,
            )));

        let cert = params
            .self_signed(&key_pair)
            .map_err(|e| ProtocolError::Crypto(format!("self-signed cert generation failed: {e}")))?;

        let cert_der = cert.der().clone();
        Ok((cert_der, key_der))
    }
}

/// Computes a BLAKE3 keyed-hash authentication proof binding `token`, `node_id`, and `public_key`.
#[must_use]
pub fn compute_pairing_proof(token: &str, node_id: &NodeId, public_key: &[u8; 32]) -> [u8; 32] {
    let key = blake3::hash(token.as_bytes());
    let mut hasher = blake3::Hasher::new_keyed(key.as_bytes());
    hasher.update(b"rsnm-mesh-auth-v1:");
    hasher.update(node_id.as_str().as_bytes());
    hasher.update(public_key);
    *hasher.finalize().as_bytes()
}

/// Verifies a pairing authentication proof in constant time.
#[must_use]
pub fn verify_pairing_proof(
    token: &str,
    node_id: &NodeId,
    public_key: &[u8; 32],
    proof: &[u8; 32],
) -> bool {
    let expected = compute_pairing_proof(token, node_id, public_key);
    // Constant-time comparison via blake3::Hash Eq implementation.
    blake3::Hash::from(expected) == blake3::Hash::from(*proof)
}

#[expect(
    deprecated,
    reason = "ring provides zero-OpenSSL pure-Rust TLS 1.3 across Windows and Linux"
)]
fn ring_provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Builds a `rustls::ServerConfig` for QUIC using our self-signed Ed25519 certificate.
pub fn build_quic_server_tls(
    identity: &NodeIdentity,
) -> Result<rustls::ServerConfig, ProtocolError> {
    let provider = ring_provider();
    let (cert, key) = identity.build_mtls_credentials()?;
    let client_verifier = Arc::new(RsnmPeerCertVerifier::new(Arc::clone(&provider)));

    let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| ProtocolError::Crypto(format!("tls13 server version error: {e}")))?
        .with_client_cert_verifier(client_verifier)
        .with_single_cert(vec![cert], key)
        .map_err(|e| ProtocolError::Crypto(format!("server cert config error: {e}")))?;

    cfg.alpn_protocols = vec![b"rsnm/1".to_vec()];
    Ok(cfg)
}

/// Builds a `rustls::ClientConfig` for QUIC with Ed25519 client auth and custom mesh cert verification.
pub fn build_quic_client_tls(
    identity: &NodeIdentity,
) -> Result<rustls::ClientConfig, ProtocolError> {
    let provider = ring_provider();
    let (cert, key) = identity.build_mtls_credentials()?;
    let server_verifier = Arc::new(RsnmPeerCertVerifier::new(Arc::clone(&provider)));

    let mut cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| ProtocolError::Crypto(format!("tls13 client version error: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(server_verifier)
        .with_client_auth_cert(vec![cert], key)
        .map_err(|e| ProtocolError::Crypto(format!("client cert config error: {e}")))?;

    cfg.alpn_protocols = vec![b"rsnm/1".to_vec()];
    Ok(cfg)
}

/// Custom `rustls` verifier for self-signed Ed25519 mesh certificates.
///
/// Transport-layer encryption and peer key possession are enforced via TLS 1.3 handshake
/// signatures, while mesh authorization is enforced immediately on stream `0x01` via
/// [`verify_pairing_proof`].
#[derive(Debug)]
struct RsnmPeerCertVerifier {
    provider: Arc<CryptoProvider>,
}

impl RsnmPeerCertVerifier {
    fn new(provider: Arc<CryptoProvider>) -> Self {
        Self { provider }
    }
}

impl ServerCertVerifier for RsnmPeerCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        if end_entity.as_ref().is_empty() {
            return Err(TlsError::InvalidCertificate(
                rustls::CertificateError::BadEncoding,
            ));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

impl ClientCertVerifier for RsnmPeerCertVerifier {
    fn root_hint_subjects(&self) -> &[RustlsDn] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, TlsError> {
        if end_entity.as_ref().is_empty() {
            return Err(TlsError::InvalidCertificate(
                rustls::CertificateError::BadEncoding,
            ));
        }
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_generates_deterministic_node_id_and_valid_mtls_configs() {
        let id = NodeIdentity::generate();
        assert_eq!(id.node_id().as_str().len(), 32);

        let server = build_quic_server_tls(&id);
        assert!(server.is_ok());

        let client = build_quic_client_tls(&id);
        assert!(client.is_ok());
    }

    #[test]
    fn pairing_proof_verifies_valid_and_rejects_wrong_token() {
        let id = NodeIdentity::generate();
        let pubkey = id.public_key_bytes();
        let proof = compute_pairing_proof("secret-mesh-token", id.node_id(), &pubkey);

        assert!(verify_pairing_proof("secret-mesh-token", id.node_id(), &pubkey, &proof));
        assert!(!verify_pairing_proof("wrong-token", id.node_id(), &pubkey, &proof));
    }
}
