use anyhow::Result;
use rubato_server::kernel::config::Config;
use rubato_server::kernel::github::{
    Client, FakeGitHub, GitHubApi, GitHubApps, LocalGit, Octo, READ_TIMEOUT, check_app,
    read_dev_issues, read_dev_pulls,
};
use rubato_server::kernel::state::AppState;
use rubato_server::kernel::{db, telemetry};
use rubato_server::{app, context_graph, map, tasks, workspace_settings};
use std::future::IntoFuture;
use std::sync::Arc;

#[tokio::main]
async fn main() -> Result<()> {
    let config = Config::from_env()?;
    let _guard = telemetry::init("rubato-server", config.otel_endpoint.as_deref())?;
    for w in &config.warnings {
        tracing::warn!("{w}");
    }
    config.report_cutover();
    config.report_webhooks();
    config.report_voice();
    config.report_context_graph();
    let pool = db::connect(&config.database_url).await?;
    let dev_issues = match &config.dev_issues {
        Some(path) => {
            tracing::warn!(
                "RUBATO_DEV_ISSUES is set: open issues come from that file; development and tests only"
            );
            read_dev_issues(path)?
        }
        None => Default::default(),
    };
    let api = config.github_api_url.as_deref();
    if api.is_some() || config.github_web_url.is_some() {
        tracing::warn!(
            api = config.github_api(),
            web = config.github_web(),
            "RUBATO_GITHUB_API_URL or RUBATO_GITHUB_WEB_URL is set: not talking to github.com"
        );
    }
    let github: GitHubApps = match (
        &config.local_repos,
        &config.github_app,
        &config.github_token,
    ) {
        (Some(spec), _, _) => {
            tracing::warn!(
                "RUBATO_LOCAL_REPOS is set: branches and plan files come from local repositories, not GitHub"
            );
            let dev_pulls = match &config.dev_pulls {
                Some(path) => read_dev_pulls(path)?,
                None => Default::default(),
            };
            GitHubApps::one(Arc::new(
                LocalGit::from_spec(spec)?
                    .with_open_issues(dev_issues)
                    .with_pulls(dev_pulls),
            ))
        }
        (None, Some(app), _) => {
            // A wrong key or client id ends the start here, with its name. Installations are
            // the tenants' (ADR 0087): one client each, made on first use.
            if let Err(e) = check_app(app, config.github_client_id.as_deref(), api).await {
                tracing::error!(error = %e, "github app check failed");
                anyhow::bail!("github app check failed: {e}");
            }
            tracing::info!(
                app_id = app.app_id,
                "acting as the GitHub App's installations, each through its tenant"
            );
            let (app, base) = (app.clone(), api.map(str::to_owned));
            GitHubApps::installations(
                Arc::new(Octo::for_app(&app, api)?),
                Box::new(move |installation_id| {
                    let one = Octo::for_installation(&app, installation_id, base.as_deref())?;
                    Ok(Arc::new(one) as Client)
                }),
            )
        }
        (None, None, Some(t)) => {
            tracing::warn!(
                "no GitHub App configured: reading with RUBATO_GITHUB_TOKEN, and map changes cannot be proposed"
            );
            GitHubApps::one(Arc::new(match api {
                Some(base) => Octo::with_base_uri(t, base, READ_TIMEOUT)?,
                None => Octo::new(t)?,
            }))
        }
        (None, None, None) => {
            tracing::warn!(
                "no GitHub App and no RUBATO_GITHUB_TOKEN: GitHub reads are disabled; map comes from the database copy only"
            );
            let fake = FakeGitHub::new();
            fake.with(|g| g.open = dev_issues);
            GitHubApps::one(Arc::new(fake) as Arc<dyn GitHubApi>)
        }
    };
    let bind = config.bind;
    let state = AppState::with_github(pool, config, github);
    // ADR 0075: seed workspace_settings once, then the database is the registry's source.
    workspace_settings::start(&state).await?;
    // ADR 0087, 0088: who a login is across tenants, and tenant `default` on the first start.
    state.set_admission(std::sync::Arc::new(rubato_server::admin::Admission));
    // Where a plan stands, for the prompt of a launch (#405).
    state.set_plan_approvals(std::sync::Arc::new(rubato_server::approve::PlanApprovals));
    rubato_server::tenants::start(&state).await?;
    rubato_server::tenants::load_routes(&state).await?;
    // Before the first map fetch and graph build, which need them (#348).
    tasks::read_installations(&state).await;
    rubato_server::auth::start(&state).await;
    rubato_server::kernel::workspaces::report(&state).await?;
    map::warm(&state).await?;
    // The context graph's own file, when its flag is on (ADR 0084).
    context_graph::start(&state).await?;
    tasks::warm_sessions(&state).await?;
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let background = tasks::spawn(state.clone(), shutdown_rx.clone());
    let listener = tokio::net::TcpListener::bind(bind).await?;
    tracing::info!(%bind, "rubato-server listening");
    // With each connection's peer address: the rate limits are per address (ADR 0090).
    let serve = axum::serve(
        listener,
        app::router(state).into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .into_future();
    // Supervise while serving, so a dead poll task ends the process at once (design D12).
    let supervised = tasks::supervise(background, shutdown_rx);
    tokio::pin!(supervised);
    tokio::select! {
        served = serve => {
            let _ = shutdown_tx.send(true);
            supervised.await?;
            served?;
        }
        r = &mut supervised => r?,
    }
    Ok(())
}
