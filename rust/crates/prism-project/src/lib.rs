//! Prism Engine — project layer: the editor lock, project format versions and upgrades, version control
//! integration and the package manager.
//!
//! Port of ProjectLock, ProjectVersion, Vcs and Packages (`engine/include/prism/*.h` + `engine/src/*.cpp`).

pub mod lock;
pub mod packages;
pub mod vcs;
pub mod version;

pub use lock::ProjectLock;
pub use packages::{
    PackageInfo, PackageManager, PackageRegistry, PackageSample, PackageSource, RegistryPackage, ResolvedPackage,
    compare_sem_ver,
};
pub use vcs::{GitProvider, VcsCommit, VcsFile, VcsProvider, VcsResult, VcsState, VcsStatus, run_process};
pub use version::{
    EDITOR_VERSION, PROJECT_FORMAT, ProjectVersionInfo, VersionCheck, check_project_version, compare_versions,
    read_project_version, upgrade_project, write_project_version,
};

/// Pretty JSON as `nlohmann::json::dump(2)` writes it, plus the trailing newline the engine adds to every file.
pub(crate) fn dump_json(j: &prism_core::Json) -> String {
    let mut s = serde_json::to_string_pretty(j).unwrap_or_else(|_| "null".into());
    s.push('\n');
    s
}
