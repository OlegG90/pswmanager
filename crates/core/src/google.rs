//! Google Drive: the `PswManager` folder in the Drive, reached through
//! SyncKit's store ([crate::clouds]). The app asks only for `drive.file`: it
//! sees the files it created itself, nothing else in the Drive. Signing in is
//! [crate::oauth].

use crate::oauth::Provider;

/// The desktop client (Windows): it signs in through a loopback address.
#[cfg(not(target_os = "android"))]
const CLIENT_ID: &str = "488783310128-a29rg9cu85a3ki2kdibuvvruapgc7ua3.apps.googleusercontent.com";
/// Google wants one for installed apps though it is no secret there; it is
/// given at build time (`PSWM_GOOGLE_CLIENT_SECRET`) rather than kept in the
/// source. Without it the desktop build offers no Google Drive.
#[cfg(not(target_os = "android"))]
const CLIENT_SECRET: Option<&str> = match option_env!("PSWM_GOOGLE_CLIENT_SECRET") {
    // CI gives an empty value when the repository has no such secret.
    Some(secret) if !secret.is_empty() => Some(secret),
    _ => None,
};
/// The Android client (the package and the release key's SHA-1, with its
/// custom URI scheme on): it comes back to `io.github.olegg90.pswmanager:/oauth2redirect`
/// and has no secret.
#[cfg(target_os = "android")]
const CLIENT_ID: &str = "488783310128-cbvgi85j606j5903d8sheqvhqtahefn1.apps.googleusercontent.com";
#[cfg(target_os = "android")]
const CLIENT_SECRET: Option<&str> = None;
/// The folder at the top of the Drive the app keeps its files in.
pub const FOLDER: &str = "PswManager";

pub const GOOGLE: Provider = Provider {
    name: "Google Drive",
    authorize_url: "https://accounts.google.com/o/oauth2/v2/auth",
    token_url: "https://oauth2.googleapis.com/token",
    path: "/google",
    redirect_host: "127.0.0.1",
    // Without its secret the desktop client cannot sign in; the Android one needs none.
    client_id: match (CLIENT_SECRET, cfg!(target_os = "android")) {
        (Some(_), _) | (None, true) => CLIENT_ID,
        (None, false) => "",
    },
    client_secret: CLIENT_SECRET,
    // `prompt=consent`: Google gives a refresh token only when asked again.
    extra: &[("scope", "https://www.googleapis.com/auth/drive.file"), ("access_type", "offline"), ("prompt", "consent")],
    credential: "google",
};
