//! Starts the bridge, or hands the link to the one that is running.
#![windows_subsystem = "windows"]

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("not_started: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("not_started: the bridge runs only on Windows, where the game runs");
    std::process::ExitCode::FAILURE
}

#[cfg(windows)]
#[tokio::main(worker_threads = 2)]
async fn run() -> Result<(), Box<dyn std::error::Error>> {
    use std::sync::Arc;

    use hexadian_telemetry_bridge::{
        Arrival, Bridge, Config,
        windows::{
            CredentialManager, Instance, Windows, bind_exclusive, claim, local_data, show_welcome,
        },
    };
    use hexadian_telemetry_protocol::{Link, PORT};
    use tokio::sync::mpsc;

    /// A build that accepts development pages never shares anything with the released one.
    const NAME: &str = if cfg!(feature = "dev-origins") {
        "hexadian-telemetry-bridge-dev"
    } else {
        "hexadian-telemetry-bridge"
    };

    let mut arguments = std::env::args().skip(1);
    let link = match (arguments.next(), arguments.next()) {
        (None, _) => {
            show_welcome();
            return Ok(());
        }
        (Some(text), None) => Link::parse(&text)?,
        (Some(_), Some(_)) => return Err("more than one argument".into()),
    };
    let Instance::First(pipe) = claim(NAME, &link).await? else {
        return Ok(());
    };
    let listener = bind_exclusive(PORT)?;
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
