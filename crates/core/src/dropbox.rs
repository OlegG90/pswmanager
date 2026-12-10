//! Dropbox: the app's folder there (`Apps/PswManager Sync`), reached through
//! SyncKit's store ([crate::clouds]). Signing in is [crate::oauth].

use crate::oauth::Provider;

/// The app at Dropbox: a public client (PKCE needs no secret), its redirect
/// registered as `http://localhost:53134/dropbox`.
pub const DROPBOX: Provider = Provider {
    name: "Dropbox",
    authorize_url: "https://www.dropbox.com/oauth2/authorize",
    token_url: "https://api.dropboxapi.com/oauth2/token",
    path: "/dropbox",
    redirect_host: "localhost",
    client_id: "let5y7fm9kxwrdi",
    client_secret: None,
    extra: &[("token_access_type", "offline")],
    credential: "dropbox",
};
