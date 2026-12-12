use librespot_core::authentication::Credentials;
use zeroize::Zeroize;

// Credentials in the frozen core have no zeroizing Drop. Guard all owned reusable
// credentials across fallible Login5 and identity checks in this orchestration.
pub(super) struct OwnedCredentials(Credentials);
impl OwnedCredentials {
    pub(super) fn new(credentials: Credentials) -> Self {
        Self(credentials)
    }
    pub(super) fn take(&mut self) -> Credentials {
        std::mem::take(&mut self.0)
    }
}
impl Drop for OwnedCredentials {
    fn drop(&mut self) {
        self.0.auth_data.zeroize();
        if let Some(name) = &mut self.0.username {
            name.zeroize();
        }
    }
}
