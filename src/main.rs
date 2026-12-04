use std::{env, net::SocketAddr, process::ExitCode, sync::Arc, time::Duration};

use ip::{client_ip::Conn, proxy_protocol::ProxyListener, trust::Trust};
use tokio::{net::TcpListener, signal, sync::Notify, time::sleep};

#[tokio::main]
async fn main() -> ExitCode {
    let raw = std::env::var("LISTEN_ADDR").unwrap_or_else(|_| "[::]:8080".to_owned());
    let addr: SocketAddr = match raw.parse() {
        Ok(addr) => addr,
        Err(e) => {
            eprintln!("invalid LISTEN_ADDR {raw:?}: {e} (expected e.g. [::]:8080 or 0.0.0.0:8080)");
            return ExitCode::FAILURE;
        }
    };
    let trust = match env::var("TRUSTED_PROXIES") {
        Ok(v) => Trust::parse(Some(&v)),
        Err(env::VarError::NotPresent) => Trust::parse(None),
        Err(e @ env::VarError::NotUnicode(_)) => Err(format!("invalid TRUSTED_PROXIES: {e}")),
    };
    let trust = match trust {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let trust = Arc::new(trust);
    let listener = match TcpListener::bind(addr).await {
        Ok(l) => ProxyListener::new(
            l,
            trust.clone(),
            Duration::from_secs(5),
            Duration::from_secs(30),
        ),
        Err(e) => Err(e),
    };
    let listener = match listener {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot bind {addr}: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("listening on {addr}, trusting {}", trust.summary());

    let app = ip::router(trust).into_make_service_with_connect_info::<Conn>();
    let stop = Arc::new(Notify::new());
    let drain = stop.clone();
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        drain.notified().await;
    });
    tokio::select! {
        r = server.into_future() => if let Err(e) = r {
            eprintln!("server error: {e}");
            return ExitCode::FAILURE;
        },
        () = async {
            shutdown().await;
            stop.notify_one(); // stores a permit, so it is not lost if not yet awaited
            sleep(Duration::from_secs(10)).await;
        } => eprintln!("shutdown: drain timed out"),
    }
    ExitCode::SUCCESS
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        match signal::unix::signal(signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(e) => {
                eprintln!("cannot install SIGTERM handler: {e}");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = term => {},
    }
}
