//! Hook input -> contract event payloads.
//!
//! The mapping itself is shared with the server (`workspace_core::hook_event_mapping`,
//! where its tests live). This module adds the one part that needs this machine's file
//! system: turning the path of an edited file into a path relative to the project root.

use std::path::{Path, PathBuf};

pub use workspace_core::hook_event_mapping::*;

/// Path of an edited file relative to the project root, with forward slashes. A file
/// outside the root keeps its absolute path with the home folder shortened to `~`.
pub fn rel_path(root: &Path, cwd: Option<&Path>, file: &str) -> String {
    let p = Path::new(file);
    let abs: PathBuf = if p.is_absolute() {
        p.to_path_buf()
    } else {
        match cwd {
            Some(c) => c.join(p),
            None => return file.replace('\\', "/"),
        }
    };
    if let Ok(rel) = abs.strip_prefix(root) {
        return rel.to_string_lossy().replace('\\', "/");
    }
    // The root is stored canonical; the tool may have used a symlinked spelling.
    if let Ok(canon) = std::fs::canonicalize(&abs)
        && let Ok(rel) = crate::paths::simplify(canon).strip_prefix(root)
    {
        return rel.to_string_lossy().replace('\\', "/");
    }
    crate::paths::tilde(&abs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_relative_to_the_project_root() {
        let root = Path::new("/work/shop-api");
        assert_eq!(
            rel_path(root, None, "/work/shop-api/src/auth.rs"),
            "src/auth.rs"
        );
        assert_eq!(
            rel_path(root, Some(Path::new("/work/shop-api/src")), "db/mod.rs"),
            "src/db/mod.rs"
        );
        assert_eq!(
            rel_path(root, None, "db/mod.rs"),
            "db/mod.rs",
            "no cwd: kept as given"
        );
        assert_eq!(rel_path(root, None, "/etc/hosts"), "/etc/hosts");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_spelling_of_the_root_is_resolved() {
        let base = crate::outbox::testutil::scratch("relpath-symlink");
        let real = base.join("real");
        std::fs::create_dir_all(real.join("src")).unwrap();
        std::fs::write(real.join("src/a.rs"), "x").unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let root = crate::paths::canonical(&real);
        let via_link = link.join("src/a.rs");
        assert_eq!(
            rel_path(&root, None, &via_link.to_string_lossy()),
            "src/a.rs"
        );
    }
}
