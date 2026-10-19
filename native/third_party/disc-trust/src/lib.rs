//! Explicit process-owned CA trust. Production has no runtime root-file override.
use native_tls::{Certificate, Protocol, TlsConnector};

pub const BUNDLE: &[u8] = include_bytes!("../../certs/cacert-2026-09-25.pem");
pub const BUNDLE_SHA256: &str = "a41b5d356aea97a529fe27e0f7316d2f9d946d75927476cf9cf1b90637d00505";
pub const ROOT_COUNT: usize = 121;
const MAX_BUNDLE: usize = 262144;
const MAX_CERTIFICATE: usize = 16384;
const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
const END: &str = "-----END CERTIFICATE-----";

/// Parse each certificate separately: native-tls::Certificate::from_pem accepts one,
/// not a complete bundle. Bounds apply before allocations and TLS construction.
pub fn certificates(pem: &[u8]) -> Result<Vec<Certificate>, &'static str> {
    if pem.is_empty() || pem.len() > MAX_BUNDLE { return Err("ca_bundle_size"); }
    let text = std::str::from_utf8(pem).map_err(|_| "ca_bundle_encoding")?;
    let mut result = Vec::new();
    let mut start = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let marker = line.trim_end_matches(['\n', '\r']);
        if marker == BEGIN {
            if start.replace(offset).is_some() { return Err("ca_nested_certificate"); }
        } else if marker == END {
            let from = start.take().ok_or("ca_unmatched_end")?;
            let to = offset + line.len();
            if to - from > MAX_CERTIFICATE { return Err("ca_certificate_size"); }
            if result.len() >= 256 { return Err("ca_certificate_count"); }
            result.push(Certificate::from_pem(&pem[from..to]).map_err(|_| "ca_certificate")?);
        } else if marker.contains("-----BEGIN") || marker.contains("-----END") {
            return Err("ca_unexpected_pem_object");
        }
        offset += line.len();
    }
    if start.is_some() || result.is_empty() { return Err("ca_incomplete_bundle"); }
    Ok(result)
}

/// Also used by isolated private-CA fixtures, never exposed as production config.
pub fn connector_for_pem(pem: &[u8]) -> Result<TlsConnector, &'static str> {
    let mut builder = TlsConnector::builder();
    builder.disable_built_in_roots(true).min_protocol_version(Some(Protocol::Tlsv12));
    for certificate in certificates(pem)? { builder.add_root_certificate(certificate); }
    // Hostname, validity, chain verification and SNI retain their secure defaults.
    builder.build().map_err(|_| "ca_connector")
}

pub fn production_connector() -> Result<TlsConnector, &'static str> {
    production_shared().cloned()
}

fn production_shared() -> Result<&'static TlsConnector, &'static str> {
    static CONNECTOR: std::sync::OnceLock<Result<TlsConnector, &'static str>> = std::sync::OnceLock::new();
    CONNECTOR.get_or_init(build_production_connector).as_ref().map_err(|error| *error)
}

fn build_production_connector() -> Result<TlsConnector, &'static str> {
    let certificates = certificates(BUNDLE)?;
    if certificates.len() != ROOT_COUNT { return Err("ca_pinned_count"); }
    let mut builder = TlsConnector::builder();
    builder.disable_built_in_roots(true).min_protocol_version(Some(Protocol::Tlsv12));
    for certificate in certificates { builder.add_root_certificate(certificate); }
    builder.build().map_err(|_| "ca_connector")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn exact_public_bundle_all_roots_loaded() {
        assert_eq!(BUNDLE.len(), 188900);
        assert_eq!(format!("{:x}", Sha256::digest(BUNDLE)), BUNDLE_SHA256);
        assert_eq!(certificates(BUNDLE).unwrap().len(), ROOT_COUNT);
        production_connector().unwrap();
    }

    #[test]
    fn recovery_reuses_the_process_trust_store() {
        let first = production_shared().unwrap();
        production_connector().unwrap();
        assert!(std::ptr::eq(first, production_shared().unwrap()));
    }

    #[test]
    fn malformed_or_oversized_bundle_rejected() {
        for bytes in [b"".as_slice(), b"junk", b"\xff", b"-----END CERTIFICATE-----\n",
            b"-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----\n",
            b"-----BEGIN CERTIFICATE-----\n", b"-----BEGIN CERTIFICATE-----\n-----BEGIN CERTIFICATE-----\n",
            b"-----BEGIN CERTIFICATE-----\nabc\n-----END CERTIFICATE-----\n"] {
            assert!(certificates(bytes).is_err());
        }
        assert!(certificates(&vec![b' '; MAX_BUNDLE + 1]).is_err());
        let oversized = format!("{BEGIN}\n{}{END}\n", "A".repeat(MAX_CERTIFICATE));
        assert!(certificates(oversized.as_bytes()).is_err());
    }

    #[test]
    fn certificate_count_is_bounded() {
        let text = std::str::from_utf8(BUNDLE).unwrap();
        let from = text.find(BEGIN).unwrap();
        let to = text[from..].find(END).unwrap() + from + END.len();
        assert!(certificates(format!("{}\n", &text[from..to]).repeat(257).as_bytes()).is_err());
    }
}
