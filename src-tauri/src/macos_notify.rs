//! Pure event-driven macOS notifications via a single `NSUserNotificationCenterDelegate`.
//!
//! Avoids `tauri-plugin-notification` / `notify-rust` / `mac-notification-sys` on macOS,
//! which spawn one blocked OS thread and one 0.5s repeating `NSTimer` polling
//! `deliveredNotifications` over XPC per unclicked banner ($O(N^2)$ CPU in `usernoted`
//! and the main thread over multi-day uptime).

use std::{
    collections::HashMap,
    sync::{
        Once, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use objc2::{
    MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{AnyObject, ProtocolObject},
};
#[allow(deprecated)]
use objc2_foundation::{
    NSBundle, NSDictionary, NSObject, NSObjectProtocol, NSString, NSUserNotification,
    NSUserNotificationCenter, NSUserNotificationCenterDelegate,
};
use tauri::AppHandle;

use crate::notification_route::Target;

const KEY_ACCOUNT_ID: &str = "accountId";
const KEY_FOLDER: &str = "folder";
const KEY_UID: &str = "uid";
const KEY_RECEIVE_EPOCH: &str = "receiveEpoch";
const KEY_UID_VALIDITY: &str = "uidValidity";

static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();
static UNBUNDLED_WARNED: Once = Once::new();
static DELEGATE_INSTALLED: AtomicBool = AtomicBool::new(false);

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MailBeaconNotificationDelegate"]
    struct MailBeaconNotificationDelegate;

    unsafe impl NSObjectProtocol for MailBeaconNotificationDelegate {}

    #[allow(deprecated)]
    unsafe impl NSUserNotificationCenterDelegate for MailBeaconNotificationDelegate {
        #[unsafe(method(userNotificationCenter:shouldPresentNotification:))]
        fn should_present(
            &self,
            _center: &NSUserNotificationCenter,
            _notification: &NSUserNotification,
        ) -> bool {
            true
        }

        #[unsafe(method(userNotificationCenter:didActivateNotification:))]
        fn did_activate(
            &self,
            center: &NSUserNotificationCenter,
            notification: &NSUserNotification,
        ) {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                handle_activated(center, notification);
            }));
        }
    }
);

impl MailBeaconNotificationDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(());
        // SAFETY: `NSObject`'s designated initializer `init` is valid for a subclass with `()` ivars.
        unsafe { msg_send![super(this), init] }
    }
}

fn has_bundle_identifier() -> bool {
    autoreleasepool(|_| NSBundle::mainBundle().bundleIdentifier().is_some())
}

fn warn_unbundled_once() {
    UNBUNDLED_WARNED.call_once(|| {
        eprintln!(
            "当前进程缺少 macOS App Bundle 标识（开发模式），已跳过系统通知注册与投递以避免异常"
        );
    });
}

#[allow(deprecated)]
fn ensure_delegate_on_main(mtm: MainThreadMarker) {
    if DELEGATE_INSTALLED.swap(true, Ordering::AcqRel) {
        return;
    }
    let delegate = MailBeaconNotificationDelegate::new(mtm);
    let center = NSUserNotificationCenter::defaultUserNotificationCenter();
    // SAFETY: `delegate` is intentionally leaked for the process lifetime via `mem::forget`
    // because `NSUserNotificationCenter.delegate` is an unretained raw pointer and must
    // never dangle even during main-thread TLS/exit teardown.
    unsafe {
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    }
    std::mem::forget(delegate);
}

/// Install the single global macOS notification delegate on the main thread during app setup.
pub(crate) fn install(app: &AppHandle) {
    let _ = APP_HANDLE.set(app.clone());
    if !has_bundle_identifier() {
        warn_unbundled_once();
        return;
    }
    if let Some(mtm) = MainThreadMarker::new() {
        autoreleasepool(|_| ensure_delegate_on_main(mtm));
        return;
    }
    let _ = app.run_on_main_thread(|| {
        if let Some(mtm) = MainThreadMarker::new() {
            autoreleasepool(|_| ensure_delegate_on_main(mtm));
        }
    });
}

/// Deliver a macOS notification asynchronously on the main thread without spawning
/// per-notification threads or timers.
#[allow(deprecated)]
pub(crate) fn show(app: &AppHandle, title: &str, body: &str, target: Option<&Target>) {
    let _ = APP_HANDLE.set(app.clone());
    if !has_bundle_identifier() {
        warn_unbundled_once();
        return;
    }
    let title = title.to_owned();
    let body = body.to_owned();
    let pairs = target.map(target_to_pairs);
    let deliver = move || {
        autoreleasepool(|_| {
            if let Some(mtm) = MainThreadMarker::new() {
                ensure_delegate_on_main(mtm);
            }
            let notification = NSUserNotification::new();
            notification.setTitle(Some(&NSString::from_str(&title)));
            notification.setInformativeText(Some(&NSString::from_str(&body)));
            notification.setHasActionButton(false);
            if let Some(pairs) = pairs.as_deref() {
                let dict = build_user_info(pairs);
                // SAFETY: `dict` maps `NSString` keys to `NSString` values (property-list types).
                unsafe {
                    notification.setUserInfo(Some(&dict));
                }
            }
            NSUserNotificationCenter::defaultUserNotificationCenter()
                .deliverNotification(&notification);
        });
    };
    if MainThreadMarker::new().is_some() {
        deliver();
    } else {
        let _ = app.run_on_main_thread(deliver);
    }
}

#[allow(deprecated)]
fn handle_activated(center: &NSUserNotificationCenter, notification: &NSUserNotification) {
    center.removeDeliveredNotification(notification);
    let Some(app) = APP_HANDLE.get() else {
        return;
    };
    crate::show_main_window(app);
    let Some(user_info) = notification.userInfo() else {
        return;
    };
    let map = extract_user_info(&user_info);
    let Some(target) = parse_target_from_map(&map) else {
        return;
    };
    crate::deliver_notification_target(app, target);
}

fn target_to_pairs(target: &Target) -> Vec<(&'static str, String)> {
    let mut pairs = Vec::with_capacity(5);
    pairs.push((KEY_ACCOUNT_ID, target.account_id.clone()));
    pairs.push((KEY_FOLDER, target.folder.clone()));
    if let Some(uid) = target.uid.filter(|&uid| uid > 0) {
        pairs.push((KEY_UID, uid.to_string()));
    }
    if target.receive_epoch > 0 {
        pairs.push((KEY_RECEIVE_EPOCH, target.receive_epoch.to_string()));
    }
    if let Some(validity) = target.uid_validity.filter(|&v| v > 0) {
        pairs.push((KEY_UID_VALIDITY, validity.to_string()));
    }
    pairs
}

fn parse_target_from_map(map: &HashMap<String, String>) -> Option<Target> {
    let account_id = map.get(KEY_ACCOUNT_ID)?.trim();
    let folder = map.get(KEY_FOLDER)?.trim();
    if account_id.is_empty() || folder.is_empty() {
        return None;
    }
    let receive_epoch = map
        .get(KEY_RECEIVE_EPOCH)
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&v| v > 0)?;
    let uid = match map.get(KEY_UID) {
        Some(raw) if !raw.trim().is_empty() => {
            Some(raw.trim().parse::<u32>().ok().filter(|&v| v > 0)?)
        }
        _ => None,
    };
    let uid_validity = match map.get(KEY_UID_VALIDITY) {
        Some(raw) if !raw.trim().is_empty() => {
            Some(raw.trim().parse::<u32>().ok().filter(|&v| v > 0)?)
        }
        _ => None,
    };
    Some(Target {
        account_id: account_id.to_owned(),
        folder: folder.to_owned(),
        uid,
        receive_epoch,
        uid_validity,
    })
}

fn build_user_info(pairs: &[(&str, String)]) -> Retained<NSDictionary<NSString, AnyObject>> {
    let keys: Vec<Retained<NSString>> = pairs.iter().map(|(k, _)| NSString::from_str(k)).collect();
    let vals: Vec<Retained<NSString>> = pairs.iter().map(|(_, v)| NSString::from_str(v)).collect();
    let key_refs: Vec<&NSString> = keys.iter().map(Retained::as_ref).collect();
    let val_refs: Vec<&AnyObject> = vals
        .iter()
        .map(|v| {
            let obj: &NSObject = v.as_ref();
            obj.as_ref()
        })
        .collect();
    NSDictionary::from_slices(&key_refs, &val_refs)
}

fn extract_user_info(dict: &NSDictionary<NSString, AnyObject>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for key in [
        KEY_ACCOUNT_ID,
        KEY_FOLDER,
        KEY_UID,
        KEY_RECEIVE_EPOCH,
        KEY_UID_VALIDITY,
    ] {
        let ns_key = NSString::from_str(key);
        if let Some(value) = dict.objectForKey(&ns_key)
            && let Some(text) = value.downcast_ref::<NSString>()
        {
            map.insert(key.to_owned(), text.to_string());
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_round_trips_through_pairs_and_nsdictionary() {
        let full = Target {
            account_id: "acct-1".into(),
            folder: "工作/收件箱".into(),
            uid: Some(42),
            receive_epoch: 3,
            uid_validity: Some(99),
        };
        let pairs = target_to_pairs(&full);
        let dict = build_user_info(&pairs);
        let parsed = parse_target_from_map(&extract_user_info(&dict));
        assert_eq!(parsed, Some(full));

        let summary = Target {
            account_id: "acct-2".into(),
            folder: "INBOX".into(),
            uid: None,
            receive_epoch: 1,
            uid_validity: None,
        };
        let dict = build_user_info(&target_to_pairs(&summary));
        assert_eq!(
            parse_target_from_map(&extract_user_info(&dict)),
            Some(summary)
        );
    }

    #[test]
    fn empty_or_invalid_user_info_returns_none_for_reminder_or_corrupt_payloads() {
        let empty: HashMap<String, String> = HashMap::new();
        assert_eq!(parse_target_from_map(&empty), None);

        let missing_epoch = HashMap::from([
            (KEY_ACCOUNT_ID.into(), "acct-1".into()),
            (KEY_FOLDER.into(), "INBOX".into()),
        ]);
        assert_eq!(parse_target_from_map(&missing_epoch), None);

        let bad_uid = HashMap::from([
            (KEY_ACCOUNT_ID.into(), "acct-1".into()),
            (KEY_FOLDER.into(), "INBOX".into()),
            (KEY_RECEIVE_EPOCH.into(), "1".into()),
            (KEY_UID.into(), "0".into()),
        ]);
        assert_eq!(parse_target_from_map(&bad_uid), None);

        let non_numeric_uid = HashMap::from([
            (KEY_ACCOUNT_ID.into(), "acct-1".into()),
            (KEY_FOLDER.into(), "INBOX".into()),
            (KEY_RECEIVE_EPOCH.into(), "1".into()),
            (KEY_UID.into(), "abc".into()),
        ]);
        assert_eq!(parse_target_from_map(&non_numeric_uid), None);
    }

    #[test]
    #[allow(deprecated)]
    fn nsusernotification_preserves_user_info_without_delivering() {
        autoreleasepool(|_| {
            let target = Target {
                account_id: "acct-9".into(),
                folder: "INBOX".into(),
                uid: Some(777),
                receive_epoch: 2,
                uid_validity: Some(12345),
            };
            let n = NSUserNotification::new();
            n.setTitle(Some(&NSString::from_str("发件人")));
            n.setInformativeText(Some(&NSString::from_str("主题")));
            let dict = build_user_info(&target_to_pairs(&target));
            unsafe {
                n.setUserInfo(Some(&dict));
            }
            let stored = n.userInfo().expect("userInfo should round-trip");
            assert_eq!(
                parse_target_from_map(&extract_user_info(&stored)),
                Some(target)
            );
        });
    }
}
