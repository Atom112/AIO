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
  /** Run headless (no visible window) */
  headless: boolean;
  /** Allowed URL origins; empty allows all URLs */
  allowedOrigins: string[];
}

/** Test-launch result. */
export interface BrowserTestResult {
  version: string;
  path: string;
}
