mod analysis;
mod context;
mod graph;
mod query;
mod source;
mod storage;
mod transport;
#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;
use rmcp::ServiceExt;
use std::{env, path::PathBuf, process::ExitCode};

fn read_root() -> Option<(PathBuf, bool)> {
    let mut args = env::args_os().skip(1);
    let flag = args.next()?;
    let root = PathBuf::from(args.next()?);
    let manual = match args.next() {
        None => false,
        Some(v) if v == "--manual" => true,
        _ => return None,
    };
    (flag == "--root" && root.is_absolute() && args.next().is_none()).then_some((root, manual))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|_| eprintln!("Internal error")));
    let Some((root, manual)) = read_root() else {
        eprintln!("Usage: veylith --root <absolute-local-directory> [--manual]");
        return ExitCode::from(2);
    };
    let Ok(root) = source::Workspace::open(&root) else {
        eprintln!("ROOT_DENIED");
        return ExitCode::from(2);
    };
    let Some(base) = env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        eprintln!("Missing local data directory");
        return ExitCode::from(2);
    };
    let server = match transport::Server::new(root, &base, manual) {
        Ok(server) => server,
        Err(code) => {
            eprintln!("{code}");
            return ExitCode::FAILURE;
        }
    };
    let coordinator = server.coordinator.clone();
    let Ok(service) = server.serve(rmcp::transport::stdio()).await else {
        eprintln!("MCP initialization failed");
        return ExitCode::FAILURE;
    };
    let outcome = service.waiting().await;
    coordinator
        .stopping
        .store(true, std::sync::atomic::Ordering::Release);
    match outcome {
        Ok(_) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
