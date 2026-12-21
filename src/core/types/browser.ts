/**
 * Browser-control settings types (mirrors `core/browser.rs`).
 *
 * The browser is a separate Chrome/Edge process with an isolated persistent
 * profile per project; these types only carry the settings surface.
 */

/** Browser settings (`browser/config.json`). */
export interface BrowserConfig {
  /** Whether browser tools are injected into the main agent */
  enabled: boolean;
  /** Explicit executable path; empty means auto-detect */
  executablePath: string;
  /** Run headless (no visible window) */
  headless: boolean;
  /** Explicit origin allowlist; empty means public origins + loopback */
  allowedOrigins: string[];
}

/** Auto-detection result. */
export interface BrowserInstallInfo {
  found: boolean;
  path: string | null;
  version: string | null;
}

/** Test-launch result. */
export interface BrowserTestResult {
  version: string;
  path: string;
}
