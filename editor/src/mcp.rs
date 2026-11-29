//! The MCP Circuit's local server (`kit.mcp`), when a project has it.
//!
//! MCP is a Circuit, not part of Kit: the server program comes only from the
//! project's installed, enabled `kit.mcp` Circuit (its signed native entry for
//! this computer, verified by [`kit_circuit::native::prepare`]). Kit never
//! ships, builds or looks for a `kit-mcp` of its own. When the Circuit isn't
//! installed, is disabled, or has no server for this computer, nothing runs
//! and no error is shown.

use anyhow::{Context, Result, bail};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

pub const CIRCUIT_ID: &str = "kit.mcp";

pub struct McpProcess {
    child: Child,
    pub address: String,
    project_root: PathBuf,
    /// The verified server program (a stable per-user copy, so AI clients
    /// configured to run it keep working after Kit closes).
    pub executable: PathBuf,
}

/// Is the MCP Circuit installed and enabled in this project?
pub fn circuit_enabled(project_root: &Path) -> bool {
    kit_circuit::install::installed(project_root).ok().is_some_and(|circuits| {
        circuits.iter().any(|c| c.lock.id == CIRCUIT_ID && c.lock.enabled && c.problem.is_none())
    })
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[cfg(not(unix))]
fn make_executable(_: &Path) -> Result<()> {
    Ok(())
}

/// The installed Circuit's verified server, copied to
/// `<Kit settings>/circuits/kit.mcp/<version>/<sha256>/`.
pub fn server_from_circuit(project_root: &Path) -> Result<PathBuf> {
    let prepared = kit_circuit::native::prepare(project_root, CIRCUIT_ID)?;
    let name = prepared.library.file_name().context("MCP server has no file name")?.to_owned();
    let dir = crate::export::config_dir()
        .context("no Kit settings folder")?
        .join("circuits")
        .join(CIRCUIT_ID)
        .join(&prepared.version)
        .join(&prepared.package_sha256[..16.min(prepared.package_sha256.len())]);
    let dest = dir.join(&name);
    let bytes = std::fs::read(&prepared.library)?;
    let current = std::fs::read(&dest).ok();
    if current.as_deref() != Some(bytes.as_slice()) {
        std::fs::create_dir_all(&dir)?;
        let partial = dir.join(format!(".{}.partial", name.to_string_lossy()));
        std::fs::write(&partial, &bytes)?;
        make_executable(&partial)?;
        std::fs::rename(&partial, &dest)?;
    }
    Ok(dest)
}

impl McpProcess {
    pub fn start(project_root: &Path) -> Result<Self> {
        let project_root = project_root.canonicalize()?;
        let executable = server_from_circuit(&project_root)?;
        let address = format!("127.0.0.1:{}", port_for(&project_root));
        let mut child = Command::new(&executable)
            .args(["--tcp", &address, "--project-root"])
            .arg(&project_root)
            .current_dir(&project_root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("starting {}", executable.display()))?;

        for _ in 0..20 {
            if let Some(status) = child.try_wait()? {
                bail!("the MCP server exited while starting ({status})");
            }
            if TcpStream::connect(&address).is_ok() {
                return Ok(Self { child, address, project_root, executable });
            }
            thread::sleep(Duration::from_millis(25));
        }
        let _ = child.kill();
        let _ = child.wait();
        bail!("the MCP server did not open {address}")
    }

    pub fn is_for(&self, project_root: &Path) -> bool {
        self.project_root == project_root
    }

    pub fn stopped(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    pub fn exited(&mut self) -> Result<bool> {
        Ok(self.child.try_wait()?.is_some())
    }
}

impl Drop for McpProcess {
    fn drop(&mut self) {
        self.stopped();
    }
}

fn port_for(root: &Path) -> u16 {
    let mut hash = 2166136261u32;
    for byte in root.to_string_lossy().as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(16777619);
    }
    42000 + (hash % 10000) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_runs_without_the_circuit() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!circuit_enabled(dir.path()));
        let err = McpProcess::start(dir.path()).err().expect("no Circuit, no server");
        assert!(format!("{err:#}").to_lowercase().contains("not installed"), "{err:#}");
    }
}
