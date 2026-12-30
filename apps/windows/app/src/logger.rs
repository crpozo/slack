//! `MINDFULTECH_SLACK_LOG=<file>` writes the log there; otherwise there is none.
//! Nothing personal is ever logged, whoever writes the line.

use std::fs::File;
use std::io::Write as _;
use std::sync::Mutex;

struct ToFile(Mutex<File>);

/// Whose lines are written whatever they say. Some libraries put in theirs what goes through
/// them: of the others, only what goes wrong.
const OURS: [&str; 2] = ["mindfultech_slack", "slack_core"];

impl log::Log for ToFile {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        let ours = OURS.iter().any(|name| metadata.target().starts_with(name));
        metadata.level()
            <= if ours {
                log::Level::Info
            } else {
                log::Level::Warn
            }
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata())
            && let Ok(mut file) = self.0.lock()
        {
            let _ = writeln!(
                file,
                "{} {}: {}",
                record.level(),
                record.target(),
                record.args()
            );
        }
    }

    fn flush(&self) {}
}

pub fn install() {
    let Some(path) = std::env::var_os("MINDFULTECH_SLACK_LOG") else {
        return;
    };
    if let Ok(file) = File::create(path)
        && log::set_boxed_logger(Box::new(ToFile(Mutex::new(file)))).is_ok()
    {
        log::set_max_level(log::LevelFilter::Info);
    }
}
