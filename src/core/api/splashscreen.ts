// Splash-screen lifecycle Tauri command wrapper (mirrors commands/splashscreen.rs).
import { invoke } from '@tauri-apps/api/core';

/**
 * Close the splash window and reveal the main window.
 * Called once the main UI is fully loaded (Layout mount complete); failures are
 * ignored by callers — the failsafe timer in public/splashscreen.html covers the
 * case where this call never happens or fails.
 */
export const closeSplashscreen = () => invoke<void>('close_splashscreen');
