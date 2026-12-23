use std::fs;
use std::path::{Path, PathBuf};

const FILE_NAME: &str = "pswm.json";
const APP_DIR: &str = "pswmanager";
/// The folder for the data of an app started from a checkout's `target`.
const DEV_DATA: &str = ".dev-data";

/// Picks where the state file lives: next to the exe when that folder is
/// writable (portable mode), otherwise `%APPDATA%\pswmanager`. A build
/// folder of a checkout has its data elsewhere, see `dev_folder`.
pub fn state_file(exe_dir: Option<&Path>, app_data: Option<&Path>) -> PathBuf {
    if let Some(dir) = exe_dir.and_then(dev_folder) {
        return dir.join(FILE_NAME);
    }
    match (exe_dir, app_data) {
        (Some(dir), _) if is_writable(dir) => dir.join(FILE_NAME),
        (_, Some(app_data)) => app_data.join(APP_DIR).join(FILE_NAME),
        (Some(dir), None) => dir.join(FILE_NAME),
        (None, None) => PathBuf::from(FILE_NAME),
    }
}

/// The data folder of a build folder of a checkout: `.dev-data/debug` at the
/// checkout's root for `target/debug`, so that `npm run clean` doesn't take the
/// data with the build. `None` for any other folder.
fn dev_folder(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .filter(|folder| folder.file_name().is_some_and(|name| name == "target"))
        .find_map(|target| {
            let root = target.parent().filter(|root| root.join("Cargo.toml").is_file())?;
            Some(root.join(DEV_DATA).join(dir.strip_prefix(target).ok()?))
        })
}

/// The state file in a folder given on the command line (`--data-dir`).
pub fn in_folder(dir: &Path) -> PathBuf {
    dir.join(FILE_NAME)
}

/// Resolves the state file of the running exe.
pub fn resolve_state_file() -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let app_data = std::env::var_os("APPDATA").map(PathBuf::from);
    state_file(exe_dir.as_deref(), app_data.as_deref())
}

fn is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".pswm-probe-{}", std::process::id()));
    match fs::File::create(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writable_exe_dir_is_portable() {
        let exe = tempfile::tempdir().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        let file = state_file(Some(exe.path()), Some(app_data.path()));
        assert_eq!(file, exe.path().join(FILE_NAME));
        assert_eq!(fs::read_dir(exe.path()).unwrap().count(), 0, "probe file left behind");
    }

    #[test]
    fn missing_exe_dir_falls_back_to_app_data() {
        let app_data = tempfile::tempdir().unwrap();
        let gone = app_data.path().join("does-not-exist");
        let file = state_file(Some(&gone), Some(app_data.path()));
        assert_eq!(file, app_data.path().join(APP_DIR).join(FILE_NAME));
    }

    #[test]
    fn a_build_folder_of_a_checkout_keeps_its_data_at_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        let root = dir.path();
        let release = root.join("target").join("release");
        let cross = root.join("target").join("aarch64-pc-windows-msvc").join("release");
        for folder in [&release, &cross] {
            fs::create_dir_all(folder).unwrap();
        }
        let place = |exe_dir: &Path| state_file(Some(exe_dir), Some(app_data.path()));
        // A folder that is only called `target`.
        assert_eq!(place(&release), release.join(FILE_NAME));
        fs::write(root.join("Cargo.toml"), "").unwrap();
        // Each build has its own.
        let dev = root.join(DEV_DATA);
        assert_eq!(place(&release), dev.join("release").join(FILE_NAME));
        assert_eq!(place(&cross), dev.join("aarch64-pc-windows-msvc").join("release").join(FILE_NAME));
        // An exe copied elsewhere is portable, in the checkout too.
        assert_eq!(place(root), root.join(FILE_NAME));
    }

    #[test]
    fn no_app_data_keeps_exe_dir() {
        let gone = Path::new(r"Z:\does\not\exist");
        assert_eq!(state_file(Some(gone), None), gone.join(FILE_NAME));
    }
}
