// Fork-owned download-root resolution.
//
// Honours the per-user external storage preference and leaves an unencrypted
// hint so the local-data-reset path can clean the directory before the DEK is
// available. Included into the `commands` module so the helpers share the
// command-layer imports.

/// Resolve the download root directory, respecting the user's external storage
/// preference when configured.
pub(crate) async fn resolve_download_root(
    app_handle: &tauri::AppHandle,
    state: &AppHandleState,
) -> Result<std::path::PathBuf, String> {
    if let Some(prefs) = load_fork_account_preferences(&state.inner, &state.app_data_dir).await?
        && prefs.use_external_storage
        && !prefs.external_storage_path.trim().is_empty()
    {
        let path = std::path::PathBuf::from(&prefs.external_storage_path);
        if path.is_absolute() {
            let root = external_download_root(&path);
            // Persist the resolved path as an unencrypted hint so that
            // the local-data-reset codepath (which runs before the DEK is
            // available) can locate and clean the download directory.
            let _ = write_download_root_hint(&state.app_data_dir, &root);
            return Ok(root);
        }
    }

    // Clear any stale external-storage hint when falling back to the default.
    let _ = clear_download_root_hint(&state.app_data_dir);
    download_root(app_handle)
}

/// Resolve the download root for a folder the user chose in Settings.
///
/// The settings page shows that folder as *the* download directory, so it is
/// used as the root itself. Builds up to 0.2.8 appended `downloads` to it
/// blindly, so a user who picked the folder the app had just shown them ended
/// up with a `downloads/downloads` tree. A library written that way is lifted
/// one level so the path matches what the setting promises; nothing is ever
/// overwritten, and if any move fails the nested layout is kept and used.
fn external_download_root(chosen: &std::path::Path) -> std::path::PathBuf {
    let nested = chosen.join("downloads");
    let is_mirror = nested.join(".git").exists() || nested.join(".runtime").exists();
    if !is_mirror || chosen.components().count() < 3 {
        return chosen.to_path_buf();
    }
    match lift_nested_mirror(chosen, &nested) {
        Ok(()) => chosen.to_path_buf(),
        Err(error) => {
            tracing::warn!("Keeping the nested download root {nested:?}: {error}");
            nested
        }
    }
}

/// Move everything out of `<chosen>/downloads` into `<chosen>`, without ever
/// replacing an entry that is already there.
fn lift_nested_mirror(
    chosen: &std::path::Path,
    nested: &std::path::Path,
) -> Result<(), String> {
    let entries = std::fs::read_dir(nested)
        .map_err(|e| format!("Failed to read {}: {e}", nested.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Failed to read {}: {e}", nested.display()))?;
        let from = entry.path();
        let target = available_destination(chosen, &entry.file_name());
        std::fs::rename(&from, &target).map_err(|e| {
            format!("Failed to move {} to {}: {e}", from.display(), target.display())
        })?;
    }
    // Only succeeds once every entry moved; a leftover keeps the nested tree
    // intact and is reported to the caller as a failure.
    std::fs::remove_dir(nested)
        .map_err(|e| format!("{} is not empty after the move: {e}", nested.display()))
}

/// `<chosen>/<name>`, or the first free `-legacy` variant of it.
///
/// The suffix goes before the extension so a displaced `notes.txt` does not
/// turn into `notes.txt-legacy`.
fn available_destination(chosen: &std::path::Path, name: &std::ffi::OsStr) -> std::path::PathBuf {
    let direct = chosen.join(name);
    if !direct.exists() {
        return direct;
    }

    let path = std::path::Path::new(name);
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_string_lossy().into_owned());
    let extension = path
        .extension()
        .map(|extension| extension.to_string_lossy().into_owned());
    let with_suffix = |suffix: &str| match &extension {
        Some(extension) => chosen.join(format!("{stem}-{suffix}.{extension}")),
        None => chosen.join(format!("{stem}-{suffix}")),
    };

    for index in 0..100 {
        let candidate = if index == 0 {
            with_suffix("legacy")
        } else {
            with_suffix(&format!("legacy{index}"))
        };
        if !candidate.exists() {
            return candidate;
        }
    }
    with_suffix(&format!("legacy{}", std::process::id()))
}

pub(crate) async fn load_fork_account_preferences(
    state: &cfms_service::state::AppState,
    app_data: &std::path::Path,
) -> Result<Option<cfms_core::UserPreference>, String> {
    if let (Some(server_addr), Some(user_id), Some(dek)) = (
        state.server_address.read().await.clone(),
        state.user_id.read().await.clone(),
        state.dek.read().await.clone(),
    ) {
        let server_hash = cfms_core::get_server_hash(&server_addr);
        let app_data = app_data.to_path_buf();
        let prefs = tokio::task::spawn_blocking(move || {
            cfms_service::user_preferences::load(&app_data, &server_hash, &user_id, Some(&*dek))
        })
        .await
        .map_err(|e| format!("Failed to load account preferences: {e}"))?
        .map_err(|e| format!("Failed to load account preferences: {e}"))?;
        return Ok(Some(prefs));
    }
    Ok(None)
}

const DOWNLOAD_ROOT_HINT_NAME: &str = ".cfms-download-root";

fn download_root_hint_path(app_data: &std::path::Path) -> std::path::PathBuf {
    app_data.join(DOWNLOAD_ROOT_HINT_NAME)
}

fn write_download_root_hint(
    app_data: &std::path::Path,
    root: &std::path::Path,
) -> Result<(), String> {
    let path = download_root_hint_path(app_data);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    std::fs::write(&path, root.to_string_lossy().as_bytes())
        .map_err(|e| format!("Failed to write download-root hint: {e}"))
}

fn clear_download_root_hint(app_data: &std::path::Path) -> Result<(), String> {
    let path = download_root_hint_path(app_data);
    if path.exists() {
        std::fs::remove_file(&path)
            .map_err(|e| format!("Failed to remove download-root hint: {e}"))?;
    }
    Ok(())
}

pub(crate) fn resolve_download_subdirectory(
    mut root: std::path::PathBuf,
    relative_path: &str,
) -> Result<std::path::PathBuf, String> {
    for raw_part in relative_path.split(['/', '\\']) {
        let part = raw_part.trim();
        if part.is_empty() || part == "." {
            continue;
        }

        if part == ".." || part.contains(':') || part.contains('\0') {
            return Err("Invalid download directory path".to_string());
        }

        root.push(part);
    }

    Ok(root)
}

#[cfg(test)]
mod fork_account_preferences_tests {
    use super::*;

    #[test]
    fn treats_the_chosen_folder_as_the_download_root() {
        let dir = tempfile::tempdir().unwrap();
        let chosen = dir.path().join("CFMS");
        std::fs::create_dir_all(&chosen).unwrap();

        // Nothing nested yet: the folder the settings page shows is the root.
        assert_eq!(external_download_root(&chosen), chosen);
    }

    #[test]
    fn lifts_a_legacy_nested_mirror_instead_of_nesting_another_level() {
        let dir = tempfile::tempdir().unwrap();
        let chosen = dir.path().join("downloads");
        let mirror = chosen.join("downloads");
        std::fs::create_dir_all(mirror.join(".git")).unwrap();
        std::fs::create_dir_all(mirror.join("notes")).unwrap();
        std::fs::write(mirror.join("notes").join("a.txt"), b"hello").unwrap();
        // A name already present at the destination must survive untouched.
        std::fs::write(chosen.join("notes-keep.txt"), b"keep").unwrap();
        std::fs::write(mirror.join("notes-keep.txt"), b"moved").unwrap();

        assert_eq!(external_download_root(&chosen), chosen);
        assert!(chosen.join(".git").is_dir());
        assert_eq!(
            std::fs::read_to_string(chosen.join("notes").join("a.txt")).unwrap(),
            "hello"
        );
        assert_eq!(
            std::fs::read_to_string(chosen.join("notes-keep.txt")).unwrap(),
            "keep"
        );
        assert_eq!(
            std::fs::read_to_string(chosen.join("notes-keep-legacy.txt")).unwrap(),
            "moved"
        );
        assert!(!mirror.exists());
    }

    #[tokio::test]
    async fn uses_account_id_for_external_storage_and_auto_check_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let state = cfms_service::state::AppState::new();
        let server = "example.invalid";
        let user_id = "account-id";
        let key = [42; cfms_core::constants::KEY_LEN];
        let prefs = cfms_core::UserPreference {
            use_external_storage: true,
            external_storage_path: dir.path().to_string_lossy().into_owned(),
            file_auto_update_enabled: true,
            ..Default::default()
        };
        cfms_service::user_preferences::update(
            dir.path(),
            &cfms_core::get_server_hash(server),
            user_id,
            &key,
            |stored| {
                *stored = prefs.clone();
                Ok(())
            },
        )
        .unwrap();
        *state.server_address.write().await = Some(server.into());
        *state.user_id.write().await = Some(user_id.into());
        *state.username.write().await = Some("different-name".into());
        *state.dek.write().await = Some(zeroize::Zeroizing::new(key));

        let loaded = load_fork_account_preferences(&state, dir.path())
            .await
            .unwrap()
            .unwrap();
        assert!(loaded.use_external_storage);
        assert_eq!(loaded.external_storage_path, prefs.external_storage_path);
        assert!(loaded.file_auto_update_enabled);
    }
}
