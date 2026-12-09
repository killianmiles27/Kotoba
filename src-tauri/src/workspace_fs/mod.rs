use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountMode {
    ReadOnly,
    ReadWriteNoDelete,
    ReadWrite,
}

impl MountMode {
    pub fn parse(value: &str) -> Self {
        match value {
            "read_write_no_delete" | "read-write-no-delete" => Self::ReadWriteNoDelete,
            "read_write" | "rw" => Self::ReadWrite,
            "read_only" | "ro" => Self::ReadOnly,
            _ => Self::ReadOnly,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::ReadWriteNoDelete => "read_write_no_delete",
            Self::ReadWrite => "read_write",
        }
    }
}

/// Resolve an untrusted relative path, checking every existing ancestor for symlink escapes.
pub fn resolve_scoped_path(root: &Path, rel: &str, must_exist: bool) -> Result<PathBuf, String> {
    let root = fs::canonicalize(root).map_err(|e| format!("Invalid root: {e}"))?;
    if !root.is_dir() {
        return Err("Root is not a directory".into());
    }
    let path = Path::new(rel);
    // Reject both platform-specific absolute paths and Windows separators/prefixes on Unix.
    if path.is_absolute()
        || rel.starts_with(['/', '\\'])
        || rel.contains('\\')
        || rel
            .split('/')
            .any(|part| part == ".." || part.contains(':'))
    {
        return Err("Path must be relative and cannot traverse outside the root".into());
    }
    let mut current = root.clone();
    for component in path.components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(part) => current.push(part),
            _ => return Err("Invalid path component".into()),
        }
        match fs::symlink_metadata(&current) {
            Ok(_) => {
                current =
                    fs::canonicalize(&current).map_err(|e| format!("Cannot resolve path: {e}"))?;
                if !current.starts_with(&root) {
                    return Err("Path escapes the root".into());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !must_exist => {}
            Err(e) => return Err(format!("Cannot resolve path: {e}")),
        }
    }
    if must_exist && !current.exists() {
        return Err("Path does not exist".into());
    }
    Ok(current)
}

fn writable(mode: MountMode) -> Result<(), String> {
    if mode == MountMode::ReadOnly {
        Err("Mount is read-only".into())
    } else {
        Ok(())
    }
}

/// Display label for the mount root itself, so an error string never reads
/// `cannot read : …` when `rel_path` is empty.
fn rel_label(rel_path: &str) -> &str {
    if rel_path.is_empty() {
        "."
    } else {
        rel_path
    }
}

/// Create the missing ancestors of an already-scoped `path` one component at a
/// time, re-canonicalizing after each step. `resolve_scoped_path` has already
/// rejected pre-existing symlink escapes; this narrows the remaining TOCTOU
/// window so a directory swapped for a symlink mid-way cannot be used to write
/// outside the mount root.
fn create_parent_dirs(root: &Path, path: &Path) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    let root = fs::canonicalize(root).map_err(|e| format!("invalid root: {e}"))?;
    if !parent.starts_with(&root) {
        return Err("path escapes the root".into());
    }
    let relative = parent
        .strip_prefix(&root)
        .map_err(|_| "path escapes the root".to_string())?;
    let mut current = root.clone();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err("invalid path component".into());
        };
        current.push(part);
        if !current.is_dir() {
            fs::create_dir(&current)
                .map_err(|e| format!("cannot create directory {}: {e}", current.display()))?;
        }
        let resolved = fs::canonicalize(&current)
            .map_err(|e| format!("cannot resolve directory {}: {e}", current.display()))?;
        if !resolved.starts_with(&root) {
            return Err("path escapes the root".into());
        }
        current = resolved;
    }
    Ok(())
}

pub fn fs_list(root: &Path, rel_path: &str, max_entries: usize) -> Result<Value, String> {
    let label = rel_label(rel_path);
    let path = resolve_scoped_path(root, rel_path, true)
        .map_err(|e| format!("cannot list {label}: {e}"))?;
    let mut entries = Vec::new();
    for entry in fs::read_dir(&path).map_err(|e| format!("cannot list {label}: {e}"))? {
        let entry = entry.map_err(|e| format!("cannot list {label}: {e}"))?;
        let ty = entry
            .file_type()
            .map_err(|e| format!("cannot list {label}: {e}"))?;
        entries.push(json!({"name": entry.file_name().to_string_lossy(), "is_dir": ty.is_dir(), "is_file": ty.is_file(), "is_symlink": ty.is_symlink()}));
    }
    entries.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let truncated = entries.len() > max_entries;
    entries.truncate(max_entries);
    Ok(json!({"entries": entries, "truncated": truncated}))
}

pub fn fs_read(root: &Path, rel_path: &str, max_bytes: usize) -> Result<Value, String> {
    let label = rel_label(rel_path);
    let path = resolve_scoped_path(root, rel_path, true)
        .map_err(|e| format!("cannot read {label}: {e}"))?;
    let file = fs::File::open(&path).map_err(|e| format!("cannot read {label}: {e}"))?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {label}: {e}"))?;
    if bytes.len() > max_bytes {
        return Err(format!(
            "cannot read {label}: file is larger than the {max_bytes} byte limit"
        ));
    }
    let content = String::from_utf8(bytes)
        .map_err(|e| format!("cannot read {label}: file is not UTF-8: {e}"))?;
    Ok(json!({"content": content}))
}

pub fn fs_write(
    root: &Path,
    mode: MountMode,
    rel_path: &str,
    content: &str,
) -> Result<Value, String> {
    writable(mode)?;
    let label = rel_label(rel_path);
    let path = resolve_scoped_path(root, rel_path, false)
        .map_err(|e| format!("cannot write {label}: {e}"))?;
    // Agents routinely create files in folders that do not exist yet; make the
    // missing ancestors inside the root instead of failing with a bare OS error.
    create_parent_dirs(root, &path).map_err(|e| format!("cannot write {label}: {e}"))?;
    fs::write(&path, content).map_err(|e| format!("cannot write {label}: {e}"))?;
    Ok(json!({"success": true, "bytes_written": content.len()}))
}

pub fn fs_edit_patch(
    root: &Path,
    mode: MountMode,
    rel_path: &str,
    old_str: &str,
    new_str: &str,
) -> Result<Value, String> {
    writable(mode)?;
    if old_str.is_empty() {
        return Err("Search text cannot be empty".into());
    }
    let label = rel_label(rel_path);
    let path = resolve_scoped_path(root, rel_path, true)
        .map_err(|e| format!("cannot edit {label}: {e}"))?;
    let content = fs::read_to_string(&path).map_err(|e| format!("cannot edit {label}: {e}"))?;
    if content.match_indices(old_str).count() != 1 {
        return Err("Search text must occur exactly once".into());
    }
    fs::write(&path, content.replacen(old_str, new_str, 1))
        .map_err(|e| format!("cannot edit {label}: {e}"))?;
    Ok(json!({"success": true}))
}

pub fn fs_move(
    root: &Path,
    mode: MountMode,
    from_rel: &str,
    to_rel: &str,
) -> Result<Value, String> {
    // Moving removes the original name, and overwriting removes the destination.
    if mode != MountMode::ReadWrite {
        return Err("Mount does not permit moving or deleting".into());
    }
    let from_label = rel_label(from_rel);
    let to_label = rel_label(to_rel);
    let failed = |e: String| format!("cannot move {from_label} to {to_label}: {e}");
    let from = resolve_scoped_path(root, from_rel, true).map_err(failed)?;
    let to = resolve_scoped_path(root, to_rel, false).map_err(failed)?;
    let canonical_root = fs::canonicalize(root)
        .map_err(|e| format!("cannot move {from_label} to {to_label}: {e}"))?;
    if from == canonical_root || to == canonical_root {
        return Err("Cannot move the mount root".into());
    }
    if to.exists() {
        return Err("Destination already exists".into());
    }
    fs::rename(from, to).map_err(|e| failed(e.to_string()))?;
    Ok(json!({"success": true}))
}

pub fn fs_delete(root: &Path, mode: MountMode, rel_path: &str) -> Result<Value, String> {
    if mode != MountMode::ReadWrite {
        return Err("Mount does not permit deleting".into());
    }
    let label = rel_label(rel_path);
    let path = resolve_scoped_path(root, rel_path, true)
        .map_err(|e| format!("cannot delete {label}: {e}"))?;
    if path == fs::canonicalize(root).map_err(|e| format!("cannot delete {label}: {e}"))? {
        return Err("Cannot delete the mount root".into());
    }
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
    .map_err(|e| format!("cannot delete {label}: {e}"))?;
    Ok(json!({"success": true}))
}

pub async fn pick_folder_native() -> Result<Option<String>, String> {
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut c = tokio::process::Command::new("powershell");
        c.args(["-NoProfile", "-STA", "-Command", "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.FolderBrowserDialog; if ($d.ShowDialog() -eq 'OK') { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8; [Console]::Write($d.SelectedPath) }"]);
        c
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut c = tokio::process::Command::new("osascript");
        c.args(["-e", "POSIX path of (choose folder)"]);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut c = tokio::process::Command::new("zenity");
        c.args(["--file-selection", "--directory"]);
        c
    };
    let output = command.output().await.map_err(|e| e.to_string())?;
    if !output.status.success() {
        #[cfg(target_os = "macos")]
        if String::from_utf8_lossy(&output.stderr).contains("-128") {
            return Ok(None);
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        if output.status.code() == Some(1) {
            return Ok(None);
        }
        return Err(format!(
            "Folder picker failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let selected = String::from_utf8(output.stdout).map_err(|e| e.to_string())?;
    let selected = selected.trim_end_matches(['\r', '\n']);
    Ok(if selected.is_empty() {
        None
    } else {
        Some(selected.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!("kotoba-fs-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn rejects_traversal_and_absolute_paths() {
        let t = Temp::new();
        for path in [
            "../outside",
            "a/../../outside",
            "/tmp/x",
            "C:/outside",
            "a\\..\\outside",
        ] {
            assert!(resolve_scoped_path(&t.0, path, false).is_err(), "{path}");
        }
        assert!(resolve_scoped_path(&t.0, "new/file", false).is_ok());
        assert!(resolve_scoped_path(&t.0, "missing", true).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escapes() {
        let t = Temp::new();
        let outside = Temp::new();
        std::os::unix::fs::symlink(&outside.0, t.0.join("link")).unwrap();
        assert!(resolve_scoped_path(&t.0, "link/new", false).is_err());
        assert!(resolve_scoped_path(&t.0, "link", true).is_err());
    }
    #[test]
    fn permissions_and_operations() {
        let t = Temp::new();
        let p = &t.0;
        assert_eq!(MountMode::parse("bad"), MountMode::ReadOnly);
        for (s, m) in [
            ("ro", MountMode::ReadOnly),
            ("rw", MountMode::ReadWrite),
            ("read-write-no-delete", MountMode::ReadWriteNoDelete),
        ] {
            assert_eq!(MountMode::parse(s), m);
            assert_eq!(MountMode::parse(m.as_str()), m);
        }
        fs::write(p.join("a"), "hello").unwrap();
        for mode in [
            MountMode::ReadOnly,
            MountMode::ReadWriteNoDelete,
            MountMode::ReadWrite,
        ] {
            assert!(fs_read(p, "a", 10).is_ok());
            assert!(fs_list(p, "", 10).is_ok());
            assert_eq!(
                fs_write(p, mode, "b", "hello").is_ok(),
                mode != MountMode::ReadOnly
            );
            assert_eq!(
                fs_edit_patch(p, mode, "a", "hello", "hello").is_ok(),
                mode != MountMode::ReadOnly
            );
            fs::write(p.join("move"), "x").unwrap();
            assert_eq!(
                fs_move(p, mode, "move", "moved").is_ok(),
                mode == MountMode::ReadWrite
            );
            fs::write(p.join("delete"), "x").unwrap();
            assert_eq!(
                fs_delete(p, mode, "delete").is_ok(),
                mode == MountMode::ReadWrite
            );
        }
        assert!(fs_read(p, "a", 2).is_err());
        assert!(fs_delete(p, MountMode::ReadWrite, "").is_err());
    }

    #[test]
    fn write_creates_missing_parent_directories_inside_the_root() {
        let t = Temp::new();
        let p = &t.0;
        let written = fs_write(p, MountMode::ReadWrite, "src/deep/new.rs", "hello").unwrap();
        assert_eq!(written["bytes_written"], 5);
        assert_eq!(
            fs::read_to_string(p.join("src").join("deep").join("new.rs")).unwrap(),
            "hello"
        );
        // The new tree is reachable through the scoped reader and lister too.
        assert!(p.join("src").is_dir());
        assert_eq!(
            fs_read(p, "src/deep/new.rs", 64).unwrap()["content"],
            "hello"
        );
        assert!(fs_list(p, "src/deep", 10).is_ok());
        // Creating directories must not open a write path for read-only mounts
        // or for anything that tries to leave the root.
        assert!(fs_write(p, MountMode::ReadOnly, "ro/deep/x", "x").is_err());
        assert!(!p.join("ro").exists());
        assert!(fs_write(p, MountMode::ReadWrite, "../escape/x", "x").is_err());
    }

    #[test]
    fn io_errors_name_the_relative_path() {
        let t = Temp::new();
        let p = &t.0;
        // A file in the way of the parent directory must surface the path the
        // model asked to write, not a bare OS message.
        fs::write(p.join("blocker"), "not a directory").unwrap();
        let error = fs_write(p, MountMode::ReadWrite, "blocker/child.txt", "x").unwrap_err();
        assert!(error.contains("blocker/child.txt"), "{error}");
        // Reading a directory as a file fails at the OS level; the path stays.
        fs::create_dir(p.join("folder")).unwrap();
        let error = fs_read(p, "folder", 16).unwrap_err();
        assert!(error.contains("folder"), "{error}");
        // A resolve failure is labelled the same way.
        let error = fs_read(p, "missing.txt", 16).unwrap_err();
        assert!(error.contains("missing.txt"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn write_refuses_a_symlinked_parent_directory() {
        let t = Temp::new();
        let outside = Temp::new();
        std::os::unix::fs::symlink(&outside.0, t.0.join("link")).unwrap();
        assert!(fs_write(&t.0, MountMode::ReadWrite, "link/deep/x", "x").is_err());
        assert!(!outside.0.join("deep").exists());
    }
}
