//! OneDrive: the app's own folder (`Apps/PswManager`, named after the app's
//! registration), reached through SyncKit's store ([crate::clouds]). Signing
//! in is [crate::oauth].

use crate::oauth::Provider;

/// What the app folder is shown as; OneDrive names it after the app.
pub const FOLDER: &str = "Apps/PswManager";

/// The app at Microsoft: a public client for personal accounts (PKCE, no
/// secret), its redirect registered as `http://localhost:53134/onedrive`, and
/// only its own folder (`Files.ReadWrite.AppFolder`).
pub const ONEDRIVE: Provider = Provider {
    name: "OneDrive",
    authorize_url: "https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize",
    token_url: "https://login.microsoftonline.com/consumers/oauth2/v2.0/token",
    path: "/onedrive",
    redirect_host: "localhost",
    client_id: "f6413fbc-5e7d-4004-a564-e2104be62597",
    client_secret: None,
    extra: &[("scope", "Files.ReadWrite.AppFolder offline_access")],
    credential: "onedrive",
};
