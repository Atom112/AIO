// Project and Git domain Tauri command wrappers (mirrors commands/project.rs and commands/git.rs).
import { invoke } from '@tauri-apps/api/core';
import type { Project } from '../store/types';

/** List all projects. */
export const listProjects = () => invoke<Project[]>('list_projects');

/** Read the project's current Git branch (null if not a git repo). */
export const getGitBranch = (projectPath: string) =>
  invoke<string | null>('get_git_branch', { projectPath });

/** List the project's local Git branches. */
export const listGitBranches = (projectPath: string) =>
  invoke<string[]>('list_git_branches', { projectPath });

/** Switch to the given Git branch. */
export const switchGitBranch = (projectPath: string, branchName: string) =>
  invoke<string>('switch_git_branch', { projectPath, branchName });

/** Revert a batch of file changes (restores the fileChanges recorded by an Agent step). */
export const revertFileChangesBatch = (projectPath: string, filePaths: string[]) =>
  invoke<void>('revert_file_changes_batch', { projectPath, filePaths });

/** Revert a single file change. */
export const revertFileChange = (projectPath: string, filePath: string) =>
  invoke<void>('revert_file_change', { projectPath, filePath });
/** Permission decision outcome (mirrors core::permission::PermissionAction). */
export type PermissionAction = 'allow' | 'ask' | 'deny';

/** One custom permission rule (mirrors core::permission::PermissionRule, camelCase serde). */
export interface PermissionRule {
  id: string;
  toolPattern: string;
  serverId?: string;
  modes: string[];
  action: PermissionAction;
  pathPattern?: string;
  commandPrefix?: string;
  /** Session-only marker (never persisted by the settings editor). */
  session?: boolean;
  /** Approval-derived marker; command-prefix rules with this flag reject chain operators. */
  auto?: boolean;
  priority: number;
}

/** Repo-shipped `.aio/permissions.json` status: rules + host-confirmation state. */
export interface ProjectPermissionsStatus {
  /** The file ships rules at all (absent → nothing to confirm). */
  hasRules: boolean;
  /** The file's fingerprint is recorded in the out-of-repo trust store. */
  confirmed: boolean;
  /** Allow rules excluded from evaluation until the host confirms. */
  pendingAllowRules: PermissionRule[];
  /** Deny/Ask rules active regardless of confirmation (read-only view). */
  activeRestrictions: PermissionRule[];
}

/** Report the project's repo-shipped permission rules and confirmation state. */
export const getProjectPermissionsStatus = (projectId: string) =>
  invoke<ProjectPermissionsStatus>('get_project_permissions_status', { projectId });

/** Confirm the project's `.aio/permissions.json` (records the rules fingerprint out-of-repo; repo edits revoke). */
export const confirmProjectPermissions = (projectId: string) =>
  invoke<PermissionRule[]>('confirm_project_permissions', { projectId });

/** Editable view of the project's persisted custom permission rules. */
export interface ProjectPermissionsConfig {
  hasFile: boolean;
  confirmed: boolean;
  updatedAt: string;
  rules: PermissionRule[];
}

/** Read every persisted custom permission rule (including confirmed Allow rules). */
export const getProjectPermissionsConfig = (projectId: string) =>
  invoke<ProjectPermissionsConfig>('get_project_permissions_config', { projectId });

/** Replace the project's custom permission rules; the backend re-confirms the fingerprint. */
export const saveProjectPermissionsConfig = (projectId: string, rules: PermissionRule[]) =>
  invoke<ProjectPermissionsConfig>('save_project_permissions_config', { projectId, rules });

/** Validate and canonicalize a project path (returns validity + canonical path). */
export const validateProjectPath = (path: string) =>
  invoke<{ valid: boolean; reason: string; canonicalPath: string }>('validate_project_path', {
    path,
  });

/** List workspace-relative file paths for the composer's @ file references (bounded scan). */
export const listProjectFiles = (projectPath: string) =>
  invoke<string[]>('list_project_files', { projectPath });

/** List workspace-relative directories for the trust-directory autocomplete (bounded scan). */
export const listProjectDirs = (projectPath: string) =>
  invoke<string[]>('list_project_dirs', { projectPath });

/** Create a project and return it. */
export const createProject = (name: string, path: string) =>
  invoke<Project>('create_project', { name, path });

/** Delete a project. */
export const deleteProject = (id: string) => invoke<void>('delete_project', { id });

/** Open the project directory in the system file manager. */
export const openProjectDirectory = (path: string) =>
  invoke<void>('open_project_directory', { path });
