// Browser-control settings commands (thin wrappers over `commands/browser.rs`).
import { invoke } from '@tauri-apps/api/core';
import type { BrowserConfig, BrowserInstallInfo, BrowserTestResult } from '../types/browser';

/** Load the persisted browser settings (defaults when the file is absent). */
export const loadBrowserConfig = () => invoke<BrowserConfig>('load_browser_config');

/** Validate + persist the settings; resolves to the normalized value. */
export const saveBrowserConfig = (config: BrowserConfig) =>
  invoke<BrowserConfig>('save_browser_config', { config });

/** Detect the browser for the given (possibly unsaved) settings. */
export const detectBrowser = (config: BrowserConfig) =>
  invoke<BrowserInstallInfo>('detect_browser', { config });

/** Launch the browser headless against a temp profile and report its version. */
export const testBrowser = (config: BrowserConfig) =>
  invoke<BrowserTestResult>('test_browser', { config });

/** Close every session and delete all profiles/screenshots (config is kept). */
export const resetBrowserProfiles = () => invoke<void>('reset_browser_profiles');
