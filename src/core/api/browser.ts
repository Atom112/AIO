// Browser-control settings commands (thin wrappers over `commands/browser.rs`).
import { invoke } from '@tauri-apps/api/core';
import type { BrowserConfig, BrowserInstallInfo, BrowserTestResult } from '../types/browser';

/** Load the persisted browser settings (defaults when the file is absent). */
export const loadBrowserConfig = () => invoke<BrowserConfig>('load_browser_config');

/** Validate + persist the settings; resolves to the normalized value. */
export const saveBrowserConfig = (config: BrowserConfig) =>
  invoke<BrowserConfig>('save_browser_config', { config });

/** Detect the auto-selected browser (Chrome/Edge/Chromium). */
export const detectBrowser = () => invoke<BrowserInstallInfo>('detect_browser');

/** Launch the auto-detected browser headless against a temp profile and report its version. */
export const testBrowser = () => invoke<BrowserTestResult>('test_browser');

/** Close every session and delete all profiles/screenshots (config is kept). */
export const resetBrowserProfiles = () => invoke<void>('reset_browser_profiles');
