//! Page screenshots (`browser_screenshot`).
//!
//! Saves a PNG beside the profile data and returns its path — the tool-result
//! pipeline is text-only, so base64 never enters the model context. With a vision
//! model configured the PNG is also turned into a text description.

use std::path::Path;

use chromiumoxide::cdp::browser_protocol::page::CaptureScreenshotFormat;
use chromiumoxide::page::ScreenshotParams;
use chromiumoxide::Page;
use tauri::AppHandle;

use crate::core::browser::screenshots_dir;
use crate::ierr;
use crate::utils::computer::capture::prune_screenshots;
use crate::utils::computer::{Rect, UiWindow, VisionRoute};

/// Screenshots kept per profile (oldest deleted by filename order beyond this).
const KEEP_SCREENSHOTS: usize = 20;

/// Capture the page, store the PNG, and optionally describe it.
///
/// `project_id` selects the per-project screenshot directory. A failed
/// description never fails the tool: the saved path is still useful.
pub async fn capture(
    app: &AppHandle,
    project_id: Option<&str>,
    page: &Page,
    describe: bool,
    vision: Option<&VisionRoute>,
) -> Result<String, String> {
    let params: ScreenshotParams = ScreenshotParams::builder()
        .format(CaptureScreenshotFormat::Png)
        .build();
    let png = page
        .screenshot(params)
        .await
        .map_err(|e| ierr!("页面截图失败: {}", "Page screenshot failed: {}", e))?;
    let dir = screenshots_dir(app, project_id)?;
    let path = save_png(&dir, &png)?;
    let mut out = format!(
        "{}: {}",
        ierr!("截图已保存", "Screenshot saved"),
        path.display()
    );
    if describe {
        match vision {
            Some(route) => {
                let window = UiWindow {
                    id: 0,
                    pid: 0,
                    app_name: "AIO Browser".into(),
                    title: page.get_title().await.ok().flatten().unwrap_or_default(),
                    rect: Rect {
                        x: 0,
                        y: 0,
                        width: super::session::WINDOW_WIDTH as i32,
                        height: super::session::WINDOW_HEIGHT as i32,
                    },
                    minimized: false,
                    focused: true,
                };
                match crate::utils::computer::vision::describe(route, &png, &window).await {
                    Ok(text) => {
                        out.push_str("\n\n");
                        out.push_str(&text);
                    }
                    Err(e) => {
                        out.push_str(&ierr!(
                            "\n生成界面描述失败: {}",
                            "\nDescription failed: {}",
                            e
                        ));
                    }
                }
            }
            None => out.push_str(&ierr!(
                "\n（未配置视觉模型，请直接打开该文件查看）",
                "\n(No vision model configured; open the file to inspect it.)"
            )),
        }
    }
    Ok(out)
}

/// Write the PNG as `<unix_ms>.png` and prune old captures.
fn save_png(dir: &Path, png: &[u8]) -> Result<std::path::PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| {
        ierr!(
            "创建截图目录失败: {}",
            "Failed to create the screenshot directory: {}",
            e
        )
    })?;
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = dir.join(format!("{millis}.png"));
    std::fs::write(&path, png)
        .map_err(|e| ierr!("保存截图失败: {}", "Failed to save the screenshot: {}", e))?;
    prune_screenshots(dir, KEEP_SCREENSHOTS);
    Ok(path)
}
