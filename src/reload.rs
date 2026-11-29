use kursor::config::{self, Config};
use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub struct Reload {
    pub path: PathBuf,
    modified: Option<(SystemTime, u64)>,
}

impl Reload {
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.to_owned(),
            modified: stamp(path),
        }
    }

    /// Returns the new configuration after the file changes. An invalid or
    /// unreadable file is reported once and the running configuration stays
    /// in effect, so a half-written save or a typo never drops custom keys.
    pub fn check(&mut self) -> Option<Config> {
        let new = stamp(&self.path);
        if self.modified == new {
            return None;
        }
        self.modified = new;
        config::load(&self.path)
            .map_err(|error| {
                crate::report_config_error(
                    &self.path,
                    &format!("{error}; keeping the current settings"),
                );
            })
            .ok()
    }
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{thread, time::Duration};

    fn write(path: &Path, yaml: &str) {
        // Ensure the stamp changes even on filesystems with coarse mtimes.
        thread::sleep(Duration::from_millis(20));
        fs::write(path, yaml).unwrap();
    }

    #[test]
    fn invalid_files_keep_the_running_configuration() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.yaml");
        fs::write(&path, "version: 1\n").unwrap();
        let mut reload = Reload::new(&path);

        write(&path, "version: 1\nbehavior: {tap_threshold_ms: 150}\n");
        let applied = reload.check().expect("valid edit reloads");
        assert_eq!(applied.behavior.tap_threshold_ms, 150);

        write(&path, "version: 1\nbehavior: [not, a, mapping\n");
        assert!(
            reload.check().is_none(),
            "invalid YAML must not replace the configuration"
        );
        assert!(
            reload.check().is_none(),
            "the same invalid file is reported once"
        );

        fs::remove_file(&path).unwrap();
        assert!(
            reload.check().is_none(),
            "a missing file must not replace the configuration"
        );
    }
}
