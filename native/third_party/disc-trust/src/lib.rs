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
    static CONNECTOR: std::sync::OnceLock<TlsConnector> = std::sync::OnceLock::new();
    cached_connector(&CONNECTOR, build_production_connector)
}

fn cached_connector(cache: &std::sync::OnceLock<TlsConnector>,
    build: impl FnOnce() -> Result<TlsConnector, &'static str>) -> Result<&TlsConnector, &'static str> {
    if let Some(connector) = cache.get() { return Ok(connector); }
    // A failed build leaves the cell empty so the next recovery attempt can retry.
    // Concurrent successful builders converge on the first published connector.
    let connector = build()?;
    Ok(cache.get_or_init(|| connector))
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
    fn failed_build_can_retry_then_reuses_success() {
        let cache = std::sync::OnceLock::new();
        assert!(matches!(cached_connector(&cache, || Err("transient")), Err("transient")));
        assert!(cache.get().is_none());
        let first = cached_connector(&cache, build_production_connector).unwrap();
        let again = cached_connector(&cache, || panic!("must reuse successful build")).unwrap();
        assert!(std::ptr::eq(first, again));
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
