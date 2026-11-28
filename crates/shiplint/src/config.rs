//! The per-project `shiplint.toml` (PLAN § 3.3): raise the dlopen level, or waive one soname.
//!
//! ```toml
//! [dlopen]
//! level = "error"
//!
//! [[waive]]
//! soname = "libdbus-1.so.3"
//! reason = "only used for the optional portal file dialog"
//! ```

use std::path::Path;

use serde::Deserialize;

use crate::Severity;

const MAX_CONFIG: u64 = 1 << 20;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub dlopen: Dlopen,
    #[serde(default)]
    pub waive: Vec<Waiver>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dlopen {
    /// The severity of `SL104` warnings. It can only raise it; findings the rules report as
    /// info stay info.
    pub level: Option<Severity>,
}

/// One soname whose `SL104` finding is dropped.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Waiver {
    pub soname: String,
    pub reason: String,
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        let config: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        if let Some(w) = config.waive.iter().find(|w| w.reason.trim().is_empty()) {
            return Err(format!("the waiver for {} gives no reason", w.soname));
        }
        if config.dlopen.level.is_some_and(|l| l < Severity::Warning) {
            return Err("dlopen.level can only raise the default, `warning`".to_owned());
        }
        Ok(config)
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
        if !meta.is_file() || meta.len() > MAX_CONFIG {
            return Err("not a configuration file".to_owned());
        }
        Config::parse(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)
    }

    pub fn waiver(&self, soname: &str) -> Option<&Waiver> {
        self.waive.iter().find(|w| w.soname == soname)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_waiver_must_give_a_reason() {
        let ok = Config::parse("[[waive]]\nsoname = \"liba.so.1\"\nreason = \"optional\"\n");
        assert_eq!(ok.unwrap().waiver("liba.so.1").unwrap().reason, "optional");
        assert!(Config::parse("[[waive]]\nsoname = \"liba.so.1\"\n").is_err());
        assert!(Config::parse("[[waive]]\nsoname = \"liba.so.1\"\nreason = \" \"\n").is_err());
    }

    #[test]
    fn the_level_can_only_be_raised() {
        let c = Config::parse("[dlopen]\nlevel = \"error\"\n").unwrap();
        assert_eq!(c.dlopen.level, Some(Severity::Error));
        assert!(Config::parse("[dlopen]\nlevel = \"info\"\n").is_err());
        assert!(Config::parse("[dlopne]\n").is_err());
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }
}
