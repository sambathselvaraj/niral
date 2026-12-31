use reporter_server::auth::{NewUser, Role, insert_user};
use reporter_server::config::Config;
use reporter_server::{App, crypto, router, runs, schedules};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

const USAGE: &str = "usage:
  reporter-server                          start the server
  reporter-server create-admin <username>  add an admin; asks for the password,
                                           or reads REPORTER_ADMIN_PASSWORD
  reporter-server generate-key             print a value for REPORTER_SECRET_KEY";

#[tokio::main]
async fn main() -> ExitCode {
    let filter =
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    tracing_subscriber::fmt().with_env_filter(filter).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        [] => serve().await,
        ["generate-key"] => crypto::generate_key().map(|key| println!("{key}")),
        ["create-admin", username] => create_admin(username).await,
        _ => Err(USAGE.to_owned()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

async fn create_admin(username: &str) -> Result<(), String> {
    let password = match std::env::var("REPORTER_ADMIN_PASSWORD") {
        Ok(password) => password,
        Err(_) => rpassword::prompt_password("Password: ").map_err(|e| e.to_string())?,
    };
    let app = App::new(Config::from_env()?).await?;
    let user = NewUser {
        username: username.into(),
        display_name: String::new(),
        password,
        role: Role::Admin,
        can_write_code: true,
    };
    insert_user(&app, user).await.map_err(|e| e.to_string())?;
    println!("{username} can now sign in");
    Ok(())
}

async fn serve() -> Result<(), String> {
    if std::env::var_os("REPORTER_SMTP_HOST").is_some_and(|host| !host.is_empty()) {
        tracing::warn!(
            "REPORTER_SMTP_HOST and the settings with it are not used any more; \
             an admin sets up email in the app, under Email"
        );
    }
    let app = App::new(Config::from_env()?).await?;
    app.fail_interrupted_runs().await.map_err(|e| e.to_string())?;
    tokio::spawn(clean_regularly(app.clone()));
    // Only now, because the step above marks everything in progress as failed.
    tokio::spawn(schedules::run_regularly(app.clone()));
    let listen = app.config.listen;
    let listener =
        tokio::net::TcpListener::bind(listen).await.map_err(|e| format!("{listen}: {e}"))?;
    tracing::info!(
        "Niral {} is listening on {listen}, for {}",
        env!("CARGO_PKG_VERSION"),
        app.config.public_url
    );
    axum::serve(listener, router(app))
        .with_graceful_shutdown(stop_signal())
        .await
        .map_err(|e| e.to_string())
}

async fn clean_regularly(app: Arc<App>) {
    let mut timer = tokio::time::interval(Duration::from_secs(600));
    loop {
        timer.tick().await;
        if let Err(e) = runs::clean_up(&app).await {
            tracing::error!("cleaning up failed: {e}");
        }
    }
}

async fn stop_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let Ok(mut terminate) = signal(SignalKind::terminate()) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = terminate.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}
