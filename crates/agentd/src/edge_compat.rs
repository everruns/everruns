//! Migration launcher only. Platform routing lives in the sibling binary;
//! this module contains no platform credentials, routes or request handling.
use std::ffi::OsString;
use std::process::Command;

pub(crate) fn run(args: Vec<OsString>) -> anyhow::Result<()> {
    let binary = std::env::current_exe()?.with_file_name(if cfg!(windows) {
        "everruns-edge.exe"
    } else {
        "everruns-edge"
    });
    let instruction = format!(
        "platform edge moved to everruns-edge; install the qualified release's everruns-edge next to {} or invoke everruns-edge directly",
        std::env::current_exe()?.display()
    );
    let mut command = Command::new(binary);
    command.args(args);
    // Replacing the process preserves signals, PID tracking and exit codes.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(anyhow::Error::new(command.exec()).context(instruction))
    }
    #[cfg(not(unix))]
    {
        let status = command
            .status()
            .map_err(|error| anyhow::Error::new(error).context(instruction))?;
        std::process::exit(status.code().unwrap_or(1));
    }
}
