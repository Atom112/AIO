//! # Core library
//!
//! Entry point of the whole Tauri app backend. Main responsibilities:
//! 1. Initialize and manage global shared state (e.g. streaming sessions and local engine processes).
//! 2. Register the Rust commands exposed to the frontend.
//! 3. Listen for window events to run cleanup tasks (e.g. shutting down local engine processes).

mod commands;
mod core;
pub mod mcp_fs_server;
mod plugins;
mod services;
mod utils;

use crate::core::state::{
    DbState, LocalEngineState, StreamManager, SubagentCompletions, SubagentHandles,
};
use crate::plugins::engine::EngineManager;
use crate::plugins::harness::HarnessManager;
use crate::plugins::lsp::LspManager;
use crate::plugins::mcp::{McpRequestManager, McpServerManager, McpServerState, PendingApprovals};
use crate::services::memory::MemoryStoreManager;
use tauri::Manager;
use tracing_subscriber::EnvFilter;

/// Initialize tracing (warn by default in production; enable debug output via RUST_LOG=info).
///
/// Note: do not write "warn,info" - in EnvFilter the later directive overrides the global
/// directive at the same granularity, so the effective level becomes INFO and hot-path per-message logs land in production logs.
fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
}

/// Application startup entry point
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    init_tracing();
    tauri::Builder::default()
        // Micro-app bundles are served under their own scheme so each app document gets an
        // origin and a CSP of its own; see `commands::apps::protocol`.
        .register_uri_scheme_protocol("aio-app", commands::apps::protocol::serve)
        .setup(|app| {
            // The main window is created in code: transparent only on Windows/macOS (rounded panel corners show the desktop);
            // on Linux/WebKitGTK transparency requires whole-window ARGB compositing with a heavy cost, so keep an opaque square-cornered window.
            #[cfg(not(target_os = "linux"))]
            let transparent = true;
            #[cfg(target_os = "linux")]
            let transparent = false;
            // Splash window: small, frameless, always-on-top, shown first; the
            // main UI calls close_splashscreen when fully loaded (failsafe timer
            // inside splashscreen.html covers a hung webview). Same transparency
            // rule as the main window (ARGB compositing is too costly on Linux).
            #[cfg(not(target_os = "linux"))]
            let splash_transparent = true;
            #[cfg(target_os = "linux")]
            let splash_transparent = false;
            let splash = tauri::WebviewWindowBuilder::new(
                app,
                "splashscreen",
                tauri::WebviewUrl::App("splashscreen.html".into()),
            )
            .title("AIO")
            .inner_size(360.0, 280.0)
            .resizable(false)
            .decorations(false)
            .transparent(splash_transparent)
            .shadow(false)
            .always_on_top(true)
            .center()
            .build()?;
            // Same webview base-color rule as the main window: transparent on
            // non-Linux so the desktop shows through (WebView2's default webview
            // background would otherwise paint an opaque fill); opaque on Linux.
            #[cfg(not(target_os = "linux"))]
            let _ = splash.set_background_color(Some(tauri::webview::Color(0, 0, 0, 0)));
            #[cfg(target_os = "linux")]
            let _ = splash.set_background_color(Some(tauri::webview::Color(10, 14, 26, 255)));
            let _ = splash.set_focus();
            let window = tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .title("AIO")
            .inner_size(1600.0, 900.0)
            .min_inner_size(960.0, 540.0)
            .decorations(false)
            .transparent(transparent)
            .shadow(false)
            // Created hidden: the splash screen shows while the main UI loads;
            // close_splashscreen (called by the main UI once initialized) reveals it.
            .visible(false)
            // F1 defense in depth (SEC review): the main window allows all
            // navigation by default — if any future render point other than
            // links in model output (Markdown.tsx already intercepts clicks)
            // leaks through, a borderless address-bar-less trusted window can
            // be navigated wholesale to an arbitrary remote page (in-app
            // phishing). Only app-owned origins are allowed here: release's
            // tauri:// and http://tauri.localhost, dev's localhost:1420, the
            // asset protocol (convertFileSrc images), and the share preview's
            // about:srcdoc iframe.
            .on_navigation(|url| {
                let s = url.as_str();
                let allowed = s.starts_with("tauri://localhost")
                    || s.starts_with("http://tauri.localhost")
                    || s.starts_with("http://localhost:1420")
                    || s.starts_with("asset://localhost")
                    || s.starts_with("http://asset.localhost")
                    // Sandboxed micro-app documents (iframe sources; never top-level).
                    || s.starts_with("aio-app://localhost")
                    || s.starts_with("http://aio-app.localhost")
                    || s.starts_with("about:");
                if !allowed {
                    tracing::warn!("[navigation] 拒绝外部导航: {s}");
                }
                allowed
            })
            .build()?;
            // Webview base color: transparent on non-Linux (desktop shows through outside the rounded corners); opaque on Linux to avoid compositing overhead
            #[cfg(not(target_os = "linux"))]
            let _ = window.set_background_color(Some(tauri::webview::Color(0, 0, 0, 0)));
            #[cfg(target_os = "linux")]
            let _ = window.set_background_color(Some(tauri::webview::Color(10, 14, 26, 255)));
            let conn = core::db::init_db(app.handle())?;
            // Create the tray at startup when close-to-tray is configured ("tray");
            // in "exit" mode (default) no tray is created at all.
            if let Ok(cfg) = crate::core::config::load_app_config(app.handle()) {
                crate::core::tray::sync_tray_with_config(app.handle(), &cfg);
            }
            app.manage(DbState(parking_lot::Mutex::new(conn)));
            // Micro-apps own a separate database (apps.db) and bundle root; the main
            // database only keeps install/grants/audit metadata.
            {
                let app_data = app.path().app_data_dir().map_err(|e| e.to_string())?;
                app.manage(commands::apps::AppsState::init(&app_data)?);
            }
            // Local model download/load needs the app data dir (injected process-wide for static load paths without an AppHandle)
            if let Ok(dir) = app.path().app_data_dir() {
                crate::plugins::rerank::local_onnx::init_app_data_dir(dir.clone());
                // Permission-rule trust store lives in app data too (mcp-trust.json;
                // core code runs without an AppHandle — same injection pattern)
                crate::core::permission::init_permissions_trust_dir(dir);
            }
            // Daily background consolidation (sleep-time consolidation): first run 2 minutes after startup, then every 24h;
            // per project, fully async in the background, never blocking the main interaction
            {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(120)).await;
                    loop {
                        crate::services::memory::consolidate::run_daily_consolidation(&handle)
                            .await;
                        tokio::time::sleep(std::time::Duration::from_secs(24 * 3600)).await;
                    }
                });
            }
            Ok(())
        })
        .plugin(tauri_plugin_dialog::init())
        // HOR-2: opener registered (the frontend openSafeUrl path targets
        // plugin:opener|open_url, which was never registered — the call failed at
        // runtime). The fs and shell plugins are gone: the frontend never invokes
        // fs, and the single shell open() usage now goes through opener.
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(StreamManager::new())
        .manage(LocalEngineState::new())
        .manage(EngineManager::new())
        .manage(McpServerManager::builtin())
        .manage(LspManager::new())
        .manage(McpServerState::default())
        .manage(McpRequestManager::new())
        .manage(PendingApprovals::new())
        .manage(SubagentHandles::new())
        .manage(SubagentCompletions::new())
        .manage(std::sync::Arc::new(
            core::file_locks::FileLockRegistry::new(),
        ))
        .manage(core::state::AgentTaskBoard::new())
        .manage(core::state::PendingAgentQuestions::new())
        .manage(core::state::PendingUserMessages::new())
        .manage(utils::computer::ComputerSnapshot::default())
        .manage(utils::browser::BrowserManager::new())
        .manage(MemoryStoreManager::new())
        .manage(HarnessManager::new())
        .manage(commands::cloud::CloudState::new())
        .invoke_handler(tauri::generate_handler![
            commands::splashscreen::close_splashscreen,
            commands::config::load_assistants,
            commands::config::save_assistant,
            commands::config::upsert_topic_messages,
            commands::config::delete_assistant,
            commands::config::set_locale,
            commands::config::list_system_commands,
            commands::config::save_app_config,
            commands::config::load_app_config,
            commands::config::patch_app_config,
            commands::config::save_activated_models,
            commands::config::load_activated_models,
            commands::config::save_fetched_models,
            commands::config::load_fetched_models,
            commands::browser::load_browser_config,
            commands::browser::save_browser_config,
            commands::browser::test_browser,
            commands::browser::reset_browser_profiles,
            commands::attachment::store_chat_attachment,
            commands::attachment::discard_chat_attachment,
            commands::fonts::list_installed_fonts,
            commands::export::save_binary_file,
            commands::export::copy_stored_image,
            commands::export::pick_save_path,
            commands::export::pick_open_path,
            commands::export::pick_open_paths,
            commands::llm::call_llm_stream,
            commands::image_gen::generate_image,
            commands::llm::stop_llm_stream,
            commands::llm::list_active_streams,
            commands::llm::run_agent_turn,
            commands::llm::stop_subagent,
            commands::llm::checkpoints::get_active_checkpoint,
            commands::llm::fetch_models,
            commands::engine::start_local_server,
            commands::engine::stop_local_server,
            commands::engine::is_local_server_running,
            commands::engine::scan_installed_engines,
            commands::engine::list_engine_models,
            commands::attachment::process_file_content,
            commands::llm::titles::summarize_history,
            commands::llm::titles::archive_history,
            commands::llm::vision::vision_analyze_images,
            commands::llm::messages::append_message,
            commands::llm::btw::ask_btw_question,
            commands::llm::btw_history::list_btw_messages,
            commands::llm::btw_history::has_btw_messages,
            commands::llm::btw_history::delete_btw_message,
            commands::llm::btw_history::clear_btw_messages,
            commands::llm::tasks::respond_agent_question,
            commands::llm::tasks::queue_user_message,
            commands::llm::messages::delete_topic_message,
            commands::llm::titles::generate_topic_title,
            commands::llm::usage::get_usage_summary,
            commands::llm::usage::get_usage_summary_by_model,
            commands::update::check_app_update,
            commands::update::install_app_update,
            commands::update::restart_app,
            commands::update::get_updater_endpoint,
            commands::feedback::get_feedback_snapshot,
            commands::feedback::export_diagnostic_package,
            commands::catalog::load_models_catalog,
            commands::catalog::load_models_catalog_full,
            commands::catalog::update_models_catalog,
            commands::catalog::get_catalog_url,
            commands::provider_config::load_provider_configs,
            commands::provider_config::save_provider_configs,
            commands::provider_config::test_provider_connection,
            commands::provider_config::probe_engine_health,
            commands::provider_config::fetch_provider_models,
            commands::provider_config::read_provider_api_key,
            commands::provider_config::delete_provider_api_key,
            // Project management
            commands::project::create_project,
            commands::project::list_projects,
            commands::project::update_project,
            commands::project::delete_project,
            commands::project::open_project_directory,
            commands::project::get_project_by_path,
            commands::project::validate_project_path,
            commands::project::list_project_files,
            commands::project::list_project_dirs,
            commands::project::get_project_permissions_status,
            commands::project::confirm_project_permissions,
            commands::project::get_project_permissions_config,
            commands::project::save_project_permissions_config,
            commands::git::get_git_branch,
            commands::git::list_git_branches,
            commands::git::switch_git_branch,
            commands::git::revert_file_change,
            commands::git::revert_file_changes_batch,
            // Skill management
            commands::skill::list_skills,
            commands::skill::save_skill,
            commands::skill::delete_skill,
            commands::skill::list_skill_market,
            commands::skill::search_skill_market,
            commands::skill::download_market_skill,
            commands::skill::discover_npx_skills,
            commands::skill::import_npx_skill,
            commands::skill::refresh_npx_skill,
            // MCP server management
            commands::mcp::list_mcp_servers,
            commands::mcp::list_untrusted_project_mcp_servers,
            commands::mcp::trust_project_mcp_server,
            commands::mcp::add_mcp_server,
            commands::mcp::save_mcp_server_secret,
            commands::mcp::remove_mcp_server,
            commands::mcp::start_mcp_server,
            commands::mcp::stop_mcp_server,
            commands::mcp::list_mcp_server_status,
            commands::mcp::list_mcp_tools,
            commands::mcp::list_mcp_tools_for_assistant,
            commands::mcp::call_mcp_tool,
            commands::mcp::test_mcp_server_connection,
            commands::mcp::respond_tool_approval,
            commands::mcp::list_mcp_transports,
            commands::mcp::list_mcp_resources,
            commands::mcp::read_mcp_resource,
            commands::mcp::list_mcp_prompts,
            commands::mcp::get_mcp_prompt,
            commands::mcp_catalog::list_mcp_catalog,
            commands::mcp_catalog::list_mcp_catalog_all,
            commands::mcp_catalog::check_mcp_catalog_runtime,
            commands::mcp_catalog::install_mcp_catalog_server,
            // LSP language server management
            commands::lsp::start_lsp_server,
            commands::lsp::stop_lsp_server,
            commands::lsp::get_diagnostics,
            commands::lsp::auto_detect_ls,
            commands::lsp::list_supported_languages,
            commands::lsp::stop_all_lsp_servers,
            // Per-profile model overrides
            commands::config::load_profile_model_overrides,
            commands::config::save_profile_model_overrides,
            commands::config::list_custom_subagent_profiles,
            commands::config::save_custom_subagent_profile,
            // Custom subagent profiles
            commands::config::delete_custom_subagent_profile,
            // System auto-start
            commands::config::set_auto_start,
            commands::config::is_auto_start_enabled,
            // Topic branching
            commands::config::branch_topic,
            // Token counting
            commands::llm::usage::count_tokens_cmd,
            // Project memory (RAG)
            commands::memory::memory_get_status,
            commands::memory::memory_get_versions,
            commands::memory::memory_merge_facts,
            commands::memory::memory_archive,
            commands::memory::memory_set_pinned,
            commands::memory::memory_prune,
            commands::memory::memory_export_file,
            commands::memory::memory_import_file,
            commands::memory::memory_code_index,
            commands::memory::memory_code_search,
            commands::memory::memory_code_status,
            commands::memory::memory_get,
            commands::memory::memory_set_enabled,
            commands::memory::memory_reset_enabled,
            commands::memory::memory_search,
            commands::memory::memory_list,
            commands::memory::memory_add,
            commands::memory::memory_update,
            commands::memory::memory_delete,
            commands::memory::memory_clear,
            commands::memory::memory_reindex,
            commands::memory::memory_update_embedding,
            commands::memory::memory_stats,
            commands::memory::memory_update_rerank,
            commands::memory::memory_consolidate,
            commands::memory::memory_graph_extract,
            commands::embedding::embedding_test,
            commands::rerank::rerank_test,
            commands::model_download::embedding_model_list,
            commands::model_download::embedding_model_status,
            commands::model_download::embedding_model_download,
            commands::model_download::embedding_model_pause_download,
            commands::model_download::embedding_model_cancel_download,
            commands::model_download::embedding_model_delete,
            commands::model_download::embedding_model_set_enabled,
            commands::model_download::embedding_models_get_dir,
            commands::model_download::embedding_models_set_dir,
            commands::local_model_market::local_model_market_list,
            commands::local_model_market::local_model_market_files,
            commands::local_model_market::local_model_hardware_profile,
            commands::local_model_market::local_model_hf_token_get,
            commands::local_model_market::local_model_hf_token_set,
            commands::local_model_download::local_model_download,
            commands::local_model_download::local_model_pause_download,
            commands::local_model_download::local_model_cancel_download,
            commands::local_model_download::local_model_delete,
            commands::local_model_download::local_model_installed_list,
            commands::local_model_download::local_models_get_dir,
            commands::local_model_download::local_models_set_dir,
            // Harness workbench (CLI-agent GUI compatibility layer)
            // Cloud sync (self-hosted team account + conversation synchronization)
            commands::cloud::cloud_device_start,
            commands::cloud::cloud_device_poll,
            commands::cloud::cloud_list_workspaces,
            commands::cloud::cloud_bind_workspace,
            commands::cloud::cloud_session_status,
            commands::cloud::cloud_list_announcements,
            commands::cloud::cloud_list_invitations,
            commands::cloud::cloud_accept_invitation,
            commands::cloud::cloud_reject_invitation,
            commands::cloud::cloud_share_topic,
            commands::cloud::cloud_unshare_topic,
            commands::cloud::cloud_logout,
            commands::cloud::cloud_sync_push,
            commands::cloud::cloud_sync_pull,
            commands::cloud::cloud_sync_apply,
            commands::cloud::cloud_sync_snapshot,
            commands::cloud::cloud_start_events,
            commands::cloud::cloud_stop_events,
            commands::cloud::cloud_attachment_upload,
            commands::cloud::cloud_attachment_download,
            commands::cloud::cloud_upload_message_payload,
            commands::cloud::cloud_get_message_payload,
            commands::cloud::runs::cloud_start_run,
            commands::cloud::runs::cloud_start_run_events,
            commands::cloud::runs::cloud_stop_run_events,
            commands::cloud::runs::cloud_cancel_run,
            commands::cloud::runs::cloud_resolve_run_approval,
            commands::cloud::runs::cloud_run_artifacts,
            commands::apps::apps_list,
            commands::apps::apps_install_local,
            commands::apps::apps_remove,
            commands::apps::apps_bridge_call,
            commands::apps::apps_catalog,
            commands::apps::apps_install_catalog,
            commands::apps::apps_registry_config,
            commands::apps::apps_registry_set_config,
            commands::apps::apps_registry_status,
            commands::apps::apps_registry_refresh,
            commands::apps::apps_registry_catalog,
            commands::apps::apps_registry_prepare,
            commands::apps::apps_registry_commit,
            commands::apps::apps_set_enabled,
            commands::apps::apps_import_file,
            commands::apps::apps_export_file,
            commands::apps::apps_audit,
            commands::cloud::collab::cloud_collab_room,
            commands::cloud::collab::cloud_collab_active,
            commands::cloud::collab::cloud_collab_start,
            commands::cloud::collab::cloud_collab_stop,
            commands::cloud::collab::cloud_collab_join,
            commands::cloud::collab::cloud_collab_leave,
            commands::cloud::collab::cloud_collab_approve,
            commands::cloud::collab::cloud_collab_deny,
            commands::cloud::collab::cloud_collab_revoke,
            commands::cloud::collab::cloud_collab_participants,
            commands::cloud::collab::cloud_collab_prompt,
            commands::cloud::collab::cloud_collab_accept_prompt,
            commands::cloud::collab::cloud_collab_deny_prompt,
            commands::cloud::collab::cloud_collab_abort,
            commands::cloud::collab::cloud_collab_publish,
            commands::cloud::collab::cloud_collab_start_events,
            commands::cloud::collab::cloud_collab_stop_events,
            commands::harness::harness_detect_tools,
            commands::harness::harness_list_workspaces,
            commands::harness::harness_add_workspace,
            commands::harness::harness_remove_workspace,
            commands::harness::harness_list_sessions,
            commands::harness::harness_list_agent_sessions,
            commands::harness::harness_adopt_agent_session,
            commands::harness::harness_new_session,
            commands::harness::harness_rename_session,
            commands::harness::harness_delete_session,
            commands::harness::harness_load_messages,
            commands::harness::harness_append_message,
            commands::harness::harness_send_message,
            commands::harness::harness_connect_topic,
            commands::harness::harness_stop_session,
            commands::harness::harness_respond_approval,
            commands::harness::harness_list_running,
            commands::harness::harness_set_permission_mode,
            commands::harness::harness_set_config_option,
            commands::harness::harness_tool_config_options,
            commands::harness::harness_tool_setup_info,
            commands::harness::harness_set_tool_api_key,
            commands::harness::harness_instruction_read,
            commands::harness::harness_instruction_write,
            commands::harness::harness_tool_config_slots,
            commands::harness::harness_tool_config_read,
            commands::harness::harness_tool_config_write,
            commands::harness::harness_tool_config_restore,
            commands::harness::harness_tool_dsh_profiles,
            commands::harness::harness_tool_structured_get,
            commands::harness::harness_tool_structured_set,
            commands::harness::harness_tool_md_entries,
            commands::harness::harness_tool_md_read,
            commands::harness::harness_tool_md_write,
            commands::harness::harness_tool_md_delete,
            commands::harness::harness_tool_mcp_list,
            commands::harness::harness_tool_mcp_set,
            commands::harness::harness_tool_mcp_delete,
            commands::harness::harness_list_custom_agents,
            commands::harness::harness_save_custom_agent,
            commands::harness::harness_delete_custom_agent,
        ])
        .on_window_event(|window, event| {
            // OS drag-and-drop is a user gesture (plan 025): record dropped
            // paths so the attachment commands can verify them. Any window —
            // the JS drop listener still drives the UI; no new frontend event.
            if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                crate::commands::export::record_dropped_paths(paths);
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                // Close-button behavior is configurable ("exit" | "tray"): in tray
                // mode the window hides instead of closing and the app keeps
                // running (the tray icon is the way back in; see core/tray.rs).
                if window.label() == "main" {
                    let cfg = match crate::core::config::load_app_config(window.app_handle()) {
                        Ok(cfg) => cfg,
                        Err(e) => {
                            // Fail-open: a config read failure must not trap the
                            // user in a window that refuses to close.
                            tracing::warn!("[tray] config load failed, closing app: {e}");
                            return;
                        }
                    };
                    if crate::core::tray::intercept_close(window.app_handle(), window, &cfg) {
                        api.prevent_close();
                    }
                }
            }
            if let tauri::WindowEvent::Destroyed = event {
                // The splash window closes on every startup (close_splashscreen);
                // app-wide cleanup (engines, streams, MCP, harness) must key on
                // the main window's destruction only.
                if window.label() != "main" {
                    return;
                }
                let state = window.state::<LocalEngineState>();
                {
                    let mut engines = state.lock();
                    for (_, mut inner) in engines.drain() {
                        if let Some(mut child) = inner.child_process.take() {
                            // ENG-06: wait after kill, or Unix leaks a zombie
                            let _ = child.kill();
                            let _ = child.wait();
                        }
                    }
                }
                // Clean up active LLM stream tasks: cancel all tokens (each task emits its own done event and removes itself)
                let stream_mgr = window.state::<StreamManager>();
                for entry in stream_mgr.0.iter() {
                    entry.value().1.cancel();
                }
                stream_mgr.0.clear();
                // Clean up MCP state: abort in-flight calls for real (MCP-2 made abort
                // actually work), then stop every connection via its transport plugin
                // (stdio children are killed explicitly — relying on stdin-EOF is not
                // reliable on Windows, MCP-15).
                let req_mgr = window.state::<McpRequestManager>();
                req_mgr.abort_all();
                let mcp_state = window.state::<McpServerState>();
                let mcp_mgr = window.state::<crate::plugins::mcp::McpServerManager>();
                let jobs: Vec<(
                    std::sync::Arc<dyn crate::plugins::mcp::McpServerPlugin>,
                    std::sync::Arc<crate::plugins::mcp::connection::McpConnection>,
                )> = {
                    let mut map = mcp_state.lock();
                    map.drain()
                        .filter_map(|(_, conn)| {
                            let plugin = mcp_mgr.get(&conn.transport_kind)?;
                            Some((plugin, conn))
                        })
                        .collect()
                };
                if !jobs.is_empty() {
                    tauri::async_runtime::spawn(async move {
                        for (plugin, conn) in jobs {
                            let _ = plugin.stop((*conn).clone()).await;
                        }
                    });
                }
                // Clean up harness workbench runtimes (CLI agent child processes):
                // two-phase stop without awaiting — the window is going away.
                let harness_mgr = window.state::<HarnessManager>();
                harness_mgr.shutdown_all();
                // Kill every browser session's process tree. Synchronous by design:
                // the window is being destroyed, so nothing may be awaited here.
                window
                    .state::<utils::browser::BrowserManager>()
                    .shutdown_all();
            }
        })
        .run(tauri::generate_context!())
        .expect("运行 tauri 应用程序时发生错误");
}
