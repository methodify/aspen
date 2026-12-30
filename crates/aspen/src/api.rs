//! The node's API: REST + WS per docs/API.md, plus SPA static serving.
//!
//! Who may call it:
//! - **Loopback only** (the default listen): the local user, no token,
//!   but a request must name this machine as its Host and come from no
//!   Origin, this node's own, or a configured console origin (CSRF and
//!   DNS-rebinding guard).
//! - **Beyond loopback** (`--listen` or `--tls-listen` on another
//!   address): the node token on every `/api` call (header, or `token=`).
//! - **Federation and relay sockets** authenticate by certificate and
//!   carry sealed frames only; the mesh CA download is public.
//! - **A console over the mesh** reaches this router through the `http` op
//!   (gateway-stamped `x-aspen-peer`), allowed for consoles of the primary
//!   mesh only; a console token minted over its link works the same way
//!   directly. Every other peer uses named ops, under its mesh's policy
//!   (MESHES.md §4).

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use aspen_core::SessionEvent;
use aspen_node::{Node, SpawnOpts, TurnState};

pub struct AppState {
    pub node: Node,
    pub node_name: String,
    pub token: Option<String>,
    /// Fired by POST /api/shutdown — the platform-independent way to ask
    /// for the graceful ladder (Windows has no SIGTERM, and a detached
    /// process has no window for taskkill to close).
    pub shutdown: Arc<tokio::sync::Notify>,
    /// The embedded rendezvous relay (relayhost.rs).
    pub relay: Arc<crate::relayhost::RelayHost>,
    /// Per-process secret the http gateway stamps on requests it makes,
    /// so `x-aspen-peer` is believed only from the gateway.
    pub gateway_secret: String,
}

type S = State<Arc<AppState>>;

pub async fn serve(
    node: Node,
    listen: SocketAddr,
    tls_listen: Option<SocketAddr>,
    ui_dir: Option<PathBuf>,
    headless: bool,
    data_dir: &std::path::Path,
) -> Result<()> {
    let shutdown_node = node.clone();
    // Loopback listeners trust the local user; anything wider requires the
    // node token on every /api call (the federation WS is exempt — it has
    // its own cryptographic auth and carries only sealed frames). TLS
    // changes nothing here: it says which node this is, not who is asking.
    let beyond_loopback =
        !listen.ip().is_loopback() || tls_listen.is_some_and(|t| !t.ip().is_loopback());
    let token = if beyond_loopback {
        Some(load_or_create_token(data_dir)?)
    } else {
        None
    };
    let shutdown_notify = Arc::new(tokio::sync::Notify::new());
    let gateway_secret = aspen_wire::identity::random_id();
    let state = Arc::new(AppState {
        node,
        node_name: hostname(),
        token: token.clone(),
        shutdown: shutdown_notify.clone(),
        relay: Arc::new(crate::relayhost::RelayHost::default()),
        gateway_secret: gateway_secret.clone(),
    });

    let api = Router::new()
        .route("/node", get(get_node))
        // Touches nothing: tells "workers pinned" from "acceptor dead".
        .route("/ping", get(|| async { "pong" }))
        .route("/agents", get(get_agents).post(post_agent))
        // Attachments ride in the body, base64'd: the composer allows 8 MB
        // each and 24 MB a message, so axum's 2 MB default refused most
        // pasted screenshots ("length limit exceeded").
        .route(
            "/agents/{name}/message",
            post(post_message).layer(axum::extract::DefaultBodyLimit::max(MESSAGE_BODY_MAX)),
        )
        .route("/agents/{name}/interrupt", post(post_interrupt))
        .route("/agents/{name}/limit/continue", post(post_limit_continue))
        .route("/agents/{name}/queue", get(get_queue).post(post_queue))
        .route(
            "/agents/{name}/permission/{request_id}",
            post(post_permission),
        )
        .route("/agents/{name}", delete(delete_agent))
        .route("/agents/{name}/revive", post(post_revive))
        .route("/agents/{name}/artifacts", get(get_artifacts))
        .route("/agents/{name}/activities", get(get_activities))
        .route("/agents/{name}/workflows/{run}", get(get_workflow))
        .route("/activities", get(get_fleet_activities))
        .route("/notices", get(get_notices))
        .route("/push/vapid", get(get_push_vapid))
        .route("/push/subscriptions", get(get_push_subs))
        .route(
            "/push/subscribe",
            post(post_push_subscribe).delete(delete_push_subscribe),
        )
        .route("/push/test", post(post_push_test))
        .route("/usage", get(get_usage))
        .route("/replicas", get(get_replicas))
        .route("/memory/resolve", post(post_memory_resolve))
        .route("/mesh/{node}/evacuate", post(post_evacuate))
        .route(
            "/harness-defaults",
            get(get_harness_defaults)
                .put(put_harness_default)
                .delete(delete_harness_default),
        )
        .route("/templates", get(get_templates))
        .route("/library/skills", get(get_library_skills))
        .route(
            "/library/skills/{id}",
            put(put_library_skill).delete(delete_library_skill),
        )
        .route("/templates/{id}", put(put_template).delete(delete_template))
        .route("/templates/{id}/spawn", post(post_template_spawn))
        .route("/agents/{name}/move/preflight", get(get_move_preflight))
        .route("/agents/{name}/replica", get(get_agent_replica))
        .route("/agents/{name}/usage", get(get_agent_usage))
        .route("/agents/{name}/subagent/{id}", get(get_subagent))
        .route("/agents/{name}/move", post(post_move))
        // Another repo on the agent's node (PROPOSALS-2026-12-I §I4).
        .route(
            "/agents/{name}/move-repo",
            get(get_move_repo).post(post_move_repo),
        )
        .route("/agents/{name}/moved", get(get_agent_moved))
        .route(
            "/agents/{name}/forget",
            get(get_forget_agent).post(post_forget_agent),
        )
        .route("/plugins", get(get_plugins))
        .route("/plugins/sync", post(post_plugins_sync))
        .route(
            "/plugins/marketplaces/{name}",
            axum::routing::put(put_marketplace).delete(delete_marketplace),
        )
        .route(
            "/plugins/rules/{id}",
            axum::routing::put(put_plugin_rule).delete(delete_plugin_rule),
        )
        .route("/plugins/effective", get(get_plugins_effective))
        .route("/plugins/status", get(get_plugins_status))
        .route("/plugins/inspect", post(post_plugins_inspect))
        .route(
            "/plugins/library/{marketplace}/{plugin}",
            axum::routing::put(put_library_entry).delete(delete_library_entry),
        )
        .route(
            "/plugins/marketplaces/{name}/library",
            post(post_marketplace_library),
        )
        .route("/boards", get(get_boards))
        .route("/projects/removed", get(get_removed_projects))
        .route("/projects/removed/{id}", delete(delete_removed_project))
        .route(
            "/boards/{id}",
            axum::routing::put(put_board).delete(delete_board),
        )
        .route("/agents/{name}/export", post(post_export))
        .route("/sessions/import", post(post_import))
        .route("/agents/{name}/file", get(get_agent_file))
        .route("/agents/{name}/files", get(get_agent_files))
        .route(
            "/agents/{name}/roots",
            post(post_agent_root).delete(delete_agent_root),
        )
        .route("/agents/{name}/files/recent", get(get_agent_files_recent))
        .route("/agents/{name}/files/find", get(get_agent_files_find))
        .route("/agents/{name}/changes", get(get_changes))
        .route("/agents/{name}/changes/diff", get(get_changes_diff))
        .route("/agents/{name}/branch", post(post_branch))
        .route("/agents/{name}/branch/undo", post(post_branch_undo))
        .route("/agents/{name}/move-to", post(post_move_to))
        .route("/agents/{name}/rename", post(post_rename))
        .route("/agents/{name}/keep-transcript", post(post_keep_transcript))
        .route("/agents/{name}/bookmarks", get(get_bookmarks))
        .route(
            "/agents/{name}/bookmarks/{id}/resume",
            post(post_bookmark_resume),
        )
        .route("/agents/{name}/bookmarks/{id}", delete(delete_bookmark))
        .route("/agents/{name}/events", get(ws_events))
        .route("/changes", get(ws_changes))
        .route("/agents/{name}/transcript", get(get_transcript))
        .route("/sessions", get(get_sessions))
        .route("/bus/log", get(get_bus_log))
        .route("/bus/send", post(post_bus_send))
        .route("/operator/inbox", get(get_inbox))
        .route("/operator/inbox/read", post(post_inbox_read))
        .route("/channels", get(get_channels).post(post_channel))
        .route("/channels/{name}", delete(delete_channel_route))
        .route("/channels/{name}/log", get(get_channel_log))
        .route("/channels/{name}/members", post(post_channel_member))
        .route(
            "/channels/{name}/members/remove",
            post(remove_channel_member_route),
        )
        .route("/activity", get(get_activity))
        .route("/repos", get(get_repos).post(post_repo))
        .route("/repos/skip", post(post_repo_skip))
        .route("/repos/harness", post(post_repo_harness))
        .route("/repos/expose", post(post_repo_expose))
        .route("/repos/forget", post(post_repo_forget))
        .route("/repos/worktree", post(post_worktree_add))
        .route("/repos/worktree/remove", post(post_worktree_remove))
        .route("/repo/autorun", get(get_autorun))
        .route("/repo/skills", get(get_skills))
        .route(
            "/repo/skill",
            get(get_skill).put(put_skill).delete(delete_skill),
        )
        .route("/agents/{name}/reload", post(post_reload))
        .route("/agents/{name}/mcp", get(get_mcp).post(post_mcp_add))
        .route("/agents/{name}/recap", post(post_recap))
        .route("/agents/{name}/glance", post(post_glance))
        .route("/agents/{name}/consults", post(post_consults))
        .route("/agents/{name}/side-tools", put(put_side_tools))
        .route(
            "/agents/{name}/answers",
            get(get_agent_answers)
                .put(put_agent_answers)
                .delete(delete_agent_answers),
        )
        .route(
            "/boards/{id}/answers",
            get(get_project_answers)
                .put(put_project_answer)
                .delete(delete_project_answer),
        )
        .route(
            "/boards/{id}/code",
            get(get_project_code)
                .put(put_project_code)
                .delete(delete_project_code),
        )
        .route("/boards/{id}/code/look", post(post_code_look))
        .route(
            "/boards/{id}/code/place",
            put(put_code_place).delete(delete_code_place),
        )
        .route("/boards/{id}/code/reads", get(get_code_reads))
        .route("/agents/{name}/take", post(post_take))
        .route("/search", get(get_search))
        .route(
            "/search/job/{id}",
            get(get_search_job).delete(delete_search_job),
        )
        .route("/agents/{name}/processes", get(get_processes))
        .route("/agents/{name}/processes/stop", post(post_process_stop))
        .route(
            "/agents/{name}/mcp/{server}/reconnect",
            post(post_mcp_reconnect),
        )
        .route("/agents/{name}/mcp/{server}/toggle", post(post_mcp_toggle))
        .route("/agents/{name}/mcp/{server}/auth", post(post_mcp_auth))
        .route("/agents/{name}/runtime", get(get_runtime))
        .route("/agents/{name}/context", get(get_context))
        .route("/agents/{name}/model", post(post_model))
        .route("/agents/{name}/effort", post(post_effort))
        .route("/agents/{name}/mode", post(post_mode))
        .route("/agents/{name}/title", post(post_title))
        .route("/agents/{name}/charter", post(post_charter))
        .route("/needs", get(get_needs))
        .route("/operator/mail", get(get_operator_mail))
        .route("/operator/mail/read", post(post_operator_mail_read))
        .route("/needs/read", post(post_needs_read))
        .route("/dms", get(get_dms))
        .route("/dm", get(get_dm))
        .route("/bus/post/{post}", get(get_post_receipts))
        .route("/mesh", get(get_mesh))
        .route("/repos/discover", post(post_repos_discover))
        .route("/repos/rename", post(post_repo_rename))
        .route("/mesh/hosts", get(get_mesh_hosts))
        .route("/mesh/backup", get(get_mesh_backup).post(post_mesh_backup))
        .route("/backup", get(get_backup).put(put_backup))
        .route("/backup/work", get(get_backup_work))
        .route("/backup/run", post(post_backup_run))
        .route("/backup/open", post(post_backup_open))
        .route("/backup/plan", post(post_backup_plan))
        .route("/backup/restore", post(post_backup_restore))
        .route("/backup/close", post(post_backup_close))
        .route("/signin", get(get_signin))
        .route("/signin/check", post(post_signin_check))
        .route("/signin/start", post(post_signin_start))
        .route("/signin/code", post(post_signin_code))
        .route("/signin/cancel", post(post_signin_cancel))
        .route("/signin/confirm", post(post_signin_confirm))
        .route(
            "/machine/notices",
            get(get_machine_notices).post(post_machine_notice),
        )
        .route("/machine/notices/{id}", delete(delete_machine_notice))
        .route("/runtimes", get(get_runtimes))
        .route("/runtimes/check", post(post_runtimes_check))
        .route("/runtimes/update", post(post_runtimes_update))
        .route(
            "/runtimes/update-all",
            post(post_runtimes_update_all).delete(delete_runtimes_update_all),
        )
        .route("/runtimes/again", post(post_runtimes_again))
        .route("/runtimes/dismiss", post(post_runtimes_dismiss))
        .route("/mesh/repos", get(get_mesh_repos))
        .route("/mesh/reload", post(post_mesh_reload))
        .route("/mesh/people", get(get_mesh_people).post(post_mesh_people))
        .route("/mesh/roles", get(get_mesh_roles).post(post_mesh_roles))
        .route("/mesh/inspect", post(post_mesh_inspect))
        .route(
            "/mesh/pending",
            get(get_mesh_pending).post(post_mesh_pending),
        )
        .route("/mesh/pending/{id}", delete(delete_mesh_pending))
        .route("/history", get(get_history))
        .route("/links", get(get_links).post(post_link))
        .route("/links/{id}", delete(delete_link))
        .route("/shutdown", post(post_shutdown))
        .route("/settings", get(get_settings).put(put_settings))
        .route(
            "/speech",
            get(get_speech).post(post_speech).delete(delete_speech),
        )
        .route("/measurements", get(get_measurements))
        .route("/measure", post(post_measure))
        .route("/mesh/measurements", get(get_mesh_measurements))
        .route("/mesh/report", get(get_mesh_report))
        .route(
            "/update",
            get(get_update).post(post_update).delete(delete_update),
        )
        .route("/node/autostart", get(get_autostart).put(put_autostart))
        .route("/update/check", post(post_update_check))
        .route("/update/policy", put(put_update_policy))
        .route(
            "/update/fleet",
            post(post_update_fleet).delete(delete_update_fleet),
        )
        .route("/logs", get(get_logs))
        .route("/adoptions", get(get_adoptions))
        .route("/adoptions/scan", post(post_adoptions_scan))
        .route("/adoptions/{id}", post(post_adoption))
        .route("/hooks/session", post(post_hook_session))
        .route("/bridge/tools", get(bridge_tools))
        .route("/bridge/call", post(bridge_call))
        .route("/copy/tools", get(copy_tools))
        .route("/copy/call", post(copy_call))
        .route("/repos/trust", post(post_repo_trust))
        .route("/repos/untrust", post(post_repo_untrust))
        .route("/federation/ws", get(ws_federation))
        .route("/federation/relay", get(ws_relay))
        .route("/sessions/preview", get(get_session_preview))
        .route(
            "/repos/export/preflight",
            post(post_bundle_export_preflight),
        )
        .route("/repos/export", post(post_bundle_export))
        .route("/boards/{id}/activity", get(get_project_activity))
        // A project the team shares (PROPOSALS-2026-11-A §5).
        .route("/boards/{id}/post", post(post_project_post))
        .route("/boards/{id}/decisions", post(post_project_decision))
        .route(
            "/boards/{id}/decisions/{did}",
            post(post_project_decision_pin),
        )
        // Pinned files in the members' repos (PROPOSALS-2026-12-E §E-1).
        .route(
            "/boards/{id}/pins",
            get(get_project_pins).post(post_project_pin),
        )
        .route("/boards/{id}/pins/{pid}", delete(delete_project_pin))
        // The work ledger (PROPOSALS-2026-12-G §G1).
        .route("/boards/{id}/goal", get(get_project_goal))
        .route(
            "/boards/{id}/work",
            get(get_project_work).post(post_project_work),
        )
        .route("/boards/{id}/work/import", post(post_project_work_import))
        .route(
            "/boards/{id}/memory",
            get(get_project_memory).post(post_project_memory),
        )
        .route(
            "/boards/{id}/memory/forget",
            post(post_project_memory_forget),
        )
        .route("/boards/{id}/work/export", get(get_project_work_export))
        .route(
            "/boards/{id}/work/{wid}",
            get(get_work_item).post(patch_project_work),
        )
        // Across projects (docs/WORK.md).
        .route("/work", get(get_work))
        .route("/work/finished", get(get_work_finished))
        .route("/libraries", get(get_libraries).post(post_library))
        .route("/joins", get(get_joins).post(post_joins))
        .route("/joins/check", post(post_joins_check))
        .route("/joins/act", post(post_joins_act))
        .route(
            "/boards/{id}/join",
            get(get_board_join)
                .post(post_board_join)
                .delete(delete_board_join),
        )
        .route("/collections", get(get_collections))
        .route("/collections/{id}/pattern", get(get_collection_pattern))
        .route("/required", get(get_required))
        .route("/boards/{id}/standards", get(get_standards))
        .route("/boards/{id}/standards/one", get(get_standard))
        .route("/boards/{id}/standards/file", get(get_standard_file))
        .route("/boards/{id}/standards/drafts", post(post_draft))
        .route(
            "/boards/{id}/standards/drafts/{did}",
            post(patch_draft).delete(delete_draft),
        )
        .route(
            "/boards/{id}/standards/drafts/{did}/publish",
            post(publish_draft),
        )
        .route("/boards/{id}/standards/mark", post(mark_standard))
        .route("/boards/{id}/standards/catalog", post(ask_catalog))
        .route("/boards/{id}/standards/import", post(import_standards))
        .route(
            "/boards/{id}/standards/use",
            post(use_standard).delete(drop_standard),
        )
        .route(
            "/boards/{id}/standards/answer",
            post(answer_required).delete(unanswer_required),
        )
        .route("/boards/{id}/standards/review", post(review_standard))
        .route("/boards/{id}/standards/harvest", post(post_harvest))
        .route("/boards/{id}/standards/ask", post(post_ask_projects))
        .route("/boards/{id}/standards/origin", get(draft_origin))
        .route("/boards/{id}/standards/notes", post(post_library_note))
        .route(
            "/boards/{id}/standards/notes/{nid}",
            post(patch_library_note),
        )
        .route(
            "/boards/{id}/standards/sources",
            post(add_source).delete(drop_source),
        )
        .route("/boards/{id}/standards/changes", get(standard_changes))
        // Requests between projects (PROPOSALS-2026-12-I §I3).
        .route("/boards/{id}/work/request", post(post_work_request))
        .route("/boards/{id}/work/sent", get(get_work_sent))
        .route("/boards/{id}/work/{wid}/accept", post(post_work_accept))
        .route("/boards/{id}/work/{wid}/decline", post(post_work_decline))
        .route(
            "/boards/{id}/files",
            get(get_project_files)
                .put(put_project_file)
                .delete(delete_project_file)
                .layer(axum::extract::DefaultBodyLimit::max(
                    aspen_node::projfiles::MAX_PROJECT_BYTES as usize + 1024 * 1024,
                )),
        )
        .route("/boards/{id}/files/raw", get(get_project_file_raw))
        .route(
            "/boards/{id}/files/upload",
            post(post_project_file_upload).layer(axum::extract::DefaultBodyLimit::max(
                (aspen_node::projfiles::MAX_PROJECT_BYTES as usize) * 4 / 3 + 1024 * 1024,
            )),
        )
        .route(
            "/boards/{id}/files/restore",
            post(post_project_file_restore),
        )
        .route(
            "/boards/{id}/links",
            get(get_project_links).post(post_project_link),
        )
        .route(
            "/boards/{id}/links/{link}",
            post(post_project_link_settings).delete(delete_project_link),
        )
        .route("/boards/{id}/links/{link}/act", post(post_project_link_act))
        .route("/boards/{id}/search", get(get_project_search))
        // Transcripts a project's home keeps (Proposal J §4.6).
        .route("/boards/{id}/transcripts", get(get_project_transcripts))
        .route(
            "/boards/{id}/transcripts/{node}/{agent}",
            get(get_project_transcript),
        )
        // Moving repos around the mesh (PROPOSALS-2026-10-U).
        .route("/fs/list", get(get_fs_list))
        .route("/fs/mkdir", post(post_fs_mkdir))
        .route(
            "/repos/import/upload/{id}",
            post(post_upload_chunk).get(get_upload_size),
        )
        .route("/repos/import/upload/{id}/done", post(post_upload_done))
        .route("/repos/export/read", get(get_export_read))
        .route("/repos/transfers", post(post_transfer))
        .route("/repos/transfers/{id}", get(get_transfer))
        .route("/repos/transfers/{id}/install", post(post_transfer_install))
        .route("/repos/export/download", get(get_bundle_download))
        .route(
            "/repos/import/upload",
            post(post_bundle_upload).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route(
            "/repos/import/preflight",
            post(post_bundle_import_preflight),
        )
        .route("/repos/import", post(post_bundle_import))
        .route("/tls", get(get_tls))
        .route("/tls/renew", post(post_tls_renew))
        .route("/tls/trust", post(post_tls_trust))
        .route("/tls/root.mobileconfig", get(get_tls_mobileconfig))
        .route("/console/token", post(post_console_token))
        .route("/mesh/{node}/console-token", post(post_peer_console_token))
        .route("/tls/root.crt", get(get_tls_root))
        // The authorization table on every matched route (authz.rs; Part 2
        // §5.3). Runs inside the auth middleware below, so the caller is
        // known.
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            authz_middleware,
        ))
        // Around it, so a refused call counts as an error too.
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            measure_middleware,
        ))
        .with_state(state.clone());

    let api = api
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            cors_middleware,
        ));
    // A container platform's probe (aspen-grove w-2630): no token, and it
    // says only whether the store answers.
    let mut app = Router::new()
        .route("/healthz", get(healthz))
        .with_state(state.clone())
        .nest("/api", api);
    let ui_for_state = ui_dir.clone();
    if headless {
        // API-only node: another node's console (or the CLI) drives it.
        app = app.fallback(headless_root);
    } else if let Some(dir) = ui_dir {
        // Explicit --ui override: serve a dist directory from disk.
        let index = dir.join("index.html");
        app = app.fallback_service(
            tower_http::services::ServeDir::new(&dir)
                .fallback(tower_http::services::ServeFile::new(index)),
        );
    } else {
        // The console ships inside the binary (rust-embed): release builds
        // embed ui/dist at compile time; debug builds read it from disk
        // live, so UI iteration needs no rebuild.
        app = app.fallback(embedded_ui);
    }

    app = app.layer(axum::middleware::from_fn(no_other_frames));

    // The `http` mesh op (RELAY.md §11): a console peer's request runs
    // through this same router, with the node token set — the link
    // already proved who is asking.
    {
        let gw_router = app.clone();
        let gw_token = token.clone();
        let gw_secret = gateway_secret.clone();
        let gateway: aspen_node::node::HttpGateway = Arc::new(
            move |method: String,
                  path: String,
                  body: Option<String>,
                  headers: std::collections::HashMap<String, String>| {
                let router = gw_router.clone();
                let tk = gw_token.clone();
                let secret = gw_secret.clone();
                Box::pin(async move {
                    use tower::ServiceExt;
                    let mut req = axum::http::Request::builder()
                        .method(method.as_str())
                        .uri(path.as_str())
                        .header("x-aspen-gateway", secret.as_str());
                    if let Some(t) = tk.as_deref() {
                        req = req.header("x-aspen-token", t);
                    }
                    let mut has_ct = false;
                    for (k, v) in &headers {
                        if k.eq_ignore_ascii_case("content-type") {
                            has_ct = true;
                        }
                        req = req.header(k.as_str(), v.as_str());
                    }
                    if body.is_some() && !has_ct {
                        req = req.header("content-type", "application/json");
                    }
                    let req = match req.body(axum::body::Body::from(body.unwrap_or_default())) {
                        Ok(r) => r,
                        Err(e) => {
                            return json!({ "status": 400, "body": format!("bad request: {e}") })
                        }
                    };
                    match router.oneshot(req).await {
                        Ok(resp) => {
                            let status = resp.status().as_u16();
                            let ct = resp
                                .headers()
                                .get("content-type")
                                .and_then(|v| v.to_str().ok())
                                .map(str::to_owned);
                            // A body over the cap used to come back as an
                            // empty 200, which the console read as `{}` (a
                            // long session's history: "e.entries is not a
                            // function", 2026-10-04). Say what happened.
                            let bytes = match axum::body::to_bytes(
                                resp.into_body(),
                                64 * 1024 * 1024,
                            )
                            .await
                            {
                                Ok(b) => b,
                                Err(e) => {
                                    return json!({
                                        "status": 502,
                                        "content_type": "application/json",
                                        "body": json!({ "error": format!("the response is too large to send over the relay (over 64 MB): {e}") }).to_string(),
                                    });
                                }
                            };
                            // A piece of a file can start or end inside a
                            // character: as text it would lose bytes.
                            let texty = status != 206
                                && ct
                                    .as_deref()
                                    .map(|c| {
                                        c.starts_with("application/json") || c.starts_with("text/")
                                    })
                                    .unwrap_or(true);
                            if texty {
                                json!({ "status": status, "content_type": ct, "body": String::from_utf8_lossy(&bytes) })
                            } else {
                                json!({ "status": status, "content_type": ct, "body_b64": aspen_wire::b64::encode(&bytes) })
                            }
                        }
                        Err(e) => json!({ "status": 500, "body": format!("{e}") }),
                    }
                })
            },
        );
        let _ = state.node.inner.http_gateway.set(gateway);
    }

    let listener = tokio::net::TcpListener::bind(listen).await?;
    // Port 0 = ephemeral: the OS just chose, so report what it chose.
    let actual = listener.local_addr().unwrap_or(listen);
    // TLS (docs/TLS.md): the same port, sniffed per connection, unless a
    // separate `--tls-listen` was asked for. The resolver starts empty and
    // fills when a leaf is installed; until then a TLS hello is refused.
    let tls_config = aspen_node::tls::server_config(state.node.inner.tls.resolver.clone())?;
    let acceptor = tokio_rustls::TlsAcceptor::from(tls_config);
    let tls_listener = match tls_listen {
        Some(addr) => Some(tokio::net::TcpListener::bind(addr).await?),
        None => None,
    };
    let tls_actual = tls_listener.as_ref().and_then(|l| l.local_addr().ok());
    let https_port = match tls_actual {
        Some(t) if !t.ip().is_loopback() => Some(t.port()),
        Some(_) => None,
        None if !actual.ip().is_loopback() => Some(actual.port()),
        None => None,
    };
    let _ = state.node.inner.tls.https_port.set(https_port);
    state
        .node
        .inner
        .tls
        .separate_port
        .store(tls_actual.is_some(), std::sync::atomic::Ordering::Relaxed);
    if let Err(e) = aspen_node::tls::reload_resolver(data_dir, &state.node.inner.tls.resolver) {
        tracing::warn!("tls: not serving the certificate on disk: {e:#}");
    }
    // A node that hosts a relay is a client of it too (federation.rs,
    // ensure_dialers): registered under its own name, so a console that
    // attaches through this relay can attach to this node.
    let _ = state.node.inner.self_relay.set(format!(
        "ws://127.0.0.1:{}/api/federation/relay",
        actual.port()
    ));
    if state.node.inner.mesh().is_some() {
        aspen_node::federation::ensure_dialers(state.node.inner.clone());
    }
    // Bound successfully — now this process owns the daemon state file.
    crate::write_daemon_state(
        data_dir,
        actual,
        listen,
        tls_actual,
        tls_listen,
        ui_for_state.as_deref(),
        headless,
    );
    tracing::info!("aspen node API listening on http://{actual}");
    // Never the token: this line lands in aspen.log, which /api/logs and
    // the node_logs op serve (the 2026-10 quality pass). `aspen console`
    // and `aspen status` print the URL with it.
    match &token {
        Some(_) => eprintln!(
            "[aspen] node up: http://{actual} (the console URL with its token: aspen console)"
        ),
        None => eprintln!("[aspen] node up: http://{actual}"),
    }
    if let Some(port) = https_port {
        let serving = state.node.inner.tls.resolver.has_cert();
        eprintln!(
            "[aspen] https on port {port}{}: {}",
            if tls_actual.is_some() {
                ""
            } else {
                " (same port)"
            },
            if serving {
                "certificate installed"
            } else if state
                .node
                .inner
                .data_dir
                .as_deref()
                .map(aspen_node::mesh::MeshFiles::new)
                .and_then(|f| aspen_node::tls::org_without_root(&state.node.inner, &f))
                .is_some()
            {
                "no certificate; the organization doesn't give its machines one"
            } else {
                "no certificate yet — issued by the mesh root once linked (aspen tls status)"
            }
        );
    }
    // Before routing (a Router::layer runs after the path is matched, too
    // late to change a path param): `bare@repo@<this node>` in an agent
    // path is this node's own `bare@repo`. Boards and links carry the
    // fully qualified form from wherever they were made.
    let app = tower::ServiceBuilder::new()
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            self_name_middleware,
        ))
        .service(app);
    let app = axum::ServiceExt::<axum::extract::Request>::into_make_service(app);
    // Two listeners at most: the main one (plain, or sniffed when https
    // shares it) and the optional TLS-only one. The shutdown ladder runs
    // once, on the main server's shutdown; the second waits for it.
    let main_mode = if tls_listener.is_some() {
        crate::tlsserve::Mode::Plain
    } else {
        crate::tlsserve::Mode::Sniff
    };
    let main_listener = crate::tlsserve::TlsListener::new(listener, acceptor.clone(), main_mode);
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
    let second = tls_listener.map(|l| {
        let l = crate::tlsserve::TlsListener::new(l, acceptor, crate::tlsserve::Mode::TlsOnly);
        axum::serve(l, app.clone()).with_graceful_shutdown(async move {
            let _ = done_rx.await;
        })
    });
    let main = axum::serve(main_listener, app).with_graceful_shutdown(async move {
        shutdown_signal(shutdown_notify).await;
        eprintln!("\n[aspen] shutting down sessions…");
        // Going down: exits during the ladder must keep each agent's
        // `live` mark — that mark IS the resume ledger, and because it
        // is maintained continuously it survives a crash too.
        shutdown_node
            .inner
            .shutting_down
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let names: Vec<String> = shutdown_node
            .inner
            .sessions
            .lock()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        // Agents under a host keep running (PROPOSALS-2026-12-A §H-3)
        // unless `aspen down --stop-agents` asked otherwise.
        let stop_all = shutdown_node
            .inner
            .data_dir
            .as_deref()
            .map(aspen_node::node::stop_agents_flag)
            .is_some_and(|f| std::fs::remove_file(f).is_ok())
            // A workspace's container goes with its node (w-354a): its
            // agents stop now, while they can finish writing, and resume at
            // the next start.
            || aspen_node::workspace::is_workspace(&shutdown_node.inner);
        // Tell peers which agents keep running (H-7) before detaching them:
        // every roster from here on names them.
        if !stop_all {
            if let Some(mesh) = shutdown_node.inner.mesh() {
                let keep: Vec<String> = names
                    .iter()
                    .filter(|n| {
                        shutdown_node
                            .inner
                            .live(n)
                            .is_some_and(|s| s.handle.hosted())
                    })
                    .cloned()
                    .collect();
                *mesh.leaving_kept.lock().unwrap() = keep;
            }
        }
        let mut kept = 0;
        for name in names {
            if !stop_all {
                if let Some(sess) = shutdown_node.inner.live(&name) {
                    if sess.handle.hosted() {
                        sess.handle.detach();
                        kept += 1;
                        continue;
                    }
                }
            }
            let hosted = shutdown_node
                .inner
                .live(&name)
                .is_some_and(|s| s.handle.hosted());
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(8),
                shutdown_node.shutdown_for_restart(&name),
            )
            .await;
            // Stopped by this node on its way down: its host's file must not
            // read as "exited while the node was away" at the next start,
            // which would keep the agent stopped instead of resuming it.
            if hosted {
                if let Some(dd) = shutdown_node.inner.data_dir.as_deref() {
                    let f = dd
                        .join("hosts")
                        .join(aspen_core::host::registry_name(&name));
                    // The host writes the exit into its file as the agent
                    // ends; wait for that write, then remove the file.
                    for _ in 0..25 {
                        let done = std::fs::read(&f)
                            .ok()
                            .and_then(|b| {
                                serde_json::from_slice::<aspen_core::host::Registry>(&b).ok()
                            })
                            .is_none_or(|r| r.exited.is_some());
                        if done {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    }
                    let _ = std::fs::remove_file(&f);
                }
            }
        }
        // The last roster: the agents it stopped, and those it keeps
        // running (`kept`), so peers show them right (H-7).
        aspen_node::federation::broadcast_roster(&shutdown_node.inner);
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        if kept > 0 {
            // Let the last acknowledgements reach the hosts.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            eprintln!("[aspen] {kept} agent(s) keep running under their hosts");
        }
        shutdown_node.inner.measure.stop();
        eprintln!("[aspen] bye");
        let _ = done_tx.send(());
    });
    match second {
        Some(s) => {
            let (a, b) = tokio::join!(main, s);
            a?;
            b?;
        }
        None => main.await?,
    }
    Ok(())
}

// --------------------------------------------------------- repo bundles

/// A repo bundle verb (docs/BUNDLES.md), on this node or — when the body
/// names another node — on that one over the mesh. Bundles are big, so the
/// remote call waits up to 30 minutes.
async fn bundle_verb(s: &AppState, op: &'static str, body: Value) -> axum::response::Response {
    if let Some(node) = body
        .get("node")
        .and_then(|n| n.as_str())
        .filter(|n| !n.is_empty() && !is_self_node(s, n))
    {
        let Some(mesh) = s.node.inner.mesh() else {
            return err(StatusCode::NOT_FOUND, "this node is not in a mesh").into_response();
        };
        return match mesh
            .api_call(
                node,
                op,
                "",
                body.clone(),
                std::time::Duration::from_secs(1800),
            )
            .await
        {
            Ok(v) => Json(v).into_response(),
            Err(e) => err(StatusCode::BAD_GATEWAY, format!("{e:#}")).into_response(),
        };
    }
    let inner = s.node.inner.clone();
    let r = tokio::task::spawn_blocking(move || match op {
        "repo_export_preflight" => aspen_node::repobundle::verb_export_preflight(&inner, &body),
        "repo_export" => aspen_node::repobundle::verb_export(&inner, &body),
        "repo_import_preflight" => aspen_node::repobundle::verb_import_preflight(&inner, &body),
        _ => aspen_node::repobundle::verb_import(&inner, &body),
    })
    .await;
    match r {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")).into_response(),
    }
}

/// A `transfer.rs` op here, or on `node` over the mesh.
async fn transfer_verb(
    s: &AppState,
    node: Option<&str>,
    op: &'static str,
    body: Value,
) -> axum::response::Response {
    if let Some(node) = node.filter(|n| !n.is_empty() && !is_self_node(s, n)) {
        let Some(mesh) = s.node.inner.mesh() else {
            return err(StatusCode::NOT_FOUND, "this node is not in a mesh").into_response();
        };
        return match mesh
            .api_call(node, op, "", body, std::time::Duration::from_secs(3600))
            .await
        {
            Ok(v) => Json(v).into_response(),
            Err(e) => err(StatusCode::BAD_GATEWAY, format!("{e:#}")).into_response(),
        };
    }
    match aspen_node::transfer::dispatch(&s.node.inner, op, &body).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct NodeDirQuery {
    node: Option<String>,
    dir: Option<String>,
}

/// GET /api/fs/list?node=&dir= — a node's directory, names only (U-1).
async fn get_fs_list(State(s): S, Query(q): Query<NodeDirQuery>) -> impl IntoResponse {
    transfer_verb(&s, q.node.as_deref(), "fs_list", json!({ "dir": q.dir })).await
}

#[derive(Deserialize)]
struct MkdirBody {
    node: Option<String>,
    dir: String,
    name: String,
}

/// POST /api/fs/mkdir `{node?, dir, name}` — a new folder on a node
/// (PROPOSALS-2026-11-B §B-1).
async fn post_fs_mkdir(State(s): S, Json(b): Json<MkdirBody>) -> impl IntoResponse {
    transfer_verb(
        &s,
        b.node.as_deref(),
        "fs_mkdir",
        json!({ "dir": b.dir, "name": b.name }),
    )
    .await
}

#[derive(Deserialize)]
struct NodeOnly {
    node: Option<String>,
}

/// POST /api/repos/import/upload/{id} `{offset, data, node?}` — one piece.
async fn post_upload_chunk(
    State(s): S,
    Path(id): Path<String>,
    Json(mut b): Json<Value>,
) -> impl IntoResponse {
    let node = b.get("node").and_then(|n| n.as_str()).map(str::to_owned);
    b["id"] = json!(id);
    transfer_verb(&s, node.as_deref(), "upload_chunk", b).await
}
async fn get_upload_size(
    State(s): S,
    Path(id): Path<String>,
    Query(q): Query<NodeOnly>,
) -> impl IntoResponse {
    transfer_verb(&s, q.node.as_deref(), "upload_size", json!({ "id": id })).await
}
async fn post_upload_done(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> impl IntoResponse {
    let node = b.get("node").and_then(|n| n.as_str()).map(str::to_owned);
    transfer_verb(&s, node.as_deref(), "upload_done", json!({ "id": id })).await
}

#[derive(Deserialize)]
struct ExportReadQuery {
    node: Option<String>,
    file: String,
    offset: Option<u64>,
    len: Option<u64>,
}
/// GET /api/repos/export/read?file=&offset=&len=&node= — a piece of an
/// exported bundle, for a download over the relay (U-2).
async fn get_export_read(State(s): S, Query(q): Query<ExportReadQuery>) -> impl IntoResponse {
    transfer_verb(
        &s,
        q.node.as_deref(),
        "export_read",
        json!({ "file": q.file, "offset": q.offset.unwrap_or(0), "len": q.len.unwrap_or(aspen_node::transfer::PIECE) }),
    )
    .await
}

/// POST /api/repos/transfers `{to, from, path, …}` — start a transfer on
/// the target node `to` (U-3).
async fn post_transfer(State(s): S, Json(b): Json<Value>) -> impl IntoResponse {
    let to = b.get("to").and_then(|n| n.as_str()).map(str::to_owned);
    transfer_verb(&s, to.as_deref(), "transfer_start", b).await
}
async fn get_transfer(
    State(s): S,
    Path(id): Path<String>,
    Query(q): Query<NodeOnly>,
) -> impl IntoResponse {
    transfer_verb(&s, q.node.as_deref(), "transfer_get", json!({ "id": id })).await
}
async fn post_transfer_install(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> impl IntoResponse {
    let node = b.get("node").and_then(|n| n.as_str()).map(str::to_owned);
    transfer_verb(&s, node.as_deref(), "transfer_install", json!({ "id": id })).await
}

async fn post_bundle_export_preflight(State(s): S, Json(b): Json<Value>) -> impl IntoResponse {
    bundle_verb(&s, "repo_export_preflight", b).await
}
async fn post_bundle_export(State(s): S, Json(b): Json<Value>) -> impl IntoResponse {
    bundle_verb(&s, "repo_export", b).await
}
async fn post_bundle_import_preflight(State(s): S, Json(b): Json<Value>) -> impl IntoResponse {
    bundle_verb(&s, "repo_import_preflight", b).await
}
async fn post_bundle_import(State(s): S, Json(b): Json<Value>) -> impl IntoResponse {
    bundle_verb(&s, "repo_import", b).await
}

#[derive(Deserialize)]
struct DownloadQuery {
    file: String,
}

/// GET /api/repos/export/download?file=<name> — a bundle from this node's
/// exports dir, streamed (a direct connection; the relay cannot carry it).
async fn get_bundle_download(
    State(s): S,
    Query(q): Query<DownloadQuery>,
) -> axum::response::Response {
    if q.file.contains(['/', '\\'])
        || q.file.starts_with('.')
        || !q.file.ends_with(aspen_node::repobundle::EXT)
    {
        return err(StatusCode::BAD_REQUEST, "bad file name").into_response();
    }
    let Some(dir) = s.node.inner.data_dir.as_deref() else {
        return err(StatusCode::NOT_FOUND, "no data dir").into_response();
    };
    let p = aspen_node::repobundle::exports_dir(dir).join(&q.file);
    let f = match tokio::fs::File::open(&p).await {
        Ok(f) => f,
        Err(_) => return err(StatusCode::NOT_FOUND, "no such export on this node").into_response(),
    };
    let len = f.metadata().await.map(|m| m.len()).unwrap_or(0);
    let body = axum::body::Body::from_stream(tokio_util::io::ReaderStream::new(f));
    (
        [
            ("content-type", "application/octet-stream".to_string()),
            ("content-length", len.to_string()),
            (
                "content-disposition",
                format!("attachment; filename=\"{}\"", q.file),
            ),
        ],
        body,
    )
        .into_response()
}

/// POST /api/repos/import/upload — the raw bundle as the request body
/// (a direct connection), saved to this node's imports dir. Answers the
/// name to pass to the preflight as `file`.
async fn post_bundle_upload(State(s): S, body: axum::body::Body) -> axum::response::Response {
    use futures_util::StreamExt;
    use tokio::io::AsyncWriteExt;
    let Some(dir) = s.node.inner.data_dir.clone() else {
        return err(StatusCode::NOT_FOUND, "no data dir").into_response();
    };
    let dir = aspen_node::repobundle::imports_dir(&dir);
    if let Err(e) = tokio::fs::create_dir_all(&dir).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")).into_response();
    }
    let name = format!(
        "upload-{}.{}",
        uuid::Uuid::new_v4().simple(),
        aspen_node::repobundle::EXT
    );
    let path = dir.join(&name);
    let mut f = match tokio::fs::File::create(&path).await {
        Ok(f) => f,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")).into_response(),
    };
    let mut stream = body.into_data_stream();
    let mut n: u64 = 0;
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(b) => {
                n += b.len() as u64;
                if let Err(e) = f.write_all(&b).await {
                    let _ = tokio::fs::remove_file(&path).await;
                    return err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")).into_response();
                }
            }
            Err(e) => {
                let _ = tokio::fs::remove_file(&path).await;
                return err(StatusCode::BAD_REQUEST, format!("upload interrupted: {e}"))
                    .into_response();
            }
        }
    }
    let _ = f.flush().await;
    Json(json!({ "file": name, "path": path.to_string_lossy(), "bytes": n })).into_response()
}

// --------------------------------------------------------------- preview

#[derive(Deserialize)]
struct PreviewQuery {
    repo: String,
    session: String,
    #[serde(default)]
    harness: Option<String>,
    /// The node the repo lives on; absent or this node = local.
    #[serde(default)]
    node: Option<String>,
    /// The newest part of a long one, not all of it.
    #[serde(default)]
    recent: bool,
}

/// GET /api/sessions/preview?repo&session&harness&node&recent — a transcript
/// read without resuming it (the Mesh list's *preview*), local or from a
/// peer over the `session_preview` op.
async fn get_session_preview(
    State(s): S,
    Query(q): Query<PreviewQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let bad = |e: String| (StatusCode::BAD_REQUEST, Json(json!({ "error": e })));
    match q.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        Some(node) => {
            let mesh = s
                .node
                .inner
                .mesh()
                .ok_or_else(|| bad("not in a mesh".into()))?;
            mesh.api_call(
                node,
                "session_preview",
                "",
                json!({ "repo": q.repo, "session": q.session, "harness": q.harness, "recent": q.recent }),
                std::time::Duration::from_secs(20),
            )
            .await
            .map(Json)
            .map_err(|e| {
                (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({ "error": format!("{e:#}") })),
                )
            })
        }
        None => {
            let harness = q
                .harness
                .as_deref()
                .and_then(aspen_core::Harness::parse)
                .unwrap_or_default();
            let inner = s.node.inner.clone();
            tokio::task::spawn_blocking(move || {
                let repo = std::path::Path::new(&q.repo);
                aspen_node::node::session_preview(&inner, repo, &q.session, harness, q.recent)
            })
            .await
            .map_err(|e| bad(e.to_string()))?
            .map(Json)
            .map_err(|e| bad(format!("{e:#}")))
        }
    }
}

// ------------------------------------------------------------------- TLS

/// GET /api/tls — the mesh CA as known here, this node's leaf and names,
/// the renewal loop's last word (docs/TLS.md).
async fn get_tls(State(s): S) -> Json<Value> {
    let mut v = aspen_node::tls::status_json(&s.node.inner);
    // Trust stores: platform tools, off the runtime's workers.
    let inner = s.node.inner.clone();
    let stores = tokio::task::spawn_blocking(move || aspen_node::tls::stores_cached(&inner, false))
        .await
        .unwrap_or_default();
    v["stores"] = json!(stores);
    Json(v)
}

#[derive(Deserialize, Default)]
struct TrustBody {
    #[serde(default)]
    stores: Vec<String>,
    #[serde(default)]
    remove: bool,
}

/// POST /api/tls/trust {stores?, remove?} — put the mesh CA into this
/// computer's trust stores (every writable one, or the named ones), behind
/// each platform's own consent (TLS.md §6).
async fn post_tls_trust(
    State(s): S,
    body: Option<Json<TrustBody>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Json(b) = body.unwrap_or_default();
    let inner = s.node.inner.clone();
    let Some(ca) = aspen_node::tls::known_ca(&inner) else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "this node knows no mesh TLS CA yet" })),
        ));
    };
    let Some(dir) = inner.data_dir.clone() else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "node has no data dir" })),
        ));
    };
    let ids = b.stores.clone();
    let remove = b.remove;
    let inner2 = inner.clone();
    let results = tokio::task::spawn_blocking(move || {
        let r = aspen_node::truststore::apply(&dir, &ca, &ids, remove);
        let stores = aspen_node::tls::stores_cached(&inner2, true);
        (r, stores)
    })
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("{e}") })),
        )
    })?;
    Ok(Json(
        json!({ "ok": results.0.iter().all(|o| o.ok), "results": results.0, "stores": results.1 }),
    ))
}

/// POST /api/tls/renew — request (or mint, on the root) a leaf now.
async fn post_tls_renew(State(s): S) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    match aspen_node::tls::renew(&s.node.inner).await {
        Ok(summary) => {
            *s.node.inner.tls.last_error.lock().unwrap() = None;
            *s.node.inner.tls.last_ok.lock().unwrap() = Some(aspen_node::store::now_epoch());
            Ok(Json(json!({ "ok": true, "summary": summary })))
        }
        Err(e) => {
            *s.node.inner.tls.last_error.lock().unwrap() = Some(format!("{e:#}"));
            Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": format!("{e:#}") })),
            ))
        }
    }
}

/// POST /api/console/token — a direct-call token for the console asking
/// over the sealed link (TLS.md §8). Refused to anyone else.
async fn post_console_token(
    State(s): S,
    req: axum::extract::Request,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let console = req
        .headers()
        .get("x-aspen-peer")
        .and_then(|v| v.to_str().ok())
        .filter(|c| s.node.inner.mesh().is_some_and(|m| m.is_console(c)))
        .map(str::to_owned)
        .ok_or_else(|| {
            (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "console tokens are minted only for a console asking over its mesh link" })),
            )
        })?;
    let (token, expires) = s.node.inner.mint_console_token(&console);
    let _ = s
        .node
        .inner
        .store
        .record_event("node", "console_token", json!({ "console": console }));
    Ok(Json(
        json!({ "token": token, "expires": expires, "node": s.node.inner.node_name() }),
    ))
}

/// POST /api/mesh/{node}/console-token — the same, for a peer: this node
/// vouches for the console over its link to the peer, which mints.
async fn post_peer_console_token(
    State(s): S,
    Path(node): Path<String>,
    req: axum::extract::Request,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if is_self_node(&s, &node) {
        return post_console_token(State(s), req).await;
    }
    let console = req
        .headers()
        .get("x-aspen-peer")
        .and_then(|v| v.to_str().ok())
        .filter(|c| s.node.inner.mesh().is_some_and(|m| m.is_console(c)))
        .map(str::to_owned)
        .ok_or_else(|| {
            (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "console tokens are minted only for a console asking over its mesh link" })),
            )
        })?;
    let mesh = s.node.inner.mesh().ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "not in a mesh" })),
        )
    })?;
    match mesh
        .api_call(
            &node,
            "console_token",
            "",
            json!({ "console": console }),
            std::time::Duration::from_secs(15),
        )
        .await
    {
        Ok(v) => Ok(Json(v)),
        Err(e) => Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": format!("{e:#}") })),
        )),
    }
}

/// GET /api/tls/root.mobileconfig — the mesh CA as an Apple configuration
/// profile (unsigned): one tap into Settings on an iPhone or a Mac; the
/// full-trust switch still has to be flipped by hand (TLS.md §8).
async fn get_tls_mobileconfig(State(s): S) -> axum::response::Response {
    let Some(ca) = aspen_node::tls::known_ca(&s.node.inner) else {
        return (StatusCode::NOT_FOUND, "this node knows no mesh TLS CA yet").into_response();
    };
    let mesh = ca.mesh.clone();
    let fp = ca.fingerprint().replace(':', "").to_lowercase();
    let uuid_of = |salt: &str| {
        let h = &fp[..32];
        format!(
            "{}-{}-{}-{}-{}{}",
            &h[0..8],
            &h[8..12],
            &h[12..16],
            &h[16..20],
            &h[20..30],
            &salt[..2]
        )
    };
    let b64 = aspen_wire::b64::encode(&ca.der);
    let body = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>PayloadContent</key>
  <array>
    <dict>
      <key>PayloadCertificateFileName</key><string>aspen-mesh-{mesh}.crt</string>
      <key>PayloadContent</key><data>{b64}</data>
      <key>PayloadDescription</key><string>The certificate authority of Aspen mesh {mesh}</string>
      <key>PayloadDisplayName</key><string>Aspen mesh {mesh} CA</string>
      <key>PayloadIdentifier</key><string>aspen.mesh.{mesh}.ca</string>
      <key>PayloadType</key><string>com.apple.security.root</string>
      <key>PayloadUUID</key><string>{u1}</string>
      <key>PayloadVersion</key><integer>1</integer>
    </dict>
  </array>
  <key>PayloadDescription</key><string>Trusts the certificates of the nodes in Aspen mesh {mesh}. After installing, enable full trust under Settings → General → About → Certificate Trust Settings.</string>
  <key>PayloadDisplayName</key><string>Aspen mesh {mesh}</string>
  <key>PayloadIdentifier</key><string>aspen.mesh.{mesh}</string>
  <key>PayloadOrganization</key><string>Aspen</string>
  <key>PayloadRemovalDisallowed</key><false/>
  <key>PayloadType</key><string>Configuration</string>
  <key>PayloadUUID</key><string>{u2}</string>
  <key>PayloadVersion</key><integer>1</integer>
</dict>
</plist>
"#,
        u1 = uuid_of("aa"),
        u2 = uuid_of("bb"),
    );
    (
        [
            (
                "content-type",
                "application/x-apple-aspen-config".to_string(),
            ),
            (
                "content-disposition",
                format!("attachment; filename=\"aspen-mesh-{mesh}.mobileconfig\""),
            ),
        ],
        body,
    )
        .into_response()
}

/// GET /api/tls/root.crt — the mesh CA certificate as a download, for a
/// device that trusts it by hand (a phone).
async fn get_tls_root(State(s): S) -> axum::response::Response {
    let st = aspen_node::tls::status_json(&s.node.inner);
    let Some(pem) = st["ca"]["pem"].as_str() else {
        return (StatusCode::NOT_FOUND, "this node knows no mesh TLS CA yet").into_response();
    };
    let mesh = st["mesh"].as_str().unwrap_or("mesh");
    (
        [
            ("content-type", "application/x-x509-ca-cert".to_string()),
            (
                "content-disposition",
                format!("attachment; filename=\"aspen-mesh-{mesh}.crt\""),
            ),
        ],
        pem.to_owned(),
    )
        .into_response()
}

/// Resolve on Ctrl-C (SIGINT) or SIGTERM — the latter is what `aspen down`
/// sends to a detached node, so both take the clean shutdown ladder.
async fn shutdown_signal(api_request: Arc<tokio::sync::Notify>) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = match signal(SignalKind::terminate()) {
            Ok(s) => s,
            Err(_) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = api_request.notified() => {}
                }
                return;
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
            _ = api_request.notified() => {}
        }
        // A daemon that wedges during the session ladder (a lock held
        // across it, say) must still be stoppable: a second signal, or
        // 60s, ends the process outright. Live marks are already on disk.
        tokio::spawn(async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
                _ = tokio::time::sleep(std::time::Duration::from_secs(60)) => {
                    eprintln!("[aspen] shutdown did not finish in 60s; exiting hard");
                }
            }
            std::process::exit(2);
        });
    }
    #[cfg(not(unix))]
    {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = api_request.notified() => {}
        }
        tokio::spawn(async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = tokio::time::sleep(std::time::Duration::from_secs(60)) => {
                    eprintln!("[aspen] shutdown did not finish in 60s; exiting hard");
                }
            }
            std::process::exit(2);
        });
    }
}

/// Graceful stop over the API: sessions get the clean ladder, agents keep
/// their live marks for revive, daemon.json is removed on exit — the
/// signal `aspen down` waits for.
async fn post_shutdown(State(s): S) -> impl IntoResponse {
    s.shutdown.notify_one();
    Json(json!({ "ok": true, "stopping": true }))
}

/// No other site may show the console in a frame. Its page carries the rest
/// of its policy (ui/policy.ts), where this rule has no effect. A file under
/// `/api` needs the token, and a console served elsewhere frames a PDF from
/// here.
async fn no_other_frames(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let page = !req.uri().path().starts_with("/api/");
    let mut res = next.run(req).await;
    if page {
        res.headers_mut().insert(
            axum::http::header::X_FRAME_OPTIONS,
            axum::http::HeaderValue::from_static("SAMEORIGIN"),
        );
    }
    res
}

/// The console, embedded. Release builds carry ui/dist inside the binary;
/// debug builds read the folder live from disk (rust-embed's behavior).
#[derive(rust_embed::RustEmbed)]
#[folder = "$CARGO_MANIFEST_DIR/../../ui/dist"]
struct UiAssets;

async fn embedded_ui(req: axum::extract::Request) -> axum::response::Response {
    let path = req.uri().path().trim_start_matches('/');
    // SPA routing: unknown paths (and "/") fall back to index.html.
    let (name, spa_fallback) = if path.is_empty() || UiAssets::get(path).is_none() {
        ("index.html", true)
    } else {
        (path, false)
    };
    let Some(file) = UiAssets::get(name) else {
        return err(
            StatusCode::NOT_FOUND,
            "console not built into this binary (build ui/dist, or pass --ui)",
        )
        .into_response();
    };
    let mime = mime_guess::from_path(name).first_or_octet_stream();
    // Hashed assets are immutable; the entry point must always revalidate.
    let cache = if !spa_fallback && name.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    (
        [
            (axum::http::header::CONTENT_TYPE, mime.as_ref().to_owned()),
            (axum::http::header::CACHE_CONTROL, cache.to_owned()),
        ],
        file.data.into_owned(),
    )
        .into_response()
}

async fn headless_root() -> impl IntoResponse {
    (
        StatusCode::NOT_FOUND,
        "aspen node running headless (--headless): API only, no console. \
         Reach this node from another node's console over the mesh.",
    )
}

#[derive(Deserialize)]
struct RepoRenameBody {
    path: String,
    handle: String,
    node: Option<String>,
}

/// Rename a repo's handle — its address segment and channel name. Refused
/// while sessions in it are running (their addresses would change).
async fn post_repo_rename(State(s): S, Json(b): Json<RepoRenameBody>) -> impl IntoResponse {
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(
            &s,
            node,
            "node_repo_rename",
            "",
            json!({ "path": b.path, "handle": b.handle }),
        )
        .await;
    }
    let path = aspen_node::node::normalize_repo(std::path::Path::new(&b.path));
    let live: Vec<String> = s
        .node
        .inner
        .sessions
        .lock()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    let me = s.node.inner.mesh().map(|m| m.identity.node.clone());
    match s
        .node
        .inner
        .store
        .rename_handle(&path, &b.handle, &live, me.as_deref())
    {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

/// Recover repos from Claude Code's session store on this machine and
/// register the new ones.
#[derive(Deserialize, Default)]
struct DiscoverBody {
    /// Node to run discovery on; absent or this node's name = local.
    node: Option<String>,
}

async fn post_repos_discover(State(s): S, body: Option<Json<DiscoverBody>>) -> impl IntoResponse {
    let node = body.and_then(|b| b.0.node);
    if let Some(node) = node.as_deref().filter(|n| !is_self_node(&s, n)) {
        // Run discovery on the peer; its repos register there, not here.
        return proxy(&s, node, "node_discover", "", json!({})).await;
    }
    match s.node.discover_repos() {
        Ok(found) => Json(json!({
            "found": found
                .iter()
                .map(|(path, sessions, added)| json!({
                    "path": path, "sessions": sessions, "added": added,
                }))
                .collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

/// `?node=` reads a peer's.
async fn get_settings(State(s): S, Query(q): Query<NodeQuery>) -> impl IntoResponse {
    if let Some(node) = q.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(&s, node, "node_settings", "", json!({})).await;
    }
    let settings = s
        .node
        .inner
        .data_dir
        .as_deref()
        .map(aspen_node::settings::load)
        .unwrap_or_default();
    Json(serde_json::to_value(settings).unwrap_or_default()).into_response()
}

/// Only the fields in the body change, in each section too; null clears one
/// (`Settings::patched`). `?node=` changes a peer's, except what is changed
/// only on that machine (`Settings::check_afar`).
async fn put_settings(
    State(s): S,
    Query(q): Query<NodeQuery>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    if let Some(node) = q.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return match aspen_node::settings::Settings::check_afar(&body) {
            Ok(()) => proxy(&s, node, "node_settings_set", "", body).await,
            Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        };
    }
    match aspen_node::settings::change(&s.node.inner, &body) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

/// Speech to text (docs/SPEECH.md), on the machine named, or else on the one
/// that reads speech for this one.
async fn speech_call(
    s: &AppState,
    q: NodeQuery,
    op: &str,
    body: Value,
) -> axum::response::Response {
    let inner = &s.node.inner;
    let node = q.node.or_else(|| aspen_node::speech::elsewhere(inner));
    if let Some(node) = node.as_deref().filter(|n| !is_self_node(s, n)) {
        return proxy(s, node, op, "", body).await;
    }
    match aspen_node::speech::serve(inner, op, body).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

async fn get_speech(State(s): S, Query(q): Query<NodeQuery>) -> impl IntoResponse {
    speech_call(&s, q, "speech", json!({})).await
}

async fn post_speech(
    State(s): S,
    Query(q): Query<NodeQuery>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    speech_call(&s, q, "speech_say", body).await
}

/// The model's files go, once speech to text is off.
async fn delete_speech(State(s): S, Query(q): Query<NodeQuery>) -> impl IntoResponse {
    speech_call(&s, q, "speech_drop", json!({})).await
}

/// A backup call, here or on the node named.
async fn backup_call(
    s: &AppState,
    q: NodeQuery,
    op: &str,
    body: Value,
) -> axum::response::Response {
    if let Some(node) = q.node.as_deref().filter(|n| !is_self_node(s, n)) {
        return proxy(s, node, op, "", body).await;
    }
    match aspen_node::backup_run::serve(&s.node.inner, op, &body).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

/// GET /api/backup?node=: a machine's backups, and how the last one went.
async fn get_backup(State(s): S, Query(q): Query<NodeQuery>) -> impl IntoResponse {
    backup_call(&s, q, "node_backup", json!({})).await
}

/// PUT /api/backup?node= {dir?, key?, nightly?, days?, weeks?, work?}
async fn put_backup(
    State(s): S,
    Query(q): Query<NodeQuery>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    backup_call(&s, q, "node_backup_set", body).await
}

/// GET /api/backup/work?node=: work that's only on that machine.
async fn get_backup_work(State(s): S, Query(q): Query<NodeQuery>) -> impl IntoResponse {
    backup_call(&s, q, "node_backup_work", json!({})).await
}

/// POST /api/backup/run?node=: start one, and answer with its name.
async fn post_backup_run(State(s): S, Query(q): Query<NodeQuery>) -> impl IntoResponse {
    backup_call(&s, q, "node_backup_now", json!({})).await
}

/// POST /api/backup/open?node= {id, key, part?}: open a backup with the
/// recovery key, and answer with its plan.
async fn post_backup_open(
    State(s): S,
    Query(q): Query<NodeQuery>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    backup_call(&s, q, "node_backup_open", body).await
}

/// POST /api/backup/plan?node= {session}: the open one's plan, as of now.
async fn post_backup_plan(
    State(s): S,
    Query(q): Query<NodeQuery>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    backup_call(&s, q, "node_backup_plan", body).await
}

/// POST /api/backup/restore?node= {session, back?, projects?, agents?,
/// conversations?, shared?}: fill in or go back, and answer with its name.
async fn post_backup_restore(
    State(s): S,
    Query(q): Query<NodeQuery>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    backup_call(&s, q, "node_backup_restore", body).await
}

/// POST /api/backup/close?node=: close it, and forget the key.
async fn post_backup_close(State(s): S, Query(q): Query<NodeQuery>) -> impl IntoResponse {
    backup_call(&s, q, "node_backup_close", json!({})).await
}

/// GET /api/mesh/backup: `GET /api/backup` of every machine.
async fn get_mesh_backup(State(s): S) -> impl IntoResponse {
    mesh_backup(&s, "node_backup").await
}

/// POST /api/mesh/backup: start one on every machine.
async fn post_mesh_backup(State(s): S) -> impl IntoResponse {
    mesh_backup(&s, "node_backup_now").await
}

async fn mesh_backup(s: &AppState, op: &'static str) -> axum::response::Response {
    match aspen_node::backup_run::everywhere(&s.node.inner, op, json!({})).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct WeeksQuery {
    weeks: Option<usize>,
    /// Only this machine (the report).
    node: Option<String>,
}

/// What this node measured, by week, newest first (docs/MEASUREMENTS.md).
async fn get_measurements(State(s): S, Query(q): Query<WeeksQuery>) -> impl IntoResponse {
    let m = s.node.inner.measure.clone();
    match tokio::task::spawn_blocking(move || m.answer(q.weeks.unwrap_or(4))).await {
        Ok(mut v) => {
            v["list"] = aspen_node::measure::list();
            Json(v).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct MeasureBody {
    #[serde(default)]
    items: Vec<aspen_node::measure::Sent>,
}

/// What a console timed and counted, for this node to keep. `on: false`
/// tells it to stop sending.
async fn post_measure(State(s): S, Json(b): Json<MeasureBody>) -> impl IntoResponse {
    let max = aspen_node::measure::CONSOLE_MAX;
    if b.items.len() > max {
        return err(
            StatusCode::BAD_REQUEST,
            format!("at most {max} items in one call"),
        )
        .into_response();
    }
    let m = &s.node.inner.measure;
    let kept = m.from_console(&b.items);
    Json(json!({ "on": m.on(), "kept": kept })).into_response()
}

/// Each machine's measurements: this node's, and every linked one's. A node
/// that is slow to answer is named, and its answer is there the next time.
async fn measured(s: &AppState, weeks: usize) -> Vec<Value> {
    let m = s.node.inner.measure.clone();
    let (here, parts) = tokio::join!(
        tokio::task::spawn_blocking(move || m.answer(weeks)),
        fanout(
            s,
            "measurements",
            json!({ "weeks": weeks }),
            std::time::Duration::from_secs(30),
            std::time::Duration::from_millis(1500),
        )
    );
    let mut nodes = match nodes_status(s, &parts) {
        Value::Array(v) => v,
        _ => Vec::new(),
    };
    let answers = std::iter::once(here.ok()).chain(parts.iter().map(|p| p.answer.clone()));
    for (n, a) in nodes.iter_mut().zip(answers) {
        n["on"] = a.as_ref().map(|a| a["on"].clone()).unwrap_or_default();
        n["weeks"] = a.map(|a| a["weeks"].clone()).unwrap_or_else(|| json!([]));
        if let (Some(mesh), Some(name)) = (s.node.inner.mesh(), n["node"].as_str()) {
            n["older"] = json!(mesh.is_older_than(name, "measurements"));
        }
    }
    nodes
}

/// For Mesh → Health.
async fn get_mesh_measurements(State(s): S, Query(q): Query<WeeksQuery>) -> impl IntoResponse {
    let nodes = measured(&s, q.weeks.unwrap_or(4)).await;
    let (this_week, last_week) = aspen_node::measure::this_and_last_week();
    Json(json!({
        "this_week": this_week,
        "last_week": last_week,
        "list": aspen_node::measure::list(),
        "nodes": nodes,
    }))
    .into_response()
}

/// The same as a report to read and share (`aspen report`), for every
/// machine or the one named. The report numbers them, and names none.
async fn get_mesh_report(State(s): S, Query(q): Query<WeeksQuery>) -> impl IntoResponse {
    let machines: Vec<Vec<aspen_node::measure::Week>> = measured(&s, q.weeks.unwrap_or(4))
        .await
        .into_iter()
        .filter(|n| q.node.as_deref().is_none_or(|one| n["node"] == one))
        .map(|mut n| serde_json::from_value(n["weeks"].take()).unwrap_or_default())
        .collect();
    Json(json!({
        "name": aspen_node::measure::report_name(),
        "text": aspen_node::measure::report(&machines),
        "machines": machines.iter().filter(|w| !w.is_empty()).count(),
    }))
    .into_response()
}

fn load_or_create_token(data_dir: &std::path::Path) -> Result<String> {
    let path = data_dir.join("api-token");
    if let Ok(existing) = std::fs::read_to_string(&path) {
        let existing = existing.trim().to_owned();
        if !existing.is_empty() {
            return Ok(existing);
        }
    }
    let bytes: [u8; 32] = aspen_wire::random();
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::create_dir_all(data_dir).ok();
    std::fs::write(&path, &token)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(token)
}

/// Collapse `/api/agents/<bare>@<repo>@<me>…` to `/api/agents/<bare>@<repo>…`
/// when `<me>` is this node's mesh identity. The segment arrives
/// percent-encoded (`%40` for `@`) or raw; both forms are handled.
async fn self_name_middleware(
    State(s): S,
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    // This node's name: its mesh name, or the hostname the console shows
    // when there is no mesh (a board pane on a solo node carries it).
    let me = s
        .node
        .inner
        .mesh()
        .map(|m| m.identity.node.clone())
        .unwrap_or_else(|| s.node_name.clone());
    {
        let path = req.uri().path().to_owned();
        if let Some(rest) = path.strip_prefix("/api/agents/") {
            let (seg, tail) = match rest.find('/') {
                Some(i) => (&rest[..i], &rest[i..]),
                None => (rest, ""),
            };
            let decoded = seg.replace("%40", "@");
            let suffix = format!("@{me}");
            if decoded.matches('@').count() == 2 && decoded.ends_with(&suffix) {
                let keep = seg.len()
                    - (if seg.ends_with(&suffix) {
                        suffix.len()
                    } else {
                        suffix.len() + 2
                    });
                let new_path = format!("/api/agents/{}{}", &seg[..keep], tail);
                let pq = match req.uri().query() {
                    Some(q) => format!("{new_path}?{q}"),
                    None => new_path,
                };
                let mut parts = req.uri().clone().into_parts();
                parts.path_and_query = pq.parse().ok();
                if let Ok(uri) = axum::http::Uri::from_parts(parts) {
                    *req.uri_mut() = uri;
                }
            }
        }
    }
    next.run(req).await
}

/// Cross-origin calls from a console that was not served by this node
/// (PROPOSALS-2026-09-D.md §3): the hosted console at methodify.github.io
/// by default, plus `aspen config console-origins`. Only listed origins
/// get the headers; the token still travels in `X-Aspen-Token`. Chrome's
/// Private Network Access preflight (a public page reaching 127.0.0.1)
/// is answered too.
async fn cors_middleware(
    State(s): S,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let origin = req
        .headers()
        .get(axum::http::header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let Some(origin) = origin else {
        return next.run(req).await;
    };
    let allowed = s
        .node
        .inner
        .data_dir
        .as_deref()
        .map(aspen_node::settings::load)
        .and_then(|st| st.console_origins)
        .unwrap_or_else(|| aspen_node::settings::DEFAULT_CONSOLE_ORIGINS.to_owned());
    let ok = allowed
        .split(',')
        .map(str::trim)
        .any(|o| !o.is_empty() && o.eq_ignore_ascii_case(&origin));
    if !ok {
        return next.run(req).await;
    }
    let mut headers = axum::http::HeaderMap::new();
    let hv = |v: &str| axum::http::HeaderValue::from_str(v).unwrap();
    headers.insert(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN, hv(&origin));
    headers.insert(axum::http::header::VARY, hv("Origin"));
    headers.insert(
        axum::http::header::ACCESS_CONTROL_ALLOW_HEADERS,
        hv("content-type, x-aspen-token, range"),
    );
    headers.insert(
        axum::http::header::ACCESS_CONTROL_ALLOW_METHODS,
        hv("GET, POST, PUT, DELETE, OPTIONS"),
    );
    headers.insert(axum::http::header::ACCESS_CONTROL_MAX_AGE, hv("600"));
    if req
        .headers()
        .contains_key("access-control-request-private-network")
    {
        headers.insert("access-control-allow-private-network", hv("true"));
    }
    if req.method() == axum::http::Method::OPTIONS {
        let mut r = StatusCode::NO_CONTENT.into_response();
        r.headers_mut().extend(headers);
        return r;
    }
    let mut r = next.run(req).await;
    r.headers_mut().extend(headers);
    r
}

/// Why a request to a token-less (loopback) node is refused, if it is:
/// a Host that is not loopback, or an Origin that is neither the node's
/// own nor a configured console origin.
fn loopback_request_refusal(s: &AppState, req: &axum::extract::Request) -> Option<String> {
    let headers = req.headers();
    let host = headers
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !host.is_empty() && !is_loopback_host(host) {
        return Some(format!(
            "refused: host {host:?} is not this machine (this node answers on loopback only)"
        ));
    }
    let origin = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|v| v.to_str().ok())?;
    // The node's own origin: the console it serves.
    let own = origin
        .split_once("://")
        .map(|(_, rest)| rest.trim_end_matches('/'))
        .is_some_and(|rest| rest.eq_ignore_ascii_case(host));
    if own {
        return None;
    }
    let allowed = s
        .node
        .inner
        .data_dir
        .as_deref()
        .map(aspen_node::settings::load)
        .and_then(|st| st.console_origins)
        .unwrap_or_else(|| aspen_node::settings::DEFAULT_CONSOLE_ORIGINS.to_owned());
    if allowed
        .split(',')
        .map(str::trim)
        .any(|o| !o.is_empty() && o.eq_ignore_ascii_case(origin))
    {
        return None;
    }
    Some(format!(
        "refused: requests from {origin} are not allowed (add it to console_origins to permit it)"
    ))
}

/// A Host header naming this machine: localhost, *.localhost, or an IP
/// literal (v4 or bracketed v6), with or without a port. A DNS name that
/// happens to resolve to 127.0.0.1 is not one.
fn is_loopback_host(host: &str) -> bool {
    if host.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    let name = if let Some(rest) = host.strip_prefix('[') {
        return rest
            .split(']')
            .next()
            .is_some_and(|ip| ip.parse::<std::net::Ipv6Addr>().is_ok());
    } else {
        host.rsplit_once(':').map_or(host, |(h, p)| {
            if p.chars().all(|c| c.is_ascii_digit()) {
                h
            } else {
                host
            }
        })
    };
    let name = name.to_ascii_lowercase();
    name == "localhost" || name.ends_with(".localhost") || name.parse::<std::net::IpAddr>().is_ok()
}

async fn auth_middleware(
    State(s): S,
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    // `x-aspen-peer` names the mesh peer a request came from over a sealed
    // link; only the http gateway may say so (it stamps a per-process
    // secret). Anyone else's claim is dropped here.
    let from_gateway = req
        .headers()
        .get("x-aspen-gateway")
        .and_then(|v| v.to_str().ok())
        == Some(s.gateway_secret.as_str());
    req.headers_mut().remove("x-aspen-gateway");
    if !from_gateway {
        req.headers_mut().remove("x-aspen-peer");
    }
    let Some(expected) = &s.token else {
        // No token: this node listens on loopback only, so the only guard
        // is that the request really is local and really is ours. A web
        // page in the operator's browser could otherwise POST here
        // (shutdown, update, spawn: CSRF), and a domain rebound to
        // 127.0.0.1 could read everything (DNS rebinding). The CLI and the
        // gateway send no Origin; the console's own origin and the
        // configured console origins pass (the 2026-10 quality pass).
        if let Some(reason) = loopback_request_refusal(&s, &req) {
            return err(StatusCode::FORBIDDEN, reason).into_response();
        }
        return as_caller(&s, req, next).await;
    };
    // Federation carries sealed frames and authenticates cryptographically;
    // the relay admits by cert + challenge and reads nothing it routes. The
    // mesh CA is public material a device fetches before it trusts anything.
    let path = req.uri().path();
    if path.ends_with("/federation/ws")
        || path.ends_with("/federation/relay")
        || path.ends_with("/tls/root.crt")
        || path.ends_with("/tls/root.mobileconfig")
        // A side copy has a secret of its own, which the handler checks. The
        // whole path: another route's could end the same.
        || matches!(
            path.strip_prefix("/api").unwrap_or(path),
            "/copy/tools" | "/copy/call"
        )
    {
        return as_caller(&s, req, next).await;
    }
    let presented = req
        .headers()
        .get("x-aspen-token")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .or_else(|| {
            req.uri().query().and_then(|q| {
                q.split('&')
                    .find_map(|kv| kv.strip_prefix("token=").map(str::to_owned))
            })
        });
    if presented.as_deref() == Some(expected.as_str()) {
        as_caller(&s, req, next).await
    } else if let Some(console) = presented
        .as_deref()
        .and_then(|t| s.node.inner.console_for_token(t))
    {
        // A console calling directly over https with a token it was
        // minted over the sealed link (TLS.md §8).
        if let Ok(v) = axum::http::HeaderValue::from_str(&console) {
            req.headers_mut().insert("x-aspen-peer", v);
        }
        as_caller(&s, req, next).await
    } else {
        err(
            StatusCode::UNAUTHORIZED,
            "missing or invalid node token — this node listens beyond loopback; open the console from the URL `aspen status` prints (it carries the token)",
        )
        .into_response()
    }
}

/// How long each route takes, how big its answer is, and which end in an
/// error (docs/MEASUREMENTS.md). Only the route's pattern is recorded.
async fn measure_middleware(
    State(s): S,
    matched: Option<axum::extract::MatchedPath>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use aspen_node::measure::{
        feature_of_route, Recorder, API_ERROR, API_LEFT, API_SIZE, API_TIME,
    };
    use axum::body::HttpBody;
    /// Dropped before the answer: the caller closed the connection.
    struct Waiting {
        m: Arc<Recorder>,
        route: String,
        answered: bool,
    }
    impl Drop for Waiting {
        fn drop(&mut self) {
            if !self.answered {
                self.m.count(&API_LEFT, &[&self.route]);
            }
        }
    }
    let path = matched.as_ref().map(|p| p.as_str()).unwrap_or_default();
    let mut w = Waiting {
        m: s.node.inner.measure.clone(),
        route: format!(
            "{} {}",
            req.method(),
            path.strip_prefix("/api").unwrap_or(path)
        ),
        answered: false,
    };
    let started = std::time::Instant::now();
    let res = next.run(req).await;
    w.answered = true;
    let status = res.status();
    // A WebSocket isn't an answer.
    if status != StatusCode::SWITCHING_PROTOCOLS {
        w.m.time(&API_TIME, &[&w.route], started.elapsed());
        // A stream has no size yet.
        if let Some(n) = res.body().size_hint().exact() {
            w.m.add(&API_SIZE, &[&w.route], n);
        }
    }
    if status.is_client_error() || status.is_server_error() {
        w.m.count(&API_ERROR, &[&w.route, status.as_str()]);
    } else if let Some((method, path)) = w.route.split_once(' ') {
        w.m.used(feature_of_route(method, path), "person");
    }
    res
}

/// The authorization table on the matched route (aspen_node::authz;
/// PROPOSALS-2026-12-I Part 2 §5.3). A route with no entry is refused. A
/// trust-class route that succeeds for a console raises the notice every
/// other console of the owner sees.
async fn authz_middleware(
    State(s): S,
    matched: Option<axum::extract::MatchedPath>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use aspen_node::authz;
    let method = req.method().as_str().to_owned();
    let template = matched
        .as_ref()
        .map(|m| {
            m.as_str()
                .strip_prefix("/api")
                .unwrap_or(m.as_str())
                .to_owned()
        })
        .unwrap_or_default();
    let Some(mut need) = authz::route_need(&method, &template) else {
        tracing::warn!(%method, %template, "route with no authorization entry refused");
        return err(
            StatusCode::FORBIDDEN,
            format!("forbidden: {method} {template} has no entry in the authorization table"),
        )
        .into_response();
    };
    let caller =
        aspen_node::caller::current().unwrap_or_else(|| aspen_node::caller::local(&s.node.inner));
    // What the request is about, for the role check (T5): the mesh's owner
    // passes every project entry, so it is worked out only for others, and
    // for this node's own token, whose projects may be in another mesh.
    let mut req = req;
    let about = if caller.mesh_owner && !caller.local {
        authz::About::default()
    } else if let Some(id) =
        path_param(&template, req.uri().path(), "{id}").filter(|_| template.starts_with("/boards/"))
    {
        authz::About::project(id)
    } else if let Some(a) = path_param(&template, req.uri().path(), "{name}")
        .filter(|_| template.starts_with("/agents/"))
    {
        authz::about_agent(&s.node.inner, &fold_self(&s, &a))
    } else if template == "/bus/send" {
        // The agent it goes to is in the body.
        let (parts, body) = req.into_parts();
        let bytes = axum::body::to_bytes(body, 64 * 1024 * 1024)
            .await
            .unwrap_or_default();
        let to = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| v.get("to").and_then(|t| t.as_str()).map(str::to_owned))
            .unwrap_or_default();
        req = axum::extract::Request::from_parts(parts, axum::body::Body::from(bytes));
        let to = to.trim().trim_start_matches('@');
        if to == "operator" || to.starts_with("person:") {
            // Writing to a person is anyone's on the mesh (Part 2 §5.6).
            need = authz::route_need("POST", "/console/token").unwrap_or(need);
            authz::About::default()
        } else {
            authz::about_agent(&s.node.inner, &fold_self(&s, to))
        }
    } else {
        authz::About::default()
    };
    // A new project (no record yet) is judged by the save itself, which
    // reads the mesh it is made in (boards::patch_and_notify).
    let new_project = method.eq_ignore_ascii_case("PUT")
        && template == "/boards/{id}"
        && caller.owner
        && about
            .projects
            .first()
            .is_some_and(|p| aspen_node::boards::project_mesh(&s.node.inner, p).is_none());
    if !new_project {
        if let Err(e) = authz::allowed_about(&s.node.inner, need, &caller, &about) {
            return err(StatusCode::FORBIDDEN, e).into_response();
        }
    }
    if !need.trust() || caller.console.is_none() {
        return next.run(req).await;
    }
    // A trust-class route from a console: read which node and agent it is
    // about, then tell the owner's other consoles once it succeeds.
    let agent = path_param(&template, req.uri().path(), "{name}")
        .map(|a| fold_self(&s, &a))
        .unwrap_or_default();
    let (parts, body) = req.into_parts();
    let bytes = match axum::body::to_bytes(body, 4 * 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => {
            return err(StatusCode::PAYLOAD_TOO_LARGE, "request too large").into_response();
        }
    };
    let mut asked = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
    // A transfer names the node it goes to `to`.
    let target = ["node", "to"]
        .iter()
        .find_map(|k| asked.get(*k).and_then(|n| n.as_str()))
        .filter(|n| !n.is_empty() && !is_self_node(&s, n))
        .map(str::to_owned);
    // The project is in the path here, and in the body of the mesh op.
    if let (Some(id), Some(o)) = (
        path_param(&template, parts.uri.path(), "{id}")
            .filter(|_| template.starts_with("/boards/")),
        asked.as_object_mut(),
    ) {
        o.insert("project".into(), json!(id));
    }
    let req = axum::extract::Request::from_parts(parts, axum::body::Body::from(bytes));
    let res = next.run(req).await;
    if !res.status().is_success() {
        return res;
    }
    // These routes answer with a small JSON object, which says what changed
    // (the path a worktree got, the repo an agent came from).
    let (parts, body) = res.into_parts();
    let bytes = match axum::body::to_bytes(body, 16 * 1024 * 1024).await {
        Ok(b) => b,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };
    let answer = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
    authz::trust_done(
        &s.node.inner,
        &caller,
        &format!("{method} {template}"),
        &agent,
        target.as_deref(),
        &asked,
        &answer,
    );
    axum::response::Response::from_parts(parts, axum::body::Body::from(bytes))
}

/// The value of `param` (like `{name}`) in `path`, by its place in
/// `template`, percent-decoded.
fn path_param(template: &str, path: &str, param: &str) -> Option<String> {
    let path = path.strip_prefix("/api").unwrap_or(path);
    let i = template.split('/').position(|seg| seg == param)?;
    let raw = path.split('/').nth(i)?.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut k = 0;
    while k < raw.len() {
        let hex = raw
            .get(k + 1..k + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (raw[k], hex) {
            (b'%', Some(b)) => {
                out.push(b);
                k += 3;
            }
            (c, _) => {
                out.push(c);
                k += 1;
            }
        }
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// Serve `req` as its caller (PROPOSALS-2026-12-I Part 2 §5.2): a console
/// that came over its link or with a minted token, or the node's own token
/// and the CLI. Code below reads it with `aspen_node::caller::current`.
async fn as_caller(
    s: &AppState,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let console = req
        .headers()
        .get("x-aspen-peer")
        .and_then(|v| v.to_str().ok())
        .filter(|c| s.node.inner.mesh().is_some_and(|m| m.is_console(c)))
        .map(str::to_owned);
    // A console's person comes from its certificate (Part 2 §5.2): the
    // owner's console is the owner; anyone else's names its person. No
    // console: the node token, which is the owner's.
    let caller = match &console {
        Some(c) => aspen_node::caller::for_peer(&s.node.inner, c, true),
        None => aspen_node::caller::local(&s.node.inner),
    };
    aspen_node::caller::scope(caller, next.run(req)).await
}

/// One definition (aspen-node), which also reads %COMPUTERNAME%: this
/// copy did not, so a Windows node with no $HOSTNAME named itself
/// differently here (the 2026-10 quality pass).
fn hostname() -> String {
    aspen_node::federation::hostname().unwrap_or_else(|| "node".into())
}

fn err(status: StatusCode, e: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    let text = e.to_string();
    // A peer refused the caller (authz.rs): a refusal, not a broken link.
    let status = if status == StatusCode::BAD_GATEWAY && peer_refused(&text) {
        StatusCode::FORBIDDEN
    } else {
        status
    };
    (status, Json(json!({ "error": text })))
}

/// Whether a proxied call's error is the peer's authorization refusal:
/// `via node 'x': forbidden: …`.
fn peer_refused(text: &str) -> bool {
    text.starts_with("forbidden:") || text.contains("': forbidden:")
}

/// A fully qualified `name@repo@node` address targeting a DIFFERENT node
/// resolves to (local key, node) for mesh proxying; one naming this node
/// collapses to local. `name@repo` is always local.
/// This node's own name, as agents' fully qualified addresses carry it: its
/// mesh name, else the name the console was told.
fn self_name(s: &AppState) -> String {
    s.node
        .inner
        .mesh()
        .map(|m| m.identity.node.clone())
        .unwrap_or_else(|| s.node_name.clone())
}

/// An agent address with this node's own name folded away
/// (PROPOSALS-2026-11-E): `x@repo@<this node>` is `x@repo` here, so a fully
/// qualified address works on the node the agent runs on.
pub(crate) fn fold_self(s: &AppState, name: &str) -> String {
    // Node names come from hostnames: `BRYON-MINI` and `bryon-mini` are one
    // node (the A-1 report: a node refusing its own full address).
    match aspen_node::addr::node_of(name) {
        Some(node) if node.eq_ignore_ascii_case(&self_name(s)) => {
            aspen_node::addr::strip_node(name, node).to_owned()
        }
        _ => name.to_owned(),
    }
}

/// An agent's name from the path, with this node's own name folded away.
struct AgentName(String);

impl axum::extract::FromRequestParts<Arc<AppState>> for AgentName {
    type Rejection = axum::response::Response;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        let Path(name) = Path::<String>::from_request_parts(parts, state)
            .await
            .map_err(|e| e.into_response())?;
        Ok(AgentName(fold_self(state, &name)))
    }
}

fn remote_parts(s: &AppState, name: &str) -> Option<(String, String)> {
    let node = aspen_node::addr::node_of(name)?;
    // This node's own name — its mesh name, or the hostname the console
    // was told when there is no mesh (a board pane on a solo node is
    // addressed `bare@repo@<hostname>`) — means local.
    let me = s
        .node
        .inner
        .mesh()
        .map(|m| m.identity.node.clone())
        .unwrap_or_else(|| s.node_name.clone());
    if node.eq_ignore_ascii_case(&me) {
        return None;
    }
    s.node.inner.mesh()?;
    let key = aspen_node::addr::strip_node(name, node).to_owned();
    Some((key, node.to_owned()))
}

const REMOTE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// For mesh-wide listings (repos), where a peer's slowness shouldn't stall
/// the page: short, and calls run concurrently.
const LIST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6);

/// Proxy one op to the agent's home node; map errors to a response.
async fn proxy(
    s: &AppState,
    node: &str,
    op: &str,
    agent: &str,
    body: Value,
) -> axum::response::Response {
    let Some(mesh) = s.node.inner.mesh() else {
        return err(StatusCode::NOT_FOUND, "this node is not in a mesh").into_response();
    };
    // It reads all of its backup's database first.
    let wait = match op {
        "node_backup_open" => REMOTE_TIMEOUT * 4,
        _ => REMOTE_TIMEOUT,
    };
    match mesh.api_call(node, op, agent, body, wait).await {
        // A peer refusing under the live-elsewhere gate answers with the
        // structured reply; surface it as the same 409 a local call gives.
        Ok(v) if v.get("live_elsewhere").is_some() => live_elsewhere_response(
            "session is being written elsewhere: choose fork or in_place (resume_choice)",
            v.get("live_elsewhere").cloned().unwrap_or(Value::Null),
        ),
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, format!("via node '{node}': {e}")).into_response(),
    }
}

/// `proxy` for ops that answer with an agent (`branch`, `resume_bookmark`,
/// `move_to`, `branch_undo`): the peer answers with its registered key
/// (bare@repo); qualify it with the node, matching the roster, so the
/// console can open it here. (A split on a peer used to come back bare,
/// and the console opened a name this node did not have.)
async fn proxy_agent(
    s: &AppState,
    node: &str,
    op: &str,
    agent: &str,
    body: Value,
) -> axum::response::Response {
    let Some(mesh) = s.node.inner.mesh() else {
        return err(StatusCode::NOT_FOUND, "this node is not in a mesh").into_response();
    };
    match mesh.api_call(node, op, agent, body, REMOTE_TIMEOUT).await {
        Ok(v) if v.get("live_elsewhere").is_some() => live_elsewhere_response(
            "session is being written elsewhere: choose fork or in_place (resume_choice)",
            v.get("live_elsewhere").cloned().unwrap_or(Value::Null),
        ),
        Ok(mut v) => {
            if let Some(key) = v.get("name").and_then(|n| n.as_str()).map(str::to_owned) {
                if aspen_node::addr::node_of(&key).is_none() {
                    v["name"] = Value::String(format!("{key}@{node}"));
                    v["bare"] = Value::String(aspen_node::addr::bare(&key).to_owned());
                    v["node"] = Value::String(node.to_owned());
                    v["remote"] = Value::Bool(true);
                }
            }
            Json(v).into_response()
        }
        Err(e) => err(StatusCode::BAD_GATEWAY, format!("via node '{node}': {e}")).into_response(),
    }
}

/// 409 with `live_elsewhere` — the console turns it into the fork /
/// resume-in-place question.
fn live_elsewhere_response(msg: impl Into<String>, le: Value) -> axum::response::Response {
    (
        StatusCode::CONFLICT,
        Json(json!({ "error": msg.into(), "live_elsewhere": le })),
    )
        .into_response()
}

// ------------------------------------------------------------------- handlers

/// `GET /healthz`: 200 `ok` when the store answers, 503 otherwise.
async fn healthz(State(s): State<Arc<AppState>>) -> (StatusCode, &'static str) {
    if s.node.inner.store.healthy() {
        (StatusCode::OK, "ok")
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "the store doesn't answer")
    }
}

async fn get_node(State(s): S) -> Json<Value> {
    let svc = &s.node.inner.servicing;
    let st = svc.state();
    let policy = s
        .node
        .inner
        .data_dir
        .as_deref()
        .map(aspen_node::settings::load)
        .unwrap_or_default()
        .update;
    let newer = svc.newer();
    let listen = s
        .node
        .inner
        .data_dir
        .as_deref()
        .and_then(crate::read_daemon_state)
        .and_then(|st| st["listen"].as_str().map(str::to_owned));
    let loopback_only = listen
        .as_deref()
        .and_then(|l| l.parse::<std::net::SocketAddr>().ok())
        .is_none_or(|a| a.ip().is_loopback());
    Json(json!({
        // The mesh identity when there is one — what peers, addresses and
        // the fleet views call this node; the hostname is a separate field.
        "node": s.node.inner.mesh().map(|m| m.identity.node.clone()).unwrap_or_else(|| s.node_name.clone()),
        "version": env!("CARGO_PKG_VERSION"),
        "sha": env!("ASPEN_GIT_SHA"),
        "built": env!("ASPEN_BUILD_DATE"),
        "listen": listen,
        "loopback_only": loopback_only,
        // Auto-start at login (PROPOSALS-2026-09-C.md §3).
        "autostart": aspen_node::servicing::autostart_json(&s.node.inner),
        // The harnesses this node can run (HARNESSES.md), with versions.
        "harnesses": s.node.inner.adapters.values().map(|a| json!({
            "name": a.harness(), "binary": a.binary(), "version": a.version(),
            "capabilities": a.capabilities(), "modes": a.permission_modes(),
            "unusable": a.unusable(),
        })).collect::<Vec<_>>(),
        // Computed once at startup: `hostname` is a child process, and a
        // spawn per request sat on a runtime worker (Windows: with a pipe
        // read that can outlive the request).
        "hostname": s.node_name,
        // The owner's name, shown where the console used to say "operator"
        // (PROPOSALS-2026-12-I Part 2 §5.2).
        "owner_name": aspen_node::caller::owner_name(&s.node.inner),
        // Servicing summary for the badge; GET /api/update has the rest.
        "update_available": newer.as_ref().map(|r| r.version.clone()),
        "update_skipped": newer.as_ref().is_some_and(|r| policy.skip.as_deref() == Some(r.version.as_str())),
        "withdrawn": svc.withdrawn(),
        "service_state": st.name(),
        "service_detail": st.detail(),
        "started_at": svc.inventory.started_at,
    }))
}

// ---------------------------------------------------------------- servicing

#[derive(Deserialize, Default)]
struct UpdateBody {
    /// quiet (default) | now
    when: Option<String>,
    /// Act on a peer instead of this node.
    node: Option<String>,
}

/// Full servicing status: release seen, policy, state, inventory, last
/// outcome, rollout progress. `?node=` asks a peer for its own.
async fn get_update(State(s): S, Query(q): Query<NodeQuery>) -> impl IntoResponse {
    if let Some(node) = q.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(&s, node, "node_update_status", "", json!({})).await;
    }
    Json(aspen_node::servicing::status_json(&s.node.inner)).into_response()
}

/// Auto-start at login (PROPOSALS-2026-09-C.md §3). `?node=` asks a peer.
async fn get_autostart(State(s): S, Query(q): Query<NodeQuery>) -> impl IntoResponse {
    if let Some(node) = q.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(&s, node, "node_autostart", "", json!({})).await;
    }
    Json(aspen_node::servicing::autostart_json(&s.node.inner)).into_response()
}

#[derive(Deserialize)]
struct AutostartBody {
    enabled: bool,
    node: Option<String>,
}

/// Enable or disable, on this node or a peer. Enabling on a node with a
/// supervisor restarts its daemon under the supervisor (sessions are
/// revived), so the work runs detached from the daemon: the answer says
/// it started, and the node's `autostart` reflects the result.
async fn put_autostart(State(s): S, Json(b): Json<AutostartBody>) -> impl IntoResponse {
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(
            &s,
            node,
            "node_autostart_set",
            "",
            json!({ "enabled": b.enabled }),
        )
        .await;
    }
    match aspen_node::servicing::launch_cli(
        &s.node.inner,
        &["autostart", if b.enabled { "enable" } else { "disable" }],
    ) {
        Ok(pid) => {
            Json(json!({ "started": true, "pid": pid, "enabled": b.enabled })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize, Default)]
struct SignInBody {
    node: Option<String>,
    harness: Option<String>,
    id: Option<String>,
    code: Option<String>,
}

/// A sign-in op on another node: up to a minute, since the program may
/// take that long to print its address or finish.
async fn signin_proxy(s: &AppState, node: &str, op: &str, body: Value) -> axum::response::Response {
    let Some(mesh) = s.node.inner.mesh() else {
        return err(StatusCode::NOT_FOUND, "this node is not in a mesh").into_response();
    };
    match mesh
        .api_call(node, op, "", body, std::time::Duration::from_secs(60))
        .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, format!("via node '{node}': {e}")).into_response(),
    }
}

/// A node's model sign-ins and the sign-in running there
/// (PROPOSALS-2026-12-I §I2).
async fn get_signin(State(s): S, Query(q): Query<NodeQuery>) -> impl IntoResponse {
    if let Some(node) = q.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return signin_proxy(&s, node, "signin_status", json!({})).await;
    }
    Json(aspen_node::signin::status_json(&s.node.inner)).into_response()
}

/// Check a node's sign-ins now.
async fn post_signin_check(State(s): S, Json(b): Json<SignInBody>) -> impl IntoResponse {
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return signin_proxy(&s, node, "signin_check", json!({})).await;
    }
    aspen_node::signin::refresh(&s.node.inner).await;
    Json(aspen_node::signin::status_json(&s.node.inner)).into_response()
}

/// Start the provider's sign-in on a node; answers with the address to
/// open. The address and the code are never logged.
async fn post_signin_start(State(s): S, Json(b): Json<SignInBody>) -> impl IntoResponse {
    let harness = b.harness.clone().unwrap_or_else(|| "claude".into());
    let by = format!("operator@{}", s.node_name);
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return signin_proxy(
            &s,
            node,
            "signin_start",
            json!({ "harness": harness, "by": by }),
        )
        .await;
    }
    match aspen_node::signin::start(&s.node.inner, &harness, &by).await {
        Ok(job) => Json(json!({ "job": job })).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

/// Pass the code from the sign-in page to the program.
async fn post_signin_code(State(s): S, Json(b): Json<SignInBody>) -> impl IntoResponse {
    let id = b.id.clone().unwrap_or_default();
    let code = b.code.clone().unwrap_or_default();
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return signin_proxy(&s, node, "signin_code", json!({ "id": id, "code": code })).await;
    }
    match aspen_node::signin::submit_code(&s.node.inner, &id, &code).await {
        Ok(job) => Json(json!({ "job": job })).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

/// POST /api/signin/confirm {node?, harness?}: the owner confirms the
/// account a console signed the node in to, and its agents carry on
/// (PROPOSALS-2026-12-I Part 2 §5.3).
async fn post_signin_confirm(State(s): S, Json(b): Json<SignInBody>) -> impl IntoResponse {
    let harness = b.harness.clone().unwrap_or_else(|| "claude".into());
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return signin_proxy(&s, node, "signin_confirm", json!({ "harness": harness })).await;
    }
    match aspen_node::signin::confirm(&s.node.inner, &harness) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

async fn post_signin_cancel(State(s): S, Json(b): Json<SignInBody>) -> impl IntoResponse {
    let id = b.id.clone().unwrap_or_default();
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return signin_proxy(&s, node, "signin_cancel", json!({ "id": id })).await;
    }
    match aspen_node::signin::cancel(&s.node.inner, &id) {
        Ok(job) => Json(json!({ "job": job })).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

// ---------------------------------------------- runtimes (PROPOSALS-2026-12-M)

#[derive(Deserialize, Default)]
struct RuntimeBody {
    node: Option<String>,
    harness: Option<String>,
}

/// A runtime op on another node, when the request names one.
async fn runtime_elsewhere(
    s: &AppState,
    b: &RuntimeBody,
    op: &str,
    body: Value,
) -> Option<axum::response::Response> {
    let node = b.node.as_deref().filter(|n| !is_self_node(s, n))?;
    Some(signin_proxy(s, node, op, body).await)
}

/// A machine notice call, here or on the node it names.
async fn machine_notice(
    s: &AppState,
    node: Option<&str>,
    op: &str,
    body: Value,
    here: impl FnOnce() -> anyhow::Result<Value>,
) -> axum::response::Response {
    let r = match node.filter(|n| !is_self_node(s, n)) {
        Some(n) => aspen_node::machine_notes::elsewhere(&s.node.inner, n, op, body).await,
        None => here(),
    };
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

/// GET /api/machine/notices?node=: what every agent there is told, and
/// which ones got it.
async fn get_machine_notices(State(s): S, Query(q): Query<NodeQuery>) -> impl IntoResponse {
    machine_notice(&s, q.node.as_deref(), "machine_notices", json!({}), || {
        aspen_node::machine_notes::list(&s.node.inner)
    })
    .await
}

/// POST /api/machine/notices {node?, text, expires?}
async fn post_machine_notice(
    State(s): S,
    Json(b): Json<aspen_node::machine_notes::Post>,
) -> impl IntoResponse {
    let body = json!({ "text": b.text, "expires": b.expires });
    machine_notice(&s, b.node.as_deref(), "machine_notice_post", body, || {
        aspen_node::machine_notes::post(&s.node.inner, &b)
    })
    .await
}

/// DELETE /api/machine/notices/{id}?node=: whoever didn't get it yet, won't.
async fn delete_machine_notice(
    State(s): S,
    Path(id): Path<String>,
    Query(q): Query<NodeQuery>,
) -> impl IntoResponse {
    let body = json!({ "id": id });
    machine_notice(
        &s,
        q.node.as_deref(),
        "machine_notice_retract",
        body,
        || aspen_node::machine_notes::retract(&s.node.inner, &id),
    )
    .await
}

/// GET /api/runtimes?node=: a node's runtimes and their updates.
async fn get_runtimes(State(s): S, Query(q): Query<NodeQuery>) -> impl IntoResponse {
    if let Some(node) = q.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return signin_proxy(&s, node, "runtime_status", json!({})).await;
    }
    Json(aspen_node::runtimes::status_json(&s.node.inner)).into_response()
}

/// POST /api/runtimes/check: every linked node reads its versions again,
/// and this one asks npm for the newest.
async fn post_runtimes_check(State(s): S) -> impl IntoResponse {
    let inner = &s.node.inner;
    let mesh = inner.mesh();
    let peers: Vec<String> = mesh
        .as_ref()
        .map(|m| {
            m.peers_serving("runtimes")
                .into_iter()
                .map(|p| p.cert.node)
                .filter(|n| m.link_up(n))
                .collect()
        })
        .unwrap_or_default();
    // A peer that doesn't answer keeps the time of its last reading.
    let asks = peers.iter().map(|p| {
        let mesh = mesh.clone();
        async move {
            if let Some(m) = mesh {
                let _ = m
                    .api_call(p, "runtime_check", "", json!({}), REMOTE_TIMEOUT)
                    .await;
            }
        }
    });
    tokio::join!(
        futures_util::future::join_all(asks),
        aspen_node::runtimes::refresh(inner),
        aspen_node::runtimes::check_newest(inner),
    );
    Json(json!({ "ok": true })).into_response()
}

/// POST /api/runtimes/update {node?, harness}: start the runtime's own
/// update command there; answers with the run, which goes on.
async fn post_runtimes_update(State(s): S, Json(b): Json<RuntimeBody>) -> impl IntoResponse {
    let harness = b.harness.clone().unwrap_or_default();
    let by = format!("operator@{}", s.node_name);
    if let Some(r) = runtime_elsewhere(
        &s,
        &b,
        "runtime_update",
        json!({ "harness": harness, "by": by }),
    )
    .await
    {
        return r;
    }
    let by = aspen_node::caller::asks(&by);
    match aspen_node::runtimes::update(&s.node.inner, &harness, &by).await {
        Ok(run) => Json(json!({ "run": run })).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

/// POST /api/runtimes/update-all {harness}: every machine that is behind,
/// one at a time, stopping at the first failure.
async fn post_runtimes_update_all(State(s): S, Json(b): Json<RuntimeBody>) -> impl IntoResponse {
    match aspen_node::runtimes::update_all(&s.node.inner, &b.harness.unwrap_or_default()) {
        Ok(a) => Json(json!({ "update_all": a })).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

/// DELETE: stop after the machine it is on.
async fn delete_runtimes_update_all(State(s): S) -> impl IntoResponse {
    Json(json!({ "ok": true, "stopping": aspen_node::runtimes::stop_all(&s.node.inner) }))
}

/// POST /api/runtimes/again {node?, harness}: start the idle agents that
/// run another version than the installed one again.
async fn post_runtimes_again(State(s): S, Json(b): Json<RuntimeBody>) -> impl IntoResponse {
    let harness = b.harness.clone().unwrap_or_default();
    if let Some(r) = runtime_elsewhere(&s, &b, "runtime_again", json!({ "harness": harness })).await
    {
        return r;
    }
    match aspen_node::runtimes::start_idle_again(&s.node.inner, &harness).await {
        Ok(a) => Json(json!({ "again": a })).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

/// POST /api/runtimes/dismiss {node?, harness}: a bad ending has been seen.
async fn post_runtimes_dismiss(State(s): S, Json(b): Json<RuntimeBody>) -> impl IntoResponse {
    let harness = b.harness.clone().unwrap_or_default();
    if let Some(r) =
        runtime_elsewhere(&s, &b, "runtime_dismiss", json!({ "harness": harness })).await
    {
        return r;
    }
    aspen_node::runtimes::dismiss(&s.node.inner, &harness);
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize, Default)]
struct NodeQuery {
    node: Option<String>,
    lines: Option<usize>,
}

/// Ask a node to update: drain (refuse spawns, wait for quiet), then run
/// the updater. `when: now` skips the quiet gate — sessions mid-turn lose
/// that turn (they are revived).
async fn post_update(State(s): S, body: Option<Json<UpdateBody>>) -> impl IntoResponse {
    let b = body.map(|b| b.0).unwrap_or_default();
    let when = b.when.clone().unwrap_or_else(|| "quiet".into());
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(
            &s,
            node,
            "node_update",
            "",
            json!({ "when": when, "by": format!("operator@{}", s.node_name) }),
        )
        .await;
    }
    let by = aspen_node::caller::asks("operator");
    match aspen_node::servicing::request(&s.node.inner, &when, &by) {
        Ok(st) => Json(serde_json::to_value(st).unwrap_or_default()).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

async fn delete_update(State(s): S, body: Option<Json<UpdateBody>>) -> impl IntoResponse {
    let b = body.map(|b| b.0).unwrap_or_default();
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(
            &s,
            node,
            "node_update_cancel",
            "",
            json!({ "by": format!("operator@{}", s.node_name) }),
        )
        .await;
    }
    let by = aspen_node::caller::asks("operator");
    match aspen_node::servicing::cancel(&s.node.inner, &by) {
        Ok(c) => Json(json!({ "ok": true, "cancelled": c })).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

async fn post_update_check(State(s): S, body: Option<Json<UpdateBody>>) -> impl IntoResponse {
    let b = body.map(|b| b.0).unwrap_or_default();
    if b.node.as_deref() == Some("*") {
        // The whole mesh: this node plus every linked peer, concurrently.
        let mut results = serde_json::Map::new();
        let peers: Vec<String> = s
            .node
            .inner
            .mesh()
            .map(|m| m.up_nodes())
            .unwrap_or_default();
        let local = aspen_node::servicing::check_async(s.node.inner.clone());
        let remote = futures_util::future::join_all(peers.iter().map(|p| {
            let s = s.clone();
            let p = p.clone();
            async move {
                let r = match s.node.inner.mesh() {
                    Some(m) => {
                        m.api_call(&p, "node_update_check", "", json!({}), LIST_TIMEOUT)
                            .await
                    }
                    None => Err(anyhow::anyhow!("not in a mesh")),
                };
                (p, r)
            }
        }));
        let (local, remote) = tokio::join!(local, remote);
        results.insert(
            self_node_name(&s),
            match local {
                Ok(r) => json!({ "ok": true, "latest": r.version, "behind": s.node.inner.servicing.newer().is_some() }),
                Err(e) => json!({ "ok": false, "error": format!("{e:#}") }),
            },
        );
        for (p, r) in remote {
            results.insert(
                p,
                match r {
                    Ok(v) => v,
                    Err(e) => json!({ "ok": false, "error": e.to_string() }),
                },
            );
        }
        let behind = results
            .values()
            .filter(|v| v["behind"].as_bool() == Some(true))
            .count();
        return Json(json!({ "ok": true, "results": results, "behind": behind })).into_response();
    }
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(&s, node, "node_update_check", "", json!({})).await;
    }
    match aspen_node::servicing::check_async(s.node.inner.clone()).await {
        Ok(r) => Json(json!({
            "ok": true, "latest": r.version, "tag": r.tag,
            "behind": s.node.inner.servicing.newer().is_some(),
        }))
        .into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct PolicyBody {
    /// A node name, or "*" for this node and every linked peer.
    node: Option<String>,
    policy: aspen_node::settings::UpdateSettings,
}

/// Set the update policy on this node, a peer, or the whole mesh (`*`).
async fn put_update_policy(State(s): S, Json(b): Json<PolicyBody>) -> impl IntoResponse {
    if let Err(e) = b.policy.validate() {
        return err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response();
    }
    let set_local = |s: &AppState| -> Result<()> {
        let dir = s
            .node
            .inner
            .data_dir
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("node has no data dir"))?;
        let mut cur = aspen_node::settings::load(dir);
        cur.update = b.policy.clone();
        aspen_node::settings::save(dir, &cur)
    };
    match b.node.as_deref() {
        Some("*") => {
            let mut results = serde_json::Map::new();
            results.insert(
                self_node_name(&s),
                match set_local(&s) {
                    Ok(()) => json!({ "ok": true }),
                    Err(e) => json!({ "ok": false, "error": format!("{e:#}") }),
                },
            );
            if let Some(mesh) = s.node.inner.mesh() {
                for p in mesh.up_nodes() {
                    let r = mesh
                        .api_call(
                            &p,
                            "node_update_policy",
                            "",
                            json!({ "policy": b.policy }),
                            LIST_TIMEOUT,
                        )
                        .await;
                    results.insert(
                        p,
                        match r {
                            Ok(_) => json!({ "ok": true }),
                            Err(e) => json!({ "ok": false, "error": e.to_string() }),
                        },
                    );
                }
            }
            Json(json!({ "ok": true, "results": results })).into_response()
        }
        Some(node) if !is_self_node(&s, node) => {
            proxy(
                &s,
                node,
                "node_update_policy",
                "",
                json!({ "policy": b.policy }),
            )
            .await
        }
        _ => match set_local(&s) {
            Ok(()) => Json(json!({ "ok": true })).into_response(),
            Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
        },
    }
}

/// Rolling update of every linked peer, then this node (docs/SERVICING §7).
async fn post_update_fleet(State(s): S, body: Option<Json<UpdateBody>>) -> impl IntoResponse {
    let when = body
        .and_then(|b| b.0.when)
        .unwrap_or_else(|| "quiet".into());
    match aspen_node::servicing::start_rollout(&s.node.inner, &when) {
        Ok(r) => Json(serde_json::to_value(r).unwrap_or_default()).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

async fn delete_update_fleet(State(s): S) -> impl IntoResponse {
    let stopped = aspen_node::servicing::stop_rollout(&s.node.inner);
    Json(json!({ "ok": true, "stopping": stopped }))
}

/// Tail this node's (or a peer's) daemon log.
async fn get_logs(State(s): S, Query(q): Query<NodeQuery>) -> impl IntoResponse {
    let lines = q.lines.unwrap_or(200);
    if let Some(node) = q.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(&s, node, "node_logs", "", json!({ "lines": lines })).await;
    }
    let Some(dir) = s.node.inner.data_dir.as_deref() else {
        return err(StatusCode::NOT_FOUND, "node has no data dir").into_response();
    };
    let dir = dir.to_path_buf();
    let out = tokio::task::spawn_blocking(move || aspen_node::servicing::tail_log(&dir, lines))
        .await
        .unwrap_or_default();
    Json(json!({ "lines": out })).into_response()
}

fn agent_json(s: &AppState, a: &aspen_node::store::AgentRow) -> Value {
    let live = s.node.inner.live(&a.name);
    let (busy_since, last_tool) = live
        .as_ref()
        .map(|m| m.presence_detail())
        .unwrap_or((None, None));
    json!({
        "name": a.name,
        // Fully qualified, the same from every node (PROPOSALS-2026-11-E).
        "address": format!("{}@{}", a.name, self_name(s)),
        "bare": aspen_node::addr::bare(&a.name),
        "title": a.title,
        "busy_since": busy_since,
        "last_tool": last_tool,
        "last_active": s.node.inner.last_active(a),
        "effort": s.node.inner.store.agent_effort(&a.name),
        "consults": s.node.inner.store.agent_consults(&a.name),
        "setup": aspen_node::setup::of(&s.node.inner, a, live.as_ref()),
        "repo": a.repo.to_string_lossy(),
        "channel": a.channel,
        "session_id": a.session_id,
        // A branch that has not taken a turn: nothing of its own on disk
        // yet, the row still points at the parent.
        "fork_pending": a.fork_pending,
        "charter": a.charter,
        "live": live.is_some(),
        // An agent host holds the process: it outlives a node restart
        // (PROPOSALS-2026-12-A).
        "hosted": live.as_ref().is_some_and(|m| m.handle.hosted()),
        "turn_state": live.as_ref().map(|m| match m.turn_state() {
            TurnState::Idle => "idle",
            TurnState::Busy => "busy",
        }),
        "pending": s.node.inner.store.pending_count(&a.name).unwrap_or(0),
        "spawn_note": live.as_ref().and_then(|m| m.spawn_note.lock().unwrap().clone()),
        "plugins": live.as_ref().map(|m| m.plugins.clone()).unwrap_or_default(),
        // Background work beside the main turn (activity.rs); counts only
        // while live — a stopped session's ledger is history.
        "activities": live.as_ref().map(|m| m.activity_counts.lock().unwrap().clone()),
        "harness": a.harness,
        "mcp": live.as_ref().map(|m| aspen_node::node::mcp_summary(m)),
        "capabilities": live.as_ref().map(|m| m.handle.capabilities()),
        "plugin_updates": match (live.as_ref(), s.node.inner.data_dir.as_deref()) {
            (Some(m), Some(dd)) => aspen_node::plugins::updates_for(dd, &m.plugins),
            _ => Vec::new(),
        },
        "summary": live.as_ref().map(|m| {
            let mut v = aspen_node::node::summary_json(m);
            v["take"] = aspen_node::take::state_json(&s.node.inner, &a.name);
            v
        }),
        "git": aspen_node::gitstate::shown(&a.repo),
        "last_exit_code": a.last_exit_code,
        "last_exit_at": a.last_exit_at,
    })
}

async fn get_agents(State(s): S) -> impl IntoResponse {
    match s.node.inner.store.agents() {
        Ok(rows) => {
            let mut out: Vec<Value> = rows.iter().map(|a| agent_json(&s, a)).collect();
            for v in out.iter_mut() {
                v["node"] = json!(s.node.inner.mesh().map(|m| m.identity.node.clone()));
            }
            if let Some(mesh) = s.node.inner.mesh() {
                // A snapshot: `link_up` takes `links`, and holding `remote`
                // across it inverts get_mesh's order (a real deadlock).
                for (node, agents) in mesh.remote_snapshot() {
                    let node = &node;
                    let reachable = mesh.link_up(node);
                    for a in agents {
                        out.push(json!({
                            "name": format!("{}@{}", a.name, node),
                            "address": format!("{}@{}", a.name, node),
                            "bare": aspen_node::addr::bare(&a.name),
                            "title": a.title,
                            "summary": if reachable { a.summary.clone() } else { None },
                            "repo": null,
                            "channel": a.channel,
                            "session_id": null,
                            "charter": null,
                            "live": a.live && reachable,
                            "turn_state": if reachable { json!(a.turn_state) } else { Value::Null },
                            "activities": if reachable { a.activities.clone() } else { None },
                            "pending": s.node.inner.store.pending_count(&format!("{}@{}", a.name, node)).unwrap_or(0),
                            "node": node,
                            "remote": true,
                            "mesh": mesh.mesh_of_peer(node),
                            "harness": a.harness,
                            "last_active": a.last_active,
                            "effort": a.effort,
                            "consults": a.consults,
                            "setup": a.setup,
                            "role": a.role,
                            "mcp": if reachable { a.mcp.clone() } else { None },
                            "plugins": if reachable { a.plugins.clone().unwrap_or_else(|| json!([])) } else { json!([]) },
                            "plugin_updates": if reachable { a.plugin_updates.clone().unwrap_or_else(|| json!([])) } else { json!([]) },
                        }));
                    }
                }
            }
            // Only the agents the caller may see (T5).
            out.retain(|a| {
                a["name"]
                    .as_str()
                    .is_none_or(|n| aspen_node::authz::may_see_agent(&s.node.inner, n))
            });
            Json(out).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct SpawnBody {
    name: String,
    repo: String,
    /// Which harness runs it: claude | codex (default: the repo's, else claude).
    harness: Option<String>,
    /// Aspen's posture: ask | edits | plan | auto | guarded (HARNESSES.md).
    posture: Option<String>,
    charter: Option<String>,
    model: Option<String>,
    resume: Option<String>,
    #[serde(default)]
    allow_all: bool,
    /// Skip permission prompts (bypassPermissions). Omit to use the repo's
    /// stored default.
    skip_permissions: Option<bool>,
    /// The operator reviewed this repo's autorun surface and trusts it.
    #[serde(default)]
    acknowledge_trust: bool,
    /// When `resume` names a session being written elsewhere: "fork" or
    /// "in_place". Absent → 409 with `live_elsewhere` for the console to ask.
    resume_choice: Option<String>,
    /// Display title to set on the new agent (e.g. carried over from an
    /// mcc session name).
    title: Option<String>,
    /// Per-session harness CLI args (raw string), appended after the
    /// harness defaults from settings.
    extra_args: Option<String>,
    /// Target node for the session. Absent or this node's own name = local;
    /// a peer name spawns on that node over the mesh.
    node: Option<String>,
    /// The starter prompt: the operator's first message once it is up
    /// (PROPOSALS-2026-11-B §B-3).
    prompt: Option<String>,
    /// A project to put it on first.
    project: Option<String>,
    /// The effort it starts at (Claude).
    effort: Option<String>,
}

async fn post_agent(State(s): S, Json(body): Json<SpawnBody>) -> impl IntoResponse {
    // The operator gives the bare name; the address is bare@<repo handle>,
    // composed by the node (names are per repo).
    let name = body.name.trim().trim_start_matches('@').to_owned();
    if name.is_empty()
        || name == "operator"
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return err(
            StatusCode::BAD_REQUEST,
            "agent names are [A-Za-z0-9_-]+ (no '@' — the repo is added for you) and not 'operator'",
        )
        .into_response();
    }

    // Remote spawn: the repo lives on a peer, so start the session there.
    if let Some(node) = body.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        let Some(mesh) = s.node.inner.mesh() else {
            return err(StatusCode::NOT_FOUND, "this node is not in a mesh").into_response();
        };
        let req = json!({
            "name": name, "repo": body.repo, "charter": body.charter,
            "model": body.model, "resume": body.resume, "allow_all": body.allow_all,
            "skip_permissions": body.skip_permissions,
            "acknowledge_trust": body.acknowledge_trust,
            "resume_choice": body.resume_choice,
            "harness": body.harness, "posture": body.posture,
            "title": body.title, "extra_args": body.extra_args,
            "prompt": body.prompt, "project": body.project, "effort": body.effort,
        });
        return match mesh.api_call(node, "spawn", "", req, REMOTE_TIMEOUT).await {
            // The remote signals an untrusted repo the same way local does:
            // a 428 the console turns into the trust-review dialog.
            Ok(v) if v.get("trust_required").and_then(|b| b.as_bool()) == Some(true) => (
                StatusCode::PRECONDITION_REQUIRED,
                Json(json!({
                    "error": "untrusted repo: review what it auto-runs, then retry with acknowledge_trust",
                    "autorun": v.get("autorun").cloned().unwrap_or(Value::Null),
                })),
            )
                .into_response(),
            Ok(v) if v.get("live_elsewhere").is_some() => (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "session is being written elsewhere: choose fork or in_place (resume_choice)",
                    "live_elsewhere": v.get("live_elsewhere").cloned().unwrap_or(Value::Null),
                })),
            )
                .into_response(),
            Ok(v) => {
                // The peer answers with the registered key (bare@repo);
                // qualify it with the node, matching the roster.
                let key = v
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or(&name)
                    .to_owned();
                Json(json!({
                    "name": format!("{key}@{node}"),
                    "bare": aspen_node::addr::bare(&key),
                    "node": node,
                    "remote": true,
                    "repo": body.repo,
                    "live": true,
                }))
                .into_response()
            }
            Err(e) => err(StatusCode::BAD_GATEWAY, format!("via node '{node}': {e}")).into_response(),
        };
    }
    let project = body.project.as_deref().filter(|p| !p.trim().is_empty());
    if let Err(e) = aspen_node::boards::may_join(&s.node.inner, project) {
        return err(StatusCode::FORBIDDEN, e.to_string()).into_response();
    }
    // The trust gate (reference §7.7): headless sessions never show the
    // workspace-trust dialog, so the console owns it. A repo that would
    // auto-run anything requires explicit consent once.
    let repo_path = aspen_node::node::normalize_repo(std::path::Path::new(&body.repo));
    let (autorun, trusted) = s.node.trust_state(&repo_path);
    if body.acknowledge_trust {
        let _ = s.node.record_trust(&repo_path);
    } else if !trusted && autorun.has_autorun {
        return (
            StatusCode::PRECONDITION_REQUIRED,
            Json(json!({
                "error": "untrusted repo: review what it auto-runs, then retry with acknowledge_trust",
                "autorun": autorun,
            })),
        )
            .into_response();
    }
    let opts = SpawnOpts {
        charter: body.charter,
        model: body.model,
        resume: body.resume,
        allow_all: body.allow_all,
        interactive: true,
        skip_permissions: body.skip_permissions,
        extra_args: body.extra_args.filter(|a| !a.trim().is_empty()),
        resume_choice: body.resume_choice,
        harness: body.harness.as_deref().and_then(aspen_core::Harness::parse),
        posture: body.posture.as_deref().and_then(aspen_core::Posture::parse),
        ..Default::default()
    };
    match s
        .node
        .spawn_agent(&name, PathBuf::from(body.repo), opts)
        .await
    {
        Ok(sess) => {
            // The registered key is bare@<repo handle>.
            let key = sess.name.clone();
            if let Some(title) = body.title.as_deref().filter(|t| !t.trim().is_empty()) {
                let _ = s.node.inner.store.set_agent_title(&key, Some(title));
            }
            if let Some(e) = body.effort.as_deref().filter(|e| !e.is_empty()) {
                let _ = s.node.set_effort(&key, Some(e)).await;
            }
            let nonempty = |v: &Option<String>| v.clone().filter(|x| !x.trim().is_empty());
            s.node
                .after_start(&key, nonempty(&body.prompt), nonempty(&body.project));
            let rows = s.node.inner.store.agents().unwrap_or_default();
            match rows.iter().find(|a| a.name == key) {
                Some(a) => Json(agent_json(&s, a)).into_response(),
                None => err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "spawned but not registered",
                )
                .into_response(),
            }
        }
        Err(e)
            if e.downcast_ref::<aspen_node::node::LiveElsewhere>()
                .is_some() =>
        {
            let le = e.downcast_ref::<aspen_node::node::LiveElsewhere>().unwrap();
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": e.to_string(),
                    "live_elsewhere": { "session": le.session, "written_ago_secs": le.written_ago_secs },
                })),
            )
                .into_response()
        }
        Err(e) if e.to_string().contains("already running") => {
            err(StatusCode::CONFLICT, format!("{e:#}")).into_response()
        }
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct MessageBody {
    text: String,
    /// Pasted attachments (PROPOSALS §4); markers in `text` place them.
    #[serde(default)]
    attachments: Vec<aspen_node::artifacts::Attachment>,
}

/// The message body cap: the composer's 24 MB of attachments as base64
/// (4/3), plus the text and JSON around it.
const MESSAGE_BODY_MAX: usize = 34 * 1024 * 1024;

async fn post_message(
    State(s): S,
    AgentName(name): AgentName,
    Json(body): Json<MessageBody>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        let Some(mesh) = s.node.inner.mesh() else {
            return err(StatusCode::NOT_FOUND, "this node is not in a mesh").into_response();
        };
        // A link that is down right now shouldn't lose the operator's
        // words: queue them on the bus (store-and-forward, and the relay
        // mailbox if there is one) and say so. Attachments do not ride
        // the bus yet: with any attached, a down link is an error.
        let has_attachments = !body.attachments.is_empty();
        let queue = |why: String| {
            if has_attachments {
                return err(
                    StatusCode::CONFLICT,
                    format!("link to node '{node}' is down ({why}); a message with attachments can't be queued — try again when the link is back"),
                )
                .into_response();
            }
            match aspen_node::tools::send_message(
                &s.node.inner,
                "operator",
                &format!("@{name}"),
                &body.text,
                "normal",
                None,
                None,
            ) {
                Ok(notes) => (
                    StatusCode::ACCEPTED,
                    Json(json!({
                        "queued": true,
                        "note": format!("link to node '{node}' is down ({why}) — queued on the bus; delivers when it returns"),
                        "notes": notes,
                    })),
                )
                    .into_response(),
                Err(e) => err(StatusCode::BAD_GATEWAY, format!("via node '{node}': {why}; could not queue either: {e}")).into_response(),
            }
        };
        if !mesh.link_up(&node) {
            return queue("no live link".into());
        }
        return match mesh
            .api_call(
                &node,
                "message",
                &bare,
                json!({ "text": body.text, "attachments": body.attachments }),
                REMOTE_TIMEOUT,
            )
            .await
        {
            Ok(v) => Json(v).into_response(),
            Err(e)
                if e.to_string().contains("no live link") || e.to_string().contains("dropped") =>
            {
                queue(e.to_string())
            }
            Err(e) => {
                err(StatusCode::BAD_GATEWAY, format!("via node '{node}': {e}")).into_response()
            }
        };
    }
    match s
        .node
        .send_operator_message_with(&name, body.text, body.attachments)
        .await
    {
        Ok(uuid) => Json(json!({ "uuid": uuid })).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e).into_response(),
    }
}

async fn post_interrupt(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "interrupt", &bare, json!({})).await;
    }
    match s.node.interrupt(&name).await {
        Ok(()) => Json(json!({})).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e).into_response(),
    }
}

/// An agent's queued messages (PROPOSALS-2026-12-F §F3).
async fn get_queue(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "queue_list", &bare, json!({})).await;
    }
    match s.node.inner.store.queue(&name) {
        Ok(q) => {
            Json(json!({ "queue": q, "notes": aspen_node::delivery::notes(&s.node.inner, &name) }))
                .into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

/// Add, edit, remove, move or send a queued message:
/// `{action, id?, text?, by?}`.
async fn post_queue(
    State(s): S,
    AgentName(name): AgentName,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "queue", &bare, body).await;
    }
    match aspen_node::queue::act(&s.node.inner, &name, &body).await {
        Ok(q) => Json(json!({ "queue": q })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e).into_response(),
    }
}

#[derive(Deserialize)]
struct LimitContinueBody {
    on: bool,
}

/// Continue at the usage limit's reset, or not (PROPOSALS-2026-12-F §F1).
async fn post_limit_continue(
    State(s): S,
    AgentName(name): AgentName,
    Json(body): Json<LimitContinueBody>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "limit_continue", &bare, json!({ "on": body.on })).await;
    }
    match s.node.limit_continue(&name, body.on) {
        Ok(st) => Json(json!({ "limit": st })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e).into_response(),
    }
}

#[derive(Deserialize)]
struct PermissionBody {
    allow: bool,
    message: Option<String>,
    updated_input: Option<Value>,
    /// "Always allow" rules — echo the prompt's `suggestions` back verbatim.
    updated_permissions: Option<Value>,
    /// One of the prompt's offered `decisions` (HARNESSES.md); its payload
    /// is the grant.
    decision_id: Option<String>,
}

async fn post_permission(
    State(s): S,
    Path((name, request_id)): Path<(String, String)>,
    Json(body): Json<PermissionBody>,
) -> impl IntoResponse {
    let name = fold_self(&s, &name);
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(
            &s,
            &node,
            "permission",
            &bare,
            json!({
                "request_id": request_id, "allow": body.allow,
                "message": body.message, "updated_input": body.updated_input,
            }),
        )
        .await;
    }
    match s.node.answer_permission_with(
        &name,
        &request_id,
        body.allow,
        body.message,
        body.updated_input,
        body.updated_permissions,
        body.decision_id,
    ) {
        Ok(()) => Json(json!({})).into_response(),
        Err(e) => err(StatusCode::GONE, e).into_response(),
    }
}

// ---- plugins (PROPOSALS §7): the registry is mesh-synced; the catalog and
// cache are this node's. Writes broadcast the roster so peers pull.

async fn get_plugins(State(s): S) -> impl IntoResponse {
    Json(aspen_node::plugins::registry_json(&s.node.inner))
}

#[derive(Deserialize, Default)]
struct SyncQuery {
    marketplace: Option<String>,
    /// `mesh`: every node (L-7); with `node`, that one node.
    scope: Option<String>,
    node: Option<String>,
}

/// Sync plugins here (the console's node), on one node, or on every
/// node of the mesh. A remote sync pushes this node's registry first, so
/// a node the roster sync never reached gets it (PROPOSALS-2026-10-P L-7).
async fn post_plugins_sync(
    State(s): S,
    axum::extract::Query(q): axum::extract::Query<SyncQuery>,
) -> impl IntoResponse {
    let inner = s.node.inner.clone();
    let me = inner.mesh().map(|m| m.identity.node.clone());
    let targets: Vec<String> = match (q.scope.as_deref(), q.node.as_deref()) {
        (_, Some(n)) => vec![n.to_owned()],
        (Some("mesh"), None) => {
            let mut v: Vec<String> = me.iter().cloned().collect();
            if let Some(mesh) = inner.mesh() {
                // Consoles enrol as peers; they hold no plugins.
                v.extend(
                    mesh.peers_serving("plugins")
                        .into_iter()
                        .map(|p| p.cert.node),
                );
            }
            v.sort();
            v.dedup();
            v
        }
        _ => {
            return match aspen_node::plugins::spawn_sync(inner, q.marketplace).await {
                Ok(c) => Json(json!(c)).into_response(),
                Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")).into_response(),
            };
        }
    };
    let registry = aspen_node::plugins::registry_tables(&inner);
    let calls = targets.into_iter().map(|n| {
        let inner = inner.clone();
        let me = me.clone();
        let registry = registry.clone();
        let only = q.marketplace.clone();
        async move {
            let r: Result<Value, String> = if Some(&n) == me.as_ref() {
                aspen_node::plugins::spawn_sync(inner, only)
                    .await
                    .map(|c| json!(c))
                    .map_err(|e| e.to_string())
            } else if let Some(mesh) = inner.mesh() {
                mesh.api_call(
                    &n,
                    "plugins_sync",
                    "",
                    json!({ "marketplace": only, "registry": registry }),
                    std::time::Duration::from_secs(240),
                )
                .await
                .map_err(|e| e.to_string())
            } else {
                Err("not in a mesh".into())
            };
            match r {
                Ok(c) => json!({
                    "node": n, "ok": true,
                    "errors": c.get("errors"), "synced_at": c.get("synced_at"),
                }),
                Err(e) => json!({ "node": n, "ok": false, "error": e }),
            }
        }
    });
    let nodes = futures_util::future::join_all(calls).await;
    Json(json!({ "nodes": nodes })).into_response()
}

/// Every node's plugin state (L-7): which marketplaces it knows, its
/// checkouts, sync times and errors. Nodes that do not answer are listed
/// with why.
async fn get_plugins_status(State(s): S) -> impl IntoResponse {
    let inner = s.node.inner.clone();
    let me = inner.mesh().map(|m| m.identity.node.clone());
    let mut out = vec![
        json!({ "node": me, "ok": true, "local": true, "status": aspen_node::plugins::node_status(&inner) }),
    ];
    if let Some(mesh) = inner.mesh() {
        let mut peers: Vec<String> = mesh
            .peers_serving("plugins")
            .into_iter()
            .map(|p| p.cert.node)
            .collect();
        peers.sort();
        peers.dedup();
        let calls = peers.into_iter().map(|p| {
            let mesh = mesh.clone();
            async move {
                let r = mesh
                    .api_call(&p, "plugins_status", "", json!({}), LIST_TIMEOUT)
                    .await;
                match r {
                    Ok(v) => json!({ "node": p, "ok": true, "status": v }),
                    Err(e) => {
                        // A node before v0.49 has no plugins_status; its
                        // registry view carries the same facts, in full.
                        match mesh
                            .api_call(&p, "plugins_registry_view", "", json!({}), LIST_TIMEOUT)
                            .await
                        {
                            Ok(v) => json!({ "node": p, "ok": true, "legacy": true, "status": legacy_status(&p, &v) }),
                            Err(_) => json!({ "node": p, "ok": false, "error": e.to_string() }),
                        }
                    }
                }
            }
        });
        out.extend(futures_util::future::join_all(calls).await);
    }
    Json(json!({ "nodes": out })).into_response()
}

/// `node_status`'s shape from an older node's full registry view.
fn legacy_status(node: &str, v: &Value) -> Value {
    let cat = v.get("catalog").cloned().unwrap_or(Value::Null);
    let rows: Vec<Value> = v
        .get("marketplaces")
        .and_then(|m| m.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|m| {
            let name = m
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_owned();
            let count = cat
                .get("plugins")
                .and_then(|p| p.as_array())
                .map(|a| {
                    a.iter()
                        .filter(|c| {
                            c.get("marketplace").and_then(|x| x.as_str()) == Some(name.as_str())
                        })
                        .count()
                })
                .unwrap_or(0);
            json!({
                "name": name,
                "source": m.get("source"),
                "checkout": Value::Null,
                "synced_at": cat.get("synced_at").and_then(|s| s.get(&name)),
                "error": cat.get("errors").and_then(|s| s.get(&name)),
                "plugins": count,
                "plugin_errors": [],
            })
        })
        .collect();
    json!({ "node": node, "version": Value::Null, "marketplaces": rows })
}

#[derive(Deserialize)]
struct PluginInspectBody {
    marketplace: String,
    plugin: String,
}

/// Look inside a plugin (L-5): cache it on this node without turning it
/// on, and report what it brings.
async fn post_plugins_inspect(State(s): S, Json(b): Json<PluginInspectBody>) -> impl IntoResponse {
    let inner = s.node.inner.clone();
    let Some(dd) = inner.data_dir.clone() else {
        return err(StatusCode::BAD_REQUEST, "no data dir").into_response();
    };
    let markets = inner.store.marketplaces(false).unwrap_or_default();
    let me = inner.mesh().map(|m| m.identity.node.clone());
    let r = tokio::task::spawn_blocking(move || {
        aspen_node::plugins::inspect(&dd, &markets, &b.marketplace, &b.plugin, me.as_deref())
    })
    .await;
    match r {
        Ok(Ok(p)) => Json(json!({ "provides": p })).into_response(),
        Ok(Err(e)) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn put_library_entry(
    State(s): S,
    Path((marketplace, plugin)): Path<(String, String)>,
) -> impl IntoResponse {
    library_write(&s, marketplace, plugin, false)
}

async fn delete_library_entry(
    State(s): S,
    Path((marketplace, plugin)): Path<(String, String)>,
) -> impl IntoResponse {
    library_write(&s, marketplace, plugin, true)
}

fn library_write(
    s: &Arc<AppState>,
    marketplace: String,
    plugin: String,
    deleted: bool,
) -> axum::response::Response {
    let store = &s.node.inner.store;
    let added_at = store
        .plugin_library(true)
        .unwrap_or_default()
        .into_iter()
        .find(|l| l.marketplace == marketplace && l.plugin == plugin)
        .map(|l| l.added_at);
    let now = store.hlc_now();
    let l = aspen_node::plugins::LibraryEntry {
        marketplace,
        plugin,
        added_at: added_at.filter(|_| !deleted).unwrap_or(now),
        updated_at: now,
        deleted,
    };
    match store.upsert_library_entry(&l) {
        Ok(_) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct MarketLibraryBody {
    /// `all` | `picked` | null (by size)
    library: Option<String>,
}

async fn post_marketplace_library(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<MarketLibraryBody>,
) -> impl IntoResponse {
    if b.library
        .as_deref()
        .is_some_and(|l| l != "all" && l != "picked")
    {
        return err(
            StatusCode::BAD_REQUEST,
            "library must be all | picked | null",
        )
        .into_response();
    }
    let store = &s.node.inner.store;
    let Some(mut m) = store
        .marketplaces(false)
        .unwrap_or_default()
        .into_iter()
        .find(|m| m.name == name)
    else {
        return err(StatusCode::NOT_FOUND, "no such marketplace").into_response();
    };
    m.library = b.library;
    m.updated_at = store.hlc_now();
    match store.upsert_marketplace(&m) {
        Ok(_) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct MarketBody {
    source: aspen_node::plugins::MarketSource,
    #[serde(default)]
    library: Option<String>,
}

async fn put_marketplace(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<MarketBody>,
) -> impl IntoResponse {
    let now = s.node.inner.store.hlc_now();
    let existing = s
        .node
        .inner
        .store
        .marketplaces(true)
        .unwrap_or_default()
        .into_iter()
        .find(|m| m.name == name && !m.deleted);
    // A directory is a path on this node; say so, so other nodes can tell
    // the operator where it lives instead of "directory missing".
    let source = match b.source {
        aspen_node::plugins::MarketSource::Directory { path, node: None } => {
            aspen_node::plugins::MarketSource::Directory {
                path,
                node: s.node.inner.mesh().map(|m| m.identity.node.clone()),
            }
        }
        other => other,
    };
    let m = aspen_node::plugins::Marketplace {
        name,
        source,
        added_at: existing.as_ref().map_or(now, |e| e.added_at),
        updated_at: now,
        deleted: false,
        library: b.library.or_else(|| existing.and_then(|e| e.library)),
    };
    match s.node.inner.store.upsert_marketplace(&m) {
        Ok(_) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            let inner = s.node.inner.clone();
            let only = m.name.clone();
            tokio::spawn(async move {
                let _ = aspen_node::plugins::spawn_sync(inner, Some(only)).await;
            });
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn delete_marketplace(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    let cur = s
        .node
        .inner
        .store
        .marketplaces(true)
        .unwrap_or_default()
        .into_iter()
        .find(|m| m.name == name);
    let Some(mut m) = cur else {
        return err(StatusCode::NOT_FOUND, "no such marketplace").into_response();
    };
    m.deleted = true;
    m.updated_at = s.node.inner.store.hlc_now();
    match s.node.inner.store.upsert_marketplace(&m) {
        Ok(_) => {
            let rules =
                aspen_node::plugins::remove_marketplace(&s.node.inner, &m.name).unwrap_or(0);
            aspen_node::federation::broadcast_roster(&s.node.inner);
            Json(json!({ "ok": true, "rules_removed": rules })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn put_plugin_rule(
    State(s): S,
    Path(id): Path<String>,
    Json(mut r): Json<aspen_node::plugins::Rule>,
) -> impl IntoResponse {
    r.id = id;
    r.deleted = false;
    r.updated_at = s.node.inner.store.hlc_now();
    if !matches!(r.scope_kind.as_str(), "mesh" | "node" | "repo" | "session") {
        return err(
            StatusCode::BAD_REQUEST,
            "scope_kind must be mesh | node | repo | session",
        )
        .into_response();
    }
    match s.node.inner.store.upsert_plugin_rule(&r) {
        Ok(_) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            // Cache what was just activated so the next spawn has it.
            if r.enabled {
                let inner = s.node.inner.clone();
                let only = r.marketplace.clone();
                tokio::spawn(async move {
                    let _ = aspen_node::plugins::spawn_sync(inner, Some(only)).await;
                });
            }
            Json(json!({ "ok": true, "rule": r })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn delete_plugin_rule(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    let cur = s
        .node
        .inner
        .store
        .plugin_rules(true)
        .unwrap_or_default()
        .into_iter()
        .find(|r| r.id == id);
    let Some(mut r) = cur else {
        return err(StatusCode::NOT_FOUND, "no such rule").into_response();
    };
    r.deleted = true;
    r.updated_at = s.node.inner.store.hlc_now();
    match s.node.inner.store.upsert_plugin_rule(&r) {
        Ok(_) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct EffectiveQuery {
    /// Agent name (local `bare@repo`, or `bare@repo@node` for a remote one).
    agent: String,
}

/// The plugins a session would start with now, per the rules.
async fn get_plugins_effective(
    State(s): S,
    axum::extract::Query(q): axum::extract::Query<EffectiveQuery>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &q.agent) {
        let _ = bare;
        // A remote agent's effective set is its home node's business; ask it.
        return proxy(&s, &node, "plugins_effective", &q.agent, json!({})).await;
    }
    let Some(dd) = s.node.inner.data_dir.as_deref() else {
        return err(StatusCode::NOT_FOUND, "no data dir").into_response();
    };
    let rows = s.node.inner.store.agents().unwrap_or_default();
    let Some(row) = rows.iter().find(|a| a.name == q.agent) else {
        return err(
            StatusCode::NOT_FOUND,
            format!("no agent named @{}", q.agent),
        )
        .into_response();
    };
    let rules = s.node.inner.store.plugin_rules(false).unwrap_or_default();
    let node = self_node_name(&s);
    let (active, missing) = aspen_node::plugins::resolve(dd, &rules, &node, &row.repo, &row.name);
    let running = s
        .node
        .inner
        .live(&row.name)
        .map(|m| m.plugins.clone())
        .unwrap_or_default();
    Json(json!({
        "would_start_with": active,
        "missing": missing,
        "running": running,
        "updates": aspen_node::plugins::updates_for(dd, &running),
    }))
    .into_response()
}

// ---- boards (PROPOSALS §6): stored here, synced across the mesh by
// roster digest; the console reads and writes the local node only.

async fn get_boards(State(s): S) -> impl IntoResponse {
    // Each with the caller's own desk (Proposal J §4.4).
    match aspen_node::boards::served_boards(&s.node.inner, false) {
        Ok(mut b) => {
            // Only the projects the caller may read (T5).
            b.retain(|b| aspen_node::authz::may_read_project(&s.node.inner, &b.id));
            let b: Vec<Value> = b
                .iter()
                .map(|b| {
                    let mut v = json!(b);
                    if let Some(y) = aspen_node::boards::yours(&s.node.inner, b) {
                        v["yours"] = y;
                    }
                    if aspen_node::holders::org_archived(&s.node.inner, &b.id) {
                        v["status"] = json!("archived");
                    }
                    v
                })
                .collect();
            Json(b).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

/// GET /api/boards/{id}/activity — a project's timeline on this node
/// (PROPOSALS-2026-11-A §A-6): its events (joins, leaves, charter,
/// status, renames) and its team's messages, oldest first.
async fn get_project_activity(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    let store = &s.node.inner.store;
    let mut items: Vec<Value> = store
        .events(0.0, f64::MAX, Some(&format!("project:{id}")), 500)
        .unwrap_or_default()
        .into_iter()
        .map(|e| json!({ "ts": e.ts, "kind": "event", "event": e.kind, "detail": e.detail }))
        .collect();
    for m in project_messages_mesh(&s, &id).await {
        items.push(json!({ "ts": m["created_at"], "kind": "message", "message": m }));
    }
    items.sort_by(|a, b| {
        a["ts"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&b["ts"].as_f64().unwrap_or(0.0))
    });
    Json(json!({ "items": items }))
}

/// A project's team thread from this node and every reachable peer: a
/// post lives on its sender's node and each recipient's, so the console's
/// node may hold none of it (PROPOSALS-2026-11-A §5). One row per post.
async fn project_messages_mesh(s: &AppState, id: &str) -> Vec<Value> {
    let mut all: Vec<Value> = s
        .node
        .inner
        .store
        .project_messages(id, 300)
        .unwrap_or_default()
        .iter()
        .map(message_json)
        .collect();
    if let Some(mesh) = s.node.inner.mesh() {
        // Only the project's own mesh hears of it (Proposal J §4.1).
        let pm =
            aspen_node::boards::project_mesh(&s.node.inner, id).unwrap_or_else(|| mesh.mesh_name());
        let calls = mesh
            .peers_serving("projects")
            .into_iter()
            .filter(|p| mesh.link_up(&p.cert.node))
            .filter(|p| {
                mesh.mesh_of_peer(&p.cert.node)
                    .unwrap_or_else(|| mesh.mesh_name())
                    == pm
            })
            .map(|peer| {
                let mesh = mesh.clone();
                let id = id.to_owned();
                async move {
                    mesh.api_call(
                        &peer.cert.node,
                        "project_activity",
                        "",
                        json!({ "id": id }),
                        std::time::Duration::from_secs(8),
                    )
                    .await
                    .ok()
                }
            });
        for v in futures_util::future::join_all(calls)
            .await
            .into_iter()
            .flatten()
        {
            all.extend(
                v.get("messages")
                    .and_then(|m| m.as_array())
                    .cloned()
                    .unwrap_or_default(),
            );
        }
    }
    // The same post seen from several nodes: its time and text agree (the
    // sender is spelled from each node's side: `far@q` there, `far@q@b`
    // here). This node's copy comes first and stays.
    let mut seen = std::collections::HashSet::new();
    all.retain(|m| {
        let key = format!(
            "{:.3}|{}|{}",
            m["created_at"].as_f64().unwrap_or(0.0),
            aspen_node::addr::bare(m["sender"].as_str().unwrap_or("")),
            m["body"].as_str().unwrap_or("")
        );
        seen.insert(key)
    });
    all
}

#[derive(Deserialize)]
struct ProjectPostBody {
    body: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    urgency: Option<String>,
}

fn project_board(s: &AppState, id: &str) -> Option<aspen_node::store::Board> {
    s.node
        .inner
        .store
        .boards(false)
        .ok()?
        .into_iter()
        .find(|b| b.id == id)
}

/// POST /api/boards/{id}/post — the operator posts on the team thread.
async fn post_project_post(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<ProjectPostBody>,
) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    let decision = b.kind.as_deref() == Some("decision");
    match aspen_node::projects::post(
        &s.node.inner,
        "operator",
        &board,
        &b.body,
        b.urgency.as_deref().unwrap_or("normal"),
        decision,
    ) {
        Ok(notes) => Json(json!({ "ok": true, "notes": notes })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e).into_response(),
    }
}

#[derive(Deserialize)]
struct DecisionBody {
    text: String,
}

/// GET /api/boards/{id}/pins — the project's pins, each with where it
/// stands: `state` (ok, missing, away, refused, no_member), the member it
/// opens through (`via`), its full path (`abs`), size and mtime.
async fn get_project_pins(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    let pins = aspen_node::pins::report(&s.node.inner, &board).await;
    Json(json!({ "pins": pins })).into_response()
}

#[derive(Deserialize)]
struct ProjectPinBody {
    /// The member it is pinned through (its repo is the pin's repo).
    agent: String,
    /// Absolute, or relative to that agent's repo.
    path: String,
    #[serde(default)]
    label: Option<String>,
}

/// POST /api/boards/{id}/pins `{agent, path, label?}` — pin a file or a
/// folder in a member's repo. A path already pinned returns that pin.
async fn post_project_pin(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<ProjectPinBody>,
) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    let agent = fold_self(&s, &b.agent);
    match aspen_node::pins::add(
        &s.node.inner,
        &board,
        &agent,
        &b.path,
        b.label.as_deref(),
        "operator",
    )
    .await
    {
        Ok(p) => Json(json!({ "ok": true, "pin": p })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

/// DELETE /api/boards/{id}/pins/{pid} — unpin.
async fn delete_project_pin(
    State(s): S,
    Path((id, pid)): Path<(String, String)>,
) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    match aspen_node::pins::remove(&s.node.inner, &board, &pid) {
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, format!("{e:#}")).into_response(),
    }
}

// ------------------------------------------------ libraries (docs/STANDARDS.md)

/// Run a library call off the runtime's workers, as the request's caller,
/// and answer with what it gives.
async fn library_call<T, F>(s: &AppState, f: F) -> axum::response::Response
where
    T: serde::Serialize + Send + 'static,
    F: FnOnce(&Arc<aspen_node::node::NodeInner>) -> anyhow::Result<T> + Send + 'static,
{
    let inner = s.node.inner.clone();
    let c = aspen_node::caller::current();
    let run = move || match c {
        Some(c) => aspen_node::caller::scope_sync(c, || f(&inner)),
        None => f(&inner),
    };
    match tokio::task::spawn_blocking(run).await {
        Ok(Ok(v)) => Json(json!(v)).into_response(),
        Ok(Err(e)) => {
            let e = format!("{e:#}");
            let code = if e.starts_with("forbidden") {
                StatusCode::FORBIDDEN
            } else if e.starts_with("no ") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            err(code, e).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn get_libraries(State(s): S) -> impl IntoResponse {
    library_call(&s, |n| {
        Ok(json!({ "libraries": aspen_node::library::list(n) }))
    })
    .await
}

#[derive(Deserialize)]
struct LibraryBody {
    name: String,
    /// What belongs in it.
    #[serde(default)]
    about: String,
    #[serde(default)]
    mesh: Option<String>,
}

async fn post_library(State(s): S, Json(b): Json<LibraryBody>) -> impl IntoResponse {
    library_call(&s, move |n| {
        let id = aspen_node::library::create(n, &b.name, &b.about, b.mesh.as_deref())?;
        Ok(json!({ "ok": true, "id": id }))
    })
    .await
}

/// GET /api/collections: the organization's collections, with the published
/// patterns that everyone in it reads.
async fn get_collections(State(s): S) -> impl IntoResponse {
    Json(aspen_node::collections::list(&s.node.inner).await)
}

#[derive(serde::Deserialize)]
struct PatternOf {
    name: String,
    #[serde(default)]
    version: Option<u32>,
}

/// GET /api/collections/{id}/pattern?name=&version=: one, with its text.
async fn get_collection_pattern(
    State(s): S,
    Path(id): Path<String>,
    Query(q): Query<PatternOf>,
) -> impl IntoResponse {
    match aspen_node::collections::get(&s.node.inner, &id, &q.name, q.version).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

/// The copy a project takes from a collection, when whoever asks can't read
/// the library on this node.
async fn copy_for(
    s: &AppState,
    lib: &str,
    name: &str,
    version: Option<u32>,
) -> Result<Option<aspen_node::collections::Copy>, String> {
    aspen_node::collections::copy_for(&s.node.inner, lib, name, version)
        .await
        .map_err(|e| format!("{e:#}"))
}

/// GET /api/boards/{id}/standards: a library's standards, drafts, and the
/// projects that use it, or the standards a project uses.
async fn get_standards(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    library_call(&s, move |n| aspen_node::library::overview(n, &id)).await
}

/// GET /api/boards/{id}/standards/one?name=&version= | ?draft= |
/// ?library=&name=: one, with its text.
async fn get_standard(
    State(s): S,
    Path(id): Path<String>,
    Query(q): Query<aspen_node::library::Which>,
) -> impl IntoResponse {
    library_call(&s, move |n| aspen_node::library::get(n, &id, &q)).await
}

/// GET /api/boards/{id}/standards/file?…&path=: one of its files. Served as
/// plain bytes, never as a page.
async fn get_standard_file(
    State(s): S,
    Path(id): Path<String>,
    Query(q): Query<aspen_node::library::Which>,
) -> axum::response::Response {
    let inner = s.node.inner.clone();
    let c = aspen_node::caller::current();
    let run = move || match c {
        Some(c) => aspen_node::caller::scope_sync(c, || aspen_node::library::file(&inner, &id, &q)),
        None => aspen_node::library::file(&inner, &id, &q),
    };
    match tokio::task::spawn_blocking(run).await {
        Ok(Ok(b)) => (
            [
                (
                    axum::http::header::CONTENT_TYPE,
                    if std::str::from_utf8(&b).is_ok() {
                        "text/plain; charset=utf-8"
                    } else {
                        "application/octet-stream"
                    },
                ),
                (axum::http::header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            b,
        )
            .into_response(),
        Ok(Err(e)) => err(StatusCode::NOT_FOUND, format!("{e:#}")).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize, Default)]
struct DraftBody {
    name: Option<String>,
    title: Option<String>,
    description: Option<String>,
    state: Option<String>,
    /// The whole folder: path → its bytes in base64.
    files: Option<std::collections::BTreeMap<String, String>>,
    /// Where files came from: path → `repository@commit:path`.
    #[serde(default)]
    from: std::collections::HashMap<String, String>,
}

impl DraftBody {
    fn patch(self) -> anyhow::Result<aspen_node::library::DraftPatch> {
        let files = self
            .files
            .map(|f| {
                f.into_iter()
                    .map(|(p, b)| {
                        let b = aspen_node::projfiles::decode_b64(&b)
                            .map_err(|e| anyhow::anyhow!("{p}: {e}"))?;
                        Ok((p, b))
                    })
                    .collect::<anyhow::Result<_>>()
            })
            .transpose()?;
        Ok(aspen_node::library::DraftPatch {
            name: self.name,
            title: self.title,
            description: self.description,
            state: self.state,
            files,
            from: self.from,
        })
    }
}

async fn post_draft(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<DraftBody>,
) -> impl IntoResponse {
    library_call(&s, move |n| {
        aspen_node::library::save_draft(n, &id, None, b.patch()?)
    })
    .await
}

async fn patch_draft(
    State(s): S,
    Path((id, did)): Path<(String, String)>,
    Json(b): Json<DraftBody>,
) -> impl IntoResponse {
    library_call(&s, move |n| {
        aspen_node::librarian::person_draft(n, &id, &did, b.patch()?)
    })
    .await
}

async fn delete_draft(State(s): S, Path((id, did)): Path<(String, String)>) -> impl IntoResponse {
    library_call(&s, move |n| {
        aspen_node::librarian::person_delete(n, &id, &did)?;
        Ok(json!({ "ok": true }))
    })
    .await
}

#[derive(Deserialize, Default)]
struct PublishBody {
    /// What changed, and why.
    #[serde(default)]
    note: String,
}

/// A version, and in `catalog` who asks the organization's controller to
/// list or withdraw it. Absent when no controller signs a catalog of it.
fn with_catalog(
    (v, asked): (
        aspen_node::library::Version,
        Option<aspen_node::catalog::Asked>,
    ),
) -> Value {
    let mut j = json!(v);
    if let Some(a) = asked {
        j["catalog"] = json!(a);
    }
    j
}

async fn publish_draft(
    State(s): S,
    Path((id, did)): Path<(String, String)>,
    body: Option<Json<PublishBody>>,
) -> impl IntoResponse {
    let note = body.map(|b| b.0.note).unwrap_or_default();
    library_call(&s, move |n| {
        aspen_node::librarian::person_publish(n, &id, &did, &note).map(with_catalog)
    })
    .await
}

#[derive(Deserialize)]
struct MarkBody {
    name: String,
    version: u32,
    /// `withdrawn` or `built`.
    what: String,
    #[serde(default)]
    note: String,
}

async fn mark_standard(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<MarkBody>,
) -> impl IntoResponse {
    library_call(&s, move |n| {
        aspen_node::library::mark(n, &id, &b.name, b.version, &b.what, &b.note).map(with_catalog)
    })
    .await
}

/// Ask the organization to list every version of a library that its catalog
/// doesn't have.
async fn ask_catalog(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    library_call(&s, move |n| {
        let (n, c) = aspen_node::catalog::ask_all(n, &id)?;
        Ok(json!({ "asked": n, "catalog": c }))
    })
    .await
}

#[derive(Deserialize)]
struct ImportStandardsBody {
    /// A folder on this node: a standard, or a folder of them.
    path: String,
}

async fn import_standards(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<ImportStandardsBody>,
) -> impl IntoResponse {
    library_call(&s, move |n| {
        let r = aspen_node::library::import(n, &id, std::path::Path::new(b.path.trim()))?;
        Ok(json!({ "folders": r }))
    })
    .await
}

#[derive(Deserialize)]
struct UseBody {
    library: String,
    name: String,
    /// The newest, without one.
    #[serde(default)]
    version: Option<u32>,
}

async fn use_standard(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<UseBody>,
) -> impl IntoResponse {
    let copy = match copy_for(&s, &b.library, &b.name, b.version).await {
        Ok(c) => c,
        Err(e) => return err(StatusCode::BAD_REQUEST, e).into_response(),
    };
    library_call(&s, move |n| {
        aspen_node::library::choose_with(n, &id, &b.library, &b.name, b.version, copy)
    })
    .await
}

/// Harvest projects into a library: `{projects: [{project, note?}],
/// look_for?, consult?, start?: {node?, harness?, model?, effort?}}`.
async fn post_harvest(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<aspen_node::librarian::Harvest>,
) -> impl IntoResponse {
    match aspen_node::librarian::harvest(&s.node, &id, b).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

async fn post_ask_projects(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<aspen_node::librarian::Ask>,
) -> impl IntoResponse {
    match aspen_node::librarian::ask_projects(&s.node, &id, b).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

async fn draft_origin(
    State(s): S,
    Path(id): Path<String>,
    Query(q): Query<aspen_node::library::Which>,
) -> impl IntoResponse {
    library_call(&s, move |n| {
        aspen_node::librarian::against_source(n, &id, &q)
    })
    .await
}

async fn post_library_note(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<aspen_node::library::NotePatch>,
) -> impl IntoResponse {
    library_call(&s, move |n| {
        aspen_node::librarian::person_note(n, &id, None, b)
    })
    .await
}

async fn patch_library_note(
    State(s): S,
    Path((id, nid)): Path<(String, String)>,
    Json(b): Json<aspen_node::library::NotePatch>,
) -> impl IntoResponse {
    library_call(&s, move |n| {
        aspen_node::librarian::person_note(n, &id, Some(&nid), b)
    })
    .await
}

#[derive(Deserialize)]
struct SourceBody {
    project: String,
    #[serde(default)]
    note: String,
}

async fn add_source(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<SourceBody>,
) -> impl IntoResponse {
    library_call(&s, move |n| {
        aspen_node::library::add_source(n, &id, &b.project, &b.note)
    })
    .await
}

async fn drop_source(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<SourceBody>,
) -> impl IntoResponse {
    library_call(&s, move |n| {
        aspen_node::library::drop_source(n, &id, &b.project)?;
        Ok(json!({ "ok": true }))
    })
    .await
}

/// GET /api/required: the patterns an organization requires, and how the
/// projects this node holds stand.
async fn get_required(State(s): S) -> impl IntoResponse {
    library_call(&s, |n| {
        Ok(json!({ "node": n.node_name(), "required": aspen_node::required::overview(n) }))
    })
    .await
}

#[derive(Deserialize)]
struct AnswerBody {
    library: String,
    name: String,
    /// Why the project doesn't use it.
    #[serde(default)]
    note: String,
}

async fn answer_required(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<AnswerBody>,
) -> impl IntoResponse {
    library_call(&s, move |n| {
        aspen_node::library::answer(n, &id, &b.library, &b.name, Some(&b.note))?;
        Ok(json!({ "ok": true }))
    })
    .await
}

async fn unanswer_required(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<AnswerBody>,
) -> impl IntoResponse {
    library_call(&s, move |n| {
        aspen_node::library::answer(n, &id, &b.library, &b.name, None)?;
        Ok(json!({ "ok": true }))
    })
    .await
}

async fn drop_standard(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<UseBody>,
) -> impl IntoResponse {
    library_call(&s, move |n| {
        aspen_node::library::drop_use(n, &id, &b.library, &b.name)?;
        Ok(json!({ "ok": true }))
    })
    .await
}

/// GET /api/boards/{id}/standards/changes?library=&name=: from the version
/// a project uses to the newest. In a library, ?draft=: from its newest
/// version to the draft.
async fn standard_changes(
    State(s): S,
    Path(id): Path<String>,
    Query(q): Query<aspen_node::library::Which>,
) -> impl IntoResponse {
    let mut copy = None;
    if let (None, Some(lib)) = (&q.draft, &q.library) {
        copy = match copy_for(&s, lib, &q.name, None).await {
            Ok(c) => c,
            Err(e) => return err(StatusCode::BAD_REQUEST, e).into_response(),
        };
    }
    library_call(&s, move |n| {
        if let Some(d) = &q.draft {
            return aspen_node::standards::draft_changes(n, &id, d);
        }
        let lib = q.library.as_deref().unwrap_or("");
        aspen_node::standards::changes_with(n, &id, lib, &q.name, copy)
    })
    .await
}

#[derive(Deserialize)]
struct ReviewBody {
    library: String,
    name: String,
    /// `taken`, `later`, or `differs`.
    word: String,
    #[serde(default)]
    note: String,
    /// With `later`: when to ask again (epoch seconds).
    #[serde(default)]
    until: Option<f64>,
}

async fn review_standard(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<ReviewBody>,
) -> impl IntoResponse {
    let mut copy = None;
    if b.word == "taken" {
        let v = aspen_node::library::waiting(&s.node.inner, &id, &b.library, &b.name);
        copy = match copy_for(&s, &b.library, &b.name, v).await {
            Ok(c) => c,
            Err(e) => return err(StatusCode::BAD_REQUEST, e).into_response(),
        };
    }
    library_call(&s, move |n| {
        let word = (b.word.as_str(), b.note.as_str(), b.until);
        aspen_node::library::review_with(n, &id, &b.library, &b.name, word, copy)
    })
    .await
}

/// GET /api/boards/{id}/work — every item of the project's work ledger,
/// done ones included, each with `ready` (could be taken now).
async fn get_project_work(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    let items = aspen_node::work::items(&s.node.inner, &board.id);
    let team = aspen_node::projects::team(&s.node.inner, &board);
    let now = aspen_node::store::now_epoch();
    let rows: Vec<serde_json::Value> = items
        .iter()
        .map(|w| {
            let mut v = json!(w);
            let who = w.assignee.as_deref();
            v["ready"] = json!(w.ready(&items, now, who));
            // Relayed by a peer that didn't make it (T5): "by X, via P".
            if let Some(p) = s.node.inner.store.via("work", &w.id, w.edited.max(w.at)) {
                v["via"] = json!(p);
            }
            // In progress with its assignee stopped (§G3): nobody on it.
            if w.status == "in_progress" {
                if let Some(a) = who {
                    let st = team
                        .iter()
                        .find(|m| m["agent"].as_str() == Some(a))
                        .and_then(|m| m["state"].as_str());
                    if st == Some("stopped") {
                        v["nobody_on_it"] = json!(true);
                    }
                }
            }
            v
        })
        .collect();
    Json(json!({ "items": rows })).into_response()
}

/// GET /api/boards/{id}/work/{wid} — one item, with its body.
async fn get_work_item(State(s): S, Path((id, wid)): Path<(String, String)>) -> impl IntoResponse {
    match aspen_node::work::find(&s.node.inner, &id, &wid) {
        Ok(w) => {
            let all = aspen_node::work::items(&s.node.inner, &id);
            let links = aspen_node::work::links(&w, &all);
            Json(json!({ "item": w, "links": links })).into_response()
        }
        Err(e) => err(StatusCode::NOT_FOUND, format!("{e:#}")).into_response(),
    }
}

/// GET /api/work — the open items of every project the caller may read,
/// each with whose turn it is, and the shape of each project.
async fn get_work(State(s): S) -> impl IntoResponse {
    Json(aspen_node::work_overview::open(&s.node.inner))
}

#[derive(Deserialize)]
struct FinishedQuery {
    #[serde(default)]
    days: Option<u32>,
}

/// GET /api/work/finished?days=7 — what was closed, newest first.
async fn get_work_finished(State(s): S, Query(q): Query<FinishedQuery>) -> impl IntoResponse {
    let days = q.days.unwrap_or(7);
    Json(aspen_node::work_overview::finished(&s.node.inner, days))
}

/// POST /api/boards/{id}/work — the operator adds an item.
async fn post_project_work(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<aspen_node::work::NewItem>,
) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    match aspen_node::work::add(&s.node.inner, &board, "operator", b) {
        Ok(w) => Json(json!({ "ok": true, "item": w })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

/// POST /api/boards/{id}/work/{wid} — the operator changes an item (any
/// field present is set; see `work::Patch`).
async fn patch_project_work(
    State(s): S,
    Path((id, wid)): Path<(String, String)>,
    Json(b): Json<aspen_node::work::Patch>,
) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    match aspen_node::work::update(&s.node.inner, &board, "operator", &wid, b) {
        Ok(w) => Json(json!({ "ok": true, "item": w })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct WorkRequestBody {
    /// The project asked (id).
    to: String,
    title: String,
    #[serde(default)]
    body: String,
}

/// POST /api/boards/{id}/work/request `{to, title, body}` — the operator
/// asks project `to` for work on behalf of project `id`.
async fn post_work_request(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<WorkRequestBody>,
) -> impl IntoResponse {
    let from = project_board(&s, &id);
    let Some(to) = project_board(&s, &b.to) else {
        return err(StatusCode::NOT_FOUND, "no such project to ask").into_response();
    };
    match aspen_node::work::request(
        &s.node.inner,
        &to,
        "operator",
        from.as_ref(),
        &b.title,
        &b.body,
    ) {
        Ok(w) => Json(json!({ "ok": true, "item": w })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

/// GET /api/boards/{id}/work/sent — requests project `id` sent to other
/// projects, newest first, each with the project it went to.
async fn get_work_sent(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    let mut items: Vec<Value> = s
        .node
        .inner
        .store
        .work_items(None)
        .unwrap_or_default()
        .into_iter()
        .filter(|w| !w.deleted)
        .filter(|w| {
            w.request()
                .is_some_and(|r| r.from_project.as_deref() == Some(id.as_str()))
        })
        .map(|w| {
            let to = aspen_node::boards::find(&s.node.inner, &w.project).map(|b| b.name);
            let state = aspen_node::work::request_state(&w);
            let mut v = serde_json::to_value(&w).unwrap_or_default();
            v["to_name"] = json!(to);
            v["state_text"] = json!(state);
            v
        })
        .collect();
    items.sort_by(|a, b| {
        b["at"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&a["at"].as_f64().unwrap_or(0.0))
    });
    Json(json!({ "items": items })).into_response()
}

#[derive(Deserialize, Default)]
struct WorkAcceptBody {
    kind: Option<String>,
    priority: Option<u8>,
    assignee: Option<String>,
}

async fn post_work_accept(
    State(s): S,
    Path((id, wid)): Path<(String, String)>,
    body: Option<Json<WorkAcceptBody>>,
) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    let b = body.map(|b| b.0).unwrap_or_default();
    match aspen_node::work::accept(
        &s.node.inner,
        &board,
        "operator",
        &wid,
        b.kind,
        b.priority,
        b.assignee,
    ) {
        Ok(w) => Json(json!({ "ok": true, "item": w })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct WorkDeclineBody {
    reason: String,
}

async fn post_work_decline(
    State(s): S,
    Path((id, wid)): Path<(String, String)>,
    Json(b): Json<WorkDeclineBody>,
) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    match aspen_node::work::decline(&s.node.inner, &board, "operator", &wid, &b.reason) {
        Ok(w) => Json(json!({ "ok": true, "item": w })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct WorkImportBody {
    /// Beads JSONL (`.beads/issues.jsonl`).
    jsonl: String,
}

/// POST /api/boards/{id}/work/import `{jsonl}` — bring in Beads items.
async fn post_project_work_import(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<WorkImportBody>,
) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    match aspen_node::work::import_beads(&s.node.inner, &board, "operator", &b.jsonl) {
        Ok((added, updated)) => {
            Json(json!({ "ok": true, "added": added, "updated": updated })).into_response()
        }
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

/// GET /api/boards/{id}/memory — the notes, and what start instructions
/// carry of them (PROPOSALS-2026-12-G §G2).
async fn get_project_goal(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    Json(aspen_node::project_goal::view_from_lead(&s.node.inner, &board).await).into_response()
}

async fn get_project_memory(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    use aspen_node::project_memory as pm;
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    let (keep, left, total) = pm::carried(&board);
    let notes: Vec<Value> = pm::notes(&board)
        .iter()
        .map(|n| {
            let mut j = n.json();
            j["carried"] = json!(keep.iter().any(|k| k.key == n.key));
            j
        })
        .collect();
    Json(json!({ "notes": notes, "bytes": total, "budget": pm::budget(&board), "left_out": left }))
        .into_response()
}

#[derive(Deserialize)]
struct MemoryBody {
    key: String,
    text: String,
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

/// POST /api/boards/{id}/memory `{key, text, type?}` — remember a note
/// (the same key replaces it).
async fn post_project_memory(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<MemoryBody>,
) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    match aspen_node::project_memory::remember(
        &s.node.inner,
        &board,
        "operator",
        &b.key,
        &b.text,
        b.kind.as_deref(),
    ) {
        Ok(replaced) => Json(json!({ "ok": true, "replaced": replaced })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e).into_response(),
    }
}

#[derive(Deserialize)]
struct ForgetBody {
    key: String,
}

/// POST /api/boards/{id}/memory/forget `{key}`.
async fn post_project_memory_forget(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<ForgetBody>,
) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    match aspen_node::project_memory::forget(&s.node.inner, &board, "operator", &b.key) {
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e).into_response(),
    }
}

/// GET /api/boards/{id}/work/export — the items as Beads JSONL.
async fn get_project_work_export(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    let body = aspen_node::work::export_beads(&s.node.inner, &board.id);
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "application/x-ndjson; charset=utf-8",
        )],
        body,
    )
        .into_response()
}

/// POST /api/boards/{id}/decisions — the operator pins a decision.
async fn post_project_decision(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<DecisionBody>,
) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    if b.text.trim().is_empty() {
        return err(StatusCode::BAD_REQUEST, "an empty decision").into_response();
    }
    match aspen_node::projects::add_decision(&s.node.inner, &board, "operator", b.text.trim()) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e).into_response(),
    }
}

#[derive(Deserialize)]
struct PinBody {
    #[serde(default)]
    pinned: Option<bool>,
    /// Keep a choice that the team made for now.
    #[serde(default)]
    keep: bool,
    /// Or what the operator wants instead.
    #[serde(default)]
    instead: Option<String>,
}

/// POST /api/boards/{id}/decisions/{did} `{pinned}` pins or unpins;
/// `{keep: true}` or `{instead}` answers a choice made for now.
async fn post_project_decision_pin(
    State(s): S,
    Path((id, did)): Path<(String, String)>,
    Json(b): Json<PinBody>,
) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    if b.keep || b.instead.is_some() {
        return match aspen_node::project_goal::looked_at(
            &s.node.inner,
            &board,
            &did,
            b.instead.as_deref(),
        ) {
            Ok(()) => Json(json!({ "ok": true })).into_response(),
            Err(e) => err(StatusCode::BAD_REQUEST, e).into_response(),
        };
    }
    let Some(pinned) = b.pinned else {
        return err(StatusCode::BAD_REQUEST, "say pinned, keep, or instead").into_response();
    };
    let Some(mut d) = board
        .decisions
        .as_ref()
        .and_then(|d| d.as_array())
        .and_then(|a| a.iter().find(|d| d["id"].as_str() == Some(did.as_str())))
        .cloned()
    else {
        return err(StatusCode::NOT_FOUND, "no such decision").into_response();
    };
    d["pinned"] = json!(pinned);
    d["edited"] = json!(s.node.inner.store.hlc_now());
    d["edited_by"] = json!(aspen_node::caller::by(&s.node.inner));
    match aspen_node::boards::patch_and_notify(
        &s.node.inner,
        &json!({ "id": id, "decisions": [d] }),
    ) {
        Ok(_) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct ProjectFileQuery {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    v: Option<String>,
}

// ------------------------------------------------- linked folders (2026-12-C)

/// Is `node` this node (empty: this node)?
fn here(s: &AppState, node: &str) -> bool {
    node.is_empty()
        || s.node
            .inner
            .mesh()
            .is_none_or(|m| m.identity.node.eq_ignore_ascii_case(node))
}

/// A linked-folder op on the node that keeps the folder.
async fn link_op(s: &AppState, node: &str, op: &str, body: Value) -> Result<Value, String> {
    if here(s, node) {
        let inner = s.node.inner.clone();
        let project = body["project"].as_str().unwrap_or("").to_owned();
        let link = body["link"].as_str().unwrap_or("").to_owned();
        let op = op.to_owned();
        return tokio::task::spawn_blocking(move || match op.as_str() {
            "project_links" => Ok(json!(aspen_node::projfiles::link_report(&inner, &project))),
            "project_link_add" => {
                aspen_node::projfiles::link_add(&inner, &project, &body["spec"]).map(|l| json!(l))
            }
            "project_link_update" => {
                aspen_node::projfiles::link_update(&inner, &project, &link, &body["spec"])
            }
            "project_link_remove" => aspen_node::projfiles::link_remove(&inner, &project, &link)
                .map(|_| json!({ "ok": true })),
            _ => aspen_node::projfiles::link_act(
                &inner,
                &project,
                &link,
                body["action"].as_str().unwrap_or(""),
                body["path"].as_str(),
            ),
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"));
    }
    let mesh = s.node.inner.mesh().ok_or("this node is in no mesh")?;
    mesh.api_call(node, op, "", body, std::time::Duration::from_secs(30))
        .await
        .map_err(|e| format!("{e:#}"))
}

/// The node a project's link is kept by.
fn link_node(s: &AppState, project: &str, link: &str) -> Option<String> {
    let b = s
        .node
        .inner
        .store
        .boards(false)
        .ok()?
        .into_iter()
        .find(|b| b.id == project)?;
    aspen_node::projfiles::links(&b)
        .into_iter()
        .find(|l| l.id == link)
        .map(|l| l.node)
}

#[derive(Deserialize, Default)]
struct HomeQuery {
    /// The home to ask; default: this node when it's a home of the
    /// project, else the first home its role list names.
    home: Option<String>,
    rel: Option<String>,
    offset: Option<u64>,
}

/// The home a transcript request goes to: None for this node.
fn transcript_home(s: &AppState, id: &str, asked: Option<&str>) -> Result<Option<String>, String> {
    if let Some(h) = asked.filter(|h| !h.is_empty()) {
        return Ok((!is_self_node(s, h)).then(|| h.to_owned()));
    }
    let me = s.node.inner.node_name();
    let homes: Vec<String> = s
        .node
        .inner
        .mesh()
        .and_then(|m| m.role_list(id))
        .map(|l| {
            l.service
                .iter()
                .filter(|e| e.service == aspen_node::replicate::PROJECT_HOME)
                .map(|e| e.name.clone())
                .collect()
        })
        .unwrap_or_default();
    if homes.contains(&me) {
        return Ok(None);
    }
    homes
        .into_iter()
        .next()
        .map(Some)
        .ok_or_else(|| "that project has no home".to_owned())
}

/// GET /api/boards/{id}/transcripts — the agents' transcripts the
/// project's home keeps that you may read: your own, and others' when the
/// project has open desks.
async fn get_project_transcripts(
    State(s): S,
    Path(id): Path<String>,
    Query(q): Query<HomeQuery>,
) -> impl IntoResponse {
    match transcript_home(&s, &id, q.home.as_deref()) {
        Err(e) => err(StatusCode::NOT_FOUND, e).into_response(),
        Ok(None) => Json(json!({
            "home": s.node.inner.node_name(),
            "transcripts": aspen_node::replicate::home_visible(&s.node.inner, &id),
        }))
        .into_response(),
        Ok(Some(h)) => match link_op(&s, &h, "project_transcripts", json!({ "project": id })).await
        {
            Ok(mut v) => {
                v["home"] = json!(h);
                Json(v).into_response()
            }
            Err(e) => err(StatusCode::BAD_GATEWAY, format!("{e:#}")).into_response(),
        },
    }
}

/// GET /api/boards/{id}/transcripts/{node}/{agent} — a piece (1 MB at
/// most, base64 in `data`) of one transcript the project's home keeps:
/// the main file, or `rel`, from `offset`.
async fn get_project_transcript(
    State(s): S,
    Path((id, node, agent)): Path<(String, String, String)>,
    Query(q): Query<HomeQuery>,
) -> impl IntoResponse {
    let body = json!({
        "project": id, "node": node, "agent": agent,
        "rel": q.rel, "offset": q.offset.unwrap_or(0),
    });
    let r = match transcript_home(&s, &id, q.home.as_deref()) {
        Err(e) => return err(StatusCode::NOT_FOUND, e).into_response(),
        Ok(None) => {
            aspen_node::replicate::home_read(&s.node.inner, &body).map_err(|e| format!("{e:#}"))
        }
        Ok(Some(h)) => link_op(&s, &h, "project_transcript", body).await,
    };
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e).into_response(),
    }
}

/// GET /api/boards/{id}/links — each linked folder with what its node
/// says of it (status, deletes waiting), asked of every keeping node.
async fn get_project_links(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    let Some(b) = s
        .node
        .inner
        .store
        .boards(false)
        .unwrap_or_default()
        .into_iter()
        .find(|b| b.id == id)
    else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    let ls = aspen_node::projfiles::links(&b);
    let nodes: std::collections::BTreeSet<String> = ls.iter().map(|l| l.node.clone()).collect();
    let mut reports: std::collections::HashMap<String, Value> = Default::default();
    let mut unreachable: std::collections::HashSet<String> = Default::default();
    for n in nodes {
        match link_op(&s, &n, "project_links", json!({ "project": id })).await {
            Ok(v) => {
                for r in v.as_array().cloned().unwrap_or_default() {
                    if let Some(lid) = r["id"].as_str() {
                        reports.insert(lid.to_owned(), r);
                    }
                }
            }
            Err(_) => {
                unreachable.insert(n);
            }
        }
    }
    let rows: Vec<Value> = ls
        .iter()
        .map(|l| {
            let mut v = json!(l);
            let r = reports.get(&l.id).cloned().unwrap_or(Value::Null);
            v["approved"] = r["approved"].clone();
            // The keeping node's word, when its version gives it: this
            // node's copy of the project may be a moment behind.
            for k in ["mirror_deletes", "label", "cap_mb"] {
                if let Some(x) = r.get(k) {
                    v[k] = x.clone();
                }
            }
            v["status"] = r["status"].clone();
            v["pending_deletes"] = r["pending_deletes"].clone();
            v["reachable"] = json!(!unreachable.contains(&l.node));
            v
        })
        .collect();
    Json(json!({ "links": rows })).into_response()
}

/// POST /api/boards/{id}/links `{node, path, prefix?, label?,
/// mirror_deletes?, cap_mb?}` — link a folder on `node` (asked of that
/// node, which checks and approves it).
async fn post_project_link(
    State(s): S,
    Path(id): Path<String>,
    Json(spec): Json<Value>,
) -> impl IntoResponse {
    let node = spec["node"].as_str().unwrap_or("").to_owned();
    match link_op(
        &s,
        &node,
        "project_link_add",
        json!({ "project": id, "spec": spec }),
    )
    .await
    {
        Ok(v) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            Json(json!({ "ok": true, "link": v })).into_response()
        }
        Err(e) => err(StatusCode::BAD_REQUEST, e).into_response(),
    }
}

/// POST /api/boards/{id}/links/{link} `{mirror_deletes?, label?, cap_mb?,
/// delete_waiting?}` — change a linked folder's settings, on the node that
/// keeps it. `delete_waiting`: which of the deletes that wait to carry out.
async fn post_project_link_settings(
    State(s): S,
    Path((id, link)): Path<(String, String)>,
    Json(spec): Json<Value>,
) -> impl IntoResponse {
    let Some(node) = link_node(&s, &id, &link) else {
        return err(StatusCode::NOT_FOUND, "no such linked folder").into_response();
    };
    match link_op(
        &s,
        &node,
        "project_link_update",
        json!({ "project": id, "link": link, "spec": spec }),
    )
    .await
    {
        Ok(v) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            Json(json!({ "ok": true, "link": v["link"], "failed": v["failed"] })).into_response()
        }
        Err(e) if aspen_node::federation::is_unknown_op(&e) => err(
            StatusCode::BAD_REQUEST,
            format!("the Aspen on {node} is too old to change a linked folder's settings. Update {node}, then save again."),
        )
        .into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e).into_response(),
    }
}

/// DELETE /api/boards/{id}/links/{link} — stop syncing the folder (its
/// files stay, in the folder and in the project).
async fn delete_project_link(
    State(s): S,
    Path((id, link)): Path<(String, String)>,
) -> impl IntoResponse {
    let Some(node) = link_node(&s, &id, &link) else {
        return err(StatusCode::NOT_FOUND, "no such linked folder").into_response();
    };
    match link_op(
        &s,
        &node,
        "project_link_remove",
        json!({ "project": id, "link": link }),
    )
    .await
    {
        Ok(_) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => err(StatusCode::BAD_REQUEST, e).into_response(),
    }
}

/// POST /api/boards/{id}/links/{link}/act `{action, path?}` — delete |
/// keep (a delete waiting), download (a cloud-only file), rescan.
async fn post_project_link_act(
    State(s): S,
    Path((id, link)): Path<(String, String)>,
    Json(b): Json<Value>,
) -> impl IntoResponse {
    let Some(node) = link_node(&s, &id, &link) else {
        return err(StatusCode::NOT_FOUND, "no such linked folder").into_response();
    };
    match link_op(
        &s,
        &node,
        "project_link_act",
        json!({ "project": id, "link": link, "action": b["action"], "path": b["path"] }),
    )
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e).into_response(),
    }
}

/// GET /api/boards/{id}/files — the manifest (current entries, both-kept
/// copies marked, each with its history), the total and the limit.
async fn get_project_files(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    let inner = &s.node.inner;
    let files = aspen_node::projfiles::listing(inner, &id);
    // Linked folders have limits of their own (PROPOSALS-2026-12-C).
    let ls = inner
        .store
        .boards(false)
        .unwrap_or_default()
        .into_iter()
        .find(|b| b.id == id)
        .map(|b| aspen_node::projfiles::links(&b))
        .unwrap_or_default();
    let total: u64 = files
        .iter()
        .filter(|e| !ls.iter().any(|l| l.rel(&e.path).is_some()))
        .map(|e| e.size)
        .sum();
    let present: Vec<bool> = files
        .iter()
        .map(|e| aspen_node::projfiles::project_has_blob(inner, &e.project, &e.sha))
        .collect();
    let rows: Vec<Value> = files
        .iter()
        .zip(present)
        .map(|(e, here)| {
            let mut v = serde_json::to_value(e).unwrap_or(Value::Null);
            v["here"] = json!(here);
            let key = format!("{}\0{}", e.project, e.path);
            if let Some(p) = inner.store.via("file", &key, e.at) {
                v["via"] = json!(p);
            }
            v
        })
        .collect();
    let folder = aspen_node::projfiles::folder(inner, &id)
        .filter(|f| f.is_dir())
        .map(|f| f.to_string_lossy().into_owned());
    Json(json!({
        "files": rows,
        "total": total,
        "limit": aspen_node::projfiles::MAX_PROJECT_BYTES,
        "folder": folder,
    }))
}

fn guess_type(path: &str, bytes: &[u8]) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "json" => "application/json; charset=utf-8",
        "html" | "htm" => "text/plain; charset=utf-8",
        _ if aspen_node::projfiles::as_text(bytes).is_some() => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// GET /api/boards/{id}/files/raw?path=…[&v=sha] — the content (an
/// earlier version by sha), fetched from a peer when this node lacks it.
async fn get_project_file_raw(
    State(s): S,
    Path(id): Path<String>,
    Query(q): Query<ProjectFileQuery>,
    req_headers: axum::http::HeaderMap,
) -> impl IntoResponse {
    use axum::http::header;
    let Some(path) = q.path else {
        return err(StatusCode::BAD_REQUEST, "missing path").into_response();
    };
    match aspen_node::projfiles::read(&s.node.inner, &id, &path, q.v.as_deref()).await {
        Ok((e, bytes)) => {
            let ct = guess_type(&e.path, &bytes);
            let name = e.path.rsplit('/').next().unwrap_or("file").replace('"', "");
            let size = bytes.len() as u64;
            // A big file goes through a relay in pieces, as an agent's does.
            let range = req_headers
                .get(header::RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(|h| one_range(h, size));
            let (status, of, bytes) = match range {
                Some(Err(())) => {
                    return (
                        StatusCode::RANGE_NOT_SATISFIABLE,
                        [(header::CONTENT_RANGE, format!("bytes */{size}"))],
                    )
                        .into_response()
                }
                Some(Ok((a, b))) => (
                    StatusCode::PARTIAL_CONTENT,
                    Some([(header::CONTENT_RANGE, format!("bytes {a}-{}/{size}", b - 1))]),
                    bytes[a as usize..b as usize].to_vec(),
                ),
                None => (StatusCode::OK, None, bytes),
            };
            (
                status,
                of.map(axum::response::AppendHeaders),
                [
                    (axum::http::header::CONTENT_TYPE, ct.to_owned()),
                    (
                        axum::http::header::CONTENT_DISPOSITION,
                        format!("inline; filename=\"{name}\""),
                    ),
                    (
                        axum::http::header::HeaderName::from_static("x-content-type-options"),
                        "nosniff".to_owned(),
                    ),
                ],
                bytes,
            )
                .into_response()
        }
        Err(e) => err(StatusCode::NOT_FOUND, format!("{e:#}")).into_response(),
    }
}

/// PUT /api/boards/{id}/files?path=… — the body is the file; written as
/// the operator.
async fn put_project_file(
    State(s): S,
    Path(id): Path<String>,
    Query(q): Query<ProjectFileQuery>,
    body: axum::body::Bytes,
) -> impl IntoResponse {
    let Some(path) = q.path else {
        return err(StatusCode::BAD_REQUEST, "missing path").into_response();
    };
    let inner = s.node.inner.clone();
    let r = tokio::task::spawn_blocking(move || {
        aspen_node::projfiles::write(&inner, &id, &path, &body, "operator")
    })
    .await;
    match r {
        Ok(Ok(e)) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            Json(json!({ "ok": true, "entry": e })).into_response()
        }
        Ok(Err(e)) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct UploadBody {
    path: String,
    data_b64: String,
}

/// POST /api/boards/{id}/files/upload `{path, data_b64}` — the same write
/// as PUT, in a JSON body (the console's way, through a relay too).
async fn post_project_file_upload(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<UploadBody>,
) -> impl IntoResponse {
    let bytes = match aspen_node::projfiles::decode_b64(&b.data_b64) {
        Ok(x) => x,
        Err(e) => return err(StatusCode::BAD_REQUEST, format!("not base64: {e}")).into_response(),
    };
    let inner = s.node.inner.clone();
    let path = b.path.clone();
    let r = tokio::task::spawn_blocking(move || {
        aspen_node::projfiles::write(&inner, &id, &path, &bytes, "operator")
    })
    .await;
    match r {
        Ok(Ok(e)) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            Json(json!({ "ok": true, "entry": e })).into_response()
        }
        Ok(Err(e)) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn delete_project_file(
    State(s): S,
    Path(id): Path<String>,
    Query(q): Query<ProjectFileQuery>,
) -> impl IntoResponse {
    let Some(path) = q.path else {
        return err(StatusCode::BAD_REQUEST, "missing path").into_response();
    };
    match aspen_node::projfiles::delete(&s.node.inner, &id, &path, "operator") {
        Ok(()) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct RestoreBody {
    path: String,
    sha: String,
}

/// POST /api/boards/{id}/files/restore `{path, sha}` — an earlier version
/// becomes the current one (a new version; nothing is lost).
async fn post_project_file_restore(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<RestoreBody>,
) -> impl IntoResponse {
    let inner = s.node.inner.clone();
    let bytes = match aspen_node::projfiles::read(&inner, &id, &b.path, Some(&b.sha)).await {
        Ok((_, bytes)) => bytes,
        Err(e) => return err(StatusCode::NOT_FOUND, format!("{e:#}")).into_response(),
    };
    match aspen_node::projfiles::write(&inner, &id, &b.path, &bytes, "operator") {
        Ok(e) => {
            aspen_node::federation::broadcast_roster(&inner);
            Json(json!({ "ok": true, "entry": e })).into_response()
        }
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct ProjectSearchQuery {
    q: String,
}

/// GET /api/boards/{id}/search?q= — the project's files (text, by line)
/// and its team thread. Its members' transcripts come from /api/search,
/// narrowed by the console.
async fn get_project_search(
    State(s): S,
    Path(id): Path<String>,
    Query(q): Query<ProjectSearchQuery>,
) -> impl IntoResponse {
    let needle = q.q.trim().to_lowercase();
    if needle.chars().count() < 2 {
        return err(
            StatusCode::BAD_REQUEST,
            "the query needs at least two characters",
        )
        .into_response();
    }
    let inner = &s.node.inner;
    let mut files = Vec::new();
    for e in aspen_node::projfiles::listing(inner, &id) {
        if e.size > 4 * 1024 * 1024 {
            continue;
        }
        let path_hit = e.path.to_lowercase().contains(&needle);
        let Ok(bytes) = aspen_node::projfiles::read_project_blob(inner, &id, &e.sha) else {
            if path_hit {
                files.push(json!({ "path": e.path, "lines": [] }));
            }
            continue;
        };
        let Some(text) = aspen_node::projfiles::as_text(&bytes) else {
            if path_hit {
                files.push(json!({ "path": e.path, "lines": [] }));
            }
            continue;
        };
        let lines: Vec<Value> = text
            .lines()
            .enumerate()
            .filter(|(_, l)| l.to_lowercase().contains(&needle))
            .take(8)
            .map(|(i, l)| json!({ "n": i + 1, "text": l.chars().take(300).collect::<String>() }))
            .collect();
        if path_hit || !lines.is_empty() {
            files.push(json!({ "path": e.path, "lines": lines }));
        }
    }
    let messages: Vec<Value> = project_messages_mesh(&s, &id)
        .await
        .into_iter()
        .filter(|m| {
            m["body"]
                .as_str()
                .is_some_and(|b| b.to_lowercase().contains(&needle))
        })
        .collect();
    Json(json!({ "files": files, "messages": messages })).into_response()
}

/// PUT /api/boards/{id}: the console's write, a patch of the fields the
/// operator changed (an older console sends the whole board). Each field
/// it sends is stamped by this node's clock (PROPOSALS-2026-11-A §A-9);
/// the rest are kept.
async fn put_board(
    State(s): S,
    Path(id): Path<String>,
    Json(mut b): Json<Value>,
) -> impl IntoResponse {
    let Some(o) = b.as_object_mut() else {
        return err(StatusCode::BAD_REQUEST, "a board is an object").into_response();
    };
    o.insert("id".into(), json!(id));
    // The node's clock decides; a console's stamps or deleted flag are not
    // its to set (delete is DELETE). Linked folders change only through
    // their node (`/links`, PROPOSALS-2026-12-C §C-4), pins through `/pins`
    // (PROPOSALS-2026-12-E), which checks the path, and memory through
    // `/memory` (PROPOSALS-2026-12-G §G2).
    for k in [
        "updated_at",
        "stamps",
        "deleted",
        "links",
        "pins",
        "memory",
        "agents",
        "answers",
        "code",
        "joins",
        "creator",
    ] {
        o.remove(k);
    }
    match aspen_node::boards::patch_and_notify(&s.node.inner, &b) {
        Ok(changed) => {
            if changed {
                aspen_node::federation::broadcast_roster(&s.node.inner);
            }
            let updated_at = s
                .node
                .inner
                .store
                .boards(false)
                .unwrap_or_default()
                .into_iter()
                .find(|x| x.id == id)
                .map(|x| x.updated_at);
            Json(json!({ "ok": true, "changed": changed, "updated_at": updated_at }))
                .into_response()
        }
        Err(e) if e.to_string().starts_with("forbidden") => {
            err(StatusCode::FORBIDDEN, e).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn delete_board(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    match aspen_node::boards::delete_and_notify(&s.node.inner, &id) {
        Ok(()) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct ExportBody {
    /// Output file path on this node (a tar: `.aspen-session`).
    out: String,
    #[serde(default)]
    tiers: Option<Vec<String>>,
}

async fn post_export(
    State(s): S,
    AgentName(name): AgentName,
    Json(body): Json<ExportBody>,
) -> impl IntoResponse {
    if remote_parts(&s, &name).is_some() {
        return err(
            StatusCode::BAD_REQUEST,
            "export runs on the agent's home node; run it there",
        )
        .into_response();
    }
    match s.node.session_export_file(&name, std::path::Path::new(&body.out), body.tiers).await {
        Ok(m) => Json(json!({ "out": body.out, "files": m.files.len(), "bytes": m.files.iter().map(|f| f.size).sum::<u64>(), "session_id": m.agent.session_id })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct ImportBody {
    file: String,
    #[serde(default)]
    repo: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    apply_patch: bool,
}

async fn post_import(State(s): S, Json(body): Json<ImportBody>) -> impl IntoResponse {
    let opts = aspen_node::migrate::ImportOpts {
        repo: body.repo,
        name: body.name,
        mode: Some("import".into()),
        apply_patch: body.apply_patch,
    };
    match s
        .node
        .session_import_file(std::path::Path::new(&body.file), &opts)
        .await
    {
        Ok(r) => Json(json!(r)).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct MoveBody {
    /// Target node name.
    to: String,
    /// Start from the replica held on the target even if the source is up.
    #[serde(default)]
    from_replica: Option<bool>,
    /// "move" (default) | "copy"
    #[serde(default)]
    mode: Option<String>,
    /// Target repo path; default: the counterpart found by origin/basename.
    #[serde(default)]
    repo: Option<String>,
    /// Register under this bare name on the target.
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    apply_patch: bool,
}

/// Move or copy a session to another node (PROPOSALS §5). The target
/// node does the work (it pulls the bundle from the agent's home); this
/// handler routes the request there.
#[derive(Deserialize)]
struct MoveRepoQuery {
    repo: String,
    #[serde(rename = "as")]
    as_name: Option<String>,
}

/// What moving an agent to another repo on its node would do.
async fn get_move_repo(
    State(s): S,
    AgentName(name): AgentName,
    Query(q): Query<MoveRepoQuery>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(
            &s,
            &node,
            "move_repo_plan",
            &bare,
            json!({ "repo": q.repo, "as": q.as_name }),
        )
        .await;
    }
    match aspen_node::repomove::plan(
        &s.node.inner,
        &name,
        std::path::Path::new(&q.repo),
        q.as_name.as_deref(),
    ) {
        Ok(p) => Json(json!({ "plan": p })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

/// Where the agent that had this address is now: `{ to }`, null when no
/// agent moved away from it.
async fn get_agent_moved(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        let Some(mesh) = s.node.inner.mesh() else {
            return Json(json!({ "to": null })).into_response();
        };
        return match mesh
            .api_call(&node, "agent_moved", &bare, json!({}), LIST_TIMEOUT)
            .await
        {
            Ok(v) => {
                // A local key there is that node's.
                let to = v["to"].as_str().map(|t| {
                    let t = if aspen_node::addr::node_of(t).is_none() {
                        format!("{t}@{node}")
                    } else {
                        t.to_owned()
                    };
                    aspen_node::addr::strip_node(&t, &self_node_name(&s)).to_owned()
                });
                Json(json!({ "to": to })).into_response()
            }
            Err(e) => {
                err(StatusCode::BAD_GATEWAY, format!("via node '{node}': {e}")).into_response()
            }
        };
    }
    Json(json!({ "to": s.node.inner.moved_to(&name) })).into_response()
}

/// What forgetting an agent would do.
async fn get_forget_agent(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "agent_forget_plan", &bare, json!({})).await;
    }
    match aspen_node::forget::plan(&s.node, &name) {
        Ok(p) => Json(json!({ "plan": p })).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, format!("{e:#}")).into_response(),
    }
}

/// Forget a stopped agent: its history and its transcript stay.
async fn post_forget_agent(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "agent_forget", &bare, json!({})).await;
    }
    match aspen_node::forget::run(&s.node, &name) {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct MoveRepoBody {
    repo: String,
    name: Option<String>,
    #[serde(default = "yes")]
    memory: bool,
}

/// Move an agent to another repo on its node, history kept as it was.
async fn post_move_repo(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<MoveRepoBody>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        let Some(mesh) = s.node.inner.mesh() else {
            return err(StatusCode::NOT_FOUND, "this node is not in a mesh").into_response();
        };
        return match mesh
            .api_call(
                &node,
                "move_repo",
                &bare,
                json!({ "repo": b.repo, "as": b.name, "memory": b.memory }),
                std::time::Duration::from_secs(300),
            )
            .await
        {
            Ok(mut v) => {
                if let Some(n) = v.get("name").and_then(|n| n.as_str()).map(str::to_owned) {
                    v["name"] = json!(format!("{n}@{node}"));
                }
                Json(v).into_response()
            }
            Err(e) => {
                err(StatusCode::BAD_GATEWAY, format!("via node '{node}': {e}")).into_response()
            }
        };
    }
    match aspen_node::repomove::run(
        &s.node,
        &name,
        std::path::Path::new(&b.repo),
        b.memory,
        b.name.as_deref(),
    )
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

async fn post_move(
    State(s): S,
    AgentName(name): AgentName,
    Json(body): Json<MoveBody>,
) -> impl IntoResponse {
    let Some(mesh) = s.node.inner.mesh() else {
        return err(StatusCode::NOT_FOUND, "this node is not in a mesh").into_response();
    };
    let me = mesh.identity.node.clone();
    let (bare, from) = match remote_parts(&s, &name) {
        Some((b, n)) => (b, n),
        None => (name.clone(), me.clone()),
    };
    if body.to == from {
        return err(
            StatusCode::BAD_REQUEST,
            format!("@{bare} already lives on {from}"),
        )
        .into_response();
    }
    let opts = json!({
        "from": from,
        "mode": body.mode.clone().unwrap_or_else(|| "move".into()),
        "repo": body.repo,
        "name": body.name,
        "apply_patch": body.apply_patch,
    });
    if body.to == me {
        let o: aspen_node::migrate::ImportOpts = serde_json::from_value(opts).unwrap_or_default();
        let source_up = mesh.link_up(&from);
        if !source_up || body.from_replica.unwrap_or(false) {
            if aspen_node::replicate::find(&s.node.inner, &from, &bare).is_some() {
                return match s.node.pull_from_replica(&from, &bare, &o).await {
                    Ok(v) => Json(v).into_response(),
                    Err(e) => err(StatusCode::BAD_GATEWAY, format!("{e:#}")).into_response(),
                };
            }
            if !source_up {
                return err(
                    StatusCode::BAD_GATEWAY,
                    format!("node '{from}' is unreachable and no replica of @{bare} is held here"),
                )
                .into_response();
            }
        }
        return match s.node.pull_session(&from, &bare, &o).await {
            Ok(v) => Json(v).into_response(),
            Err(e) => err(StatusCode::BAD_GATEWAY, format!("{e:#}")).into_response(),
        };
    }
    match mesh
        .api_call(
            &body.to,
            "session_pull",
            &bare,
            opts,
            std::time::Duration::from_secs(600),
        )
        .await
    {
        Ok(v) if v.get("error").is_some() => err(
            StatusCode::BAD_GATEWAY,
            format!("via node '{}': {}", body.to, v["error"]),
        )
        .into_response(),
        Ok(v) => Json(v).into_response(),
        Err(e) => err(
            StatusCode::BAD_GATEWAY,
            format!("via node '{}': {e}", body.to),
        )
        .into_response(),
    }
}

/// The session's activity ledger (PROPOSALS §8), newest first.
async fn get_activities(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "activities", &bare, json!({})).await;
    }
    match s.node.activities(&name).await {
        Ok(acts) => Json(json!(acts)).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e).into_response(),
    }
}

/// GET /api/agents/{name}/workflows/{run} — one workflow run: phases,
/// agents, results, logs (PROPOSALS-2026-09-O §2.3).
async fn get_workflow(State(s): S, Path((name, run)): Path<(String, String)>) -> impl IntoResponse {
    let name = fold_self(&s, &name);
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "workflow", &bare, json!({ "run": run })).await;
    }
    match s.node.workflow(&name, &run).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, format!("{e:#}")).into_response(),
    }
}

/// Everything running across the estate: this node's live sessions plus
/// every up peer's, each item tagged `agent` (full address) and `node`.
async fn get_fleet_activities(State(s): S) -> impl IntoResponse {
    let me = s.node.inner.mesh().map(|m| m.identity.node.clone());
    let mut out: Vec<Value> = {
        let inner = s.node.inner.clone();
        tokio::task::spawn_blocking(move || aspen_node::node::fleet_activities(&inner))
            .await
            .unwrap_or_default()
    };
    for v in out.iter_mut() {
        v["node"] = json!(me);
    }
    if let Some(mesh) = s.node.inner.mesh() {
        let peers: Vec<String> = mesh.up_serving("sessions");
        let calls = peers.iter().map(|p| {
            let mesh = mesh.clone();
            let p = p.clone();
            async move {
                let r = mesh
                    .api_call(&p, "fleet_activities", "", json!({}), LIST_TIMEOUT)
                    .await;
                (p, r)
            }
        });
        for (p, r) in futures_util::future::join_all(calls).await {
            if let Ok(Value::Array(items)) = r {
                for mut v in items {
                    if let Some(a) = v.get("agent").and_then(|a| a.as_str()) {
                        v["agent"] = json!(format!("{a}@{p}"));
                    }
                    v["node"] = json!(p);
                    out.push(v);
                }
            }
        }
    }
    Json(out).into_response()
}

/// Replicas held on this node (REPLICATION.md), one per (node, agent).
async fn get_replicas(State(s): S) -> impl IntoResponse {
    let me = self_node_name(&s);
    let out: Vec<Value> = aspen_node::replicate::list(&s.node.inner)
        .iter()
        .map(|r| aspen_node::replicate::replica_json(r, &me))
        .collect();
    Json(out).into_response()
}

/// Is there a replica of this (remote) agent here, and is its home up?
async fn get_agent_replica(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    let Some((bare, node)) = remote_parts(&s, &name) else {
        return Json(json!({ "replica": null, "home_up": true })).into_response();
    };
    let me = s
        .node
        .inner
        .mesh()
        .map(|m| m.identity.node.clone())
        .unwrap_or_default();
    let up = s.node.inner.mesh().is_some_and(|m| m.link_up(&node));
    let r = aspen_node::replicate::find(&s.node.inner, &node, &bare)
        .map(|r| aspen_node::replicate::replica_json(&r, &me));
    Json(json!({ "replica": r, "home_up": up })).into_response()
}

#[derive(Deserialize)]
struct UsageQuery {
    from: Option<f64>,
    to: Option<f64>,
    mesh: Option<bool>,
    nodes: Option<bool>,
}

/// Usage (USAGE.md) across the estate: every agent's transcript totals and
/// the spend observed in the window, this node's and every up peer's.
///
/// GET /api/usage: every session's usage, from every node. A node that is
/// slow to answer doesn't hold the rest: its last answer is used, or it is
/// left out until it answers. With `nodes=true` the answer is `{rows,
/// nodes}`, which says which nodes answered.
async fn get_usage(State(s): S, Query(q): Query<UsageQuery>) -> impl IntoResponse {
    let from = q.from.unwrap_or(0.0);
    let to = q.to.unwrap_or(f64::MAX);
    let me = s.node.inner.mesh().map(|m| m.identity.node.clone());
    let inner = s.node.inner.clone();
    let here =
        tokio::task::spawn_blocking(move || aspen_node::node::usage_rows(&inner, from, to, None));
    let peers = async {
        if !q.mesh.unwrap_or(true) {
            return Vec::new();
        }
        // Answers for ranges nobody asks for any more.
        peer_answers().lock().unwrap().retain(|(k, _), (_, at, _)| {
            !k.starts_with("usage\u{0}") || at.elapsed().as_secs() < 3600
        });
        fanout(
            &s,
            "usage",
            json!({ "from": from, "to": to }),
            std::time::Duration::from_secs(5),
            std::time::Duration::from_millis(1500),
        )
        .await
    };
    let (here, parts) = tokio::join!(here, peers);
    let mut out: Vec<Value> = here.unwrap_or_default();
    for v in out.iter_mut() {
        v["node"] = json!(me);
    }
    for p in parts.iter().filter(|p| p.linked) {
        for v in p
            .answer
            .as_ref()
            .and_then(|a| a.as_array())
            .into_iter()
            .flatten()
        {
            let mut v = v.clone();
            if let Some(a) = v.get("agent").and_then(|a| a.as_str()) {
                v["agent"] = json!(format!("{a}@{}", p.node));
            }
            v["node"] = json!(p.node);
            out.push(v);
        }
    }
    if q.nodes.unwrap_or(false) {
        return Json(json!({ "rows": out, "nodes": nodes_status(&s, &parts) })).into_response();
    }
    Json(out).into_response()
}

async fn get_agent_usage(
    State(s): S,
    AgentName(name): AgentName,
    Query(q): Query<UsageQuery>,
) -> impl IntoResponse {
    let from = q.from.unwrap_or(0.0);
    let to = q.to.unwrap_or(f64::MAX);
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "usage", &bare, json!({ "from": from, "to": to })).await;
    }
    let inner = s.node.inner.clone();
    let rows = tokio::task::spawn_blocking(move || {
        aspen_node::node::usage_rows(&inner, from, to, Some(&name))
    })
    .await
    .unwrap_or_default();
    Json(json!(rows)).into_response()
}

#[derive(Deserialize)]
struct NoticesQuery {
    /// Per-node cursors: `node=id,node=id`. A node absent from the list
    /// answers with its head and no notices (the first poll learns where
    /// "now" is instead of replaying a week).
    #[serde(default)]
    since: String,
    #[serde(default)]
    mesh: Option<bool>,
}

// ------------------------------------------------------------- Web Push
// (PROPOSALS-2026-09-D.md §4, CONSOLE_APP.md): this node's VAPID public
// key, the subscriptions consoles registered, subscribe/unsubscribe, and a
// test push. Reached through the tunnel like any other request.

async fn get_push_vapid(State(s): S) -> impl IntoResponse {
    match aspen_node::push::vapid(&s.node.inner) {
        Ok(v) => Json(json!({ "public_key": v.public_key })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn get_push_subs(State(s): S) -> impl IntoResponse {
    match s.node.inner.store.push_subs() {
        Ok(v) => Json(json!({ "subscriptions": v })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct PushSubscribeBody {
    /// The browser's `PushSubscription.toJSON()`.
    subscription: Value,
    /// The console's name (its mesh identity, or a browser id).
    console: Option<String>,
    /// Notice kinds to push; absent = the needs-you kinds.
    kinds: Option<Vec<String>>,
    /// The sender key the subscription was made with, when the console
    /// holds it (`{private_key, public_key}`, base64url): one browser
    /// subscription registered in several meshes needs one key everywhere.
    vapid: Option<Value>,
}

async fn post_push_subscribe(State(s): S, Json(b): Json<PushSubscribeBody>) -> impl IntoResponse {
    let endpoint = b
        .subscription
        .get("endpoint")
        .and_then(|e| e.as_str())
        .unwrap_or("")
        .to_owned();
    let p256dh = b
        .subscription
        .pointer("/keys/p256dh")
        .and_then(|e| e.as_str())
        .unwrap_or("")
        .to_owned();
    let auth = b
        .subscription
        .pointer("/keys/auth")
        .and_then(|e| e.as_str())
        .unwrap_or("")
        .to_owned();
    if endpoint.is_empty() || p256dh.is_empty() || auth.is_empty() {
        return err(
            StatusCode::BAD_REQUEST,
            "a subscription needs endpoint, keys.p256dh and keys.auth",
        )
        .into_response();
    }
    let kinds: Vec<String> = match b.kinds {
        Some(k) if !k.is_empty() => k,
        _ => aspen_node::push::DEFAULT_KINDS
            .iter()
            .map(|k| k.to_string())
            .collect(),
    };
    let console = b.console.unwrap_or_else(|| "console".into());
    let vapid = match b.vapid {
        Some(v) => {
            let ok = v.get("private_key").and_then(Value::as_str).is_some()
                && v.get("public_key").and_then(Value::as_str).is_some();
            if !ok {
                return err(
                    StatusCode::BAD_REQUEST,
                    "vapid needs private_key and public_key",
                )
                .into_response();
            }
            Some(v.to_string())
        }
        None => None,
    };
    match s.node.inner.store.push_sub_upsert(
        &console,
        &endpoint,
        &p256dh,
        &auth,
        &kinds,
        vapid.as_deref(),
    ) {
        Ok(()) => Json(json!({ "ok": true, "kinds": kinds })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct PushEndpointBody {
    endpoint: String,
}

async fn delete_push_subscribe(State(s): S, Json(b): Json<PushEndpointBody>) -> impl IntoResponse {
    match s.node.inner.store.push_sub_delete(&b.endpoint) {
        Ok(found) => Json(json!({ "ok": true, "found": found })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn post_push_test(State(s): S, Json(b): Json<PushEndpointBody>) -> impl IntoResponse {
    let inner = s.node.inner.clone();
    match tokio::task::spawn_blocking(move || aspen_node::push::send_test(&inner, &b.endpoint))
        .await
    {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(e)) => err(StatusCode::BAD_GATEWAY, e).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

/// Notices (NOTIFICATIONS.md) since the given cursors, this node's and
/// every up peer's, with the new cursors.
async fn get_notices(State(s): S, Query(q): Query<NoticesQuery>) -> impl IntoResponse {
    let mut cursors: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for part in q.since.split(',') {
        if let Some((n, id)) = part.split_once('=') {
            if let Ok(id) = id.trim().parse::<i64>() {
                cursors.insert(n.trim().to_owned(), id);
            }
        }
    }
    let me = s
        .node
        .inner
        .mesh()
        .map(|m| m.identity.node.clone())
        .unwrap_or_else(|| "local".to_owned());
    let mut notices: Vec<Value> = Vec::new();
    let mut heads: serde_json::Map<String, Value> = serde_json::Map::new();
    // Each person's notices (Part 2 §5.6).
    let viewer = aspen_node::attention::Viewer::current(&s.node.inner);
    let owns_here = viewer.owns_here(&s.node.inner);
    match cursors.get(&me) {
        Some(&since) => {
            let rows = s
                .node
                .inner
                .store
                .notices_since(since, 200)
                .unwrap_or_default();
            let head = rows.last().map(|n| n.id).unwrap_or(since);
            heads.insert(me.clone(), json!(head));
            for n in rows
                .iter()
                .filter(|n| viewer.sees_notice(n.person.as_deref(), owns_here))
            {
                notices.push(aspen_node::notify::notice_json(n, Some(&me)));
            }
        }
        None => {
            heads.insert(me.clone(), json!(s.node.inner.store.notices_head()));
        }
    }
    if q.mesh.unwrap_or(true) {
        if let Some(mesh) = s.node.inner.mesh() {
            let peers = mesh.up_serving("trust");
            let calls = peers.iter().map(|p| {
                let mesh = mesh.clone();
                let p = p.clone();
                let since = cursors.get(&p).copied().unwrap_or(-1);
                let body = json!({ "since": since, "for": viewer.to_json() });
                async move {
                    let r = mesh.api_call(&p, "notices", "", body, LIST_TIMEOUT).await;
                    (p, r)
                }
            });
            for (p, r) in futures_util::future::join_all(calls).await {
                if let Ok(v) = r {
                    // A node older than T7 sends its owner's notices.
                    if v.get("for_viewer").is_none() && !viewer.owns_node(&s.node.inner, &p) {
                        continue;
                    }
                    if let Some(h) = v.get("head") {
                        heads.insert(p.clone(), h.clone());
                    }
                    if let Some(Value::Array(items)) = v.get("notices") {
                        for mut n in items.clone() {
                            n["node"] = json!(p);
                            if let Some(a) = n.get("agent").and_then(|a| a.as_str()) {
                                let full = format!("{a}@{p}");
                                n["agent"] = json!(full);
                                if let Some(l) = n.get("link").and_then(|l| l.as_str()) {
                                    if let Some(rest) = l.strip_prefix("/session/") {
                                        n["link"] = json!(format!("/session/{rest}@{p}"));
                                    }
                                }
                            }
                            notices.push(n);
                        }
                    }
                }
            }
        }
    }
    notices.sort_by(|a, b| {
        let ta = a.get("ts").and_then(|t| t.as_f64()).unwrap_or(0.0);
        let tb = b.get("ts").and_then(|t| t.as_f64()).unwrap_or(0.0);
        ta.partial_cmp(&tb).unwrap_or(std::cmp::Ordering::Equal)
    });
    Json(json!({ "notices": notices, "cursors": heads })).into_response()
}

/// A subagent's own transcript, rehydrated like the session's.
async fn get_subagent(State(s): S, Path((name, id)): Path<(String, String)>) -> impl IntoResponse {
    let name = fold_self(&s, &name);
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "subagent", &bare, json!({ "id": id })).await;
    }
    let rows = s.node.inner.store.agents().unwrap_or_default();
    let Some(row) = rows.iter().find(|a| a.name == name) else {
        return err(StatusCode::NOT_FOUND, format!("no agent named @{name}")).into_response();
    };
    let Some(sid) = row.session_id.as_deref() else {
        return Json(json!([])).into_response();
    };
    if id.contains(['/', '\\', '.']) {
        return err(StatusCode::BAD_REQUEST, "bad agent id").into_response();
    }
    match s
        .node
        .inner
        .store_for(row.harness)
        .subagent(&row.repo, sid, &id)
    {
        Ok(items) => Json(items).into_response(),
        Err(_) => err(StatusCode::NOT_FOUND, "no transcript for that agent (yet)").into_response(),
    }
}

async fn get_artifacts(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "artifacts", &bare, json!({})).await;
    }
    match s.node.artifacts(&name) {
        Ok(v) => Json(json!(v)).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct FileQuery {
    path: String,
    /// `1` → JSON stat only (exists, size, mtime, media type).
    #[serde(default)]
    stat: Option<String>,
    /// `1` → Content-Disposition: attachment.
    #[serde(default)]
    download: Option<String>,
}

/// A file the agent pointed at, served from its home node (PROPOSALS §3):
/// locally straight from disk; for a remote agent assembled from
/// `file_read` chunks over the mesh, sealed end to end, direct or relayed.
#[derive(Deserialize, Default)]
struct FilesQuery {
    dir: Option<String>,
    limit: Option<usize>,
}

/// The agent's file space, one directory at a time (PROPOSALS-2026-10-R.md
/// R-1); no `dir`: the roots. Gated like reading files; remote agents via
/// the `file_list` op.
async fn get_agent_files(
    State(s): S,
    AgentName(name): AgentName,
    axum::extract::Query(q): axum::extract::Query<FilesQuery>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "file_list", &bare, json!({ "dir": q.dir })).await;
    }
    let node = s.node.clone();
    match tokio::task::spawn_blocking(move || node.file_list(&name, q.dir.as_deref())).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => err(StatusCode::FORBIDDEN, format!("{e:#}")).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct RootBody {
    path: String,
    /// `agent` or `repo` (a project's folders are a field of the project).
    #[serde(default)]
    scope: Option<String>,
}

/// POST /api/agents/{name}/roots `{path, scope}` — serve a folder for this
/// agent or every agent of its repo (PROPOSALS-2026-11-C §C-3).
async fn post_agent_root(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<RootBody>,
) -> impl IntoResponse {
    agent_root(&s, &name, b, true).await
}

/// DELETE /api/agents/{name}/roots `{path, scope}` — stop serving it.
async fn delete_agent_root(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<RootBody>,
) -> impl IntoResponse {
    agent_root(&s, &name, b, false).await
}

async fn agent_root(s: &AppState, name: &str, b: RootBody, add: bool) -> axum::response::Response {
    let scope = b.scope.unwrap_or_else(|| "agent".into());
    if let Some((bare, node)) = remote_parts(s, name) {
        return proxy(
            s,
            &node,
            "served_root",
            &bare,
            json!({ "path": b.path, "scope": scope, "add": add }),
        )
        .await;
    }
    match s.node.set_served_root(name, &b.path, &scope, add) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize, Default)]
struct FindQuery {
    q: String,
    root: Option<String>,
    limit: Option<usize>,
}

/// GET /api/agents/{name}/files/find?q=&root=&limit= — go to file
/// (PROPOSALS-2026-12-E §E-3), local or over the mesh.
#[derive(Deserialize)]
struct ChangesQuery {
    source: Option<String>,
    path: Option<String>,
}

/// The agent's repo changes (PROPOSALS-2026-12-F §F4).
async fn get_changes(
    State(s): S,
    AgentName(name): AgentName,
    axum::extract::Query(q): axum::extract::Query<ChangesQuery>,
) -> impl IntoResponse {
    let source = q.source.unwrap_or_else(|| "uncommitted".to_owned());
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "changes", &bare, json!({ "source": source })).await;
    }
    let node = s.node.clone();
    match tokio::task::spawn_blocking(move || node.changes_list(&name, &source)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

/// One changed file's diff.
async fn get_changes_diff(
    State(s): S,
    AgentName(name): AgentName,
    axum::extract::Query(q): axum::extract::Query<ChangesQuery>,
) -> impl IntoResponse {
    let source = q.source.unwrap_or_else(|| "uncommitted".to_owned());
    let path = q.path.unwrap_or_default();
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(
            &s,
            &node,
            "changes_diff",
            &bare,
            json!({ "source": source, "path": path }),
        )
        .await;
    }
    let node = s.node.clone();
    match tokio::task::spawn_blocking(move || node.changes_diff(&name, &source, &path)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn get_agent_files_find(
    State(s): S,
    AgentName(name): AgentName,
    axum::extract::Query(q): axum::extract::Query<FindQuery>,
) -> impl IntoResponse {
    let limit = q.limit.unwrap_or(50);
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(
            &s,
            &node,
            "file_find",
            &bare,
            json!({ "q": q.q, "root": q.root, "limit": limit }),
        )
        .await;
    }
    let node = s.node.clone();
    match tokio::task::spawn_blocking(move || node.file_find(&name, &q.q, q.root.as_deref(), limit))
        .await
    {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => err(StatusCode::FORBIDDEN, format!("{e:#}")).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

/// The newest files in the agent's repo (R-1 "recent").
async fn get_agent_files_recent(
    State(s): S,
    AgentName(name): AgentName,
    axum::extract::Query(q): axum::extract::Query<FilesQuery>,
) -> impl IntoResponse {
    let limit = q.limit.unwrap_or(50);
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "file_recent", &bare, json!({ "limit": limit })).await;
    }
    let node = s.node.clone();
    match tokio::task::spawn_blocking(move || node.file_recent(&name, limit)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => err(StatusCode::NOT_FOUND, format!("{e:#}")).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

/// The one range a `Range` header asks for, as `[start, end)`. `None`: no
/// range this route answers (several ranges, another unit), so the whole
/// file goes. `Err`: the range starts past the end of the file.
fn one_range(h: &str, size: u64) -> Option<Result<(u64, u64), ()>> {
    let (a, b) = h.trim().strip_prefix("bytes=")?.split_once('-')?;
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() {
        let last: u64 = b.parse().ok()?;
        if last == 0 || size == 0 {
            return Some(Err(()));
        }
        return Some(Ok((size.saturating_sub(last), size)));
    }
    let start: u64 = a.parse().ok()?;
    let end = if b.is_empty() {
        size
    } else {
        let last: u64 = b.parse().ok()?;
        if last < start {
            return None;
        }
        last.saturating_add(1).min(size)
    };
    if start >= size {
        return Some(Err(()));
    }
    Some(Ok((start, end)))
}

async fn get_agent_file(
    State(s): S,
    AgentName(name): AgentName,
    axum::extract::Query(q): axum::extract::Query<FileQuery>,
    req_headers: axum::http::HeaderMap,
) -> axum::response::Response {
    use axum::http::header;
    let want_stat = q.stat.as_deref() == Some("1");
    let remote = remote_parts(&s, &name);

    // Stat first, local or remote.
    let st: Value = match &remote {
        Some((bare, node)) => {
            let Some(mesh) = s.node.inner.mesh() else {
                return err(StatusCode::NOT_FOUND, "this node is not in a mesh").into_response();
            };
            match mesh
                .api_call(
                    node,
                    "file_stat",
                    bare,
                    json!({ "path": q.path }),
                    REMOTE_TIMEOUT,
                )
                .await
            {
                Ok(v) => v,
                Err(e) => {
                    return err(StatusCode::FORBIDDEN, format!("via node '{node}': {e}"))
                        .into_response()
                }
            }
        }
        None => match s.node.file_stat(&name, &q.path) {
            Ok(v) => v,
            Err(e) => return err(StatusCode::FORBIDDEN, format!("{e:#}")).into_response(),
        },
    };
    if want_stat {
        return Json(st).into_response();
    }
    if st.get("exists").and_then(|b| b.as_bool()) != Some(true) {
        return err(
            StatusCode::NOT_FOUND,
            format!("no such file on the agent's node: {}", q.path),
        )
        .into_response();
    }
    if st.get("is_dir").and_then(|b| b.as_bool()) == Some(true) {
        return err(StatusCode::BAD_REQUEST, "that path is a directory").into_response();
    }
    let size = st.get("size").and_then(|n| n.as_u64()).unwrap_or(0);
    let range = match req_headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|h| one_range(h, size))
    {
        Some(Err(())) => {
            return (
                StatusCode::RANGE_NOT_SATISFIABLE,
                [(header::CONTENT_RANGE, format!("bytes */{size}"))],
            )
                .into_response()
        }
        Some(Ok(r)) => Some(r),
        None => None,
    };
    if size > aspen_node::artifacts::VIEW_CAP
        && range.is_none()
        && q.download.as_deref() != Some("1")
    {
        return err(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "This file is {} MB, too large to show here. To open it, download it.",
                size.div_ceil(1024 * 1024)
            ),
        )
        .into_response();
    }
    let media = st
        .get("media_type")
        .and_then(|m| m.as_str())
        .unwrap_or("application/octet-stream")
        .to_owned();
    let fname = st
        .get("name")
        .and_then(|n| n.as_str())
        .unwrap_or("file")
        .to_owned();

    // Body: streamed from disk when local; piece by piece over the mesh
    // when remote, passed on as each arrives, so a big download starts at
    // once and never sits whole in memory. The first piece is read before
    // the answer starts: a refusal is then an error, not a cut-off file.
    let (start, end) = range.unwrap_or((0, size));
    let body: axum::body::Body = match &remote {
        Some((bare, node)) => {
            let Some(mesh) = s.node.inner.mesh() else {
                return err(StatusCode::NOT_FOUND, "this node is not in a mesh").into_response();
            };
            let (node, bare, path) = (node.clone(), bare.clone(), q.path.clone());
            let read = move |offset: u64| {
                let (mesh, node, bare, path) =
                    (mesh.clone(), node.clone(), bare.clone(), path.clone());
                async move {
                    let len = (end - offset).min(aspen_node::artifacts::READ_CHUNK);
                    let v = mesh
                        .api_call(
                            &node,
                            "file_read",
                            &bare,
                            json!({ "path": path, "offset": offset, "len": len }),
                            REMOTE_TIMEOUT,
                        )
                        .await
                        .map_err(|e| format!("via node '{node}': {e}"))?;
                    let data = v.get("data").and_then(|d| d.as_str()).unwrap_or("");
                    let mut bytes =
                        aspen_wire::b64::decode(data).map_err(|e| format!("bad chunk: {e}"))?;
                    bytes.truncate(len as usize);
                    if (bytes.len() as u64) < len {
                        return Err("the file got shorter while it was read".to_owned());
                    }
                    Ok(bytes)
                }
            };
            if start >= end {
                axum::body::Body::empty()
            } else {
                let first = match read(start).await {
                    Ok(b) => b,
                    Err(e) => return err(StatusCode::BAD_GATEWAY, e).into_response(),
                };
                // Four at a time: over a distance, one by one is mostly
                // waiting. `buffered` keeps them in order.
                use futures_util::StreamExt;
                let step = aspen_node::artifacts::READ_CHUNK as usize;
                let rest =
                    futures_util::stream::iter((start + first.len() as u64..end).step_by(step))
                        .map(move |at| {
                            let piece = read(at);
                            async move {
                                piece
                                    .await
                                    .map(axum::body::Bytes::from)
                                    .map_err(std::io::Error::other)
                            }
                        })
                        .buffered(4);
                let head =
                    futures_util::stream::once(async move { Ok(axum::body::Bytes::from(first)) });
                axum::body::Body::from_stream(head.chain(rest))
            }
        }
        None => {
            use tokio::io::{AsyncReadExt, AsyncSeekExt};
            let path = match s.node.agent_file(&name, &q.path) {
                Ok(p) => p,
                Err(e) => return err(StatusCode::FORBIDDEN, format!("{e:#}")).into_response(),
            };
            let mut f = match tokio::fs::File::open(&path).await {
                Ok(f) => f,
                Err(e) => return err(StatusCode::NOT_FOUND, format!("{e}")).into_response(),
            };
            if start > 0 {
                if let Err(e) = f.seek(std::io::SeekFrom::Start(start)).await {
                    return err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
                }
            }
            axum::body::Body::from_stream(tokio_util::io::ReaderStream::new(f.take(end - start)))
        }
    };
    // A file an agent wrote is not the console: opened as a page (raw ↗),
    // HTML or SVG ran script at the console's origin and could read the
    // node token. nosniff always; a sandbox (an opaque origin, no script
    // reach into ours) for the active document types. Not on PDFs: the
    // browser's viewer will not render sandboxed (the 2026-10 quality pass).
    let active = {
        let m = media.to_ascii_lowercase();
        m.starts_with("text/html")
            || m.starts_with("application/xhtml")
            || m.starts_with("image/svg")
            || m.starts_with("text/xml")
            || m.starts_with("application/xml")
    };
    let mut resp = axum::response::Response::builder()
        .status(if range.is_some() {
            StatusCode::PARTIAL_CONTENT
        } else {
            StatusCode::OK
        })
        .header(header::CONTENT_TYPE, media)
        .header(header::CONTENT_LENGTH, end - start)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "private, max-age=30")
        .header("x-content-type-options", "nosniff");
    if range.is_some() {
        resp = resp.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{size}", end - 1),
        );
    }
    if active {
        resp = resp.header("content-security-policy", "sandbox");
    }
    if q.download.as_deref() == Some("1") {
        resp = resp.header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{}\"", fname.replace('"', "")),
        );
    }
    resp.body(body).unwrap_or_else(|_| {
        err(StatusCode::INTERNAL_SERVER_ERROR, "response build failed").into_response()
    })
}

#[derive(Deserialize, Default)]
struct ReviveBody {
    /// Answer to the live-elsewhere gate: "fork" | "in_place". Absent →
    /// 409 with `live_elsewhere` for the console to ask, as on start.
    resume_choice: Option<String>,
}

async fn post_revive(
    State(s): S,
    AgentName(name): AgentName,
    body: Option<Json<ReviveBody>>,
) -> impl IntoResponse {
    let body = body.map(|Json(b)| b).unwrap_or_default();
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(
            &s,
            &node,
            "revive",
            &bare,
            json!({ "resume_choice": body.resume_choice }),
        )
        .await;
    }
    match s.node.revive_agent(&name, true, body.resume_choice).await {
        Ok(_) => {
            let rows = s.node.inner.store.agents().unwrap_or_default();
            match rows.iter().find(|a| a.name == name) {
                Some(a) => Json(agent_json(&s, a)).into_response(),
                None => err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "revived but not registered",
                )
                .into_response(),
            }
        }
        Err(e)
            if e.downcast_ref::<aspen_node::node::LiveElsewhere>()
                .is_some() =>
        {
            let le = e.downcast_ref::<aspen_node::node::LiveElsewhere>().unwrap();
            live_elsewhere_response(
                e.to_string(),
                json!({ "session": le.session, "written_ago_secs": le.written_ago_secs }),
            )
        }
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize, Default)]
struct BranchBody {
    /// Label for the bookmark left on the tip being departed.
    label: Option<String>,
    /// Branch from this message (assistant message uuid) instead of the tip.
    at: Option<String>,
    /// Continue the fork as a NEW agent with this name; this agent keeps
    /// its session (split). Absent: this name follows the fork (carry).
    r#as: Option<String>,
}

/// Branch here: bookmark the current tip, fork, move the head.
async fn post_branch(
    State(s): S,
    AgentName(name): AgentName,
    body: Option<Json<BranchBody>>,
) -> impl IntoResponse {
    let b = body.map(|j| j.0).unwrap_or_default();
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy_agent(
            &s,
            &node,
            "branch",
            &bare,
            json!({ "label": b.label, "at": b.at, "as": b.r#as }),
        )
        .await;
    }
    match s
        .node
        .branch_agent(
            &name,
            b.label.as_deref(),
            b.at.as_deref(),
            b.r#as.as_deref(),
        )
        .await
    {
        // A split answers with the NEW agent; a carry with this one.
        Ok(sess) => agent_response(&s, &sess.name),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct MoveToBody {
    /// The transcript to move the name onto (a session id in its repo).
    session: String,
    /// Branch from this message instead of the transcript's tip.
    at: Option<String>,
}

/// Move a name onto a transcript: it relaunches on a branch of it; the
/// transcript it was on is kept as an earlier point.
async fn post_move_to(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<MoveToBody>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy_agent(
            &s,
            &node,
            "move_to",
            &bare,
            json!({ "session": b.session, "at": b.at }),
        )
        .await;
    }
    match s.node.move_to(&name, &b.session, b.at.as_deref()).await {
        Ok(sess) => agent_response(&s, &sess.name),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct KeepTranscriptBody {
    /// "copy" (each other name gets a branch of it) | "fresh" | "merge".
    others_get: Option<String>,
}

/// Two names on one transcript: `name` keeps it, the others get a copy or
/// a fresh start. Answers `{ others }`.
async fn post_keep_transcript(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<KeepTranscriptBody>,
) -> impl IntoResponse {
    let others_get = b.others_get.unwrap_or_else(|| "copy".into());
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy_agent(
            &s,
            &node,
            "keep_transcript",
            &bare,
            json!({ "others_get": others_get }),
        )
        .await;
    }
    match s.node.keep_transcript(&name, &others_get).await {
        Ok(others) => Json(json!({ "others": others })).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct EffortBody {
    /// low | medium | high | xhigh | max; null is the model's default.
    effort: Option<String>,
}

/// POST /api/agents/{name}/effort — the effort the agent runs at (A-10).
async fn post_effort(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<EffortBody>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy_agent(
            &s,
            &node,
            "set_effort",
            &bare,
            json!({ "effort": b.effort }),
        )
        .await;
    }
    match s.node.set_effort(&name, b.effort.as_deref()).await {
        Ok(()) => Json(json!({ "ok": true, "effort": b.effort })).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct RenameBody {
    to: String,
}

/// Rename a stopped name; answers `{ name }` with the new key (node-
/// qualified on a peer).
async fn post_rename(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<RenameBody>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy_agent(&s, &node, "rename", &bare, json!({ "to": b.to })).await;
    }
    match s.node.rename_agent(&name, &b.to).await {
        Ok(new) => {
            Json(json!({ "name": new, "bare": aspen_node::addr::bare(&new) })).into_response()
        }
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

/// Undo a branch before its first turn: the name goes back onto its
/// transcript in place and the bookmark the branch left is removed.
async fn post_branch_undo(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy_agent(&s, &node, "branch_undo", &bare, json!({})).await;
    }
    match s.node.undo_branch(&name).await {
        Ok(sess) => agent_response(&s, &sess.name),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

/// The agent's bookmarks (tips left behind by branch/swap, plus manual
/// ones) and the lineage of its current head.
async fn get_bookmarks(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "bookmarks", &bare, json!({})).await;
    }
    Json(bookmarks_json(&s.node, &name)).into_response()
}

#[derive(Deserialize, Default)]
struct ResumeBookmarkBody {
    /// Continue the bookmark as a NEW agent with this name (split).
    r#as: Option<String>,
}

async fn post_bookmark_resume(
    State(s): S,
    Path((name, id)): Path<(String, i64)>,
    body: Option<Json<ResumeBookmarkBody>>,
) -> impl IntoResponse {
    let name = fold_self(&s, &name);
    let b = body.map(|j| j.0).unwrap_or_default();
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy_agent(
            &s,
            &node,
            "resume_bookmark",
            &bare,
            json!({ "id": id, "as": b.r#as }),
        )
        .await;
    }
    match s.node.resume_bookmark(&name, id, b.r#as.as_deref()).await {
        Ok(sess) => agent_response(&s, &sess.name),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

async fn delete_bookmark(State(s): S, Path((name, id)): Path<(String, i64)>) -> impl IntoResponse {
    let name = fold_self(&s, &name);
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "delete_bookmark", &bare, json!({ "id": id })).await;
    }
    match s.node.inner.store.delete_bookmark(&name, id) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

fn agent_response(s: &AppState, name: &str) -> axum::response::Response {
    let rows = s.node.inner.store.agents().unwrap_or_default();
    match rows.iter().find(|a| a.name == name) {
        Some(a) => Json(agent_json(s, a)).into_response(),
        None => err(StatusCode::INTERNAL_SERVER_ERROR, "not registered").into_response(),
    }
}

/// Shared by the local handler and the federation op.
pub fn bookmarks_json(node: &Node, name: &str) -> Value {
    let head = node
        .inner
        .store
        .agents()
        .unwrap_or_default()
        .into_iter()
        .find(|a| a.name == name)
        .and_then(|a| a.session_id);
    let lineage = head
        .as_deref()
        .and_then(|h| node.inner.store.lineage_of(h).ok())
        .unwrap_or_default();
    json!({
        "head": head,
        "lineage": lineage.iter().map(|(p, at)| json!({ "session_id": p, "fork_message": at })).collect::<Vec<_>>(),
        "bookmarks": node.inner.store.bookmarks(name).unwrap_or_default(),
    })
}

async fn delete_agent(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "shutdown", &bare, json!({})).await;
    }
    match s.node.shutdown_agent(&name).await {
        Ok(()) => Json(json!({})).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e).into_response(),
    }
}

// --------------------------------------------------------------------- events

async fn ws_events(
    State(s): S,
    AgentName(name): AgentName,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        let Some(mesh) = s.node.inner.mesh() else {
            return err(StatusCode::NOT_FOUND, "not in a mesh").into_response();
        };
        return ws
            .on_upgrade(move |socket| pump_remote_events(socket, mesh, node, bare))
            .into_response();
    }
    let Some(rx) = s.node.subscribe(&name) else {
        return err(StatusCode::NOT_FOUND, format!("no running agent @{name}")).into_response();
    };
    ws.on_upgrade(move |socket| pump_events(socket, rx))
        .into_response()
}

/// GET /api/changes: which topics changed, as they do (feed.rs).
async fn ws_changes(State(s): S, ws: WebSocketUpgrade) -> impl IntoResponse {
    ws.on_upgrade(move |mut socket| async move {
        let mut feed = aspen_node::feed::watch(&s.node.inner, true).await;
        loop {
            tokio::select! {
                frame = feed.next() => {
                    let Some(frame) = frame else { return };
                    if socket.send(Message::Text(frame.to_string().into())).await.is_err() {
                        return;
                    }
                }
                msg = socket.recv() => match msg {
                    Some(Ok(_)) => {}
                    _ => return,
                },
            }
        }
    })
}

/// Bridge a console WS to a subscription served by the agent's home node.
async fn pump_remote_events(
    mut socket: WebSocket,
    mesh: Arc<aspen_node::federation::MeshState>,
    node: String,
    agent: String,
) {
    let sub_id = uuid::Uuid::new_v4().to_string();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
    mesh.remote_subs
        .lock()
        .unwrap()
        .insert(sub_id.clone(), (node.clone(), tx));
    if mesh
        .send_to(&node, &json!({ "t": "sub", "id": sub_id, "agent": agent }))
        .is_err()
    {
        mesh.remote_subs.lock().unwrap().remove(&sub_id);
        let _ = socket
            .send(Message::Text(
                json!({ "kind": "status", "raw": { "error": format!("node '{node}' unreachable") } })
                    .to_string()
                    .into(),
            ))
            .await;
        return;
    }
    loop {
        tokio::select! {
            frame = rx.recv() => match frame {
                Some(f) => {
                    if f.get("t").and_then(|t| t.as_str()) == Some("sub_end") {
                        let _ = socket.send(Message::Close(None)).await;
                        break;
                    }
                    let Some(ev) = f.get("ev") else { continue };
                    if socket.send(Message::Text(ev.to_string().into())).await.is_err() {
                        break;
                    }
                }
                None => { // link died
                    let _ = socket.send(Message::Close(None)).await;
                    break;
                }
            },
            msg = socket.recv() => match msg {
                Some(Ok(_)) => {}
                _ => break, // console gone: tell the serving node to stop
            },
        }
    }
    mesh.remote_subs.lock().unwrap().remove(&sub_id);
    let _ = mesh.send_to(&node, &json!({ "t": "unsub", "id": sub_id }));
}

async fn pump_events(
    mut socket: WebSocket,
    mut rx: tokio::sync::broadcast::Receiver<SessionEvent>,
) {
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                Ok(ev) => {
                    let Ok(text) = serde_json::to_string(&ev) else { continue };
                    if socket.send(Message::Text(text.into())).await.is_err() {
                        return; // client gone
                    }
                    if matches!(ev, SessionEvent::Exited { .. }) {
                        let _ = socket.send(Message::Close(None)).await;
                        return;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    let note = json!({ "kind": "status", "raw": { "lagged": n } });
                    if socket.send(Message::Text(note.to_string().into())).await.is_err() {
                        return;
                    }
                }
                Err(_) => { return; }
            },
            msg = socket.recv() => match msg {
                Some(Ok(_)) => {} // inbound frames ignored today
                _ => return,      // closed
            },
        }
    }
}

#[derive(Deserialize)]
struct SessionsQuery {
    repo: String,
    /// Owning node; absent or this node's name = local.
    node: Option<String>,
}

/// Enumerate a repo's sessions from disk (the filesystem is the registry).
async fn get_sessions(State(s): S, Query(q): Query<SessionsQuery>) -> impl IntoResponse {
    // Remote repo: enumerate on its owning node.
    if let Some(node) = q.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(&s, node, "node_sessions", "", json!({ "repo": q.repo })).await;
    }
    Json(aspen_node::node::sessions_json(
        &s.node.inner,
        std::path::Path::new(&q.repo),
    ))
    .into_response()
}

/// Rehydrated history for an agent's session — what the console renders
/// above the live stream.
#[derive(Deserialize, Default)]
struct TranscriptQuery {
    /// Return only items after this user line (a delta); the response is
    /// then `{items, after_found}` rather than a bare array.
    after: Option<String>,
    /// Page the history (`node::transcript_page`): at most about this many
    /// bytes, newest first; the response is then `{items, after_found,
    /// earlier}`, `earlier` the cursor for the page before.
    tail_bytes: Option<usize>,
    /// With `tail_bytes`: the page just before this user line.
    before: Option<String>,
}

/// A transcript answer for the query: a bare array (no paging asked), or
/// `{items, after_found, earlier}`. A delta that outgrew the page budget is
/// answered as a fresh tail (`after_found: false`) so the console reseeds.
fn transcript_answer(items: Vec<Value>, found: bool, q: &TranscriptQuery) -> Value {
    match q.tail_bytes {
        None if q.after.is_some() => json!({ "items": items, "after_found": found }),
        None => json!(items),
        Some(budget) => {
            let budget = budget.clamp(256 * 1024, 48 * 1024 * 1024);
            if q.after.is_some() && found && q.before.is_none() {
                let size: usize = items.iter().map(|i| i.to_string().len()).sum();
                if size <= budget {
                    return json!({ "items": items, "after_found": true, "earlier": Value::Null });
                }
            }
            let (page, earlier) =
                aspen_node::node::transcript_page(items, q.before.as_deref(), budget);
            json!({ "items": page, "after_found": false, "earlier": earlier })
        }
    }
}

async fn get_transcript(
    State(s): S,
    AgentName(name): AgentName,
    axum::extract::Query(q): axum::extract::Query<TranscriptQuery>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        // The home node is down: serve the replica held here, if any
        // (REPLICATION.md). The console learns it is a replica from
        // `GET /api/agents/{name}/replica`.
        let up = s.node.inner.mesh().is_some_and(|m| m.link_up(&node));
        if !up {
            if let Some(r) = aspen_node::replicate::find(&s.node.inner, &node, &bare) {
                if let Some(main) = r.main.as_deref() {
                    let st = s.node.inner.store_for(r.harness);
                    // A page is read from the end of the file, when the
                    // store can.
                    let from = q.before.as_deref().map(|b| b.strip_prefix("o:"));
                    if let (Some(budget), None | Some(Some(_))) = (q.tail_bytes, from) {
                        let budget = budget.clamp(256 * 1024, 48 * 1024 * 1024) as u64;
                        let from = from.flatten().and_then(|n| n.parse().ok());
                        let (st, main) = (st.clone(), main.to_owned());
                        let page = tokio::task::spawn_blocking(move || {
                            st.rehydrate_tail(&main, from, budget * 4, 1024 * 1024)
                        })
                        .await;
                        if let Ok(Some(Ok((items, start)))) = page {
                            return Json(json!({
                                "items": items,
                                "after_found": false,
                                "earlier": start.map(|o| format!("o:{o}")),
                            }))
                            .into_response();
                        }
                    }
                    let all = st.rehydrate_file(main).unwrap_or_default();
                    // With paging asked, the whole file is the input (a
                    // delta is cut from it below); without, as before.
                    let (items, found) = match q.after.as_deref() {
                        Some(after) if q.before.is_none() => {
                            match all
                                .iter()
                                .position(|i| i.get("uuid").and_then(|u| u.as_str()) == Some(after))
                            {
                                Some(i) => (all[i + 1..].to_vec(), true),
                                None => (all, false),
                            }
                        }
                        _ => (all, false),
                    };
                    if q.tail_bytes.is_some() && !found {
                        // Not a delta: page the whole file.
                        return Json(transcript_answer(
                            items,
                            false,
                            &TranscriptQuery { after: None, ..q },
                        ))
                        .into_response();
                    }
                    return Json(transcript_answer(items, found, &q)).into_response();
                }
            }
        }
        return proxy(
            &s,
            &node,
            "transcript",
            &bare,
            json!({ "after": q.after, "tail_bytes": q.tail_bytes, "before": q.before }),
        )
        .await;
    }
    let rows = match s.node.inner.store.agents() {
        Ok(r) => r,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };
    let Some(agent) = rows.iter().find(|a| a.name == name) else {
        return err(StatusCode::NOT_FOUND, format!("no agent named @{name}")).into_response();
    };
    if agent.session_id.is_none() {
        return Json(transcript_answer(Vec::new(), false, &q)).into_response();
    }
    let q_after_given = q.after.is_some();
    // Whole-file reads: off the runtime workers. The merged view: split
    // lines and the input record (node.rs transcript_with_record).
    let inner = s.node.inner.clone();
    let row = agent.clone();
    if let Some(budget) = q.tail_bytes {
        // Paged (PROPOSALS-2026-10-Q.md): read from the end where the
        // store can, following compactions.
        let budget = budget.clamp(256 * 1024, 48 * 1024 * 1024);
        let (after, before) = (q.after.clone(), q.before.clone());
        let r = tokio::task::spawn_blocking(move || {
            aspen_node::node::transcript_paged(
                &inner,
                &row,
                after.as_deref(),
                before.as_deref(),
                budget,
            )
        })
        .await;
        return match r {
            Ok((items, found, earlier)) => {
                Json(json!({ "items": items, "after_found": found, "earlier": earlier }))
                    .into_response()
            }
            Err(_) => Json(json!({ "items": [], "after_found": false, "earlier": Value::Null }))
                .into_response(),
        };
    }
    let after = q.after.clone();
    let r = tokio::task::spawn_blocking(move || {
        aspen_node::node::transcript_with_record(&inner, &row, after.as_deref())
    })
    .await;
    match (r, q_after_given) {
        (Ok((items, found)), true) => {
            Json(json!({ "items": items, "after_found": found })).into_response()
        }
        (Ok((items, _)), false) => Json(items).into_response(),
        (Err(_), true) => Json(json!({ "items": [], "after_found": false })).into_response(),
        (Err(_), false) => Json(Vec::<Value>::new()).into_response(),
    }
}

/// Inbound federation link: bridge the axum socket to text-frame channels
/// and hand it to the transport-blind link runner. Every frame after hello
/// is a sealed envelope, so an unauthenticated caller can hold a socket
/// open but can neither read nor forge mesh traffic.
/// The embedded relay: any member may rendezvous here (docs: relayhost.rs).
async fn ws_relay(State(s): S, ws: WebSocketUpgrade) -> impl IntoResponse {
    let Some(mesh) = s.node.inner.mesh() else {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "this node has not joined a mesh",
        )
        .into_response();
    };
    let host = s.relay.clone();
    let meshes: Vec<_> = mesh
        .configs()
        .into_iter()
        .map(|c| (c.mesh, c.root_public, c.issuers))
        .collect();
    let me = mesh.identity.node.clone();
    ws.on_upgrade(move |socket| crate::relayhost::serve(host, meshes, me, socket))
        .into_response()
}

async fn ws_federation(State(s): S, ws: WebSocketUpgrade) -> impl IntoResponse {
    if s.node.inner.mesh().is_none() {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "this node has not joined a mesh",
        )
        .into_response();
    }
    let inner = s.node.inner.clone();
    ws.on_upgrade(move |socket| async move {
        let (mut sink, mut stream) = {
            use futures_util::StreamExt as _;
            socket.split()
        };
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let (in_tx, in_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let writer = tokio::spawn(async move {
            use futures_util::SinkExt as _;
            while let Some(f) = out_rx.recv().await {
                if sink.send(Message::Text(f.into())).await.is_err() {
                    break;
                }
            }
        });
        let reader = tokio::spawn(async move {
            use futures_util::StreamExt as _;
            while let Some(Ok(msg)) = stream.next().await {
                if let Message::Text(t) = msg {
                    if in_tx.send(t.to_string()).is_err() {
                        break;
                    }
                }
            }
        });
        if let Err(e) = aspen_node::federation::run_link(inner, out_tx, in_rx, None, None).await {
            tracing::debug!(error = %e, "inbound federation link ended");
        }
        writer.abort();
        reader.abort();
    })
    .into_response()
}

// --------------------------------------------------------------------- skills

#[derive(Deserialize)]
struct RepoQuery {
    repo: String,
}

// -------------------------------------------------- session runtime controls

/// The runtime's own view: handshake (commands/models/output style) plus the
/// system/init inventory. This is the source for slash autocomplete and the
/// loaded-skill/MCP panel — never parsed from disk.
async fn get_runtime(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "runtime", &bare, json!({})).await;
    }
    match s.node.runtime_info(&name) {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e).into_response(),
    }
}

async fn get_context(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "context", &bare, json!({})).await;
    }
    match s.node.context_usage(&name).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e).into_response(),
    }
}

#[derive(Deserialize)]
struct ModelBody {
    model: Option<String>,
}

async fn post_model(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<ModelBody>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "set_model", &bare, json!({ "model": b.model })).await;
    }
    match s.node.set_model(&name, b.model.as_deref()).await {
        Ok(()) => Json(json!({})).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e).into_response(),
    }
}

#[derive(Deserialize)]
struct ModeBody {
    mode: String,
}

async fn post_mode(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<ModeBody>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "set_mode", &bare, json!({ "mode": b.mode })).await;
    }
    match s.node.set_permission_mode(&name, &b.mode).await {
        Ok(()) => Json(json!({})).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e).into_response(),
    }
}

#[derive(Deserialize)]
struct TitleBody {
    title: Option<String>,
}

async fn post_title(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<TitleBody>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "title", &bare, json!({ "title": b.title })).await;
    }
    match s.node.set_title(&name, b.title.as_deref()) {
        Ok(()) => Json(json!({})).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e).into_response(),
    }
}

#[derive(Deserialize)]
struct CharterBody {
    charter: Option<String>,
}

async fn post_charter(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<CharterBody>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "charter", &bare, json!({ "charter": b.charter })).await;
    }
    match s.node.set_charter(&name, b.charter.as_deref()) {
        Ok(()) => Json(json!({})).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e).into_response(),
    }
}

// ------------------------------------------------------ the mesh-wide inbox

// ------------------------------------------------- asking the mesh at once
// (PROPOSALS-2026-11-D §D-2): every linked peer in parallel, each answer
// kept, so a slow or unreachable peer never holds a page.

/// When it was asked for, when it arrived, and the answer.
type PeerAnswer = (std::time::Instant, std::time::Instant, Value);
type PeerAnswers = std::sync::Mutex<std::collections::HashMap<(String, String), PeerAnswer>>;

fn peer_answers() -> &'static PeerAnswers {
    static C: std::sync::OnceLock<PeerAnswers> = std::sync::OnceLock::new();
    C.get_or_init(Default::default)
}

/// The calls still out, so a second look waits for the first one's.
type PeerAsks = std::sync::Mutex<
    std::collections::HashMap<
        (String, String),
        futures_util::future::Shared<futures_util::future::BoxFuture<'static, ()>>,
    >,
>;

fn peer_asks() -> &'static PeerAsks {
    static C: std::sync::OnceLock<PeerAsks> = std::sync::OnceLock::new();
    C.get_or_init(Default::default)
}

/// One peer's part of a fan-out: its answer (the last one, if this round's
/// is still out), how old it is, and whether this round reached it.
struct PeerPart {
    node: String,
    answer: Option<Value>,
    age: Option<f64>,
    /// Linked now; an unlinked peer's answer is its last known one.
    linked: bool,
}

/// Ask every linked peer `op` at once. An answer younger than `fresh` is
/// used as it is; the others are asked in parallel and awaited at most
/// `wait`; a peer still out gives its last answer, and its new one lands
/// for the next call. A peer is asked the same thing once at a time.
async fn fanout(
    s: &AppState,
    op: &str,
    body: Value,
    fresh: std::time::Duration,
    wait: std::time::Duration,
) -> Vec<PeerPart> {
    use futures_util::FutureExt as _;
    let Some(mesh) = s.node.inner.mesh() else {
        return Vec::new();
    };
    // The calls run outside this request, so its caller is checked here:
    // a node speaks only for its owner (§5.2), unless the call names the
    // person it is for and the peer answers for them.
    if body.get("for").is_none() && aspen_node::caller::may_forward().is_err() {
        return Vec::new();
    }
    // Linked peers are asked; a known peer that is away keeps its last
    // answer and is named as not answering (its mail does not vanish).
    // Consoles hold no mail and answer no ops.
    // Only peers that answer the call's group (Proposal 2026-12-L): a
    // peer that stops listing it drops out, with its kept answer.
    let group = aspen_node::federation::group_of(op).unwrap_or("mail");
    let linked: std::collections::HashSet<String> = mesh.up_serving(group).into_iter().collect();
    let mut peers: Vec<String> = linked.iter().cloned().collect();
    for p in mesh.peers_serving(group) {
        let n = p.cert.node;
        if !peers.contains(&n) {
            peers.push(n);
        }
    }
    peers.sort();
    let key = format!("{op}\u{0}{body}");
    let topic = aspen_node::feed::topic_of(op);
    let mut asks = Vec::new();
    for peer in peers.iter().filter(|p| linked.contains(*p)) {
        let at = (key.clone(), peer.clone());
        let stale = peer_answers()
            .lock()
            .unwrap()
            .get(&at)
            .is_none_or(|(asked, landed, _)| {
                // A peer that says what changes: until it does. Any other:
                // for as long as `fresh`.
                topic
                    .and_then(|t| aspen_node::feed::stands(&s.node.inner, peer, t, *asked))
                    .map_or(landed.elapsed() >= fresh, |stands| !stands)
            });
        if !stale {
            continue;
        }
        let mut out = peer_asks().lock().unwrap();
        if let Some(ask) = out.get(&at).filter(|a| a.peek().is_none()) {
            asks.push(ask.clone());
            continue;
        }
        let mesh = mesh.clone();
        let (op, body, done) = (op.to_owned(), body.clone(), at.clone());
        let inner = s.node.inner.clone();
        let task = tokio::spawn(async move {
            // Usage takes a node before v0.76 longer than the rest.
            let limit = if op == "usage" { 120 } else { 10 };
            let asked = std::time::Instant::now();
            let got = mesh
                .api_call(
                    &done.1,
                    &op,
                    "",
                    body,
                    std::time::Duration::from_secs(limit),
                )
                .await;
            let failed = got.is_err();
            if let Ok(v) = got {
                peer_answers()
                    .lock()
                    .unwrap()
                    .insert(done.clone(), (asked, std::time::Instant::now(), v));
            }
            peer_asks().lock().unwrap().remove(&done);
            // A console with the change feed doesn't ask again on its own:
            // tell it when this came too late for it, or is out of date
            // already, and to try again when the peer didn't answer.
            if let Some(t) = topic {
                let stands = aspen_node::feed::stands(&inner, &done.1, t, asked);
                if failed && stands.is_some() {
                    tokio::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                        aspen_node::feed::touch(&inner, t);
                    });
                } else if stands == Some(false) || (stands.is_some() && asked.elapsed() >= wait) {
                    aspen_node::feed::touch(&inner, t);
                }
            }
        });
        let ask = task.map(|_| ()).boxed().shared();
        out.insert(at, ask.clone());
        asks.push(ask);
    }
    let _ = tokio::time::timeout(wait, futures_util::future::join_all(asks)).await;
    let held = peer_answers().lock().unwrap();
    peers
        .into_iter()
        .map(|p| {
            let got = held.get(&(key.clone(), p.clone()));
            PeerPart {
                answer: got.map(|(_, _, v)| v.clone()),
                age: got.map(|(_, at, _)| at.elapsed().as_secs_f64()),
                linked: linked.contains(&p),
                node: p,
            }
        })
        .collect()
}

/// Which nodes answered and how long ago (for "asked 3 s ago; b did not
/// answer").
fn nodes_status(s: &AppState, parts: &[PeerPart]) -> Value {
    let mut v = vec![json!({ "node": self_node_name(s), "self": true, "age": 0.0 })];
    for p in parts {
        v.push(json!({
            "node": p.node,
            "self": false,
            "age": p.age,
            "answered": p.answer.is_some(),
            "linked": p.linked,
        }));
    }
    json!(v)
}

#[derive(Deserialize)]
struct MailQuery {
    limit: Option<i64>,
}

/// GET /api/operator/mail — the operator's mail from every node, read and
/// unread, newest first (PROPOSALS-2026-11-D §D-2).
async fn get_operator_mail(State(s): S, Query(q): Query<MailQuery>) -> impl IntoResponse {
    let limit = q.limit.unwrap_or(300).clamp(1, 2000);
    let me = self_node_name(&s);
    // The viewer's own mail (Part 2 §5.6).
    let viewer = aspen_node::attention::Viewer::current(&s.node.inner);
    let mut mail: Vec<Value> = s
        .node
        .inner
        .store
        .mail_for(&viewer.recipients(&s.node.inner), limit)
        .unwrap_or_default()
        .iter()
        .map(|m| {
            let mut v = m.to_json();
            aspen_node::attention::fix_sender(&s.node.inner, &viewer, &mut v);
            v["node"] = json!(me);
            v["self"] = json!(true);
            v
        })
        .collect();
    let parts = fanout(
        &s,
        "operator_mail",
        json!({ "limit": limit, "for": viewer.to_json() }),
        std::time::Duration::from_secs(4),
        std::time::Duration::from_millis(1500),
    )
    .await;
    for p in &parts {
        // `{mail}` from a node that filtered for the viewer; a bare list
        // from an older node, which is its owner's mail.
        let list = match p.answer.as_ref() {
            Some(a) if a.get("mail").is_some() => a.get("mail"),
            Some(a) if viewer.owns_node(&s.node.inner, &p.node) => Some(a),
            _ => None,
        };
        for m in list.and_then(|a| a.as_array()).into_iter().flatten() {
            let mut m = m.clone();
            // A sender on that node is named from here with its node.
            if let Some(snd) = m.get("sender").and_then(|x| x.as_str()) {
                if snd != "operator" && snd.split('@').count() == 2 {
                    m["sender"] = json!(format!("{snd}@{}", p.node));
                }
            }
            m["node"] = json!(p.node);
            m["self"] = json!(false);
            mail.push(m);
        }
    }
    mail.sort_by(|a, b| {
        b["created_at"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&a["created_at"].as_f64().unwrap_or(0.0))
    });
    let unread = mail.iter().filter(|m| m["delivered_at"].is_null()).count();
    Json(json!({ "mail": mail, "unread": unread, "nodes": nodes_status(&s, &parts) }))
        .into_response()
}

#[derive(Deserialize)]
struct MailMark {
    node: Option<String>,
    id: i64,
}

#[derive(Deserialize)]
struct MailReadBody {
    items: Vec<MailMark>,
    #[serde(default = "yes")]
    read: bool,
}

/// POST /api/operator/mail/read `{items: [{node, id}], read}` — read or
/// unread again, each on its own node.
async fn post_operator_mail_read(State(s): S, Json(b): Json<MailReadBody>) -> impl IntoResponse {
    let mut by: std::collections::BTreeMap<Option<String>, Vec<i64>> = Default::default();
    for it in b.items {
        let node = it.node.filter(|n| !is_self_node(&s, n));
        by.entry(node).or_default().push(it.id);
    }
    let mut changed = 0usize;
    // Each person's read state is their own (Part 2 §5.6).
    let viewer = aspen_node::attention::Viewer::current(&s.node.inner);
    for (node, ids) in by {
        match node {
            None => {
                changed += s
                    .node
                    .inner
                    .store
                    .set_mail_read_for(&viewer.recipients(&s.node.inner), &ids, b.read)
                    .unwrap_or(0)
            }
            Some(n) => {
                if let Some(mesh) = s.node.inner.mesh() {
                    match mesh
                        .api_call(
                            &n,
                            "mail_read",
                            "",
                            json!({ "ids": ids, "read": b.read, "for": viewer.to_json() }),
                            std::time::Duration::from_secs(8),
                        )
                        .await
                    {
                        Ok(v) => changed += v["changed"].as_u64().unwrap_or(0) as usize,
                        // A node older than v0.57 has no `mail_read`: it
                        // marks read with `inbox_read` (no unread). Without
                        // this, a card dismissed here came back on the next
                        // poll from that node, again and again.
                        Err(_) if b.read && viewer.owns_node(&s.node.inner, &n) => {
                            if let Ok(v) = mesh
                                .api_call(
                                    &n,
                                    "inbox_read",
                                    "",
                                    json!({ "ids": ids }),
                                    std::time::Duration::from_secs(8),
                                )
                                .await
                            {
                                changed += v["read"].as_u64().unwrap_or(0) as usize;
                            }
                        }
                        Err(e) => {
                            tracing::warn!(node = %n, err = %e, "mail not marked read on its node")
                        }
                    }
                }
            }
        }
    }
    // The next look at the mail asks again.
    peer_answers()
        .lock()
        .unwrap()
        .retain(|(k, _), _| !k.starts_with("operator_mail") && !k.starts_with("needs"));
    Json(json!({ "changed": changed })).into_response()
}

/// Everything in the WHOLE MESH that needs the operator: open permission
/// prompts and questions (local + every connected peer) and @operator mail
/// from every node's store. The console's Command surface is built on this.
async fn get_needs(State(s): S) -> impl IntoResponse {
    use aspen_node::attention;
    // Who is asking (Part 2 §5.6): each person sees what is theirs.
    let viewer = attention::Viewer::current(&s.node.inner);
    let here = attention::needs_here(&s.node, &viewer);
    let local = |k: &str| -> Vec<Value> {
        here.get(k)
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|mut v| {
                v["node"] = Value::Null;
                v
            })
            .collect()
    };
    let mut prompts = local("prompts");
    let mut inbox = local("inbox");
    let mut adoptions = local("adoptions");
    let mut memory = local("memory");
    // Trust-class ops done from a console (Part 2 §5.3), until dismissed.
    let mut trust: Vec<Value> = here
        .get("trust")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    // Every peer at once, each answer kept (PROPOSALS-2026-11-D §D-2):
    // asked one after another with 5 s each, a slow peer held the page.
    let parts = fanout(
        &s,
        "needs",
        json!({ "for": viewer.to_json() }),
        std::time::Duration::from_secs(2),
        std::time::Duration::from_millis(1200),
    )
    .await;
    for part in &parts {
        let peer = &part.node;
        let Some(v) = part.answer.as_ref() else {
            continue;
        };
        // A node older than T7 answers for its owner whoever asks.
        if v.get("for_viewer").is_none() && !viewer.owns_node(&s.node.inner, peer) {
            continue;
        }
        if let Some(ps) = v.get("prompts").and_then(|p| p.as_array()) {
            for p in ps {
                let mut p = p.clone();
                p["node"] = json!(peer);
                // Remote prompts are answered via name@node.
                if let Some(a) = p.get("agent").and_then(|a| a.as_str()) {
                    p["agent"] = json!(format!("{a}@{peer}"));
                }
                prompts.push(p);
            }
        }
        if let Some(ms) = v.get("inbox").and_then(|m| m.as_array()) {
            for m in ms {
                let mut m = m.clone();
                m["node"] = json!(peer);
                inbox.push(m);
            }
        }
        if let Some(ads) = v.get("adoptions").and_then(|m| m.as_array()) {
            for a in ads {
                let mut a = a.clone();
                a["node"] = json!(peer);
                if let Some(ag) = a.get("of_agent").and_then(|x| x.as_str()) {
                    a["of_agent"] = json!(format!("{ag}@{peer}"));
                }
                adoptions.push(a);
            }
        }
        if let Some(ms) = v.get("memory").and_then(|m| m.as_array()) {
            for m in ms {
                let mut m = m.clone();
                m["node"] = json!(peer);
                memory.push(m);
            }
        }
        if let Some(ts) = v.get("trust").and_then(|m| m.as_array()) {
            trust.extend(ts.iter().cloned());
        }
    }
    trust.sort_by(|a, b| {
        a["ts"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&b["ts"].as_f64().unwrap_or(0.0))
    });
    let nodes = nodes_status(&s, &parts);
    // Sign-ins that need a person: ended, or ending within the warning
    // window, on any node (from the roster; PROPOSALS-2026-12-I §I2).
    let now = aspen_node::store::now_epoch();
    let me = s.node.inner.node_name();
    let mut signin: Vec<Value> = Vec::new();
    for (node, list) in s.node.inner.signin.all(&me) {
        // Sign-in for nodes the viewer owns.
        if !viewer.owns_node(&s.node.inner, &node) {
            continue;
        }
        for st in list {
            let ending = st
                .ends_at
                .is_some_and(|at| at - now < aspen_node::signin::WARN_SECS);
            if !st.signed_in || ending || st.held_from.is_some() {
                let mut v = serde_json::to_value(&st).unwrap_or_default();
                v["node"] = Value::String(node.clone());
                v["self"] = Value::Bool(node == me);
                signin.push(v);
            }
        }
    }
    signin.sort_by(|a, b| a["node"].as_str().cmp(&b["node"].as_str()));
    // Nodes that can't write to their data folder.
    let disk = aspen_node::datadir::needs(&s.node.inner, |n| viewer.owns_node(&s.node.inner, n));
    // Runtime updates that ended badly, until someone dismisses them or
    // a later one goes well (PROPOSALS-2026-12-M).
    let mut runtimes: Vec<Value> = Vec::new();
    for (node, list) in aspen_node::runtimes::all(&s.node.inner) {
        if !viewer.owns_node(&s.node.inner, &node) {
            continue;
        }
        for run in list.into_iter().filter_map(|r| r.run) {
            if run.state.bad() && !run.seen {
                let said = aspen_node::runtimes::words(&run, &node);
                let mut v = serde_json::to_value(&run).unwrap_or_default();
                v["node"] = json!(node);
                v["said"] = json!(said);
                runtimes.push(v);
            }
        }
    }
    runtimes.sort_by(|a, b| a["node"].as_str().cmp(&b["node"].as_str()));
    // Organizations whose controller asks this node for a sign-in
    // (proposals 2026-12-K): `aspen login` again, on this node.
    let mut org_sign_in: Vec<Value> = Vec::new();
    // Terms of an organization that this node's owner hasn't accepted.
    let mut org_terms: Vec<Value> = Vec::new();
    // Newer versions an organization asks for, when the owner decides, or
    // when it stopped renewing this node's certificate until then.
    let mut org_fleet: Vec<Value> = Vec::new();
    if let Some(mesh) = s.node.inner.mesh() {
        if viewer.owns_node(&s.node.inner, &me) {
            for c in mesh.configs() {
                // A membership the organization says is out (`stopped`)
                // comes first: signing in again alone won't fix it.
                if let Some(ctl) = c
                    .controller
                    .as_ref()
                    .filter(|c| c.stopped.is_some() || c.needs_sign_in.is_some())
                {
                    org_sign_in.push(json!({
                        "node": me, "mesh": c.mesh, "name": ctl.name, "url": ctl.url,
                        "message": ctl.stopped.as_ref().or(ctl.needs_sign_in.as_ref()),
                        "stopped": ctl.stopped.as_ref().map(|_| ctl.stopped_code.as_deref().unwrap_or("person_inactive")),
                    }));
                }
                let active = c.controller.as_ref().filter(|c| c.stopped.is_none());
                if let Some((ctl, dir)) = active.zip(s.node.inner.data_dir.as_deref()) {
                    let name = if ctl.name.is_empty() {
                        &c.mesh
                    } else {
                        &ctl.name
                    };
                    let notice = aspen_node::fleet_notice::json_for(&s.node.inner, &c.mesh);
                    let refused = ctl.behind_refused.as_ref().map(|r| &r.message);
                    let theirs = notice["managed"] == true || notice["from_image"] == true;
                    if refused.is_some() || (!notice.is_null() && !theirs) {
                        org_fleet.push(json!({
                            "node": me, "mesh": c.mesh, "name": name,
                            "notice": notice, "refused": refused,
                        }));
                    }
                    let terms = aspen_node::terms::json_for(dir, &c.mesh, &c.root_public, name);
                    if !terms["open"].is_null() || ctl.terms_refused.is_some() {
                        org_terms.push(json!({
                            "node": me, "mesh": c.mesh, "name": name,
                            "terms": terms,
                            "refused": ctl.terms_refused.as_ref().map(|r| &r.message),
                        }));
                    }
                }
            }
        }
    }
    // Work assigned to the viewer, and requests to their projects.
    let work = attention::assigned_work(&s.node.inner);
    let requests = attention::open_requests(&s.node.inner, &viewer);
    Json(json!({ "prompts": prompts, "inbox": inbox, "adoptions": adoptions, "memory": memory, "signin": signin, "disk": disk, "runtimes": runtimes, "org_sign_in": org_sign_in, "org_terms": org_terms, "org_fleet": org_fleet, "trust": trust, "work": work, "requests": requests, "nodes": nodes }))
        .into_response()
}

// ---- session templates (PLUGINS.md §templates): stored here, synced
// across the mesh by roster digest like boards.

// -------------------------------------------------- harness defaults
// (PROPOSALS-MCP.md §5): mesh-wide rows with per-node overrides, and the
// effective value per node so "why did that session start with those
// flags" has an answer.

async fn get_harness_defaults(State(s): S) -> impl IntoResponse {
    let rows = s
        .node
        .inner
        .store
        .harness_defaults(false)
        .unwrap_or_default();
    let me = s.node.inner.node_name();
    let mut nodes: Vec<String> = vec![me.clone()];
    if let Some(mesh) = s.node.inner.mesh() {
        for p in mesh.peers_serving("plugins") {
            if !nodes.contains(&p.cert.node) {
                nodes.push(p.cert.node.clone());
            }
        }
    }
    let harnesses: Vec<String> = s
        .node
        .inner
        .adapters
        .keys()
        .map(|h| h.as_str().to_owned())
        .collect();
    let mut effective = Vec::new();
    for n in &nodes {
        for h in ["claude", "codex"] {
            let scope = format!("node:{n}");
            let (args, source) = rows
                .iter()
                .find(|r| r.scope == scope && r.harness == h)
                .map(|r| (r.args.clone(), scope.clone()))
                .or_else(|| {
                    rows.iter()
                        .find(|r| r.scope == "mesh" && r.harness == h)
                        .map(|r| (r.args.clone(), "mesh".to_owned()))
                })
                .unwrap_or_default();
            let compact = s.node.inner.store.effective_compact_window(n, h);
            effective.push(json!({
                "node": n, "harness": h, "args": args,
                "source": if source.is_empty() { Value::Null } else { json!(source) },
                "compact_window": compact.as_ref().map(|c| c.0),
                "compact_source": compact.map(|c| c.1),
            }));
        }
    }
    Json(json!({ "rows": rows, "effective": effective, "nodes": nodes, "harnesses_here": harnesses, "me": me })).into_response()
}

#[derive(Deserialize)]
struct HarnessDefaultBody {
    /// `mesh`, or a node name (stored as `node:<name>`).
    scope: String,
    harness: String,
    args: String,
    /// Claude: where agents compact, in tokens (at least 100,000); absent
    /// or null leaves it to Claude's own settings.
    #[serde(default)]
    compact_window: Option<u64>,
}

/// Claude refuses a compact window below this (its `autoCompactWindow`).
const MIN_COMPACT_WINDOW: u64 = 100_000;

fn default_scope(scope: &str) -> String {
    let t = scope.trim();
    if t.is_empty() || t == "mesh" {
        "mesh".into()
    } else if let Some(n) = t.strip_prefix("node:") {
        format!("node:{n}")
    } else {
        format!("node:{t}")
    }
}

async fn put_harness_default(State(s): S, Json(b): Json<HarnessDefaultBody>) -> impl IntoResponse {
    if aspen_core::Harness::parse(&b.harness).is_none() {
        return err(
            StatusCode::BAD_REQUEST,
            format!("unknown harness {:?}", b.harness),
        )
        .into_response();
    }
    // The same guard every node applies at spawn: protocol-owned flags refused here too.
    if let Err(e) = aspen_node::settings::split_args(b.args.trim(), None) {
        return err(StatusCode::BAD_REQUEST, e).into_response();
    }
    if let Some(w) = b.compact_window {
        if w < MIN_COMPACT_WINDOW {
            return err(
                StatusCode::BAD_REQUEST,
                format!("the compact point must be at least {MIN_COMPACT_WINDOW} tokens; Claude ignores a smaller one"),
            )
            .into_response();
        }
    }
    let d = aspen_node::store::HarnessDefault {
        scope: default_scope(&b.scope),
        harness: b.harness.trim().to_lowercase(),
        args: b.args.trim().to_owned(),
        updated_at: s.node.inner.store.hlc_now(),
        deleted: false,
        compact_window: b.compact_window,
    };
    match s.node.inner.store.upsert_harness_default(&d) {
        Ok(changed) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            Json(json!({ "ok": true, "changed": changed, "row": d })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct HarnessDefaultDelete {
    scope: String,
    harness: String,
}

async fn delete_harness_default(
    State(s): S,
    Json(b): Json<HarnessDefaultDelete>,
) -> impl IntoResponse {
    let d = aspen_node::store::HarnessDefault {
        scope: default_scope(&b.scope),
        harness: b.harness.trim().to_lowercase(),
        args: String::new(),
        updated_at: s.node.inner.store.hlc_now(),
        deleted: true,
        compact_window: None,
    };
    match s.node.inner.store.upsert_harness_default(&d) {
        Ok(_) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn get_templates(State(s): S) -> impl IntoResponse {
    match s.node.inner.store.templates(false) {
        Ok(t) => Json(json!(t)).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct TemplateBody {
    name: String,
    spec: Value,
}

async fn put_template(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<TemplateBody>,
) -> impl IntoResponse {
    let t = aspen_node::store::Template {
        id,
        name: b.name.trim().to_owned(),
        spec: b.spec,
        updated_at: s.node.inner.store.hlc_now(),
        deleted: false,
    };
    if t.name.is_empty() {
        return err(StatusCode::BAD_REQUEST, "a template needs a name").into_response();
    }
    match s.node.inner.store.upsert_template(&t) {
        Ok(changed) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            Json(json!({ "ok": true, "changed": changed, "template": t })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

// ------------------------------------------------- skills (PROPOSALS-2026-11-F)

async fn get_library_skills(State(s): S) -> impl IntoResponse {
    match s.node.inner.store.skills(false) {
        Ok(rows) => Json(
            rows.iter()
                .map(aspen_node::skilllib::row_json)
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct SkillBody {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    scopes: Vec<Value>,
}

/// PUT /api/skills/{id} `{name, description, body, scopes}` — add or
/// change a skill in the mesh's library; running agents' folders follow.
async fn put_library_skill(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<SkillBody>,
) -> impl IntoResponse {
    let name = b.name.trim().to_owned();
    if !aspen_node::skilllib::valid_name(&name) {
        return err(
            StatusCode::BAD_REQUEST,
            "a skill name uses lowercase letters, digits and hyphens (for example house-writing-style)",
        )
        .into_response();
    }
    if b.body.trim().is_empty() {
        return err(
            StatusCode::BAD_REQUEST,
            "a skill needs its text (the SKILL.md)",
        )
        .into_response();
    }
    let taken = s
        .node
        .inner
        .store
        .skills(false)
        .unwrap_or_default()
        .into_iter()
        .any(|t| t.name == name && t.id != id);
    if taken {
        return err(
            StatusCode::CONFLICT,
            format!("a skill named {name} already exists"),
        )
        .into_response();
    }
    let t = aspen_node::store::Template {
        id,
        name,
        spec: json!({ "description": b.description.trim(), "body": b.body, "scopes": b.scopes }),
        updated_at: s.node.inner.store.hlc_now(),
        deleted: false,
    };
    match s.node.inner.store.upsert_skill(&t) {
        Ok(changed) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            aspen_node::skilllib::refresh_live(&s.node.inner);
            Json(json!({ "ok": true, "changed": changed, "skill": aspen_node::skilllib::row_json(&t) }))
                .into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn delete_library_skill(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    let Some(mut t) = s
        .node
        .inner
        .store
        .skills(false)
        .unwrap_or_default()
        .into_iter()
        .find(|t| t.id == id)
    else {
        return err(StatusCode::NOT_FOUND, "no such skill").into_response();
    };
    t.deleted = true;
    t.updated_at = s.node.inner.store.hlc_now();
    match s.node.inner.store.upsert_skill(&t) {
        Ok(_) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            aspen_node::skilllib::refresh_live(&s.node.inner);
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn delete_template(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    match s.node.inner.store.delete_template(&id) {
        Ok(()) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize, Default)]
struct TemplateSpawnBody {
    /// Start it on this node (default: here).
    node: Option<String>,
    name: Option<String>,
    repo: Option<String>,
    charter: Option<String>,
    model: Option<String>,
    extra_args: Option<String>,
    skip_permissions: Option<bool>,
    title: Option<String>,
    /// A project template's role to start (PROPOSALS-2026-11-A §5).
    role: Option<u64>,
    /// The starter prompt (overrides the template's) and the project to
    /// join (PROPOSALS-2026-11-B).
    prompt: Option<String>,
    project: Option<String>,
    effort: Option<String>,
    #[serde(default)]
    acknowledge_trust: bool,
}

/// Start a session from a template, here or on a peer. The trust gate
/// applies as for any spawn (428 with the autorun surface).
async fn post_template_spawn(
    State(s): S,
    Path(id): Path<String>,
    body: Option<Json<TemplateSpawnBody>>,
) -> impl IntoResponse {
    let b = body.map(|b| b.0).unwrap_or_default();
    let overrides = json!({
        "name": b.name, "repo": b.repo, "charter": b.charter, "model": b.model,
        "extra_args": b.extra_args, "skip_permissions": b.skip_permissions, "title": b.title,
        "role": b.role, "prompt": b.prompt, "project": b.project, "effort": b.effort,
    });
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        let Some(mesh) = s.node.inner.mesh() else {
            return err(StatusCode::NOT_FOUND, "this node is not in a mesh").into_response();
        };
        return match mesh
            .api_call(
                node,
                "template_spawn",
                "",
                json!({ "id": id, "overrides": overrides }),
                REMOTE_TIMEOUT,
            )
            .await
        {
            Ok(mut v) => {
                if let Some(key) = v.get("name").and_then(|n| n.as_str()).map(str::to_owned) {
                    v["name"] = json!(format!("{key}@{node}"));
                }
                v["node"] = json!(node);
                Json(v).into_response()
            }
            Err(e) => {
                err(StatusCode::BAD_GATEWAY, format!("via node '{node}': {e}")).into_response()
            }
        };
    }
    // Trust gate: resolve the repo the way the node will, then check it.
    let repo_ref = b.repo.clone().or_else(|| {
        let t = s
            .node
            .inner
            .store
            .templates(false)
            .ok()?
            .into_iter()
            .find(|t| t.id == id || t.name == id)?;
        let spec = match b.role {
            Some(i) => t.spec.get("roles")?.get(i as usize)?.clone(),
            None => t.spec,
        };
        spec.get("repo")?.as_str().map(str::to_owned)
    });
    if let Some(r) = repo_ref.as_deref() {
        let path = if std::path::Path::new(r).is_absolute() {
            Some(PathBuf::from(r))
        } else {
            s.node.inner.store.repos().ok().and_then(|rs| {
                rs.iter()
                    .find(|x| x.handle == r)
                    .or_else(|| {
                        rs.iter().find(|x| {
                            x.path
                                .file_name()
                                .map(|n| n.to_string_lossy() == r)
                                .unwrap_or(false)
                        })
                    })
                    .map(|x| x.path.clone())
            })
        };
        if let Some(p) = path {
            let repo_path = aspen_node::node::normalize_repo(&p);
            let (autorun, trusted) = s.node.trust_state(&repo_path);
            if b.acknowledge_trust {
                let _ = s.node.record_trust(&repo_path);
            } else if !trusted && autorun.has_autorun {
                return (
                    StatusCode::PRECONDITION_REQUIRED,
                    Json(json!({
                        "error": "untrusted repo: review what it auto-runs, then retry with acknowledge_trust",
                        "autorun": autorun,
                    })),
                )
                    .into_response();
            }
        }
    }
    match s.node.spawn_from_template(&id, &overrides).await {
        Ok(mut v) => {
            v["node"] = json!(s.node_name);
            Json(v).into_response()
        }
        Err(e) if e.to_string().contains("already running") => {
            err(StatusCode::CONFLICT, format!("{e:#}")).into_response()
        }
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize, Default)]
struct EvacuateBody {
    to: String,
}

/// Evacuate a node (SERVICING.md): every live session there moves to `to`.
async fn post_evacuate(
    State(s): S,
    Path(node): Path<String>,
    Json(b): Json<EvacuateBody>,
) -> impl IntoResponse {
    let by = format!("operator@{}", s.node_name);
    if !is_self_node(&s, &node) {
        return proxy(
            &s,
            &node,
            "node_evacuate",
            "",
            json!({ "to": b.to, "by": by }),
        )
        .await;
    }
    match aspen_node::servicing::evacuate(&s.node.inner, &b.to, &by) {
        Ok(st) => Json(serde_json::to_value(st).unwrap_or_default()).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct PreflightQuery {
    to: String,
}

/// What a move of `name` to `to` would involve, before anything happens:
/// sizes and state from the source, counterpart and readiness from the
/// target, and whether a replica is held on the target.
async fn get_move_preflight(
    State(s): S,
    AgentName(name): AgentName,
    Query(q): Query<PreflightQuery>,
) -> impl IntoResponse {
    let source: Value = match remote_parts(&s, &name) {
        Some((bare, node)) => {
            if let Some(mesh) = s.node.inner.mesh() {
                if !mesh.link_up(&node) {
                    let replica = aspen_node::replicate::find(&s.node.inner, &node, &bare)
                        .map(|r| aspen_node::replicate::replica_json(&r, &self_node_name(&s)));
                    return Json(json!({ "source_up": false, "replica": replica, "blockers": if replica.is_some() { Vec::<String>::new() } else { vec![format!("node {node} is unreachable and no replica is held here")] } })).into_response();
                }
                match mesh
                    .api_call(&node, "session_preflight", &bare, json!({}), LIST_TIMEOUT)
                    .await
                {
                    Ok(v) => v,
                    Err(e) => {
                        return err(StatusCode::BAD_GATEWAY, format!("{e:#}")).into_response()
                    }
                }
            } else {
                return err(StatusCode::NOT_FOUND, "not in a mesh").into_response();
            }
        }
        None => match s.node.session_preflight(&name) {
            Ok(v) => v,
            Err(e) => return err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        },
    };
    let spec = source.get("agent").cloned().unwrap_or(Value::Null);
    let target: Value = if is_self_node(&s, &q.to) {
        let sp: Option<aspen_node::migrate::AgentSpec> = serde_json::from_value(spec.clone()).ok();
        let counterpart = sp
            .as_ref()
            .and_then(|sp| aspen_node::migrate::find_counterpart(&s.node.inner.store, sp));
        json!({
            "counterpart": counterpart.map(|p| p.to_string_lossy().into_owned()),
            "harness": sp
                .as_ref()
                .and_then(|sp| s.node.inner.adapters.get(&sp.harness))
                .and_then(|a| a.version()),
            "state": s.node.inner.servicing.state().name(),
            "accepting": s.node.inner.servicing.accepting_spawns(),
        })
    } else if let Some(mesh) = s.node.inner.mesh() {
        match mesh
            .api_call(
                &q.to,
                "node_preflight_target",
                "",
                json!({ "spec": spec }),
                LIST_TIMEOUT,
            )
            .await
        {
            Ok(v) => v,
            Err(e) => json!({ "error": e.to_string(), "accepting": false }),
        }
    } else {
        Value::Null
    };
    let mut blockers: Vec<String> = Vec::new();
    if target.get("accepting").and_then(|a| a.as_bool()) == Some(false) {
        blockers.push(format!(
            "{} is {}",
            q.to,
            target
                .get("state")
                .and_then(|x| x.as_str())
                .unwrap_or("not accepting sessions")
        ));
    }
    if let Some(e) = target.get("error").and_then(|e| e.as_str()) {
        blockers.push(format!("{}: {e}", q.to));
    }
    let warnings: Vec<String> = {
        let mut w = Vec::new();
        if target
            .get("counterpart")
            .map(|c| c.is_null())
            .unwrap_or(true)
        {
            w.push("no counterpart repo found on the target — give a repo path".into());
        }
        let hs = source.get("harness").and_then(|h| h.as_str());
        let ht = target.get("harness").and_then(|h| h.as_str());
        if let (Some(a), Some(b)) = (hs, ht) {
            if a != b {
                w.push(format!("harness versions differ: {a} here, {b} there"));
            }
        }
        if source.get("dirty").and_then(|d| d.as_u64()).unwrap_or(0) > 0 {
            w.push(format!(
                "{} uncommitted change(s) stay behind unless carried as a patch",
                source["dirty"]
            ));
        }
        if source.get("busy").and_then(|b| b.as_bool()) == Some(true) {
            w.push("the session is mid-turn; the move waits for the boundary".into());
        }
        w
    };
    Json(json!({ "source_up": true, "source": source, "target": target, "blockers": blockers, "warnings": warnings })).into_response()
}

#[derive(Deserialize)]
struct MemoryResolveBody {
    node: Option<String>,
    repo: String,
    rel: String,
    copy: String,
    /// mine | theirs
    choice: String,
}

/// Resolve a memory conflict (MEMORY.md) here or on the node it lives on.
async fn post_memory_resolve(State(s): S, Json(b): Json<MemoryResolveBody>) -> impl IntoResponse {
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(
            &s,
            node,
            "memory_resolve",
            "",
            json!({ "repo": b.repo, "rel": b.rel, "copy": b.copy, "choice": b.choice }),
        )
        .await;
    }
    match aspen_node::memory::resolve(
        &s.node.inner,
        std::path::Path::new(&b.repo),
        &b.rel,
        &b.copy,
        &b.choice,
    ) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

// ----------------------------------------------------------------- adoption

#[derive(Deserialize)]
struct AdoptionBody {
    /// carry | split | ignore | revive
    action: String,
    /// For split: the new agent's bare name.
    name: Option<String>,
    /// The node the adoption belongs to (absent/self = local).
    node: Option<String>,
}

/// All adoptions this node has recorded (answered ones included, newest
/// first) — the mesh-wide open ones ride /api/needs.
async fn get_adoptions(State(s): S) -> impl IntoResponse {
    match s.node.inner.store.adoptions(false) {
        Ok(v) => Json(
            v.iter()
                .map(aspen_node::adoption::adoption_json)
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

/// Answer an adoption: which identity follows the session.
async fn post_adoption(
    State(s): S,
    Path(id): Path<i64>,
    Json(b): Json<AdoptionBody>,
) -> impl IntoResponse {
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(
            &s,
            node,
            "adoption",
            "",
            json!({ "id": id, "action": b.action, "name": b.name }),
        )
        .await;
    }
    match aspen_node::adoption::resolve(&s.node, id, &b.action, b.name.as_deref()).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

/// Run the adoption scan now (the console's "check" and tests).
async fn post_adoptions_scan(State(s): S) -> impl IntoResponse {
    let inner = s.node.inner.clone();
    match tokio::task::spawn_blocking(move || aspen_node::adoption::scan(&inner)).await {
        Ok(Ok(raised)) => Json(json!({ "ok": true, "raised": raised })).into_response(),
        Ok(Err(e)) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")).into_response(),
    }
}

/// Claude Code's SessionStart/SessionEnd hook, relayed by `aspen hook`.
/// Body is the hook's own JSON (session_id, transcript_path, cwd, source /
/// reason, hook_event_name). We only use it as a nudge.
/// The tool bridge (HARNESSES.md §2, `aspen mcp`): a harness that reaches
/// tools only through a stdio MCP server gets the bus tools by proxy. The
/// bridge lists what it forwards, then forwards each call here.
#[derive(Deserialize)]
struct BridgeQuery {
    agent: String,
}

async fn bridge_tools(State(s): S, Query(q): Query<BridgeQuery>) -> impl IntoResponse {
    let tools = aspen_node::tools::build_tools(s.node.inner.clone(), q.agent);
    let list: Vec<Value> = tools
        .list()
        .into_iter()
        .map(|t| json!({ "name": t.name, "description": t.description, "input_schema": t.input_schema }))
        .collect();
    Json(json!({ "tools": list }))
}

#[derive(Deserialize)]
struct BridgeCallBody {
    agent: String,
    tool: String,
    #[serde(default)]
    args: Value,
}

async fn bridge_call(State(s): S, Json(b): Json<BridgeCallBody>) -> impl IntoResponse {
    let agent = fold_self(&s, &b.agent);
    let tools = aspen_node::tools::build_tools(s.node.inner.clone(), agent);
    let args = if b.args.is_null() { json!({}) } else { b.args };
    match tools.call(&b.tool, args) {
        Ok(text) => Json(json!({ "text": text, "is_error": false })),
        Err(text) => Json(json!({ "text": text, "is_error": true })),
    }
}

/// A side copy's own tools (copytools.rs), by the secret it was started with.
fn copy_secret(h: &axum::http::HeaderMap) -> &str {
    h.get("x-aspen-copy")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

async fn copy_tools(State(s): S, h: axum::http::HeaderMap) -> impl IntoResponse {
    match aspen_node::copytools::list(&s.node.inner, copy_secret(&h)) {
        Ok(l) => {
            let l: Vec<Value> = l
                .into_iter()
                .map(|t| json!({ "name": t.name, "description": t.description, "input_schema": t.input_schema }))
                .collect();
            Json(json!({ "tools": l })).into_response()
        }
        Err(e) => err(StatusCode::UNAUTHORIZED, e).into_response(),
    }
}

#[derive(Deserialize)]
struct CopyCallBody {
    tool: String,
    #[serde(default)]
    args: Value,
}

async fn copy_call(
    State(s): S,
    h: axum::http::HeaderMap,
    Json(b): Json<CopyCallBody>,
) -> impl IntoResponse {
    let args = if b.args.is_object() {
        b.args
    } else {
        json!({})
    };
    let r = aspen_node::copytools::call(&s.node.inner, copy_secret(&h), &b.tool, args).await;
    let (text, is_error) = match r {
        Ok(t) => (t, false),
        Err(e) => (e, true),
    };
    Json(json!({ "text": text, "is_error": is_error }))
}

async fn post_hook_session(State(s): S, Json(b): Json<Value>) -> impl IntoResponse {
    let cwd = b
        .get("cwd")
        .and_then(|c| c.as_str())
        .map(std::path::PathBuf::from);
    let _ = s.node.inner.store.record_event(
        "node",
        "hook_session",
        json!({
            "event": b.get("hook_event_name"), "session": b.get("session_id"),
            "cwd": b.get("cwd"), "source": b.get("source"), "reason": b.get("reason"),
        }),
    );
    aspen_node::adoption::on_hook(&s.node.inner, cwd.as_deref());
    Json(json!({ "ok": true }))
}

/// Mark the operator inbox read — locally and on every connected peer.
#[derive(Deserialize, Default)]
struct NeedsReadBody {
    /// Only these message ids (a dismissed card); absent = everything.
    #[serde(default)]
    ids: Vec<i64>,
    /// The node the ids live on; absent = this node (and, with no ids,
    /// every linked peer too).
    #[serde(default)]
    node: Option<String>,
    /// Dismiss the trust-class cards instead (Part 2 §5.3): on `node`, or
    /// on every node when absent.
    #[serde(default)]
    trust: bool,
}

/// POST /api/needs/read {ids?, node?} — mark the operator's mail read:
/// all of it everywhere (no body), or one card (`ids` on `node`).
async fn post_needs_read(State(s): S, body: Option<Json<NeedsReadBody>>) -> impl IntoResponse {
    let Json(b) = body.unwrap_or_default();
    let store = &s.node.inner.store;
    let local = b.node.as_deref().is_none_or(|n| is_self_node(&s, n));
    let viewer = aspen_node::attention::Viewer::current(&s.node.inner);
    if b.trust {
        // Trust cards are the node owner's (Part 2 §5.6).
        if local && viewer.owns_here(&s.node.inner) {
            aspen_node::authz::mark_trust_seen(&s.node.inner);
        }
        if let Some(mesh) = s.node.inner.mesh() {
            let peers: Vec<String> = match &b.node {
                Some(n) if !local => vec![n.clone()],
                Some(_) => vec![],
                None => mesh
                    .up_peers()
                    .into_iter()
                    .filter(|p| !mesh.is_console(p))
                    .collect(),
            };
            let peers: Vec<String> = peers
                .into_iter()
                .filter(|p| viewer.owns_node(&s.node.inner, p))
                .collect();
            for peer in peers {
                let _ = mesh
                    .api_call(
                        &peer,
                        "trust_seen",
                        "",
                        json!({}),
                        std::time::Duration::from_secs(5),
                    )
                    .await;
            }
        }
        return Json(json!({})).into_response();
    }
    if local {
        for r in viewer.recipients(&s.node.inner) {
            if let Ok(rows) = store.pending_for(&r) {
                let ids: Vec<i64> = rows
                    .iter()
                    .map(|m| m.id)
                    .filter(|id| b.ids.is_empty() || b.ids.contains(id))
                    .collect();
                let _ = store.mark_delivered(&ids, "operator-ui", None);
            }
        }
    }
    if let Some(mesh) = s.node.inner.mesh() {
        let peers: Vec<String> = match &b.node {
            Some(n) if !local => vec![n.clone()],
            Some(_) => vec![],
            None => mesh.up_nodes(),
        };
        // All of a person's mail on a node older than T7 would be its
        // owner's: only a card's own ids go to a node the viewer doesn't own.
        let peers: Vec<String> = peers
            .into_iter()
            .filter(|p| !b.ids.is_empty() || viewer.owns_node(&s.node.inner, p))
            .collect();
        for peer in peers {
            let _ = mesh
                .api_call(
                    &peer,
                    "inbox_read",
                    "",
                    json!({ "ids": if b.ids.is_empty() { Value::Null } else { json!(b.ids) }, "for": viewer.to_json() }),
                    std::time::Duration::from_secs(5),
                )
                .await;
        }
    }
    Json(json!({})).into_response()
}

// -------------------------------------------------------- direct messages

/// A name as this node writes it: an agent on `node` gets `@node` when it
/// does not carry one (`main@cyberdeck` there is `main@cyberdeck@node`
/// here); the operator is the operator everywhere.
fn qualify(name: &str, node: &str) -> String {
    if name == "operator" || name.split('@').count() != 2 {
        name.to_owned()
    } else {
        format!("{name}@{node}")
    }
}

/// GET /api/dms — direct conversations from every node (PROPOSALS-2026-11-D
/// §D-4): an agent's messages to the operator live on its own node.
async fn get_dms(State(s): S) -> impl IntoResponse {
    let mut pairs: std::collections::BTreeMap<(String, String), (f64, i64)> = Default::default();
    let mut add = |a: String, b: String, last: f64, n: i64| {
        let k = if a <= b { (a, b) } else { (b, a) };
        let e = pairs.entry(k).or_insert((0.0, 0));
        e.0 = e.0.max(last);
        // A message the operator sent is on both nodes: the larger count
        // is the conversation's.
        e.1 = e.1.max(n);
    };
    for (a, b, last, n) in s.node.inner.store.dm_pairs().unwrap_or_default() {
        add(a, b, last, n);
    }
    let parts = fanout(
        &s,
        "dm_pairs",
        json!({}),
        std::time::Duration::from_secs(5),
        std::time::Duration::from_millis(1500),
    )
    .await;
    for p in &parts {
        for d in p
            .answer
            .as_ref()
            .and_then(|a| a.as_array())
            .into_iter()
            .flatten()
        {
            let (Some(a), Some(b)) = (d["a"].as_str(), d["b"].as_str()) else {
                continue;
            };
            add(
                qualify(a, &p.node),
                qualify(b, &p.node),
                d["last_at"].as_f64().unwrap_or(0.0),
                d["messages"].as_i64().unwrap_or(0),
            );
        }
    }
    let mut rows: Vec<Value> = pairs
        .into_iter()
        .map(|((a, b), (last, n))| json!({ "a": a, "b": b, "last_at": last, "messages": n }))
        .collect();
    rows.sort_by(|x, y| {
        y["last_at"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&x["last_at"].as_f64().unwrap_or(0.0))
    });
    Json(rows).into_response()
}

#[derive(Deserialize)]
struct DmQuery {
    a: String,
    b: String,
    n: Option<i64>,
}

/// GET /api/dm?a&b — one conversation, whole: this node's rows and, for an
/// agent on another node, that node's (merged by uuid, oldest first).
async fn get_dm(State(s): S, Query(mut q): Query<DmQuery>) -> impl IntoResponse {
    q.a = fold_self(&s, &q.a);
    q.b = fold_self(&s, &q.b);
    let n = q.n.unwrap_or(200);
    let mut out: Vec<Value> = s
        .node
        .inner
        .store
        .dm_log(&q.a, &q.b, n)
        .unwrap_or_default()
        .iter()
        .map(message_json)
        .collect();
    let remote = [&q.a, &q.b]
        .into_iter()
        .find_map(|x| remote_parts(&s, x).map(|(bare, node)| (x.clone(), bare, node)));
    if let (Some((full, bare, node)), Some(mesh)) = (remote, s.node.inner.mesh()) {
        let other = if q.a == full { &q.b } else { &q.a };
        if let Ok(v) = mesh
            .api_call(
                &node,
                "dm_log",
                "",
                json!({ "a": bare, "b": other, "n": n }),
                std::time::Duration::from_secs(8),
            )
            .await
        {
            let seen: std::collections::HashSet<String> = out
                .iter()
                .filter_map(|m| m["uuid"].as_str().map(str::to_owned))
                .collect();
            for m in v.as_array().into_iter().flatten() {
                if m["uuid"].as_str().is_some_and(|u| seen.contains(u)) {
                    continue;
                }
                let mut m = m.clone();
                for k in ["sender", "recipient"] {
                    if let Some(x) = m[k].as_str() {
                        m[k] = json!(qualify(x, &node));
                    }
                }
                m["node"] = json!(node);
                out.push(m);
            }
        }
    }
    out.sort_by(|x, y| {
        x["created_at"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&y["created_at"].as_f64().unwrap_or(0.0))
    });
    let skip = out.len().saturating_sub(n.max(0) as usize);
    Json(out.split_off(skip)).into_response()
}

/// Per-recipient receipts for one logical post — watch a routed message land.
async fn get_post_receipts(State(s): S, Path(post): Path<String>) -> impl IntoResponse {
    match s.node.inner.store.post_receipts(&post) {
        Ok(rows) => Json(rows.iter().map(message_json).collect::<Vec<_>>()).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

// ---------------------------------------------------------------- mesh info

/// Mesh legibility: identity, peers with live link state, relay health.
async fn get_mesh(State(s): S) -> impl IntoResponse {
    let data_dir = s.node.inner.data_dir.clone();
    let pending = data_dir
        .as_deref()
        .map(aspen_node::pending::load)
        .unwrap_or_default();
    let Some(mesh) = s.node.inner.mesh() else {
        // Not in a mesh — but the files may say otherwise (enrolled, not
        // joined), and the console can still author the ceremony.
        let files = data_dir.as_deref().map(aspen_node::mesh::MeshFiles::new);
        let identity = files
            .as_ref()
            .and_then(|f| f.load_identity().ok().flatten());
        return Json(json!({
            "in_mesh": false,
            "node": s.node_name,
            "identity": identity.map(|id| json!({
                "node": id.node,
                "fingerprint": aspen_node::federation::fingerprint(&id.ed_public),
                "certified": id.cert.is_some(),
                "enroll_blob": aspen_wire::identity::to_blob("enroll", &id.join_request()).ok(),
            })),
            "pending": pending,
        }))
        .into_response();
    };
    // Before the std guards below: an await while holding them would make
    // this future !Send.
    let hosted_present = s.relay.present().await;
    let hosted_waiting = s.relay.waiting().await;
    let relays: Vec<Value> = {
        let up = mesh.relay_up.lock().unwrap();
        let errs = mesh.relay_errors.lock().unwrap();
        let sessions = mesh.relay_sessions.lock().unwrap();
        mesh.relay_urls()
            .iter()
            .map(|u| {
                // Who else the relay says is there — the first thing to
                // look at when two nodes on one relay don't see each other.
                let present: Vec<String> = sessions
                    .get(u)
                    .map(|s| {
                        let mut v: Vec<String> = s.present.iter().cloned().collect();
                        v.sort();
                        v
                    })
                    .unwrap_or_default();
                json!({
                    "url": u,
                    "connected_at": up.get(u).map(|(t, _)| *t),
                    "last_error": errs.get(u).map(|(e, _)| e.clone()),
                    "last_error_at": errs.get(u).map(|(_, t)| *t),
                    "present": present,
                    "host": sessions.get(u).and_then(|s| s.host.clone()),
                })
            })
            .collect()
    };
    let mailed = mesh.mailed.lock().unwrap().len();
    let discovered: Vec<Value> = {
        let up = mesh.relay_up.lock().unwrap();
        mesh.discovered_relays
            .lock()
            .unwrap()
            .iter()
            .map(|(u, from)| json!({ "url": u, "from": from, "connected_at": up.get(u).map(|(t, _)| *t) }))
            .collect()
    };
    let my_adv = aspen_node::federation::advertised(&s.node.inner);
    let kinds = mesh.link_kind.lock().unwrap().clone();
    let no_node = mesh.no_node.lock().unwrap().clone();
    // Reach memory per peer — computed before `health` is held below
    // (dial_candidates takes that lock itself).
    let candidates: std::collections::HashMap<String, Vec<Value>> = mesh
        .peers()
        .iter()
        .map(|p| {
            let name = p.cert.node.clone();
            let c = mesh.reach_of(&aspen_node::federation::dial_candidates(&mesh, &name));
            (name, c)
        })
        .collect();
    let links = mesh.links.lock().unwrap();
    let remote = mesh.remote.lock().unwrap();
    let health = mesh.health.lock().unwrap();
    // Console peers (RELAY.md §11) are links, not members: listed apart.
    let consoles: Vec<String> = links
        .keys()
        .filter(|k| k.starts_with("console-"))
        .cloned()
        .collect();
    // A console is listed apart (above). By the certificate's kind, with
    // no lock: `links` and `health` are held here.
    let peers: Vec<Value> = mesh
        .peers()
        .iter()
        .filter(|p| p.cert.kind() != "console")
        .map(|p| {
            let name = &p.cert.node;
            let h = health.get(name).cloned().unwrap_or_default();
            json!({
                "node": name,
                // The groups it answers (Proposal 2026-12-L); null: it
                // doesn't say (older than the list, or no roster yet).
                "serves": h.serves,
                "mesh": mesh.mesh_of_peer(name),
                // `you`, `other`, or `service` (an organization's own);
                // null when the certificates don't name people.
                "whose": mesh.whose(&p.cert),
                "url": p.url,
                // Where that node's console probably is: its dial URL minus
                // the federation path (a guess when it listens headless).
                "console_url": p.url.as_deref().and_then(console_url_of),
                "link_up": links.contains_key(name),
                // "direct" or "relay:<url>" while linked.
                "link_kind": kinds.get(name),
                "advertised": h.advertised,
                // Every URL we may dial for this peer, with what we know
                // about each: failures, backoff left, when it last worked.
                "candidates": candidates.get(name.as_str()),
                "agents": remote.get(name).map(|v| v.len()).unwrap_or(0),
                // With no link: the agents its last roster had running
                // under a host. They keep running without a node (H-3);
                // `aspen down --stop-agents` sends a roster without them.
                "no_node": if links.contains_key(name) {
                    Vec::new()
                } else {
                    no_node.get(name).cloned().unwrap_or_default()
                },
                "fingerprint": aspen_node::federation::fingerprint(&p.cert.ed_public),
                "has_root": h.has_root,
                "health": h,
            })
        })
        .collect();
    let (version, sha) = aspen_node::federation::VERSION
        .get()
        .cloned()
        .unwrap_or_default();
    let cert_blob = mesh
        .identity
        .cert
        .as_ref()
        .and_then(|c| aspen_wire::identity::to_blob("cert", c).ok());
    let has_root = data_dir
        .as_deref()
        .map(aspen_node::mesh::MeshFiles::new)
        .and_then(|f| f.load_root().ok().flatten())
        .is_some();
    Json(json!({
        "in_mesh": true,
        "mesh": mesh.mesh_name(),
        // Every mesh this node is in (MESHES.md), the primary first.
        "meshes": mesh.configs().iter().map(|c| json!({
            "mesh": c.mesh,
            "primary": c.mesh == mesh.mesh_name(),
            "policy": mesh.policy_of(&c.mesh),
            "peers": c.peers.iter().map(|p| p.cert.node.clone()).collect::<Vec<_>>(),
            "relays": c.relay_urls(),
            "tls_ca": c.tls_ca.as_ref().map(|ca| json!({ "fingerprint": ca.fingerprint(), "not_after": aspen_node::tls::ca_not_after(&ca.der) })),
            "root_here": c.mesh == mesh.mesh_name() && s.node.inner.data_dir.as_deref().map(aspen_node::mesh::MeshFiles::new).and_then(|f| f.load_root().ok().flatten()).is_some(),
            // A membership made with `aspen login` (proposals 2026-12-K).
            "controller": c.controller.as_ref().map(|ctl| aspen_node::grove::status_json(ctl, mesh.cert_for(&c.mesh).as_ref())),
            // What this machine last told that controller, as sent.
            "report": c.controller.as_ref().and_then(|_| aspen_node::fleet::last_sent(&s.node.inner, &c.mesh)),
            // What its organization's fleet notice asks for and isn't met.
            "fleet": c.controller.as_ref().map(|_| aspen_node::fleet_notice::json_for(&s.node.inner, &c.mesh)),
            // What its owner accepted, and what waits for them.
            "terms": c.controller.as_ref().zip(s.node.inner.data_dir.as_deref()).map(|(ctl, dir)| aspen_node::terms::json_for(dir, &c.mesh, &c.root_public, if ctl.name.is_empty() { &c.mesh } else { &ctl.name })),
        })).collect::<Vec<_>>(),
        "multi_mesh": mesh.is_multi(),
        "consoles": consoles,
        "node": mesh.identity.node,
        "identity": {
            "node": mesh.identity.node,
            "fingerprint": aspen_node::federation::fingerprint(&mesh.identity.ed_public),
            "certified": true,
            "cert_blob": cert_blob,
            "version": version,
            "sha": sha,
            "has_root": has_root,
            "root_key_path": if has_root { data_dir.as_deref().map(|d| d.join("root.key").to_string_lossy().into_owned()) } else { None },
            // What this node tells peers about reaching it; empty = spoke.
            "advertised": my_adv,
        },
        "root_public": aspen_wire::b64::encode(&mesh.root_public()),
        "peers": peers,
        "relay": {
            // First relay, for older readers; `relays` has them all.
            "url": mesh.relay_url(),
            "connected_at": *mesh.relay_connected_at.lock().unwrap(),
            "relays": relays,
            // Relays peers host, learned from their rosters (not configured).
            "discovered": discovered,
            // Bus rows this node has handed to a relay mailbox, awaiting the
            // peer's ack.
            "mailed": mailed,
            // This node's own relay endpoint: who is rendezvousing here and
            // whose mail is waiting here.
            "hosted_path": "/api/federation/relay",
            "hosted_present": hosted_present,
            "hosted_waiting": hosted_waiting,
        },
        "pending": pending,
    }))
    .into_response()
}

/// ws://host:port/api/federation/ws → http://host:port
fn console_url_of(dial: &str) -> Option<String> {
    let (scheme, rest) = dial.split_once("://")?;
    let host = rest.split('/').next()?;
    let http = match scheme {
        "ws" => "http",
        "wss" => "https",
        other => other,
    };
    Some(format!("{http}://{host}"))
}

// ---------------------------------------------------------- mesh ceremony

#[derive(Deserialize)]
struct InspectBody {
    blob: String,
}

/// Read-only: parse an enroll / cert / bundle blob and say what it is and
/// what accepting it would do here, with warnings (duplicate names…).
async fn post_mesh_inspect(State(s): S, Json(b): Json<InspectBody>) -> impl IntoResponse {
    use aspen_node::mesh::JoinBundle;
    use aspen_wire::identity::{self, JoinRequest, NodeCert};
    let blob = b.blob.trim();
    let files = s
        .node
        .inner
        .data_dir
        .as_deref()
        .map(aspen_node::mesh::MeshFiles::new);
    let my_name = files
        .as_ref()
        .and_then(|f| f.load_identity().ok().flatten())
        .map(|id| id.node);
    let peer_names: Vec<String> = files
        .as_ref()
        .and_then(|f| f.verified_peers().ok())
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.cert.node)
        .collect();
    let mut warnings: Vec<String> = Vec::new();
    let dup = |name: &str, warnings: &mut Vec<String>| {
        if my_name.as_deref() == Some(name) {
            warnings.push(format!(
                "'{name}' is THIS node's name — re-enroll the other node with a distinct name"
            ));
        } else if peer_names.iter().any(|p| p == name) {
            warnings.push(format!("a peer named '{name}' already exists in this mesh"));
        }
    };
    if let Ok(req) = identity::from_blob::<JoinRequest>("enroll", blob) {
        dup(&req.node, &mut warnings);
        return Json(json!({
            "kind": "enroll", "node": req.node,
            "fingerprint": aspen_node::federation::fingerprint(&req.ed_public),
            "warnings": warnings,
            "next": "certify here (needs the root key on this node)",
        }))
        .into_response();
    }
    if let Ok(bun) = identity::from_blob::<JoinBundle>("bundle", blob) {
        return Json(json!({
            "kind": "bundle", "node": bun.cert.node, "mesh": bun.cert.mesh,
            "fingerprint": aspen_node::federation::fingerprint(&bun.cert.ed_public),
            "certifier": bun.certifier.node,
            "certifier_fingerprint": aspen_node::federation::fingerprint(&bun.certifier.ed_public),
            "certifier_url": bun.certifier_url, "relay": bun.relay,
            "warnings": warnings,
            "next": "join here (installs this node's cert and registers the certifier as a peer)",
        }))
        .into_response();
    }
    if let Ok(cert) = identity::from_blob::<NodeCert>("cert", blob) {
        dup(&cert.node, &mut warnings);
        return Json(json!({
            "kind": "cert", "node": cert.node, "mesh": cert.mesh,
            "fingerprint": aspen_node::federation::fingerprint(&cert.ed_public),
            "warnings": warnings,
            "next": "peers-add here (registers this node as a peer, optionally with a dial URL)",
        }))
        .into_response();
    }
    err(
        StatusCode::BAD_REQUEST,
        "not an aspen enroll/cert/bundle blob",
    )
    .into_response()
}

#[derive(Deserialize)]
struct ProposeBody {
    kind: String,
    #[serde(default)]
    args: Value,
}

/// Queue a mesh change for `aspen mesh apply`. The daemon never executes
/// these — see pending.rs.
async fn post_mesh_pending(State(s): S, Json(b): Json<ProposeBody>) -> impl IntoResponse {
    if ![
        "enroll",
        "certify",
        "join",
        "peers_add",
        "relay",
        "init",
        "peers_remove",
        "leave",
    ]
    .contains(&b.kind.as_str())
    {
        return err(
            StatusCode::BAD_REQUEST,
            "kind must be enroll|certify|join|peers_add|relay|init|peers_remove|leave",
        )
        .into_response();
    }
    let Some(dir) = s.node.inner.data_dir.as_deref() else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "node has no data dir").into_response();
    };
    match aspen_node::pending::propose(dir, &b.kind, b.args, "console") {
        Ok(p) => {
            Json(json!({ "ok": true, "proposal": p, "apply": "aspen mesh apply" })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn get_mesh_pending(State(s): S) -> impl IntoResponse {
    let q = s
        .node
        .inner
        .data_dir
        .as_deref()
        .map(aspen_node::pending::load)
        .unwrap_or_default();
    Json(q)
}

async fn delete_mesh_pending(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    let Some(dir) = s.node.inner.data_dir.as_deref() else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "node has no data dir").into_response();
    };
    if id == "outcomes" {
        let _ = aspen_node::pending::clear_outcomes(dir);
        return Json(json!({ "ok": true })).into_response();
    }
    match aspen_node::pending::withdraw(dir, &id) {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => err(StatusCode::NOT_FOUND, "no such proposal").into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

// -------------------------------------------------------------- trust gate// -------------------------------------------------------------- trust gate

async fn post_repo_trust(State(s): S, Json(b): Json<RepoPathBody>) -> impl IntoResponse {
    let path = aspen_node::node::normalize_repo(std::path::Path::new(&b.path));
    match s.node.record_trust(&path) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn post_repo_untrust(State(s): S, Json(b): Json<RepoPathBody>) -> impl IntoResponse {
    let path = aspen_node::node::normalize_repo(std::path::Path::new(&b.path));
    match s.node.revoke_trust(&path) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

// ------------------------------------------------------------------- channels

/// Every channel the operator can address: the auto per-repo channels
/// (derived from where agents live) and custom channels (explicit
/// membership, may span repos/nodes). Auto and custom are distinguished so
/// the UI can present them differently.
/// The machines under this node and its peers: each node's samples of
/// CPU, load, memory and its busiest programs, oldest first, for the last
/// 15 minutes (hoststats.rs). A peer on an older version sends none.
async fn get_mesh_hosts(State(s): S) -> impl IntoResponse {
    let inner = &s.node.inner;
    let me = inner.node_name();
    let mut all = inner.host.all();
    // Model sign-ins, from the roster (PROPOSALS-2026-12-I §I2).
    let mut signins = inner.signin.all(&me);
    let mut runtimes = aspen_node::runtimes::all(inner);
    let mut nodes: Vec<Value> = Vec::new();
    let mut push = |name: String,
                    own: bool,
                    link_up: Option<bool>,
                    version: Option<String>,
                    serves: Option<Vec<String>>,
                    all: &mut std::collections::HashMap<
        String,
        Vec<aspen_node::hoststats::HostSample>,
    >| {
        let samples = all.remove(&name).unwrap_or_default();
        let signin = aspen_node::signin::view(
            signins.remove(&name).unwrap_or_default(),
            aspen_node::signin::may_see_account(inner, &name),
        );
        // Missing for a node that doesn't report them (before v0.75.0).
        let runtimes = runtimes.remove(&name);
        nodes.push(json!({ "node": name, "self": own, "link_up": link_up, "version": version, "serves": serves, "samples": samples, "signin": signin, "runtimes": runtimes }));
    };
    let (version, _) = aspen_node::federation::VERSION
        .get()
        .cloned()
        .unwrap_or_default();
    let mine: Vec<String> = aspen_node::federation::my_serves(inner)
        .into_iter()
        .map(str::to_owned)
        .collect();
    push(me.clone(), true, None, Some(version), Some(mine), &mut all);
    if let Some(mesh) = inner.mesh() {
        // Every machine, not only those answering a group: this lists
        // them. A console is not a machine of the mesh.
        let peers: Vec<String> = mesh
            .peers()
            .iter()
            .filter(|p| p.cert.kind() != "console")
            .map(|p| p.cert.node.clone())
            .filter(|n| *n != me)
            .collect();
        let up: std::collections::HashSet<String> =
            mesh.links.lock().unwrap().keys().cloned().collect();
        type Seen = (Option<String>, Option<Vec<String>>);
        let seen: std::collections::HashMap<String, Seen> = {
            let h = mesh.health.lock().unwrap();
            peers
                .iter()
                .map(|p| {
                    let x = h.get(p);
                    (
                        p.clone(),
                        (
                            x.and_then(|x| x.version.clone()),
                            x.and_then(|x| x.serves.clone()),
                        ),
                    )
                })
                .collect()
        };
        for p in peers {
            let (v, sv) = seen.get(&p).cloned().unwrap_or_default();
            let l = up.contains(&p);
            push(p, false, Some(l), v, sv, &mut all);
        }
    }
    Json(
        json!({ "node": me, "every_secs": aspen_node::hoststats::SAMPLE_SECS, "nodes": nodes, "runtimes": aspen_node::runtimes::overview(inner) }),
    )
}

async fn get_channels(State(s): S) -> impl IntoResponse {
    let mut out: Vec<Value> = Vec::new();
    // Each channel's last message (Flow folds the quiet ones).
    let last = s.node.inner.store.channel_last_at().unwrap_or_default();
    let last_at = |name: &str| last.get(&format!("#{name}")).copied();

    // Auto repo channels: group agents by their channel.
    let agents = s.node.inner.store.agents().unwrap_or_default();
    let mut by_channel: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for a in &agents {
        by_channel
            .entry(a.channel.clone())
            .or_default()
            .push(a.name.clone());
    }
    // Remote roster contributes auto members too.
    if let Some(mesh) = s.node.inner.mesh() {
        for ras in mesh.remote.lock().unwrap().values() {
            for ra in ras {
                by_channel
                    .entry(ra.channel.clone())
                    .or_default()
                    .push(ra.name.clone());
            }
        }
    }
    for (name, members) in by_channel {
        out.push(json!({
            "name": name, "kind": "repo", "topic": Value::Null,
            "members": members, "member_count": null, "last_at": last_at(&name),
        }));
    }

    // Custom channels.
    if let Ok(chans) = s.node.inner.store.channels() {
        for (name, topic, count) in chans {
            let members = s
                .node
                .inner
                .store
                .custom_channel_members(&name)
                .unwrap_or_default();
            out.push(json!({
                "last_at": last_at(&name),
                "name": name, "kind": "custom", "topic": topic,
                "members": members, "member_count": count,
            }));
        }
    }
    Json(out).into_response()
}

#[derive(Deserialize)]
struct ChannelCreate {
    name: String,
    topic: Option<String>,
    #[serde(default)]
    members: Vec<String>,
}

async fn post_channel(State(s): S, Json(b): Json<ChannelCreate>) -> impl IntoResponse {
    let name = b.name.trim().trim_start_matches('#').to_owned();
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return err(StatusCode::BAD_REQUEST, "channel names are [A-Za-z0-9_-]+").into_response();
    }
    let store = &s.node.inner.store;
    if let Err(e) = store.create_channel(&name, b.topic.as_deref()) {
        return err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
    }
    for m in &b.members {
        let m = aspen_node::tools::canonical_member(m);
        let _ = store.add_channel_member(&name, &m);
    }
    Json(json!({ "ok": true, "name": name })).into_response()
}

async fn delete_channel_route(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    match s
        .node
        .inner
        .store
        .delete_channel(name.trim_start_matches('#'))
    {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct MemberBody {
    member: String,
}

async fn post_channel_member(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<MemberBody>,
) -> impl IntoResponse {
    let name = name.trim_start_matches('#');
    let store = &s.node.inner.store;
    let _ = store.create_channel(name, None); // ensure it exists
    match store.add_channel_member(name, &aspen_node::tools::canonical_member(&b.member)) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn remove_channel_member_route(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<MemberBody>,
) -> impl IntoResponse {
    match s.node.inner.store.remove_channel_member(
        name.trim_start_matches('#'),
        &aspen_node::tools::canonical_member(&b.member),
    ) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn get_channel_log(
    State(s): S,
    AgentName(name): AgentName,
    Query(q): Query<LogQuery>,
) -> impl IntoResponse {
    let display = format!("#{}", name.trim_start_matches('#'));
    match s.node.inner.store.channel_log(&display, q.n.unwrap_or(100)) {
        Ok(posts) => Json(
            posts
                .iter()
                .map(|p| {
                    json!({
                        "post": p.post, "sender": p.sender, "urgency": p.urgency,
                        "body": p.body, "thread": p.thread, "record": p.record_ref,
                        "created_at": p.created_at, "recipients": p.recipients,
                        "delivered": p.delivered, "ingested": p.ingested,
                    })
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

// ------------------------------------------------------------------- activity

/// A mesh-wide snapshot for the home/command surface: every session with its
/// live turn-state and pending count (local + remote), plus the recent trail
/// tail. Presence is DERIVED from turn-state, so it can't lie.
async fn get_activity(State(s): S) -> impl IntoResponse {
    let mut sessions: Vec<Value> = Vec::new();
    let node_name = s
        .node
        .inner
        .mesh()
        .map(|m| m.identity.node.clone())
        .unwrap_or_else(|| s.node_name.clone());
    for a in s.node.inner.store.agents().unwrap_or_default() {
        let live = s.node.inner.live(&a.name);
        let (busy_since, last_tool) = live
            .as_ref()
            .map(|m| m.presence_detail())
            .unwrap_or((None, None));
        sessions.push(json!({
            "name": a.name, "node": node_name, "channel": a.channel,
            "repo": a.repo.to_string_lossy(),
            "title": a.title,
            "live": live.is_some(),
            "turn_state": live.as_ref().map(|m| match m.turn_state() {
                TurnState::Idle => "idle", TurnState::Busy => "busy" }),
            "busy_since": busy_since,
            "last_tool": last_tool,
            "pending": s.node.inner.store.pending_count(&a.name).unwrap_or(0),
            "remote": false,
        }));
    }
    if let Some(mesh) = s.node.inner.mesh() {
        for (node, ras) in mesh.remote_snapshot() {
            let node = &node;
            let reachable = mesh.link_up(node);
            for ra in ras {
                sessions.push(json!({
                    "name": format!("{}@{}", ra.name, node), "node": node,
                    "channel": ra.channel, "repo": Value::Null,
                    "live": ra.live && reachable,
                    "turn_state": if reachable { json!(ra.turn_state) } else { Value::Null },
                    "pending": s.node.inner.store.pending_count(&format!("{}@{}", ra.name, node)).unwrap_or(0),
                    "remote": true,
                    "harness": ra.harness,
                }));
            }
        }
    }
    let recent = s.node.inner.store.log(200).unwrap_or_default();
    let trail: Vec<Value> = recent
        .iter()
        .rev()
        .take(40)
        .rev()
        .map(message_json)
        .collect();

    // Waiting-on heuristic: an IDLE agent whose most recent outbound direct
    // message has seen no reply is *likely waiting* on that counterpart.
    // Honest labeling ("likely") — this is inference from the trail, not a
    // protocol fact.
    let mut waiting: Vec<Value> = Vec::new();
    for sv in &sessions {
        if sv["live"] != json!(true) || sv["turn_state"] != json!("idle") {
            continue;
        }
        let name = sv["name"].as_str().unwrap_or_default();
        let last_out = recent
            .iter()
            .rev()
            .find(|m| m.sender == name && !m.to_display.starts_with('#'));
        if let Some(out) = last_out {
            let replied = recent.iter().any(|m| {
                m.id > out.id
                    && (m.sender == out.recipient
                        || m.sender == format!("{}@{}", out.recipient, node_name))
                    && (m.recipient == name || m.recipient.starts_with(&format!("{name}@")))
            });
            if !replied {
                let snippet: String = out.body.chars().take(90).collect();
                waiting.push(json!({
                    "agent": name,
                    "on": out.recipient,
                    "since": out.created_at,
                    "snippet": snippet,
                }));
            }
        }
    }

    let inbox = s.node.inner.store.pending_count("operator").unwrap_or(0);
    Json(json!({ "sessions": sessions, "trail": trail, "inbox": inbox, "waiting": waiting }))
        .into_response()
}

// ---------------------------------------------------------------------- repos

// ----------------------------------------------------------------- search
// (PROPOSALS-2026-09-C.md §2): text search over every session this node
// holds — registered repos, both harnesses, replicas — and every up peer's.

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    limit: Option<usize>,
    /// Repo handle or path (this node's repos only; reads the files).
    repo: Option<String>,
    project: Option<String>,
    agent: Option<String>,
    /// Kinds, comma-separated.
    kind: Option<String>,
    since: Option<f64>,
    until: Option<f64>,
    /// Include peers (default true).
    mesh: Option<bool>,
    /// Answer at once with a job the console polls as nodes answer
    /// (`GET /api/search/job/{id}`), not the whole answer at the end.
    stream: Option<bool>,
}

/// GET /api/search?q=&project=&agent=&kind=&since=&until=&limit= — ranked
/// search over what every node holds (PROPOSALS-2026-12-I §I1): transcript
/// items, project files, Briefs, decisions, notes, work items and
/// messages. `results` is every kind by rank; `sessions` groups the
/// transcript hits as before.
async fn get_search(State(s): S, Query(q): Query<SearchQuery>) -> impl IntoResponse {
    // Spelled out: serde's flatten reads numbers in a query as strings.
    let p = aspen_node::search::Params {
        q: q.q.trim().to_owned(),
        limit: q.limit,
        repo: q.repo,
        project: q.project,
        agent: q.agent,
        kind: q.kind,
        since: q.since,
        until: q.until,
    };
    if p.q.chars().count() < 2 {
        return err(
            StatusCode::BAD_REQUEST,
            anyhow::anyhow!("the query needs at least two characters"),
        )
        .into_response();
    }
    let started = std::time::Instant::now();
    let needle = p.q.clone();
    if q.stream == Some(true) {
        let mut v = aspen_node::search::search_start(&s.node.inner, p, q.mesh.unwrap_or(true));
        v["q"] = json!(needle);
        v["self"] = json!(self_node_name(&s));
        return Json(v).into_response();
    }
    let mut v = aspen_node::search::search_mesh(&s.node.inner, p, q.mesh.unwrap_or(true)).await;
    v["q"] = json!(needle);
    v["self"] = json!(self_node_name(&s));
    v["took_ms"] = json!(started.elapsed().as_millis() as u64);
    Json(v).into_response()
}

/// GET /api/search/job/{id} — a streamed search's answer so far: the
/// merged results, `pending` (nodes not yet answered), and `done`.
async fn get_search_job(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    match aspen_node::search::search_poll(&id) {
        Some(mut v) => {
            v["self"] = json!(self_node_name(&s));
            Json(v).into_response()
        }
        None => err(
            StatusCode::NOT_FOUND,
            anyhow::anyhow!("no search {id}; it may have ended"),
        )
        .into_response(),
    }
}

/// DELETE /api/search/job/{id} — stop waiting on the nodes that haven't
/// answered; the answer so far, marked done.
async fn delete_search_job(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    match aspen_node::search::search_cancel(&id) {
        Some(mut v) => {
            v["self"] = json!(self_node_name(&s));
            Json(v).into_response()
        }
        None => err(
            StatusCode::NOT_FOUND,
            anyhow::anyhow!("no search {id}; it may have ended"),
        )
        .into_response(),
    }
}

// ---------------------------------------------------------------- history

#[derive(Deserialize)]
struct HistoryQuery {
    /// Window, epoch seconds. Defaults: the last 24h.
    from: Option<f64>,
    to: Option<f64>,
    agent: Option<String>,
    n: Option<i64>,
    /// Include peers' events (default true).
    mesh: Option<bool>,
}

/// The fleet's timeline: events (asks, turns, tools, prompts, exits,
/// spawns/branches) plus bus messages in a window, this node and every
/// reachable peer, each item tagged with its node.
async fn get_history(State(s): S, Query(q): Query<HistoryQuery>) -> impl IntoResponse {
    let now = aspen_node::store::now_epoch();
    let to = q.to.unwrap_or(now);
    let from = q.from.unwrap_or(to - 86400.0);
    let n = q.n.unwrap_or(2000).clamp(1, 20000);
    let me = self_node_name(&s);
    let accounts = aspen_node::signin::may_see_account(&s.node.inner, &me);
    let mut events: Vec<Value> = s
        .node
        .inner
        .store
        .events(from, to, q.agent.as_deref(), n)
        .unwrap_or_default()
        .into_iter()
        .map(|mut e| {
            if !accounts {
                aspen_node::signin::event_without_account(&e.kind, &mut e.detail);
            }
            json!({ "id": e.id, "ts": e.ts, "agent": e.agent, "kind": e.kind, "detail": e.detail, "node": me })
        })
        .collect();
    let mut messages: Vec<Value> = s
        .node
        .inner
        .store
        .messages_between(from, to, n)
        .unwrap_or_default()
        .iter()
        .filter(|m| {
            q.agent
                .as_deref()
                .is_none_or(|a| m.sender == a || m.recipient == a)
        })
        .map(|m| {
            let mut v = message_json(m);
            v["node"] = json!(me);
            v
        })
        .collect();

    if q.mesh.unwrap_or(true) {
        if let Some(mesh) = s.node.inner.mesh() {
            let calls = mesh
                .peers_serving("sessions")
                .into_iter()
                .filter(|p| mesh.link_up(&p.cert.node))
                .map(|peer| {
                    let mesh = mesh.clone();
                    let agent = q.agent.clone();
                    async move {
                        let name = peer.cert.node.clone();
                        let r = mesh
                            .api_call(
                                &name,
                                "history",
                                "",
                                json!({ "from": from, "to": to, "agent": agent, "n": n }),
                                LIST_TIMEOUT,
                            )
                            .await
                            .ok();
                        (name, r)
                    }
                });
            for (name, r) in futures_util::future::join_all(calls).await {
                let Some(v) = r else { continue };
                for e in v
                    .get("events")
                    .and_then(|e| e.as_array())
                    .cloned()
                    .unwrap_or_default()
                {
                    let mut e = e;
                    e["node"] = json!(name);
                    // Remote agents are addressed here as key@node.
                    if let Some(a) = e.get("agent").and_then(|a| a.as_str()) {
                        e["agent"] = json!(format!("{a}@{name}"));
                    }
                    events.push(e);
                }
                for m in v
                    .get("messages")
                    .and_then(|m| m.as_array())
                    .cloned()
                    .unwrap_or_default()
                {
                    let mut m = m;
                    m["node"] = json!(name);
                    messages.push(m);
                }
            }
        }
    }
    events.sort_by(|a, b| {
        a["ts"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&b["ts"].as_f64().unwrap_or(0.0))
    });
    messages.sort_by(|a, b| {
        a["created_at"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&b["created_at"].as_f64().unwrap_or(0.0))
    });
    Json(json!({ "from": from, "to": to, "self": me, "events": events, "messages": messages }))
        .into_response()
}

// ------------------------------------------------------------------ links

#[derive(Deserialize)]
struct LinkBody {
    /// Endpoints: `agent:name@repo[@node]`, `repo:handle[@node]`,
    /// `node:name`, `operator` (bare `@x`/`#x` accepted).
    from: String,
    to: String,
    #[serde(default)]
    two_way: bool,
    purpose: Option<String>,
    urgency: Option<String>,
}

fn endpoint_node(s: &AppState, e: &aspen_node::topology::Endpoint) -> Option<String> {
    use aspen_node::topology::Endpoint;
    let n = match e {
        Endpoint::Agent { node, .. } | Endpoint::Repo { node, .. } => node.clone(),
        Endpoint::Node(n) => Some(n.clone()),
        Endpoint::Operator => None,
    };
    n.filter(|n| !is_self_node(s, n))
}

/// Declare a link. Stored here, and mirrored to any peer node an endpoint
/// lives on, so agents on both ends are told about it.
async fn post_link(State(s): S, Json(b): Json<LinkBody>) -> impl IntoResponse {
    use aspen_node::topology::Endpoint;
    let (from, to) = match (Endpoint::parse(&b.from), Endpoint::parse(&b.to)) {
        (Ok(f), Ok(t)) => (f, t),
        (Err(e), _) | (_, Err(e)) => return err(StatusCode::BAD_REQUEST, e).into_response(),
    };
    if from == to {
        return err(
            StatusCode::BAD_REQUEST,
            "a link needs two different endpoints",
        )
        .into_response();
    }
    if let Some(u) = b.urgency.as_deref() {
        if !["gating", "normal", "notice"].contains(&u) {
            return err(
                StatusCode::BAD_REQUEST,
                "urgency must be gating|normal|notice",
            )
            .into_response();
        }
    }
    let (src, dst) = (from.to_string(), to.to_string());
    let id = match s.node.inner.store.add_link(
        &src,
        &dst,
        b.two_way,
        b.purpose.as_deref(),
        b.urgency.as_deref(),
    ) {
        Ok(id) => id,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };
    // Mirror to peers that host an endpoint.
    let mut peers: Vec<String> = [endpoint_node(&s, &from), endpoint_node(&s, &to)]
        .into_iter()
        .flatten()
        .collect();
    peers.dedup();
    if let Some(mesh) = s.node.inner.mesh() {
        for peer in peers {
            let _ = mesh
                .api_call(
                    &peer,
                    "link_add",
                    "",
                    json!({ "src": src, "dst": dst, "two_way": b.two_way, "purpose": b.purpose, "urgency": b.urgency }),
                    REMOTE_TIMEOUT,
                )
                .await;
        }
    }
    Json(json!({ "ok": true, "id": id })).into_response()
}

async fn get_links(State(s): S) -> impl IntoResponse {
    match s.node.inner.store.links() {
        Ok(ls) => Json(ls).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn delete_link(State(s): S, Path(id): Path<i64>) -> impl IntoResponse {
    use aspen_node::topology::Endpoint;
    let Some(link) = s
        .node
        .inner
        .store
        .links()
        .unwrap_or_default()
        .into_iter()
        .find(|l| l.id == id)
    else {
        return err(StatusCode::NOT_FOUND, "no such link").into_response();
    };
    let _ = s.node.inner.store.delete_link(id);
    let ends = [
        Endpoint::parse(&link.src).ok(),
        Endpoint::parse(&link.dst).ok(),
    ];
    let mut peers: Vec<String> = ends
        .iter()
        .flatten()
        .filter_map(|e| endpoint_node(&s, e))
        .collect();
    peers.dedup();
    if let Some(mesh) = s.node.inner.mesh() {
        for peer in peers {
            let _ = mesh
                .api_call(
                    &peer,
                    "link_del",
                    "",
                    json!({ "src": link.src, "dst": link.dst }),
                    REMOTE_TIMEOUT,
                )
                .await;
        }
    }
    Json(json!({ "ok": true })).into_response()
}

/// Apply mesh files to the running daemon (join live, pick up peers/relay).
/// The mesh CLI calls this after every mutation so no restart is needed.
/// The nodes of the primary mesh that don't run Part 2, with why: their
/// last roster lacked `certs_v2`, or none came since this node started.
fn nodes_without_part2(s: &AppState) -> Vec<String> {
    nodes_behind(s, |h| h.certs_v2 == Some(true))
}

/// The nodes of the primary mesh that don't sync project by project yet
/// (Proposal J, `sync: 2`). Such a node serves any project file's blob to
/// any peer that names its sha, so people wait for every node.
fn nodes_without_sync2(s: &AppState) -> Vec<String> {
    nodes_behind(s, |h| h.sync2 == Some(true))
}

/// The primary mesh's nodes whose last roster fails `ok`, each with the
/// version it runs, or not seen since this node started.
fn nodes_behind(
    s: &AppState,
    ok: impl Fn(&aspen_node::federation::PeerHealth) -> bool,
) -> Vec<String> {
    let Some(mesh) = s.node.inner.mesh() else {
        return Vec::new();
    };
    let primary = mesh.mesh_name();
    let peers: Vec<String> = mesh
        .config
        .read()
        .unwrap()
        .peers
        .iter()
        .filter(|p| p.cert.mesh == primary && p.cert.kind() == "node")
        .map(|p| p.cert.node.clone())
        .collect();
    let h = mesh.health.lock().unwrap();
    peers
        .into_iter()
        .filter_map(|n| match h.get(&n) {
            Some(x) if ok(x) => None,
            Some(x) if x.last_roster.is_some() => Some(format!(
                "{n} (runs {})",
                x.version.as_deref().unwrap_or("an older version")
            )),
            _ => Some(format!("{n} (not seen since this node started)")),
        })
        .collect()
}

/// GET /api/mesh/people — the directory (PROPOSALS-2026-12-I Part 2 §5.1),
/// and on the root node the consoles it has certified, each with whether
/// it is linked and when it last was.
async fn get_mesh_people(State(s): S) -> impl IntoResponse {
    let inner = &s.node.inner;
    let Some(mesh) = inner.mesh() else {
        return Json(json!({ "upgraded": false, "people": [], "consoles": [] })).into_response();
    };
    let dir = mesh.config.read().unwrap().directory();
    let root_here = inner
        .data_dir
        .as_deref()
        .map(aspen_node::mesh::MeshFiles::new)
        .and_then(|f| f.load_root().ok().flatten())
        .is_some();
    // Consoles are the owner's to see (another person sees only people
    // and roles).
    let owner_asks = aspen_node::caller::current().is_none_or(|c| c.owner);
    let consoles: Vec<Value> = if root_here && owner_asks {
        let dd = inner.data_dir.as_deref().unwrap();
        let reg = aspen_node::people::load(dd);
        let up = mesh.up_peers();
        let h = mesh.health.lock().unwrap();
        aspen_node::people::consoles(dd)
            .into_iter()
            .map(|c| {
                json!({
                    "name": c.name,
                    "person": c.person,
                    "person_name": reg.person(&c.person).map(|p| p.name.clone()),
                    "serial": c.serial,
                    "not_after": c.not_after,
                    "revoked": c.revoked_at.is_some(),
                    "linked": up.contains(&c.name),
                    "last_up": h.get(&c.name).and_then(|x| x.last_up),
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    let notice = mesh.config.read().unwrap().notice();
    Json(json!({
        "upgraded": dir.is_some(),
        "root_here": root_here,
        "people": dir.map(|d| d.people).unwrap_or_default(),
        "projects": aspen_node::attention::project_people(inner),
        "consoles": consoles,
        "notice_serial": notice.as_ref().map(|n| n.serial),
        "min_cert": notice.map(|n| n.min_cert).unwrap_or(1),
        "my_cert_version": mesh.my_cert().map(|c| c.version()),
        "without_part2": nodes_without_part2(&s),
        "without_sync2": nodes_without_sync2(&s),
    }))
    .into_response()
}

/// Each project's role list, for the console and `aspen roles show`
/// (Part 2 §5.3): one project's (by id or name), or every one with a list.
fn roles_json(s: &AppState, project: Option<&str>) -> Value {
    let inner = &s.node.inner;
    let Some(mesh) = inner.mesh() else {
        return json!({ "lists": [] });
    };
    let boards = inner.store.boards(false).unwrap_or_default();
    let name_of = |id: &str| {
        boards
            .iter()
            .find(|b| b.id == id)
            .map(|b| b.name.clone())
            .unwrap_or_default()
    };
    let want: Option<String> = project.map(|p| {
        boards
            .iter()
            .find(|b| b.id == p || b.name.eq_ignore_ascii_case(p))
            .map(|b| b.id.clone())
            .unwrap_or_else(|| p.to_owned())
    });
    let cfg = mesh.config.read().unwrap();
    let names: std::collections::HashMap<String, String> = cfg
        .directory()
        .map(|d| d.people.into_iter().map(|p| (p.id, p.name)).collect())
        .unwrap_or_default();
    let now = aspen_node::mesh::now_secs();
    let day = |t: u64| aspen_node::when::day(t as i64).unwrap_or_default();
    let lists: Vec<Value> = cfg
        .roles
        .keys()
        .filter(|id| want.as_deref().is_none_or(|w| w == id.as_str()))
        .filter(|id| aspen_node::authz::may_read_project(inner, id))
        .filter_map(|id| cfg.role_list(id))
        .map(|l| {
            json!({
                "project": l.project,
                "project_name": name_of(&l.project),
                "serial": l.serial,
                "issued_at": l.issued_at,
                "not_after": l.not_after,
                "until": day(l.not_after),
                "expired": now > l.not_after,
                "expiring": l.not_after.saturating_sub(now) < aspen_wire::identity::ROLES_WARN,
                "roles": l.roles,
                "service": l.service,
                "settings": l.settings,
                "members": l.members.iter().map(|m| json!({
                    "person": m.person,
                    "name": names.get(&m.person).cloned().unwrap_or_else(|| m.name.clone()),
                    "role": m.role,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let owner = cfg
        .directory()
        .and_then(|d| d.people.into_iter().find(|p| p.owner))
        .map(|p| p.name);
    // Every project the caller may read, with or without a list: one with
    // none allows only the owner (§5.3).
    let projects: Vec<Value> = boards
        .iter()
        .filter(|b| b.status.as_ref().and_then(|s| s.as_str()) != Some("archived"))
        .filter(|b| aspen_node::authz::may_read_project(inner, &b.id))
        .map(|b| json!({ "id": b.id, "name": b.name }))
        .collect();
    json!({ "lists": lists, "owner": owner, "projects": projects })
}

#[derive(Deserialize, Default)]
struct RolesQuery {
    project: Option<String>,
}

/// GET /api/mesh/roles?project= — role lists (anyone on the mesh: every
/// node holds them).
async fn get_mesh_roles(State(s): S, Query(q): Query<RolesQuery>) -> impl IntoResponse {
    Json(roles_json(&s, q.project.as_deref())).into_response()
}

/// GET /api/projects/removed — the projects this node was removed from
/// (Proposal J §4.5), newest first. A hidden one carries its copy,
/// read-only: the record, its work items, and its files' paths.
async fn get_removed_projects(State(s): S) -> impl IntoResponse {
    let inner = s.node.inner.clone();
    let out = tokio::task::spawn_blocking(move || {
        let boards = inner.store.boards(true).unwrap_or_default();
        inner
            .store
            .removed_projects()
            .unwrap_or_default()
            .into_iter()
            .map(|r| {
                let mut v = json!(r);
                if r.mode == "hide" {
                    v["record"] = json!(boards.iter().find(|b| b.id == r.id));
                    v["work"] = json!(inner.store.work_items(Some(&r.id)).unwrap_or_default());
                    v["files"] = json!(inner
                        .store
                        .file_entries(Some(&r.id))
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|e| !e.deleted)
                        .map(|e| e.path)
                        .collect::<Vec<_>>());
                }
                v
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    Json(json!({ "projects": out }))
}

/// DELETE /api/projects/removed/{id} — delete a hidden copy: its record,
/// work items, files, and the blobs nothing else uses. It stays listed,
/// as deleted.
async fn delete_removed_project(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    let inner = s.node.inner.clone();
    let r = tokio::task::spawn_blocking(move || -> anyhow::Result<usize> {
        let Some(r) = inner
            .store
            .removed_projects()?
            .into_iter()
            .find(|r| r.id == id)
        else {
            anyhow::bail!("this node wasn't removed from a project {id:?}");
        };
        let shas = inner
            .store
            .remove_project(&r.id, &r.name, &r.mesh, "delete")?;
        Ok(aspen_node::projfiles::drop_unused_blobs(&inner, &shas))
    })
    .await;
    match r {
        Ok(Ok(blobs)) => Json(json!({ "ok": true, "blobs": blobs })).into_response(),
        Ok(Err(e)) => err(StatusCode::NOT_FOUND, e.to_string()).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct RolesSetBody {
    project: String,
    #[serde(default)]
    person: String,
    #[serde(default)]
    role: String,
    /// Name this node the project's home instead (`aspen roles home`).
    #[serde(default)]
    home: Option<String>,
    /// With `home`: stop it being the project's home.
    #[serde(default)]
    off: bool,
}

/// POST /api/mesh/roles `{project, person, role}` — `aspen roles set`, on
/// the root node, from its shell. Signs the project's new role list and
/// spreads it at once.
/// A refusal while a node of the mesh doesn't sync project by project yet
/// (see [`nodes_without_sync2`]), for `what` (such as "people are added").
fn sync2_refusal(s: &AppState, what: &str) -> Option<axum::response::Response> {
    let behind = nodes_without_sync2(s);
    (!behind.is_empty()).then(|| {
        err(
            StatusCode::CONFLICT,
            format!(
                "every node must sync project by project before {what}; update these first: {}",
                behind.join(", ")
            ),
        )
        .into_response()
    })
}

async fn post_mesh_roles(State(s): S, Json(b): Json<RolesSetBody>) -> impl IntoResponse {
    // Giving a role lets another person's node ask for the project's
    // files, which an older node would serve by sha alone.
    if b.home.is_none() && b.role != "none" {
        if let Some(r) = sync2_refusal(&s, "a person gets a role") {
            return r;
        }
    }
    let Some(dd) = s.node.inner.data_dir.clone() else {
        return err(StatusCode::BAD_REQUEST, "no data folder").into_response();
    };
    let boards = s.node.inner.store.boards(false).unwrap_or_default();
    let Some(board) = boards
        .iter()
        .find(|x| x.id == b.project || x.name.eq_ignore_ascii_case(&b.project))
    else {
        return err(
            StatusCode::NOT_FOUND,
            format!("no project {:?} here", b.project),
        )
        .into_response();
    };
    // A role list names its project's mesh, and only that mesh's root signs
    // it (Proposal J §4.1). This node's root is its primary mesh's.
    if let Some(mesh) = s.node.inner.mesh() {
        let pm = aspen_node::boards::mesh_of(&s.node.inner, board);
        // An organization's projects change members and roles in its
        // controller, which signs their lists; no node holds its root.
        if let Some(ctl) = mesh
            .configs()
            .into_iter()
            .find(|c| c.mesh == pm)
            .and_then(|c| c.controller)
        {
            let org = if ctl.name.is_empty() {
                pm.clone()
            } else {
                ctl.name
            };
            return err(
                StatusCode::BAD_REQUEST,
                format!(
                    "Members and roles of {} change in {org}'s controller ({}).",
                    board.name, ctl.url
                ),
            )
            .into_response();
        }
        if pm != mesh.mesh_name() {
            return err(
                StatusCode::BAD_REQUEST,
                format!(
                    "{} is a project of mesh '{pm}'; set its roles on that mesh's root node",
                    board.name
                ),
            )
            .into_response();
        }
    }
    let files = aspen_node::mesh::MeshFiles::new(&dd);
    if let Some(home) = b.home.as_deref() {
        return match aspen_node::people::roles_home(&files, &board.id, &board.name, home, b.off) {
            Ok(list) => {
                let _ = s.node.reload_mesh();
                let said = if b.off {
                    format!("{home} is no longer the home of {}", board.name)
                } else {
                    format!("{home} is the home of {}", board.name)
                };
                Json(json!({ "ok": true, "said": said, "project_name": board.name, "serial": list.serial }))
                    .into_response()
            }
            Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        };
    }
    match aspen_node::people::roles_set(&files, &board.id, &board.name, &b.person, &b.role) {
        Ok(list) => {
            let _ = s.node.reload_mesh();
            let who = aspen_node::people::load(&dd)
                .by_handle(&b.person)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| b.person.clone());
            let said = if b.role == "none" {
                format!("{who} has no role on {}", board.name)
            } else {
                format!("{who} is {} on {}", b.role, board.name)
            };
            let until = aspen_node::when::day(list.not_after as i64).unwrap_or_default();
            Json(json!({ "ok": true, "said": said, "project_name": board.name, "serial": list.serial, "until": until }))
                .into_response()
        }
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct PeopleAddBody {
    name: String,
}

/// POST /api/mesh/people `{name}` — add a person on the root node. Refused
/// while any node of the mesh runs a version without Part 2: such a node
/// would take the person's console for the owner's (§5.4, Mixed versions).
async fn post_mesh_people(State(s): S, Json(b): Json<PeopleAddBody>) -> impl IntoResponse {
    let behind = nodes_without_part2(&s);
    if !behind.is_empty() {
        return err(
            StatusCode::CONFLICT,
            format!(
                "every node must run Part 2 before people are added; update these first: {}",
                behind.join(", ")
            ),
        )
        .into_response();
    }
    if let Some(r) = sync2_refusal(&s, "people are added") {
        return r;
    }
    let Some(dd) = s.node.inner.data_dir.clone() else {
        return err(StatusCode::BAD_REQUEST, "no data folder").into_response();
    };
    let files = aspen_node::mesh::MeshFiles::new(&dd);
    match aspen_node::people::add(&files, &b.name) {
        Ok(p) => {
            let _ = s.node.reload_mesh();
            Json(json!({ "ok": true, "id": p.id, "name": p.name, "handle": p.handle }))
                .into_response()
        }
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

async fn post_mesh_reload(State(s): S) -> impl IntoResponse {
    // A certificate installed by hand (`aspen tls install`) rides the same
    // reload; the loop also re-checks on its next tick.
    if let Some(d) = s.node.inner.data_dir.as_deref() {
        if let Err(e) = aspen_node::tls::reload_resolver(d, &s.node.inner.tls.resolver) {
            tracing::warn!("tls: reload: {e:#}");
        }
        *s.node.inner.tls.next_try.lock().unwrap() = 0.0;
    }
    match s.node.reload_mesh() {
        Ok(summary) => Json(json!({ "ok": true, "summary": summary })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

/// True when `node` names this node (or the mesh isn't set up, so
/// everything is local).
fn is_self_node(s: &AppState, node: &str) -> bool {
    match s.node.inner.mesh() {
        Some(m) => m.identity.node == node,
        None => true,
    }
}

/// The self node's name, or "local" when not in a mesh.
fn self_node_name(s: &AppState) -> String {
    s.node
        .inner
        .mesh()
        .map(|m| m.identity.node.clone())
        .unwrap_or_else(|| "local".into())
}

/// Mesh-wide repo registry, grouped by node: this node plus every peer with
/// a live link. Peers that are down are listed as unreachable with no repos
/// (their content lives on them; a broken link hides it, by design).
async fn get_mesh_repos(State(s): S) -> impl IntoResponse {
    let mut nodes = Vec::new();
    let local: Vec<Value> = s
        .node
        .inner
        .store
        .repos()
        .unwrap_or_default()
        .iter()
        .map(|r| repo_json(&s, r))
        .collect();
    nodes.push(json!({
        "node": self_node_name(&s),
        "self": true,
        "reachable": true,
        "repos": local,
    }));

    if let Some(mesh) = s.node.inner.mesh() {
        // All peers at once, with a listing-appropriate timeout — one slow
        // or wedged peer must not hold the whole Library hostage.
        let calls = mesh.peers_serving("repos").into_iter().map(|peer| {
            let mesh = mesh.clone();
            async move {
                let name = peer.cert.node.clone();
                let reachable = mesh.link_up(&name);
                let repos = if reachable {
                    mesh.api_call(&name, "node_repos", "", json!({}), LIST_TIMEOUT)
                        .await
                        .ok()
                        .and_then(|v| v.as_array().cloned())
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                json!({
                    "node": name,
                    "self": false,
                    "reachable": reachable,
                    "repos": repos,
                })
            }
        });
        nodes.extend(futures_util::future::join_all(calls).await);
    }
    Json(json!({ "nodes": nodes }))
}

fn repo_json(s: &AppState, r: &aspen_node::store::RepoRow) -> Value {
    // How many discovered sessions and how many live agents this repo has.
    let sessions = aspen_node::node::enumerate_all(&s.node.inner, &r.path)
        .iter()
        .filter(|si| si.user_messages > 0)
        .count();
    let live = s
        .node
        .inner
        .store
        .agents()
        .unwrap_or_default()
        .iter()
        .filter(|a| a.repo == r.path && s.node.inner.live(&a.name).is_some())
        .count();
    let (autorun, trusted) = s.node.trust_state(&r.path);
    let multi = s.node.inner.mesh().is_some_and(|m| m.is_multi());
    json!({
        "path": r.path.to_string_lossy(),
        "handle": r.handle,
        "meshes": if multi { Some(s.node.inner.store.exposed_meshes(&r.path).unwrap_or_default()) } else { None },
        "git": aspen_node::gitstate::last(&r.path),
        "skip_permissions": r.skip_permissions,
        "default_harness": s.node.inner.store.repo_default_harness(&r.path),
        "last_used_at": r.last_used_at,
        "sessions": sessions,
        "live_agents": live,
        "trusted": trusted,
        "has_autorun": autorun.has_autorun,
        "worktree": aspen_node::worktree::is_worktree(&r.path),
    })
}

async fn get_repos(State(s): S) -> impl IntoResponse {
    match s.node.inner.store.repos() {
        Ok(rows) => Json(rows.iter().map(|r| repo_json(&s, r)).collect::<Vec<_>>()).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct ExposeBody {
    path: String,
    meshes: Vec<String>,
}

/// Set which meshes a repo is exposed to (MESHES.md §exposure).
async fn post_repo_expose(State(s): S, Json(b): Json<ExposeBody>) -> impl IntoResponse {
    let path = aspen_node::node::normalize_repo(std::path::Path::new(&b.path));
    let known = s
        .node
        .inner
        .mesh()
        .map(|m| m.mesh_names())
        .unwrap_or_default();
    if let Some(bad) = b.meshes.iter().find(|m| !known.contains(m)) {
        return err(
            StatusCode::BAD_REQUEST,
            format!("this node is not in mesh '{bad}'"),
        )
        .into_response();
    }
    match s.node.inner.store.set_exposure(&path, &b.meshes) {
        Ok(()) => {
            aspen_node::federation::broadcast_roster(&s.node.inner);
            Json(json!({ "ok": true, "meshes": b.meshes })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct RepoAddBody {
    path: String,
    skip_permissions: Option<bool>,
    /// Make the folder if it is not there (PROPOSALS-2026-11-B §B-1).
    #[serde(default)]
    create: bool,
    /// `git init` in it.
    #[serde(default)]
    git_init: bool,
    /// Register on this peer instead (the path is one on that node).
    node: Option<String>,
}

async fn post_repo(State(s): S, Json(b): Json<RepoAddBody>) -> impl IntoResponse {
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(
            &s,
            node,
            "node_repo_add",
            "",
            json!({ "path": b.path, "skip_permissions": b.skip_permissions, "create": b.create, "git_init": b.git_init }),
        )
        .await;
    }
    // Register only real directories, stored in the one normalized form
    // every other entry point uses (see aspen_node::node::normalize_repo);
    // a missing one is made first when asked (B-1).
    let path = match aspen_node::transfer::prepare_repo_dir(&b.path, b.create, b.git_init) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    };
    if let Err(e) = s.node.inner.store.add_repo(&path, b.skip_permissions) {
        return err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
    }
    match s.node.inner.store.repo(&path) {
        Ok(Some(r)) => Json(repo_json(&s, &r)).into_response(),
        _ => err(StatusCode::INTERNAL_SERVER_ERROR, "added but not found").into_response(),
    }
}

#[derive(Deserialize)]
struct RepoSkipBody {
    path: String,
    skip_permissions: bool,
    /// Owning node; absent or this node's name = local.
    node: Option<String>,
}

#[derive(Deserialize)]
struct RepoHarnessBody {
    path: String,
    /// `claude` | `codex` | null (clear: the node's default, claude).
    harness: Option<String>,
    node: Option<String>,
}

/// The repo's default harness for new sessions (HARNESSES.md §4).
async fn post_repo_harness(State(s): S, Json(b): Json<RepoHarnessBody>) -> impl IntoResponse {
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(
            &s,
            node,
            "node_repo_harness",
            "",
            json!({ "path": b.path, "harness": b.harness }),
        )
        .await;
    }
    let harness = match b.harness.as_deref().filter(|h| !h.is_empty()) {
        Some(h) => match aspen_core::Harness::parse(h) {
            Some(h) => Some(h),
            None => {
                return err(StatusCode::BAD_REQUEST, format!("unknown harness {h:?}"))
                    .into_response()
            }
        },
        None => None,
    };
    if let Some(h) = harness {
        if !s.node.inner.adapters.contains_key(&h) {
            return err(
                StatusCode::CONFLICT,
                format!("{h} is not available on this node"),
            )
            .into_response();
        }
    }
    let path = aspen_node::node::normalize_repo(std::path::Path::new(&b.path));
    match s.node.inner.store.set_repo_default_harness(&path, harness) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e).into_response(),
    }
}

async fn post_repo_skip(State(s): S, Json(b): Json<RepoSkipBody>) -> impl IntoResponse {
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(
            &s,
            node,
            "node_repo_skip",
            "",
            json!({ "path": b.path, "skip_permissions": b.skip_permissions }),
        )
        .await;
    }
    let path = aspen_node::node::normalize_repo(std::path::Path::new(&b.path));
    match s.node.inner.store.set_repo_skip(&path, b.skip_permissions) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e).into_response(),
    }
}

#[derive(Deserialize)]
struct RepoPathBody {
    path: String,
    /// Owning node; absent or this node's name = local.
    node: Option<String>,
}

async fn post_repo_forget(State(s): S, Json(b): Json<RepoPathBody>) -> impl IntoResponse {
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(&s, node, "node_repo_forget", "", json!({ "path": b.path })).await;
    }
    let path = aspen_node::node::normalize_repo(std::path::Path::new(&b.path));
    match s.node.inner.store.remove_repo(&path) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct WorktreeBody {
    repo: String,
    name: String,
    branch: Option<String>,
    node: Option<String>,
}

/// Make a worktree of a repo for a new agent (F5); answers its folder.
async fn post_worktree_add(State(s): S, Json(b): Json<WorktreeBody>) -> impl IntoResponse {
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(
            &s,
            node,
            "worktree_add",
            "",
            json!({ "repo": b.repo, "name": b.name, "branch": b.branch }),
        )
        .await;
    }
    let n = s.node.clone();
    match tokio::task::spawn_blocking(move || {
        n.worktree_add(std::path::Path::new(&b.repo), &b.name, b.branch.as_deref())
    })
    .await
    {
        Ok(Ok(p)) => Json(json!({ "path": p.to_string_lossy() })).into_response(),
        Ok(Err(e)) => err(StatusCode::BAD_REQUEST, e).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

/// Remove a worktree and forget it; refused while agents run there or it
/// has uncommitted work.
async fn post_worktree_remove(State(s): S, Json(b): Json<RepoPathBody>) -> impl IntoResponse {
    if let Some(node) = b.node.as_deref().filter(|n| !is_self_node(&s, n)) {
        return proxy(&s, node, "worktree_remove", "", json!({ "path": b.path })).await;
    }
    let n = s.node.clone();
    match tokio::task::spawn_blocking(move || n.worktree_remove(std::path::Path::new(&b.path)))
        .await
    {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(e)) => err(StatusCode::CONFLICT, e).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

/// The trust gate's inspection: exactly what this repo would auto-run on
/// spawn (hooks, MCP servers, skills). "Here is everything this repository
/// will run, before it runs" (reference §7.7).
async fn get_autorun(Query(q): Query<RepoQuery>) -> impl IntoResponse {
    Json(aspen_node::trust::inspect(std::path::Path::new(&q.repo))).into_response()
}

async fn get_skills(Query(q): Query<RepoQuery>) -> impl IntoResponse {
    match aspen_node::skills::list(std::path::Path::new(&q.repo)) {
        Ok(entries) => Json(entries).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct SkillQuery {
    repo: String,
    rel: String,
}

async fn get_skill(Query(q): Query<SkillQuery>) -> impl IntoResponse {
    match aspen_node::skills::read(std::path::Path::new(&q.repo), &q.rel) {
        Ok(content) => Json(json!({ "content": content })).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e).into_response(),
    }
}

#[derive(Deserialize)]
struct SkillWrite {
    repo: String,
    rel: String,
    content: String,
    /// Reload live sessions in this repo after saving (default true).
    #[serde(default = "yes")]
    reload: bool,
}

fn yes() -> bool {
    true
}

async fn put_skill(State(s): S, Json(b): Json<SkillWrite>) -> impl IntoResponse {
    let repo = std::path::PathBuf::from(&b.repo);
    if let Err(e) = aspen_node::skills::write(&repo, &b.rel, &b.content) {
        return err(StatusCode::BAD_REQUEST, e).into_response();
    }
    let reloaded = if b.reload {
        s.node.reload_repo(&repo).await
    } else {
        0
    };
    Json(json!({ "ok": true, "reloaded_sessions": reloaded })).into_response()
}

async fn delete_skill(Query(q): Query<SkillQuery>) -> impl IntoResponse {
    match aspen_node::skills::delete(std::path::Path::new(&q.repo), &q.rel) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e).into_response(),
    }
}

// ------------------------------------------------------------ processes
// (PROPOSALS-MCP.md §6.4): the session's child processes, and a stop.

async fn get_processes(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "processes", &bare, json!({})).await;
    }
    match s.node.processes(&name).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e).into_response(),
    }
}

#[derive(Deserialize, Default)]
struct ProcessStopBody {
    activity: Option<String>,
    pid: Option<u32>,
}

async fn post_process_stop(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<ProcessStopBody>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(
            &s,
            &node,
            "process_stop",
            &bare,
            json!({ "activity": b.activity, "pid": b.pid }),
        )
        .await;
    }
    match s
        .node
        .stop_process(&name, b.activity.as_deref(), b.pid)
        .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::CONFLICT, e).into_response(),
    }
}

// ------------------------------------------------------------------- MCP
// (PROPOSALS-MCP.md §3.2): the session's servers, refreshed on demand.

#[derive(Deserialize, Default)]
struct McpQuery {
    /// `1` or `true`: ask the harness now.
    #[serde(default)]
    refresh: Option<String>,
}

async fn get_mcp(
    State(s): S,
    AgentName(name): AgentName,
    Query(q): Query<McpQuery>,
) -> impl IntoResponse {
    let refresh = matches!(q.refresh.as_deref(), Some("1") | Some("true") | Some("yes"));
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "mcp_list", &bare, json!({ "refresh": refresh })).await;
    }
    match s.node.mcp_list(&name, refresh).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::CONFLICT, e).into_response(),
    }
}

/// `POST /api/agents/{name}/recap` (PROPOSALS-2026-09-C.md §1): the
/// harness's own one-line recap. 409 while the session is busy or a
/// recap is already in flight; 501 for a harness without one.
async fn post_recap(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "recap", &bare, json!({})).await;
    }
    match s.node.recap(&name).await {
        Ok(v) => Json(v).into_response(),
        Err(e) if e.to_string().starts_with("unsupported:") => {
            err(StatusCode::NOT_IMPLEMENTED, e).into_response()
        }
        Err(e) => err(StatusCode::CONFLICT, e).into_response(),
    }
}

/// POST /api/agents/{name}/glance — "stuck or thinking?": one line from a
/// side copy of the agent on what it is doing (PROPOSALS-2026-12-G §G3).
async fn post_glance(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "glance", &bare, json!({})).await;
    }
    match aspen_node::watchdog::glance(&s.node.inner, &name).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::CONFLICT, e).into_response(),
    }
}

#[derive(Deserialize)]
struct ConsultsBody {
    on: bool,
}

/// POST /api/agents/{name}/consults `{on}`: whether the agent may ask side
/// copies of other agents (aspen_node::consult).
async fn post_consults(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<ConsultsBody>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy_agent(&s, &node, "set_consults", &bare, json!({ "on": b.on })).await;
    }
    match aspen_node::consult::allow(&s.node.inner, &name, b.on) {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct SideToolsBody {
    allow: Vec<String>,
}

/// PUT /api/agents/{name}/side-tools `{allow: ["server", "server/tool"]}`:
/// the MCP tools the agent's side copies may use.
async fn put_side_tools(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<SideToolsBody>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        let body = json!({ "allow": b.allow });
        return proxy_agent(&s, &node, "set_side_tools", &bare, body).await;
    }
    match aspen_node::consult::set_side_tools(&s.node.inner, &name, &b.allow) {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

// ------------------------------------ who answers for a project (docs/ASKING.md)

fn answered(r: anyhow::Result<Value>) -> axum::response::Response {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) if e.to_string().starts_with("forbidden") => {
            err(StatusCode::FORBIDDEN, format!("{e:#}")).into_response()
        }
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

/// GET /api/agents/{name}/answers: for the agent's person. What a first
/// question costs now, the projects it answers for, and what other people
/// asked it, in full.
async fn get_agent_answers(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy_agent(&s, &node, "answers_get", &bare, json!({})).await;
    }
    answered(aspen_node::asking::of_agent(&s.node.inner, &name).await)
}

/// PUT /api/agents/{name}/answers `{project, allowance, text?}`: let the
/// agent answer other people's questions about a project.
async fn put_agent_answers(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<Value>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy_agent(&s, &node, "answers_set", &bare, b).await;
    }
    answered(aspen_node::asking::allow(&s.node.inner, &name, &b).await)
}

#[derive(Deserialize)]
struct AnswersQuery {
    project: String,
}

/// DELETE /api/agents/{name}/answers?project=: it stops answering at once.
async fn delete_agent_answers(
    State(s): S,
    AgentName(name): AgentName,
    Query(q): Query<AnswersQuery>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        let body = json!({ "project": q.project });
        return proxy_agent(&s, &node, "answers_stop", &bare, body).await;
    }
    answered(aspen_node::asking::stop(&s.node.inner, &name, &q.project).await)
}

/// GET /api/boards/{id}/answers: who answers for the project.
async fn get_project_answers(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    answered(aspen_node::asking::report(&s.node.inner, &board).await)
}

#[derive(Deserialize)]
struct AnswerText {
    /// The entry: the agent's full address.
    id: String,
    #[serde(default)]
    text: String,
}

/// PUT /api/boards/{id}/answers `{id, text}`: when to ask that agent.
async fn put_project_answer(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<AnswerText>,
) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    answered(
        aspen_node::asking::set_text(&s.node.inner, &board, &b.id, &b.text)
            .map(|()| json!({ "ok": true })),
    )
}

/// DELETE /api/boards/{id}/answers `{id}`: take an agent off the list.
async fn delete_project_answer(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<AnswerText>,
) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    answered(
        aspen_node::asking::remove(&s.node.inner, &board, &b.id).map(|()| json!({ "ok": true })),
    )
}

// ---------------------------------------- a project's code (docs/CODE.md)

fn joined<T: serde::Serialize>(r: anyhow::Result<T>) -> axum::response::Response {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

/// GET /api/joins: what could join an organization, what did, and how far
/// the run is (joinrun.rs).
async fn get_joins(State(s): S) -> impl IntoResponse {
    let inner = s.node.inner.clone();
    joined(
        tokio::task::spawn_blocking(move || aspen_node::joinrun::status(&inner))
            .await
            .unwrap_or_else(|e| Err(e.into())),
    )
}

/// POST /api/joins/check `{org, projects, gone?}`: what would come along,
/// and what's in the way.
async fn post_joins_check(State(s): S, Json(b): Json<Value>) -> impl IntoResponse {
    joined(aspen_node::joinrun::check(&s.node.inner, &b).await)
}

/// POST /api/joins, the same body: ask for the permit. The answer has the
/// address where the person approves it.
async fn post_joins(State(s): S, Json(b): Json<Value>) -> impl IntoResponse {
    joined(aspen_node::joinrun::start(&s.node.inner, &b).await)
}

/// POST /api/joins/act `{what}`: `again`, `skip`, `stop`, or `accept` a
/// backup that lacks something.
async fn post_joins_act(State(s): S, Json(b): Json<Value>) -> impl IntoResponse {
    joined(aspen_node::joinrun::act(&s.node.inner, &b).await)
}

/// GET /api/boards/{id}/join: for the original, what an undo leaves in the
/// copy. For the copy, what a person has to choose.
async fn get_board_join(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    let inner = s.node.inner.clone();
    joined(
        tokio::task::spawn_blocking(move || {
            Ok(json!({
                "since": aspen_node::joinrun::since(&inner, &id).ok(),
                "choices": aspen_node::joining::choices(&inner, &id)?,
                "waits": aspen_node::joining::waits(&id),
            }))
        })
        .await
        .unwrap_or_else(|e| Err(e.into())),
    )
}

/// POST /api/boards/{id}/join `{key, take}`: take the original's late
/// change into the copy, or keep the copy's.
async fn post_board_join(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> impl IntoResponse {
    let key = b["key"].as_str().unwrap_or("");
    joined(
        aspen_node::joining::choose(&s.node.inner, &id, key, b["take"] == true)
            .await
            .map(|c| json!({ "choices": c })),
    )
}

/// DELETE /api/boards/{id}/join: undo the join of the original `id`.
async fn delete_board_join(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    joined(
        aspen_node::joinrun::undo(&s.node.inner, &id)
            .await
            .map(|()| json!({ "ok": true })),
    )
}

/// GET /api/boards/{id}/code: its parts, where each can be read, and what
/// the team's folders suggest.
async fn get_project_code(State(s): S, Path(id): Path<String>) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    answered(aspen_node::code::report(&s.node.inner, &board).await)
}

/// PUT /api/boards/{id}/code `{id?, name, what, kept, origin?}`: add a part,
/// or change one.
async fn put_project_code(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    answered(aspen_node::code::put_part(&s.node.inner, &board, &b))
}

/// DELETE /api/boards/{id}/code `{id}`: take a part off, or one machine
/// that offers it.
async fn delete_project_code(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> impl IntoResponse {
    let Some(board) = project_board(&s, &id) else {
        return err(StatusCode::NOT_FOUND, "no such project").into_response();
    };
    let which = b["id"].as_str().unwrap_or("");
    answered(aspen_node::code::remove(&s.node.inner, &board, which))
}

/// An op of code.rs on the machine that has the folder: `body.node`, or
/// this one.
async fn code_op(
    s: &AppState,
    op: &str,
    project: &str,
    mut body: Value,
) -> axum::response::Response {
    body["project"] = json!(project);
    let node = body["node"].as_str().unwrap_or("").to_owned();
    if !node.is_empty() && !is_self_node(s, &node) {
        return proxy(s, &node, op, "", body).await;
    }
    answered(aspen_node::code::serve(&s.node.inner, op, &body).await)
}

/// POST /api/boards/{id}/code/look `{node?, path, leave_out?}`: what other
/// people's agents could read there.
async fn post_code_look(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> impl IntoResponse {
    code_op(&s, "code_look", &id, b).await
}

/// PUT /api/boards/{id}/code/place `{node?, part, path, leave_out?}`: let
/// the project read a folder of that machine.
async fn put_code_place(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> impl IntoResponse {
    code_op(&s, "code_allow", &id, b).await
}

/// DELETE /api/boards/{id}/code/place `{node?, part}`.
async fn delete_code_place(
    State(s): S,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> impl IntoResponse {
    code_op(&s, "code_stop", &id, b).await
}

/// GET /api/boards/{id}/code/reads?node=: what other people's agents read
/// on that machine, for its person.
async fn get_code_reads(
    State(s): S,
    Path(id): Path<String>,
    Query(q): Query<NodeOnly>,
) -> impl IntoResponse {
    code_op(&s, "code_reads", &id, json!({ "node": q.node })).await
}

#[derive(Deserialize)]
struct TakeBody {
    choice: String,
}

/// POST /api/agents/{name}/take `{choice: "on"|"off"|"project"}` — whether
/// the agent takes ready work when idle, on every project it is on
/// (PROPOSALS-2026-12-G §G4).
async fn post_take(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<TakeBody>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "take", &bare, json!({ "choice": b.choice })).await;
    }
    match aspen_node::take::set_choice(&s.node.inner, &name, &b.choice) {
        Ok(n) => Json(json!({ "ok": true, "projects": n })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

async fn post_mcp_reconnect(
    State(s): S,
    Path((name, server)): Path<(String, String)>,
) -> impl IntoResponse {
    let name = fold_self(&s, &name);
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(
            &s,
            &node,
            "mcp_reconnect",
            &bare,
            json!({ "server": server }),
        )
        .await;
    }
    match s.node.mcp_reconnect(&name, &server).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::CONFLICT, e).into_response(),
    }
}

#[derive(Deserialize)]
struct McpToggleBody {
    enabled: bool,
}

async fn post_mcp_toggle(
    State(s): S,
    Path((name, server)): Path<(String, String)>,
    Json(b): Json<McpToggleBody>,
) -> impl IntoResponse {
    let name = fold_self(&s, &name);
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(
            &s,
            &node,
            "mcp_toggle",
            &bare,
            json!({ "server": server, "enabled": b.enabled }),
        )
        .await;
    }
    match s.node.mcp_toggle(&name, &server, b.enabled).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::CONFLICT, e).into_response(),
    }
}

async fn post_mcp_auth(
    State(s): S,
    Path((name, server)): Path<(String, String)>,
) -> impl IntoResponse {
    let name = fold_self(&s, &name);
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "mcp_auth", &bare, json!({ "server": server })).await;
    }
    match s.node.mcp_auth(&name, &server).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::CONFLICT, e).into_response(),
    }
}

#[derive(Deserialize)]
struct McpAddBody {
    name: String,
    /// The harness's server config: `{type: "stdio", command, args?, env?}`
    /// or `{type: "http"|"sse", url, headers?}`.
    config: Value,
}

async fn post_mcp_add(
    State(s): S,
    AgentName(name): AgentName,
    Json(b): Json<McpAddBody>,
) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(
            &s,
            &node,
            "mcp_add",
            &bare,
            json!({ "server": b.name, "config": b.config }),
        )
        .await;
    }
    let server = b.name.trim().to_owned();
    if server.is_empty() {
        return err(StatusCode::BAD_REQUEST, "a server needs a name").into_response();
    }
    match s.node.mcp_add(&name, &server, b.config).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::CONFLICT, e).into_response(),
    }
}

async fn post_reload(State(s): S, AgentName(name): AgentName) -> impl IntoResponse {
    if let Some((bare, node)) = remote_parts(&s, &name) {
        return proxy(&s, &node, "reload", &bare, json!({})).await;
    }
    match s.node.reload_plugins(&name).await {
        Ok(inv) => Json(inv).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e).into_response(),
    }
}

// ------------------------------------------------------------------------ bus

fn message_json(m: &aspen_node::StoredMessage) -> Value {
    m.to_json()
}

#[derive(Deserialize)]
struct LogQuery {
    n: Option<i64>,
    sender: Option<String>,
    recipient: Option<String>,
    thread: Option<String>,
    record: Option<String>,
    urgency: Option<String>,
    q: Option<String>,
    /// Only rows not yet delivered (stuck / queued).
    pending: Option<bool>,
}

async fn get_bus_log(State(s): S, Query(q): Query<LogQuery>) -> impl IntoResponse {
    let res = s.node.inner.store.log_filtered(
        q.sender.as_deref().filter(|v| !v.is_empty()),
        q.recipient.as_deref().filter(|v| !v.is_empty()),
        q.thread.as_deref().filter(|v| !v.is_empty()),
        q.record.as_deref().filter(|v| !v.is_empty()),
        q.urgency.as_deref().filter(|v| !v.is_empty()),
        q.pending.unwrap_or(false),
        q.q.as_deref().filter(|v| !v.is_empty()),
        q.n.unwrap_or(50),
    );
    match res {
        Ok(rows) => Json(rows.iter().map(message_json).collect::<Vec<_>>()).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct BusSendBody {
    to: String,
    body: String,
    urgency: Option<String>,
    thread: Option<String>,
    record: Option<String>,
}

async fn post_bus_send(State(s): S, Json(b): Json<BusSendBody>) -> impl IntoResponse {
    // The console's person: `operator` on their own node, else
    // `person:<id>`, so a reply finds them (Part 2 §5.6).
    let from = aspen_node::attention::Viewer::current(&s.node.inner).sender(&s.node.inner);
    match aspen_node::tools::send_message(
        &s.node.inner,
        &from,
        b.to.trim(),
        &b.body,
        b.urgency.as_deref().unwrap_or("normal"),
        b.thread.as_deref(),
        b.record.as_deref(),
    ) {
        Ok(notes) => Json(json!({ "notes": notes })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e).into_response(),
    }
}

async fn get_inbox(State(s): S) -> impl IntoResponse {
    match s.node.inner.store.pending_for("operator") {
        Ok(rows) => Json(rows.iter().map(message_json).collect::<Vec<_>>()).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn post_inbox_read(State(s): S) -> impl IntoResponse {
    let store = &s.node.inner.store;
    match store.pending_for("operator") {
        Ok(rows) => {
            let ids: Vec<i64> = rows.iter().map(|m| m.id).collect();
            match store.mark_delivered(&ids, "operator-ui", None) {
                Ok(()) => Json(json!({})).into_response(),
                Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
            }
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[cfg(test)]
mod loopback_tests {
    use super::is_loopback_host;

    #[test]
    fn only_this_machine_names_pass() {
        for ok in [
            "localhost",
            "localhost:7421",
            "aspen.localhost:80",
            "127.0.0.1:7695",
            "[::1]:7421",
            "::1",
            "10.0.0.5:7420",
        ] {
            assert!(is_loopback_host(ok), "{ok}");
        }
        for bad in [
            "evil.example:7421",
            "rebind.attacker.test",
            "localhost.evil.com:7421",
        ] {
            assert!(!is_loopback_host(bad), "{bad}");
        }
    }
}

#[cfg(test)]
mod authz_route_tests {
    /// Every route the router serves, by method and template, read from
    /// this file: the `.route(...)` calls of the API router.
    fn routes() -> Vec<(String, String)> {
        let src = include_str!("api.rs");
        let start = src.find("let api = Router::new()").unwrap();
        let end = start + src[start..].find(".with_state(state.clone());").unwrap();
        let block = &src[start..end];
        // Drop line comments so a commented-out route isn't counted.
        let block: String = block
            .lines()
            .map(|l| match l.find("//") {
                Some(i) if !l[..i].contains('"') => &l[..i],
                _ => l,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mut out = Vec::new();
        let mut rest = block.as_str();
        while let Some(i) = rest.find(".route(") {
            rest = &rest[i + ".route(".len()..];
            // The call's own text, to its closing parenthesis.
            let mut depth = 1;
            let mut end = 0;
            for (k, c) in rest.char_indices() {
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = k;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let call = &rest[..end];
            let path = call.split('"').nth(1).expect("a route path").to_owned();
            let handlers = &call[call.find(',').unwrap()..];
            let mut any = false;
            for (word, method) in [
                ("get(", "GET"),
                ("post(", "POST"),
                ("put(", "PUT"),
                ("delete(", "DELETE"),
                ("patch(", "PATCH"),
            ] {
                let hit = handlers.match_indices(word).any(|(k, _)| {
                    let before = handlers[..k].chars().last();
                    !before.is_some_and(|c| c.is_alphanumeric() || c == '_')
                });
                if hit {
                    out.push((method.to_owned(), path.clone()));
                    any = true;
                }
            }
            assert!(any, "no method found for route {path}");
            rest = &rest[end..];
        }
        out
    }

    #[test]
    fn every_route_has_an_authorization_entry() {
        let routes = routes();
        assert!(routes.len() > 200, "found only {} routes", routes.len());
        let missing: Vec<String> = routes
            .iter()
            .filter(|(m, p)| aspen_node::authz::route_need(m, p).is_none())
            .map(|(m, p)| format!("{m} {p}"))
            .collect();
        assert!(
            missing.is_empty(),
            "no entry in aspen_node::authz::ROUTES, so these are refused: {missing:?}"
        );
        // And the table names no route the router doesn't serve.
        let stale: Vec<String> = aspen_node::authz::ROUTES
            .iter()
            .filter(|(m, p, _)| !routes.iter().any(|(rm, rp)| rm == m && rp == p))
            .map(|(m, p, _)| format!("{m} {p}"))
            .collect();
        assert!(
            stale.is_empty(),
            "authz.rs lists routes the router doesn't serve: {stale:?}"
        );
    }

    #[test]
    fn path_params_are_read_by_place() {
        assert_eq!(
            super::path_param(
                "/agents/{name}/move-repo",
                "/api/agents/main%40hub%40j3/move-repo",
                "{name}"
            )
            .as_deref(),
            Some("main@hub@j3")
        );
        assert_eq!(super::path_param("/repos", "/api/repos", "{name}"), None);
    }
}

#[cfg(test)]
mod peer_refusal_tests {
    use super::*;

    #[test]
    fn a_peers_refusal_is_forbidden_not_bad_gateway() {
        let (st, _) = err(
            StatusCode::BAD_GATEWAY,
            "via node 'anindor': forbidden: only this node's owner may do that, not Ana Ruiz",
        );
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, _) = err(StatusCode::BAD_GATEWAY, "via node 'anindor': link down");
        assert_eq!(st, StatusCode::BAD_GATEWAY);
        let (st, _) = err(StatusCode::NOT_FOUND, "forbidden: x");
        assert_eq!(st, StatusCode::NOT_FOUND);
    }
}

#[cfg(test)]
mod range_tests {
    use super::one_range;

    #[test]
    fn one_range_is_read_as_a_browser_and_the_console_send_it() {
        assert_eq!(one_range("bytes=0-1", 10), Some(Ok((0, 2))));
        assert_eq!(one_range("bytes=4-", 10), Some(Ok((4, 10))));
        assert_eq!(one_range("bytes=-3", 10), Some(Ok((7, 10))));
        assert_eq!(one_range("bytes=-30", 10), Some(Ok((0, 10))));
        assert_eq!(one_range("bytes=8-99", 10), Some(Ok((8, 10))));
        // Past the end, and any range of an empty file.
        assert_eq!(one_range("bytes=10-", 10), Some(Err(())));
        assert_eq!(one_range("bytes=0-", 0), Some(Err(())));
        assert_eq!(one_range("bytes=-0", 10), Some(Err(())));
        // Not one this route answers: the whole file goes.
        assert_eq!(one_range("bytes=0-1,4-5", 10), None);
        assert_eq!(one_range("bytes=5-2", 10), None);
        assert_eq!(one_range("lines=0-1", 10), None);
    }
}
