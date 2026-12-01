// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright 2026 Bogdan Shapovalov and the Fury authors

//! Where the agent keeps things.
//!
//! One directory holds the local database, the profile data dirs and the IPC
//! socket, so "back up Fury" and "wipe Fury" are each one operation on one path.

use std::path::PathBuf;

/// Root of everything this machine's agent owns.
///
/// Deliberately not the desktop shell's config directory: the agent runs with
/// the UI closed (docs/01 — it holds locks and serves the automation API), and
/// tying its data to a GUI application's identity would be wrong the first time
/// someone runs the agent headless on a box with no desktop.
pub use fury_platform::dirs::data_dir;

/// Personas added on this machine, beside the built-in catalogue: a capture of
/// this computer, kept here instead of published. See personas.rs.
pub fn personas_dir() -> PathBuf {
    data_dir().join("personas")
}

pub fn db_path() -> PathBuf {
    data_dir().join("fury.db")
}

/// Directory storing multiple selectable browser engine kernels (`<project_root>/kernels` by default).
///
/// Honors `FURY_KERNELS_DIR` first; falls back to `<FURY_HOME>/kernels` when an isolated `FURY_HOME`
/// test environment is active; otherwise resolves the project/workspace root (`<project_root>/kernels`)
/// or executable sibling `kernels/` folder so heavy kernel archives never clutter `AppData`.
pub fn kernels_dir() -> PathBuf {
    if let Ok(explicit) = std::env::var("FURY_KERNELS_DIR") {
        if !explicit.is_empty() {
            return PathBuf::from(explicit);
        }
    }
    if let Ok(home) = std::env::var("FURY_HOME") {
        if !home.is_empty() {
            return PathBuf::from(home).join("kernels");
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent();
        for _ in 0..5 {
            if let Some(dir) = cur {
                if dir.join("Cargo.toml").exists() && dir.join("desktop").exists() {
                    return dir.join("kernels");
                }
                cur = dir.parent();
            } else {
                break;
            }
        }
        if let Some(parent) = exe.parent() {
            return parent.join("kernels");
        }
    }
    std::env::current_dir()
        .unwrap_or_else(|_| data_dir())
        .join("kernels")
}

/// Where an installed core lives.
///
/// Separate from the desktop shell's application bundle, and that separation is
/// the point. The shell is 12 MB and the core is 134 MB compressed; they are
/// versioned apart, and putting the core inside the shell's bundle would break
/// the shell's code signature every time the core was replaced — a signed
/// application whose contents changed underneath it is one macOS refuses to
/// launch, with a message about damage rather than about signing.
///
/// So the shell is a signed bundle that stays as it was shipped, and the core
/// is data next to the profiles. `fury-agent install-core` puts it here.
///
/// On macOS the directory ends in `.noindex`, because Spotlight indexes a
/// `.app` as an application and the core showed up in search as a second
/// thing called Fury beside the one the user opens. Spotlight lists nothing
/// under a `.noindex` directory (dock_dir has relied on that since 12.10.2026).
///
/// It was `core.bundle` from 0.2.x to 0.7.0, on the belief that Spotlight does
/// not look inside a package. It does: on 26.11.2026 `mdfind` listed
/// core.bundle/Fury.app as an application, and the 0.7.0 core, the first with
/// Fury's own icon, would have made that a second Fury in every search. A
/// `.metadata_never_index` file does not help either (macOS 26 indexed a
/// bundle with one). install_core::migrate_legacy_dir moves an existing core.
///
/// Elsewhere it stays `core.bundle`: there is no Spotlight there, and on
/// Windows a rename fails while any file in the directory is open.
pub fn core_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        data_dir().join("core.noindex")
    }
    #[cfg(not(target_os = "macos"))]
    {
        data_dir().join("core.bundle")
    }
}

/// Which release the installed core came from, written by install_core.
///
/// Beside core.bundle rather than in it: an install replaces that directory
/// whole, and the record must describe whatever is there after it.
pub fn core_release_file() -> PathBuf {
    data_dir().join("core.release")
}

/// Where a core installed by an earlier version may sit, oldest first:
/// `core` until 0.2.x everywhere, and on macOS `core.bundle` until 0.7.0.
///
/// Renamed rather than left: two copies of a 544 MB browser is not a tidy way
/// to change a directory name, and a core the agent no longer looks at is a
/// browser that silently stops being used.
pub fn legacy_core_dirs() -> Vec<PathBuf> {
    let core = data_dir().join("core");
    #[cfg(target_os = "macos")]
    {
        vec![core, data_dir().join("core.bundle")]
    }
    #[cfg(not(target_os = "macos"))]
    {
        vec![core]
    }
}

/// Where each profile's copy of the core, named after the profile, is made
/// for the macOS Dock (dock.rs).
///
/// `.noindex`, not `.bundle`: measured 12.10.2026, Spotlight lists
/// core.bundle/Fury.app as an application despite what core_dir says, and
/// lists nothing under a `.noindex` directory (core/src/out/*.noindex holds
/// several Fury.app and none appears). A clone per profile in search would be
/// a list of fake applications named after accounts.
pub fn dock_dir() -> PathBuf {
    data_dir().join("dock.noindex")
}

/// Where a profile's browser data lives between runs.
pub fn profile_dir(profile_id: &str) -> PathBuf {
    data_dir().join("profiles").join(profile_id)
}

/// Checks whether a filesystem metadata entry is a symlink or Windows reparse point.
pub fn is_reparse_or_symlink(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    false
}

/// Root directory for ephemeral per-launch browser temp directories (never synced in profile bundles).
pub fn runtime_tmp_root() -> PathBuf {
    data_dir().join("runtime-tmp")
}

fn validate_runtime_profile_id(profile_id: &str) -> std::io::Result<()> {
    let trimmed = profile_id.trim();
    let mut comps = std::path::Path::new(trimmed).components();
    let ok = match (comps.next(), comps.next()) {
        (Some(std::path::Component::Normal(_)), None) => {
            !trimmed.is_empty()
                && !trimmed.contains(['/', '\\', ':', '\0'])
                && !trimmed.ends_with([' ', '.'])
        }
        _ => false,
    };
    if !ok {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("invalid profile id for runtime tmp dir: {profile_id:?}"),
        ));
    }
    Ok(())
}

/// Owns the temporary directory for one browser launch.
pub struct RuntimeTmpDir {
    path: PathBuf,
}

impl RuntimeTmpDir {
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for RuntimeTmpDir {
    fn drop(&mut self) {
        let Some(root) = self.path.parent() else {
            return;
        };
        if std::fs::symlink_metadata(root)
            .is_ok_and(|meta| meta.is_dir() && !is_reparse_or_symlink(&meta))
            && std::fs::symlink_metadata(&self.path)
                .is_ok_and(|meta| meta.is_dir() && !is_reparse_or_symlink(&meta))
        {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// Prepares a clean, owner-only runtime temp directory outside the synced profile folder.
pub fn prepare_runtime_tmp_dir(profile_id: &str) -> std::io::Result<RuntimeTmpDir> {
    validate_runtime_profile_id(profile_id)?;
    let root = runtime_tmp_root();
    std::fs::create_dir_all(&root)?;
    let meta = std::fs::symlink_metadata(&root)?;
    if !meta.is_dir() || is_reparse_or_symlink(&meta) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "runtime-tmp root must be a real directory",
        ));
    }
    fury_platform::perms::owner_only_dir(&root)?;

    // Windows background transfers may keep files from an earlier launch open
    // after the browser exits. Each launch owns a new directory.
    let dir = root.join(uuid::Uuid::now_v7().to_string());
    std::fs::create_dir(&dir)?;
    let runtime = RuntimeTmpDir { path: dir };
    fury_platform::perms::owner_only_dir(runtime.path())?;
    Ok(runtime)
}

/// Removes any leftover runtime temp subdirectories when the agent starts with no browsers running.
pub fn cleanup_orphan_runtime_tmp_dirs() {
    let root = runtime_tmp_root();
    let Ok(meta) = std::fs::symlink_metadata(&root) else {
        return;
    };
    if is_reparse_or_symlink(&meta) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(&root) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if let Ok(em) = std::fs::symlink_metadata(&p) {
            if is_reparse_or_symlink(&em) {
                let _ = std::fs::remove_file(&p);
            } else if em.is_dir() {
                let _ = std::fs::remove_dir_all(&p);
            } else {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
}

/// Where named blocklists are kept.
///
/// Files rather than database rows. A published list is a hundred thousand
/// domains; copying that into every profile that uses it would be the same
/// megabytes stored fifty times, and the profile row would stop being something
/// a person can read.
pub fn blocklists_dir() -> PathBuf {
    data_dir().join("blocklists")
}

/// The IP geolocation database the exit check reads country, city, zone and
/// coordinates from (geodb.rs): DB-IP's free City Lite, refreshed monthly.
pub fn geo_db_file() -> PathBuf {
    data_dir().join("geo").join("dbip-city-lite.mmdb")
}

/// Saved profile templates (docs/16 5.6): one JSON file, a few kilobytes. A
/// template is a named set of answers to the batch dialog — proxy, tags,
/// stage, sites, languages — not a profile, and not a table.
pub fn templates_file() -> PathBuf {
    data_dir().join("templates.json")
}

/// Farming plans and where each profile is in them (farm.rs): one JSON file,
/// rewritten when it changes.
pub fn farms_file() -> PathBuf {
    data_dir().join("farms.json")
}

/// Bookmark sets and the profiles each is given to (bookmarks.rs): one JSON
/// file, rewritten when a set is saved or deleted.
pub fn bookmarks_file() -> PathBuf {
    data_dir().join("bookmarks.json")
}

/// Client-level proxy, IP query channel, and gateway auto-start preferences.
pub fn client_network_file() -> PathBuf {
    data_dir().join("client_network.json")
}

/// The developer keys this machine generated for extensions imported without
/// one, by extension name (ext.rs, `stage`): reinstalling the same extension
/// keeps its id, and with it the storage its logins live in.
pub fn extension_keys_file() -> PathBuf {
    data_dir().join("extension-keys.json")
}

/// Where this profile's unpacked extensions sit.
///
/// INSIDE the profile directory, which means the team bundle carries them
/// without anything extra being written — and it means every profile has its
/// own copy at its own path. That would normally give the same extension a
/// different id in every profile; `ext::install` writes the developer key into
/// the manifest so it does not. See `agent/src/ext.rs`.
///
/// The space in the name is deliberate: Chromium's own directories under a
/// profile are `Local Extension Settings`, `Extension Rules`, `Extension
/// State`. A bare `Extensions` would collide with the one Chromium creates for
/// packed extensions it manages itself.
pub fn extensions_dir(profile_id: &str) -> PathBuf {
    profile_dir(profile_id).join(EXTENSIONS_DIR)
}

/// The name of [`extensions_dir`] inside a profile directory.
pub const EXTENSIONS_DIR: &str = "Fury Extensions";

/// Where the desktop shell reaches this agent.
///
/// A Unix socket on macOS, a named pipe on Windows. Both this and the shell
/// call the same function in `fury_platform::dirs`, which is the point — the
/// two find each other by computing the same address from the same inputs, and
/// there is no discovery step to fall back on if they disagree.
pub use fury_platform::dirs::ipc_endpoint;

/// Creates the data directory if needed, readable only by this user.
///
/// The directory holds cookie jars for live accounts. World-readable would be a
/// gift to anything else running on the machine.
pub fn ensure_data_dir() -> std::io::Result<PathBuf> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir)?;
    fury_platform::perms::owner_only_dir(&dir)?;
    Ok(dir)
}

/// Where the agent writes its log, once [`crate::logging`] has made it.
///
/// Inside the data directory rather than beside the application: the agent is
/// a separate process that outlives the window, and its log belongs with the
/// profiles it is holding, in a directory that is already owner-only.
pub fn log_file() -> PathBuf {
    data_dir().join("logs").join("agent.log")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_locked_temp_file_from_a_previous_launch_does_not_block_the_next_launch() {
        use std::os::windows::fs::OpenOptionsExt;

        let _guard = crate::ENV.lock().unwrap_or_else(|e| e.into_inner());
        let old_home = std::env::var_os("FURY_HOME");
        let scratch = std::env::temp_dir().join(format!("fury-runtime-test-{}", uuid::Uuid::now_v7()));
        unsafe { std::env::set_var("FURY_HOME", &scratch) };

        let profile_id = "profile-with-old-download";
        let legacy_dir = runtime_tmp_root().join(profile_id);
        std::fs::create_dir_all(&legacy_dir).unwrap();
        fury_platform::perms::owner_only_dir(&legacy_dir).unwrap();
        let locked_path = legacy_dir.join("previous-download.tmp");
        let locked = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(3) // FILE_SHARE_READ | FILE_SHARE_WRITE, without delete sharing.
            .open(&locked_path)
            .unwrap();
        assert_eq!(std::fs::remove_file(&locked_path).unwrap_err().raw_os_error(), Some(32));

        let first = prepare_runtime_tmp_dir(profile_id).unwrap();
        let second = prepare_runtime_tmp_dir(profile_id).unwrap();
        let first_path = first.path().to_path_buf();
        let second_path = second.path().to_path_buf();
        assert_ne!(first_path, second_path);
        assert!(locked_path.is_file());
        drop(first);
        assert!(!first_path.exists());
        assert!(second_path.is_dir());
        drop(second);
        assert!(!second_path.exists());
        drop(locked);
        cleanup_orphan_runtime_tmp_dirs();
        assert!(!legacy_dir.exists());

        unsafe {
            match old_home {
                Some(value) => std::env::set_var("FURY_HOME", value),
                None => std::env::remove_var("FURY_HOME"),
            }
        }
        std::fs::remove_dir_all(scratch).unwrap();
    }

    // The address itself is tested in fury_platform::dirs, which is now the
    // only place that computes it.

    #[test]
    fn the_core_is_out_of_spotlight_so_search_shows_one_fury() {
        // The whole reason for the extension. Losing it silently would put a
        // second "Fury" in everybody's Spotlight and nobody would connect the
        // two.
        let want = if cfg!(target_os = "macos") { "noindex" } else { "bundle" };
        assert_eq!(
            core_dir().extension().and_then(|e| e.to_str()),
            Some(want),
            "core_dir must keep its extension — see the note on it"
        );
        assert!(!legacy_core_dirs().contains(&core_dir()));
    }

    #[test]
    fn an_installed_core_is_under_the_same_root() {
        // "Wipe Fury" has to remove the browser as well, or 134 MB survives an
        // uninstall in a directory nobody would think to look in.
        assert!(core_dir().starts_with(data_dir()));
    }

    #[test]
    fn the_data_a_backup_needs_lives_under_one_root() {
        let root = data_dir();
        assert!(db_path().starts_with(&root));
        assert!(profile_dir("abc").starts_with(&root));
        // The socket is explicitly not here: it is a runtime object, and
        // copying one into a backup would be meaningless.
    }

    #[test]
    fn kernels_dir_honors_explicit_env_and_avoids_appdata() {
        let _guard = crate::ENV.lock().unwrap_or_else(|e| e.into_inner());
        let old_k = std::env::var_os("FURY_KERNELS_DIR");
        let old_h = std::env::var_os("FURY_HOME");

        let custom_dir = std::env::temp_dir().join("prism-custom-kernels");
        unsafe {
            std::env::remove_var("FURY_HOME");
            std::env::set_var("FURY_KERNELS_DIR", &custom_dir);
        }
        assert_eq!(kernels_dir(), custom_dir);

        unsafe {
            std::env::remove_var("FURY_KERNELS_DIR");
        }
        let dir = kernels_dir();
        assert!(dir.ends_with("kernels"));

        unsafe {
            if let Some(v) = old_k {
                std::env::set_var("FURY_KERNELS_DIR", v);
            }
            if let Some(v) = old_h {
                std::env::set_var("FURY_HOME", v);
            }
        }
    }
}
