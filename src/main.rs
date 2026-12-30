mod analysis;
mod context;
mod graph;
mod insights;
mod planner;
mod query;
mod search;
mod source;
mod storage;
mod transport;
#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;
use rmcp::ServiceExt;
use std::{env, path::PathBuf, process::ExitCode};

enum Root {
    Fixed(PathBuf),
    Workspace,
}

fn read_root() -> Option<(Root, bool, bool)> {
    let mut args = env::args_os().skip(1);
    let root = match args.next()?.to_str()? {
        "--workspace" => Root::Workspace,
        "--root" => {
            let path = PathBuf::from(args.next()?);
            if !path.is_absolute() {
                return None;
            }
            Root::Fixed(path)
        }
        _ => return None,
    };
    let (manual, dashboard) = match args.next() {
        None => (false, false),
        Some(v) if v == "--manual" => (true, false),
        Some(v) if v == "--dashboard" => (false, true),
        _ => return None,
    };
    args.next().is_none().then_some((root, manual, dashboard))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|_| eprintln!("Internal error")));
    if env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--version")])
    {
        println!("veylith {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let Some((root, manual, dashboard)) = read_root() else {
        eprintln!(
            "Usage: veylith (--root <absolute-local-directory> | --workspace) [--manual | --dashboard]"
        );
        return ExitCode::from(2);
    };
    let workspace = match root {
        Root::Fixed(path) => source::Workspace::open(&path),
        Root::Workspace => source::Workspace::current(),
    };
    let Ok(root) = workspace else {
        eprintln!("ROOT_DENIED");
        return ExitCode::from(2);
    };
    let Some(base) = env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        eprintln!("Missing local data directory");
        return ExitCode::from(2);
    };
    if dashboard {
        return match storage::disk::Store::open(&root, &base).and_then(|s| s.load()) {
            Ok(Some(index)) => {
                println!("{}", index.dashboard());
                ExitCode::SUCCESS
            }
            Ok(None) => {
                eprintln!("NOT_INDEXED");
                ExitCode::FAILURE
            }
            Err(code) => {
                eprintln!("{code}");
                ExitCode::FAILURE
            }
        };
    }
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
