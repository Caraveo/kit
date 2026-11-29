use anyhow::{Context, Result, bail};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

pub struct McpProcess {
    child: Child,
    pub address: String,
    project_root: PathBuf,
}

impl McpProcess {
    pub fn start(project_root: &Path) -> Result<Self> {
        let project_root = project_root.canonicalize()?;
        let address = format!("127.0.0.1:{}", port_for(&project_root));
        let executable = executable()?;
        let mut child = Command::new(&executable)
            .args(["--tcp", &address, "--project-root"])
            .arg(&project_root)
            .current_dir(&project_root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .with_context(|| format!("starting {}", executable.display()))?;

        for _ in 0..20 {
            if let Some(status) = child.try_wait()? {
                bail!("kit-mcp exited while starting ({status})");
            }
            if TcpStream::connect(&address).is_ok() {
                return Ok(Self { child, address, project_root });
            }
            thread::sleep(Duration::from_millis(25));
        }
        let _ = child.kill();
        let _ = child.wait();
        bail!("kit-mcp did not open {address}")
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

pub fn executable() -> Result<PathBuf> {
    let current = std::env::current_exe()?;
    let name = if cfg!(windows) { "kit-mcp.exe" } else { "kit-mcp" };
    let sibling = current.parent().unwrap_or(Path::new(".")).join(name);
    if sibling.is_file() {
        return Ok(sibling);
    }
    let profile = if cfg!(debug_assertions) { "debug" } else { "release" };
    let development = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target").join(profile).join(name);
    if development.is_file() {
        return Ok(development);
    }
    bail!("kit-mcp was not found next to the editor; reinstall Kit or build the kit-mcp package")
}

fn port_for(root: &Path) -> u16 {
    let mut hash = 2166136261u32;
    for byte in root.to_string_lossy().as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(16777619);
    }
    42000 + (hash % 10000) as u16
}
