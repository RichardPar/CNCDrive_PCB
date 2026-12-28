use cncdrive::server::{self, Access};
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;

const USAGE: &str = "usage: cncdrive [--port 8087] [--sim-speed 20] [--listen ADDRESS --password-file FILE] [--data-dir DIR]";

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut port: u16 = 8087;
    let mut sim_speed: f64 = 20.0;
    let mut listen = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let mut password_file = None;
    let mut data_dir = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--port" => port = args.next().ok_or("--port needs a value")?.parse()?,
            "--sim-speed" => sim_speed = args.next().ok_or("--sim-speed needs a value")?.parse()?,
            "--listen" => listen = args.next().ok_or("--listen needs a value")?.parse()?,
            "--data-dir" => data_dir = Some(PathBuf::from(args.next().ok_or("--data-dir needs a value")?)),
            "--password-file" => password_file = Some(args.next().ok_or("--password-file needs a value")?),
            _ => {
                println!("{USAGE}");
                return Ok(());
            }
        }
    }
    let access = match password_file {
        Some(path) => {
            let text = std::fs::read_to_string(&path).map_err(|e| format!("cannot read {path}: {e}"))?;
            let password = text.trim_end_matches(['\r', '\n']);
            if password.len() < 8 {
                return Err("the password must be at least 8 characters".into());
            }
            Access::Password(password.into())
        }
        // Anyone who can reach this server can move the machine.
        None if !listen.is_loopback() => return Err("--listen needs --password-file".into()),
        None => Access::Local { port },
    };
    let listener = tokio::net::TcpListener::bind((listen, port)).await?;
    println!("CNCDrive is listening on http://{listen}:{port}/");
    let data_dir = data_dir.or_else(default_data_dir);
    let (router, shutdown) = server::router(access, sim_speed, data_dir);
    tokio::select! {
        served = axum::serve(listener, router) => served?,
        _ = stop_signal() => {
            println!("Stopping the machine and shutting down.");
            shutdown.stop_machine().await;
        }
    }
    Ok(())
}

/// Where the service manager, or else the desktop, keeps a program's settings.
fn default_data_dir() -> Option<PathBuf> {
    data_dir_from(cfg!(windows), |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from))
}

fn data_dir_from(windows: bool, var: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    if windows {
        // Roaming application data, usually C:\Users\<name>\AppData\Roaming.
        return var("APPDATA")
            .or_else(|| var("USERPROFILE").map(|d| d.join("AppData").join("Roaming")))
            .map(|d| d.join("cncdrive"));
    }
    var("STATE_DIRECTORY")
        .or_else(|| var("XDG_CONFIG_HOME").map(|d| d.join("cncdrive")))
        .or_else(|| var("HOME").map(|d| d.join(".config/cncdrive")))
}

/// Ctrl-C, or the service manager asking us to stop.
async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_folder_suits_the_system() {
        let env = |set: &'static [(&str, &str)]| move |name: &str| {
            set.iter().find(|v| v.0 == name).map(|v| PathBuf::from(v.1))
        };
        // HOME may be set on Windows by tools such as Git; it is not where settings belong.
        let windows = env(&[("APPDATA", "roaming"), ("HOME", "home")]);
        assert_eq!(data_dir_from(true, windows), Some(PathBuf::from("roaming").join("cncdrive")));
        let bare = env(&[("USERPROFILE", "me")]);
        assert_eq!(data_dir_from(true, bare), Some(["me", "AppData", "Roaming", "cncdrive"].iter().collect()));
        assert_eq!(data_dir_from(false, windows), Some(PathBuf::from("home").join(".config/cncdrive")));
        assert_eq!(data_dir_from(false, env(&[("STATE_DIRECTORY", "/var/lib/cncdrive")])), Some("/var/lib/cncdrive".into()));
        assert_eq!(data_dir_from(true, env(&[])), None);
    }
}
