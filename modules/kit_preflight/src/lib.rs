//! Project Check: inspect project requirements before Kit initializes a
//! project. Legacy projects without requirements remain compatible.

use anyhow::{Context, Result, bail};
use kit_resource::{ProjectConfig, ProjectRequirement, RequirementPhase};
use semver::{Version, VersionReq};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ready,
    Missing,
    Disabled,
    Incompatible,
    Invalid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub id: String,
    pub phase: RequirementPhase,
    pub status: Status,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub project: PathBuf,
    pub findings: Vec<Finding>,
}

impl Report {
    pub fn can_open(&self) -> bool {
        self.findings.iter().all(|finding| {
            !finding.phase.blocks_opening() || matches!(finding.status, Status::Ready)
        })
    }

    pub fn blocking(&self) -> impl Iterator<Item = &Finding> {
        self.findings.iter().filter(|finding| {
            finding.phase.blocks_opening() && !matches!(finding.status, Status::Ready)
        })
    }
}

pub fn inspect(path: &Path) -> Result<Report> {
    let file = if path.is_dir() { path.join(kit_resource::PROJECT_FILE) } else { path.to_path_buf() };
    let root = file.parent().context("project path has no folder")?.to_path_buf();
    let config = ProjectConfig::load(&file)?;
    let mut findings = Vec::new();

    if let Some(version) = config.requirements.engine.version.as_deref().filter(|v| !v.trim().is_empty()) {
        let status = match VersionReq::parse(version) {
            Ok(requirement) => match Version::parse(env!("CARGO_PKG_VERSION")) {
                Ok(current) if requirement.matches(&current) => Status::Ready,
                Ok(current) => {
                    findings.push(Finding {
                        id: "engine".into(),
                        phase: RequirementPhase::Open,
                        status: Status::Incompatible,
                        detail: format!("This project requires Kit {requirement}; this editor is {current}."),
                    });
                    return Ok(Report { project: root, findings });
                }
                Err(_) => Status::Invalid,
            },
            Err(error) => {
                findings.push(Finding {
                    id: "engine".into(),
                    phase: RequirementPhase::Open,
                    status: Status::Invalid,
                    detail: format!("Invalid Kit version requirement `{version}`: {error}."),
                });
                return Ok(Report { project: root, findings });
            }
        };
        findings.push(Finding {
            id: "engine".into(),
            phase: RequirementPhase::Open,
            status,
            detail: format!("Kit version requirement `{version}` is satisfied."),
        });
    }

    let circuits = kit_circuit::install::installed(&root).context("checking installed Circuits")?;
    for requirement in &config.requirements.circuits {
        if !requirement.required || !requirement.phase.blocks_opening() {
            continue;
        }
        let finding = circuit_finding(requirement, &circuits);
        findings.push(finding);
    }

    Ok(Report { project: root, findings })
}

fn circuit_finding(requirement: &ProjectRequirement, installed: &[kit_circuit::install::Installed]) -> Finding {
    let phase = requirement.phase;
    let Some(circuit) = installed.iter().find(|installed| installed.lock.id == requirement.id) else {
        return Finding {
            id: requirement.id.clone(),
            phase,
            status: Status::Missing,
            detail: format!("Required Circuit `{}` is not installed.", requirement.id),
        };
    };
    if !circuit.lock.enabled {
        return Finding {
            id: requirement.id.clone(),
            phase,
            status: Status::Disabled,
            detail: format!("Required Circuit `{}` is disabled.", requirement.id),
        };
    }
    if let Some(problem) = &circuit.problem {
        return Finding {
            id: requirement.id.clone(),
            phase,
            status: Status::Invalid,
            detail: format!("Required Circuit `{}` is invalid: {problem}", requirement.id),
        };
    }
    if let Some(version) = requirement.version.as_deref().filter(|version| !version.is_empty()) {
        match VersionReq::parse(version) {
            Ok(version_req) if Version::parse(&circuit.lock.version).is_ok_and(|v| version_req.matches(&v)) => {}
            Ok(_) => {
                return Finding {
                    id: requirement.id.clone(),
                    phase,
                    status: Status::Incompatible,
                    detail: format!(
                        "Circuit `{}` requires version {version}; installed version is {}.",
                        requirement.id, circuit.lock.version
                    ),
                };
            }
            Err(error) => {
                return Finding {
                    id: requirement.id.clone(),
                    phase,
                    status: Status::Invalid,
                    detail: format!("Invalid version requirement for Circuit `{}`: {error}.", requirement.id),
                };
            }
        }
    }
    Finding {
        id: requirement.id.clone(),
        phase,
        status: Status::Ready,
        detail: format!("Circuit `{}` is ready.", requirement.id),
    }
}

pub fn ensure_open(path: &Path) -> Result<Report> {
    let report = inspect(path)?;
    if !report.can_open() {
        let details = report.blocking().map(|finding| finding.detail.as_str()).collect::<Vec<_>>().join(" ");
        bail!("Project Check blocked opening this project: {details}");
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_projects_are_openable() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("kit.project"), "[project]\ntitle = \"Legacy\"\n").unwrap();
        assert!(ensure_open(dir.path()).unwrap().can_open());
    }
}
