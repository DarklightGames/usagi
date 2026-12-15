//! The record of which packages are up to date, a TOML file.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use usagi_config::{Compiler, Target};

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// The CRC of the mod's `Default.ini` at the last build. When it
    /// changes, everything is rebuilt.
    pub default_ini_crc: Option<u32>,
    /// What compiled the packages, and the build of UCC whose code it
    /// wrote. When either changes, every package is rebuilt. A manifest
    /// written before they were recorded is taken to be UCC's, for 3369.
    #[serde(default)]
    pub compiler: Compiler,
    #[serde(default)]
    pub target: Target,
    /// The CRC of each package's sources when it last compiled.
    #[serde(default)]
    pub packages: BTreeMap<String, u32>,
}

impl Manifest {
    /// Loads the manifest. A missing or unreadable one is empty, which
    /// rebuilds everything.
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn write(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string(self).expect("the manifest serializes");
        let text = format!(
            "# Written by `usagi build`: the packages that are up to date. Don't edit it.\n\n{}",
            text
        );
        fs::write(path, text).map_err(|e| format!("{}: {}", path.display(), e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_tolerates_bad_files() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join(".usagi-build.toml");
        assert_eq!(Manifest::load(&path), Manifest::default());
        let mut manifest = Manifest {
            default_ini_crc: Some(7),
            compiler: Compiler::Usagi,
            target: Target::Ucc3374,
            ..Manifest::default()
        };
        manifest.packages.insert("Pkg".to_string(), 42);
        manifest.write(&path).unwrap();
        assert_eq!(Manifest::load(&path), manifest);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("default_ini_crc = 7\n"), "{}", text);
        assert!(text.contains("compiler = \"usagi\"\n"), "{}", text);
        assert!(text.contains("target = \"3374\"\n"), "{}", text);
        // One written before they were recorded: UCC's, for 3369.
        fs::write(&path, "default_ini_crc = 7\n").unwrap();
        let old = Manifest::load(&path);
        assert_eq!((old.compiler, old.target), (Compiler::Ucc, Target::Ucc3369));
        assert!(text.contains("[packages]\nPkg = 42\n"), "{}", text);
        fs::write(&path, "{\"not\": \"toml\"}").unwrap();
        assert_eq!(Manifest::load(&path), Manifest::default());
    }
}
