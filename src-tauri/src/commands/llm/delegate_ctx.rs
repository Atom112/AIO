//! Delegate parameter packing (stage-4 item 1, sub-goal 3/5: the delegate
//! argument-packing factory).
//!
//! `handle_delegate_task` / `handle_delegate_tasks` previously each took 17
//! independent parameters, 15 of which were the "inherited execution context"
//! cloned one by one in the main loop and passed positionally. The main loop's
//! three call sites (background delegation / single-task delegation / batch
//! delegation) each maintained a 17-line clone waterfall plus an argument
//! waterfall, and every new context field meant synchronizing 2 function
//! signatures + 3 call sites. This struct packs the inherited context into a
//! single value: the main loop builds one `DelegateContext`, call signatures
//! shrink to `(ctx, arguments)`, and a new context field is one struct
//! definition change.

use crate::core::models::{AgentMode, CustomSubagentProfile, ProfileModelOverride};
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

/// Inherited execution context (owned: the main loop builds it once and can
/// move it whole into a background task; every field handle is a cheap Arc
/// clone).
#[derive(Clone)]
pub(crate) struct DelegateContext {
    pub window: tauri::Window,
    pub app: tauri::AppHandle,
    pub client: reqwest::Client,
    pub api_url: String,
    pub api_key: String,
    pub model: String,
    pub parent_assistant_id: String,
    pub parent_topic_id: String,
    pub project_id: Option<String>,
    pub agent_mode: AgentMode,
    pub token: CancellationToken,
    pub profile_model_overrides: Vec<ProfileModelOverride>,
    pub custom_profiles: Vec<CustomSubagentProfile>,
    pub mcp_server_ids: Vec<String>,
    pub semaphore: Arc<Semaphore>,
    pub locale: String,
    /// Turn-scoped approval guard inherited by the subagent: a subagent spawned from a
    /// collaboration guest turn must also force host approval for every tool call.
    pub approval_policy: crate::core::permission::TurnApprovalPolicy,
}
