//! Starts the bridge, or hands the link to the one that is running. Opened by hand, it only says what it is.
#![windows_subsystem = "windows"]

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use hexadian_telemetry_bridge::windows::{show_failure, show_welcome};
    use hexadian_telemetry_protocol::Link;

    let mut arguments = std::env::args().skip(1);
    let link = match (arguments.next(), arguments.next()) {
        (None, _) => {
            show_welcome();
            return std::process::ExitCode::SUCCESS;
        }
        (Some(text), None) => Link::parse(&text).map_err(|error| error.to_string()),
        (Some(_), Some(_)) => Err("more than one argument".to_owned()),
    };
    let link = match link {
        Ok(link) => link,
        // Any page can open a bad link: it gets no window.
        Err(error) => {
            eprintln!("not_started: {error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    if let Err(error) = run(link) {
        eprintln!("not_started: {error}");
        show_failure(error.is::<PortTaken>());
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

/// The port is not free: another program or another user of this computer has it.
#[cfg(windows)]
#[derive(Debug)]
struct PortTaken(std::io::Error);

#[cfg(windows)]
impl std::fmt::Display for PortTaken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the port is not free: {}", self.0)
    }
}

#[cfg(windows)]
impl std::error::Error for PortTaken {}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("not_started: the bridge runs only on Windows, where the game runs");
    std::process::ExitCode::FAILURE
}

#[cfg(windows)]
#[tokio::main(worker_threads = 2)]
async fn run(link: hexadian_telemetry_protocol::Link) -> Result<(), Box<dyn std::error::Error>> {
    use std::sync::Arc;

    use hexadian_telemetry_bridge::{
        Arrival, Bridge, Config,
        windows::{CredentialManager, Instance, Windows, bind_exclusive, claim, local_data},
    };
    use hexadian_telemetry_protocol::PORT;
    use tokio::sync::mpsc;

    /// A build that accepts development pages never shares anything with the released one.
    const NAME: &str = if cfg!(feature = "dev-origins") {
        "hexadian-telemetry-bridge-dev"
    } else {
        "hexadian-telemetry-bridge"
    };

    let Instance::First(pipe) = claim(NAME, &link).await? else {
        return Ok(());
    };
    let listener = bind_exclusive(PORT).map_err(PortTaken)?;
    let folder = local_data().ok_or("Windows does not tell the data folder")?;
    let config = Config::new(folder.join(NAME));
    let bridge = Bridge::open(
        &config,
        Arc::new(Windows),
        Arc::new(CredentialManager::new(NAME)),
    )?;
    let (links, received) = mpsc::channel(8);
    links.send(Arrival::new(link).0).await?;
    tokio::spawn(pipe.run(links));
    bridge.serve(listener, received).await;
    Ok(())
}
