//! Separate-process host for signed native Circuit editors.

use std::ffi::{CString, OsString};
use std::path::Path;

use anyhow::{Context, Result, bail};
use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

pub fn launch(project: &Path, id: &str) -> Result<()> {
    kit_circuit::manifest::validate_id(id)?;
    let mut command = std::process::Command::new(std::env::current_exe()?);
    command
        .arg("--native-circuit-host")
        .arg(project)
        .arg(id)
        .env("KIT_CIRCUIT_THEME", if crate::theme::is_light() { "light" } else { "dark" });
    if let Some(dir) = crate::export::config_dir() {
        command.env("KIT_CIRCUIT_CONFIG_DIR", dir);
    }
    let mut child = command.spawn().context("starting the native Circuit host")?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub fn host(args: &[OsString]) -> i32 {
    let result = run(args);
    if let Err(error) = result {
        MessageDialog::new()
            .set_level(MessageLevel::Error)
            .set_title("Circuit editor could not start")
            .set_description(format!("{error:#}"))
            .show();
        return 1;
    }
    0
}

fn run(args: &[OsString]) -> Result<()> {
    run_with_consent(args, |prompt| {
        MessageDialog::new()
            .set_level(MessageLevel::Warning)
            .set_title("Run native Circuit editor?")
            .set_description(prompt)
            .set_buttons(MessageButtons::YesNo)
            .show()
            == MessageDialogResult::Yes
    })
}

fn run_with_consent(args: &[OsString], consent: impl FnOnce(&str) -> bool) -> Result<()> {
    if args.len() != 2 {
        bail!("Expected a project and Circuit ID");
    }
    let project = std::path::PathBuf::from(&args[0]).canonicalize().context("opening project")?;
    if !project.join("kit.project").is_file() {
        bail!("Not a Kit project");
    }
    let id = args[1].to_str().context("Circuit ID is not UTF-8")?;
    let prepared = kit_circuit::native::prepare(&project, id)?;
    let prompt = format!(
        "Run native code from {} {}?\n\n\
         This code has full access to your computer and project. Its signature was verified, \
         but the publisher identity is not independently authenticated by this prompt. \
         Only continue if you trust the publisher and have verified this key fingerprint.\n\n\
         Key ID: {}\nKey SHA-256: {}\nPackage SHA-256: {}",
        prepared.id, prepared.version, prepared.key_id, prepared.publisher_key_sha256, prepared.package_sha256
    );
    if !consent(&prompt) {
        return Ok(());
    }
    let path = project.to_str().context("project path is not UTF-8")?;
    let path = CString::new(path)?;
    // Load only after signature checks and explicit user consent, in this
    // helper process. The private extracted directory outlives the library.
    unsafe {
        let library = libloading::Library::new(&prepared.library).context("loading native Circuit library")?;
        let entry: libloading::Symbol<unsafe extern "C" fn(*const std::ffi::c_char) -> i32> =
            library.get(b"kit_circuit_editor_main_v1\0").context("Circuit editor entry point is missing")?;
        let status = entry(path.as_ptr());
        if status != 0 {
            bail!("Circuit editor exited with status {status}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use kit_circuit::package::{self, PublisherKey};

    #[test]
    fn signed_native_code_runs_only_after_consent() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let project = temp.path().join("project");
        std::fs::create_dir(&source).unwrap();
        std::fs::create_dir(&project).unwrap();
        std::fs::write(project.join("kit.project"), "").unwrap();
        let platform = kit_circuit::manifest::host_platform();
        let arch = std::env::consts::ARCH;
        // The fixture library is built with the default `rustc`; when these
        // tests are cross-built (e.g. Intel macOS on Apple Silicon) it can't be
        // loaded, so the check runs on native builds only.
        let host = std::process::Command::new("rustc").arg("-vV").output().ok();
        let host = host.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        if !host.lines().any(|l| l.starts_with("host: ") && l.contains(arch)) {
            eprintln!("skipped: rustc doesn't build for {arch} here");
            return;
        }
        let filename = if cfg!(windows) {
            "test.dll"
        } else if cfg!(target_os = "macos") {
            "test.dylib"
        } else {
            "test.so"
        };
        std::fs::write(
            source.join("circuit.toml"),
            format!("schema = 1\n[circuit]\nid = \"kit.test\"\nname = \"Test\"\npublisher = \"kit\"\ndescription = \"Test\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\nkit = \">=0.0.1\"\nplatforms = [\"{platform}\"]\narchitectures = [\"{arch}\"]\npermissions = [\"native\", \"editor.ui\"]\n[entry.native]\n\"{platform}-{arch}\" = \"{filename}\"\n"),
        ).unwrap();
        let fixture = temp.path().join("fixture.rs");
        std::fs::write(
            &fixture,
            r#"
            #[no_mangle]
            pub unsafe extern "C" fn kit_circuit_editor_main_v1(project: *const std::ffi::c_char) -> i32 {
                let path = unsafe { std::ffi::CStr::from_ptr(project) }.to_str().unwrap();
                std::fs::write(std::path::Path::new(path).join("ran"), "yes").unwrap();
                0
            }
        "#,
        )
        .unwrap();
        assert!(
            std::process::Command::new("rustc")
                .arg("--crate-type=cdylib")
                .arg(&fixture)
                .arg("-o")
                .arg(source.join(filename))
                .status()
                .unwrap()
                .success()
        );
        let (manifest, bytes) = package::pack(&source).unwrap();
        let key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
        let keys = vec![PublisherKey {
            key_id: "test".into(),
            public_key: base64::engine::general_purpose::STANDARD.encode(key.verifying_key().to_bytes()),
        }];
        let release = package::release_manifest(&manifest, &bytes, None, Some(("test", &key)));
        kit_circuit::install::install(&project, &release, &bytes, &keys, "test").unwrap();
        let args = [project.as_os_str().to_owned(), OsString::from("kit.test")];
        run_with_consent(&args, |_| false).unwrap();
        assert!(!project.join("ran").exists());
        run_with_consent(&args, |prompt| prompt.contains("not independently authenticated")).unwrap();
        assert_eq!(std::fs::read(project.join("ran")).unwrap(), b"yes");
    }
}
