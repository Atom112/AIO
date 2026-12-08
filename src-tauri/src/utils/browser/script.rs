//! Arbitrary page-script execution (`browser_script`, Danger mode only).
//!
//! This is the escape hatch for pages the ref/action model cannot drive. It runs
//! in the page's main world with the page's own privileges, which is why the tool
//! is injected only in the full-permission (Danger) tier and never derives an
//! "always allow" rule.

use std::time::Duration;

use chromiumoxide::cdp::js_protocol::runtime::EvaluateParams;
use chromiumoxide::Page;

use crate::ierr;

/// Cap for the submitted script source.
pub const CODE_MAX: usize = 20_000;

/// Evaluate `code` as an async IIFE and return the JSON envelope.
///
/// The wrapper catches page errors and reports them as `{ok:false,error}` text so
/// a thrown exception does not look like a transport failure.
pub async fn execute(page: &Page, code: &str, timeout_ms: u64) -> Result<String, String> {
    let expression = format!(
        r#"(async () => {{
  try {{
    const __r = await (async () => {{ {code} }})();
    return JSON.stringify({{ ok: true, result: __r === undefined ? null : __r }});
  }} catch (e) {{
    return JSON.stringify({{ ok: false, error: String((e && e.stack) || e) }});
  }}
}})()"#
    );
    let mut params = EvaluateParams::new(expression);
    params.await_promise = Some(true);
    params.return_by_value = Some(true);
    let fut = page.evaluate(params);
    let result = match tokio::time::timeout(Duration::from_millis(timeout_ms.clamp(1_000, 30_000)), fut)
        .await
    {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            return Err(ierr!(
                "页面脚本执行失败: {}",
                "Page script execution failed: {}",
                e
            ))
        }
        Err(_) => {
            return Err(ierr!(
                "页面脚本超时（{}ms）；脚本可能仍在页面中运行，请勿自动重试",
                "The page script timed out ({}ms); it may still be running in the page — do not retry it automatically",
                timeout_ms
            ))
        }
    };
    match result.into_value::<String>() {
        Ok(text) => Ok(text),
        Err(_) => Err(ierr!(
            "页面脚本返回了非文本结果，无法序列化",
            "The page script returned a non-text result that cannot be serialized"
        )),
    }
}
