//! What the native service and the UI's catalog client (ui/catalog_ipc.c) must agree on. The UI is C, so it keeps its
//! own copies; the test below reads them from the C sources so a change on one side fails until the other follows.

/// The Spotify client ID the device signs in as; the saved login and INFO are bound to it.
pub const CLIENT_ID: &str = "65b708073fc0480ea92a077233ca87bd";
/// Where the phone completes the device-code sign-in (INFO `pairing_url`).
pub const PAIRING_URL: &str = "https://accounts.spotify.com/pair";

#[cfg(test)]
mod tests {
    use std::path::Path;

    fn ui(name: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui").join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
    }
    fn define(header: &str, name: &str) -> usize {
        header.lines().find_map(|line| {
            let mut words = line.split_whitespace();
            (words.next() == Some("#define") && words.next() == Some(name)).then(|| words.next()?.parse().ok()).flatten()
        }).unwrap_or_else(|| panic!("ui/catalog_ipc.h has no numeric #define {name}"))
    }

    #[test]
    fn ui_catalog_client_matches_the_native_limits_and_identity() {
        let header = ui("catalog_ipc.h");
        assert_eq!(define(&header, "CAT_PAGE_MAX"), crate::catalog::ROWS);
        assert_eq!(define(&header, "CAT_RESPONSE_MAX"), crate::catalog::RESPONSE_MAX);
        assert_eq!(define(&header, "CAT_ART_CHUNK"), crate::catalog::artwork::CHUNK);
        assert_eq!(define(&header, "CAT_LYRICS_LINES"), crate::catalog::lyrics::WINDOW);
        assert_eq!(define(&header, "CAT_LYRICS_TEXT"), crate::catalog::lyrics::TEXT_BYTES);
        let client = ui("catalog_ipc.c");
        assert!(client.contains(&format!("\"{}\"", super::CLIENT_ID)), "ui/catalog_ipc.c checks another client ID");
        assert!(client.contains(&format!("\"{}\"", super::PAIRING_URL)), "ui/catalog_ipc.c checks another pairing URL");
    }
}
