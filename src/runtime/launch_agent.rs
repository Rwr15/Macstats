use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const PLIST_FILENAME: &str = "com.macstats.app.plist";
const LAUNCH_AGENT_LABEL: &str = "com.macstats.app";

/// Returns `~/Library/LaunchAgents` when `HOME` is set.
pub fn default_launch_agents_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    if home.is_empty() {
        return None;
    }
    Some(PathBuf::from(home).join("Library").join("LaunchAgents"))
}

/// Creates or removes `com.macstats.app.plist` in `plist_dir`.
pub fn sync_launch_agent_plist(
    enabled: bool,
    app_executable: &Path,
    plist_dir: &Path,
) -> io::Result<()> {
    let plist_path = plist_dir.join(PLIST_FILENAME);
    if !enabled {
        return match fs::remove_file(&plist_path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        };
    }

    let exec = app_executable.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "app executable path is not valid UTF-8",
        )
    })?;
    fs::create_dir_all(plist_dir)?;
    fs::write(&plist_path, render_plist(exec))
}

fn xml_escape(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

fn render_plist(executable: &str) -> String {
    let escaped_exec = xml_escape(executable);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LAUNCH_AGENT_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{escaped_exec}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "macstats_launch_agent_test_{}_{}_{}",
                prefix,
                std::process::id(),
                seq
            ));
            fs::create_dir_all(&dir).expect("create temp test dir");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn launch_agent_creates_and_removes_plist_in_tempdir() {
        let dir = TempDir::new("plist");
        let plist_path = dir.0.join("com.macstats.app.plist");
        let exec = Path::new("/Applications/MacStats.app/Contents/MacOS/macstats");

        sync_launch_agent_plist(true, exec, &dir.0).expect("create plist");
        let content = fs::read_to_string(&plist_path).expect("read created plist");
        assert!(content.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(content.contains("<string>com.macstats.app</string>"));
        assert!(content
            .contains("<string>/Applications/MacStats.app/Contents/MacOS/macstats</string>"));
        assert!(content.contains("<key>RunAtLoad</key>"));
        assert!(content.contains("<true/>"));

        let special_exec = Path::new("/tmp/A&B <C> \"D\" 'E'/macstats");
        sync_launch_agent_plist(true, special_exec, &dir.0)
            .expect("overwrite plist with escaped path");
        let escaped = fs::read_to_string(&plist_path).expect("read escaped plist");
        assert!(escaped.contains("/tmp/A&amp;B &lt;C&gt; &quot;D&quot; &apos;E&apos;/macstats"));

        sync_launch_agent_plist(false, exec, &dir.0).expect("remove plist");
        assert!(!plist_path.exists());

        // Removing an already-absent plist must succeed.
        sync_launch_agent_plist(false, exec, &dir.0).expect("remove missing plist");

        if let Some(default_dir) = default_launch_agents_dir() {
            assert!(default_dir.ends_with("Library/LaunchAgents"));
        }
    }
}
