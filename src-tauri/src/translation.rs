//! Local, user-initiated translation of reader text. No MIME, credentials,
//! network client or persistent cache crosses this boundary.
use std::{
    ffi::{CStr, c_char},
    sync::Mutex,
};
use tokio::sync::oneshot;

const FAILED: &str = "系统翻译未完成，请确认支持该语言并已下载语言包。";
type Reply = Result<Vec<String>, String>;

fn validate(source: &str, texts: &[String]) -> Result<(), String> {
    if source.is_empty()
        || source.len() > 32
        || !source.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-')
        || source
            .split('-')
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("zh"))
    {
        return Err("请选择中文以外的源语言".into());
    }
    if texts.is_empty()
        || texts.len() > 1024
        || texts.iter().any(|s| s.trim().is_empty() || s.len() > 8192)
        || texts.iter().map(String::len).sum::<usize>() > 512 * 1024
    {
        return Err("邮件过长或没有可翻译的文字".into());
    }
    Ok(())
}

struct Pending {
    id: u64,
    count: usize,
    tx: oneshot::Sender<Reply>,
}

// Both admission and cancellation run on the main thread. Keep the latest
// sequence even after completion: asynchronous IPC can deliver a start after
// its cancellation, or after a newer translation has already finished.
#[derive(Default)]
struct ReaderRequests {
    latest: u64,
    active: Option<Pending>,
}

impl ReaderRequests {
    fn start(&mut self, job: Pending) -> bool {
        if job.id <= self.latest {
            return false;
        }
        self.latest = job.id;
        self.active = Some(job);
        true
    }

    fn cancel(&mut self, id: u64) -> bool {
        self.latest = self.latest.max(id);
        self.take(id).is_some()
    }

    fn take(&mut self, id: u64) -> Option<Pending> {
        self.active.take_if(|job| job.id == id)
    }
}

static REQUESTS: Mutex<ReaderRequests> = Mutex::new(ReaderRequests {
    latest: 0,
    active: None,
});

extern "C" fn completed(id: u64, json: *const c_char) {
    let Ok(mut requests) = REQUESTS.lock() else {
        return;
    };
    let Some(job) = requests.take(id) else { return };
    drop(requests);
    let result = if json.is_null() {
        None
    } else {
        // SAFETY: Swift lends a NUL-terminated string only during this callback.
        let bytes = unsafe { CStr::from_ptr(json) }.to_bytes();
        serde_json::from_slice::<Vec<String>>(bytes)
            .ok()
            .filter(|texts| texts.len() == job.count && texts.iter().all(|s| !s.trim().is_empty()))
    };
    let _ = job.tx.send(result.ok_or_else(|| FAILED.to_owned()));
}

#[cfg(target_os = "macos")]
pub mod apple {
    use super::*;
    use std::{
        ffi::{CString, c_void},
        time::Duration,
    };
    use tauri::WebviewWindow;

    unsafe extern "C" {
        fn mb_translation_available() -> bool;
        fn mb_translation_language(sample: *const c_char, output: *mut c_char, capacity: isize);
        fn mb_translate(
            window: *mut c_void,
            id: u64,
            json: *const c_char,
            reply: extern "C" fn(u64, *const c_char),
        );
        fn mb_cancel_translation(id: u64);
    }

    #[tauri::command]
    pub fn apple_translation_available() -> bool {
        unsafe { mb_translation_available() }
    }

    #[tauri::command]
    pub async fn apple_translation_language(sample: String) -> Result<String, String> {
        if sample.len() > 16 * 1024 {
            return Err("语言样本过长".into());
        }
        let input = CString::new(sample).map_err(|_| "语言样本无效")?;
        tokio::task::spawn_blocking(move || {
            let mut output = [0 as c_char; 64];
            // SAFETY: strlcpy writes at most capacity bytes, including the NUL.
            unsafe {
                mb_translation_language(input.as_ptr(), output.as_mut_ptr(), output.len() as isize);
                CStr::from_ptr(output.as_ptr())
                    .to_string_lossy()
                    .into_owned()
            }
        })
        .await
        .map_err(|_| "无法识别语言".into())
    }

    #[tauri::command]
    pub fn cancel_apple_translation(window: WebviewWindow, request_id: u64) -> Result<(), String> {
        if window.label() != "main" {
            return Err("仅支持主窗口".into());
        }
        window
            .run_on_main_thread(move || {
                let active = REQUESTS.lock().is_ok_and(|mut q| q.cancel(request_id));
                // Swift can call completed synchronously. Never hold the lock across FFI.
                if active {
                    unsafe {
                        mb_cancel_translation(request_id);
                    }
                }
            })
            .map_err(|_| "无法取消翻译".into())
    }

    #[tauri::command]
    pub async fn apple_translate(
        window: WebviewWindow,
        request_id: u64,
        source: String,
        texts: Vec<String>,
    ) -> Reply {
        if window.label() != "main" || !apple_translation_available() {
            return Err("系统翻译需要 macOS 15 或更高版本".into());
        }
        validate(&source, &texts)?;
        let count = texts.len();
        let json =
            CString::new(serde_json::json!({ "source": source, "texts": texts }).to_string())
                .map_err(|_| "翻译文本无效")?;
        let (tx, rx) = oneshot::channel();
        let reader = window.clone();
        window
            .run_on_main_thread(move || {
                let Ok(ptr) = reader.ns_window() else { return };
                if ptr.is_null() {
                    return;
                }
                let pending = Pending {
                    id: request_id,
                    count,
                    tx,
                };
                if !REQUESTS.lock().is_ok_and(|mut q| q.start(pending)) {
                    return;
                }
                // SAFETY: the live NSWindow is only accessed on its own main
                // thread. Swift decodes the entire payload before returning.
                unsafe {
                    mb_translate(ptr, request_id, json.as_ptr(), completed);
                }
            })
            .map_err(|_| "无法启动系统翻译")?;
        match tokio::time::timeout(Duration::from_secs(300), rx).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => Err("翻译已结束".into()),
            Err(_) => {
                let _ = cancel_apple_translation(window, request_id);
                Err("翻译超时，请确认语言包已下载后重试".into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn validate_reader_limits() {
        assert!(validate("en", &["A letter".into()]).is_ok());
        assert!(validate("zh-Hans", &["你好".into()]).is_err());
        assert!(validate("en", &["x".repeat(8193)]).is_err());
        assert!(validate("en", &vec!["a".into(); 1025]).is_err());
        assert!(validate("en", &vec!["a".repeat(8192); 65]).is_err());
    }

    fn pending(id: u64) -> Pending {
        Pending {
            id,
            count: 1,
            tx: oneshot::channel().0,
        }
    }

    #[test]
    fn cancellation_before_start_blocks_late_admission() {
        let mut q = ReaderRequests::default();
        assert!(!q.cancel(10));
        assert!(!q.start(pending(10)));
        assert!(q.start(pending(11)));
        assert!(q.cancel(11));
        assert!(!q.start(pending(11)));
        assert!(q.active.is_none());
    }

    #[test]
    fn reordered_starts_and_stale_cancels_never_displace_a_newer_job() {
        let mut q = ReaderRequests::default();
        assert!(q.start(pending(10)));
        assert!(q.start(pending(12)));
        assert!(!q.start(pending(11)));
        assert!(!q.cancel(10));
        assert!(q.take(10).is_none());
        assert!(q.take(12).is_some());
        assert!(!q.start(pending(11)));
        assert!(!q.start(pending(12)));
        assert!(q.start(pending(13)));
    }

    #[test]
    fn ignore_late_duplicate_and_malformed_swift_responses() {
        for (data, ok) in [
            (r#"["已收到"]"#, true),
            ("[]", false),
            ("bad", false),
            ("", false),
        ] {
            let (tx, mut rx) = oneshot::channel();
            REQUESTS.lock().unwrap().active = Some(Pending {
                id: 42,
                count: 1,
                tx,
            });
            let json = CString::new(data).unwrap();
            completed(41, json.as_ptr());
            assert!(rx.try_recv().is_err());
            completed(
                42,
                if data.is_empty() {
                    std::ptr::null()
                } else {
                    json.as_ptr()
                },
            );
            completed(42, std::ptr::null());
            assert_eq!(rx.try_recv().unwrap().is_ok(), ok);
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn apple_bridge_recognizes_an_english_message() {
        if apple::apple_translation_available() {
            let language = apple::apple_translation_language(
                "Please confirm your subscription by clicking the link in this email.".into(),
            )
            .await
            .unwrap();
            assert_eq!(language, "en");
        }
    }
}
