//! Executable lookup without invoking a shell.

use std::path::{Path, PathBuf};

use crate::{PtyError, SpawnSpec};

/// Find `name` on `PATH`. On Windows, also tries `PATHEXT` extensions when
/// `name` has none. Never searches the current working directory implicitly.
pub fn find_executable(name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    if path.components().count() > 1 || path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    let exts: Vec<String> = if cfg!(windows) && path.extension().is_none() {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
            .split(';')
            .filter(|e| !e.is_empty())
            .map(str::to_owned)
            .collect()
    } else {
        vec![String::new()]
    };
    let dirs = std::env::var_os("PATH")?;
    std::env::split_paths(&dirs)
        .filter(|d| d.is_absolute())
        .flat_map(|d| exts.iter().map(move |e| d.join(format!("{name}{e}"))))
        .find(|p| p.is_file())
}

pub(crate) fn resolve_program(program: &Path) -> Result<PathBuf, PtyError> {
    let name = program.to_string_lossy();
    find_executable(&name).ok_or_else(|| PtyError::ExecutableNotFound(name.into_owned()))
}

/// Default interactive shell: PowerShell 7 if installed, otherwise Windows
/// PowerShell, otherwise `cmd.exe`. On non-Windows, `$SHELL` or `/bin/sh`.
pub fn resolve_default_shell() -> SpawnSpec {
    if cfg!(windows) {
        for candidate in ["pwsh.exe", "powershell.exe"] {
            if let Some(p) = find_executable(candidate) {
                return SpawnSpec::new(p).arg("-NoLogo");
            }
        }
        SpawnSpec::new(find_executable("cmd.exe").unwrap_or_else(|| "cmd.exe".into()))
    } else {
        SpawnSpec::new(std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_executable_is_reported() {
        assert!(find_executable("definitely-not-a-real-program-xyz").is_none());
        let err = resolve_program(Path::new("definitely-not-a-real-program-xyz")).unwrap_err();
        assert!(matches!(err, PtyError::ExecutableNotFound(_)));
    }

    #[cfg(windows)]
    #[test]
    fn finds_cmd_with_and_without_extension() {
        assert!(find_executable("cmd").is_some());
        assert!(find_executable("cmd.exe").is_some());
    }
}
