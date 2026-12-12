//! Notifications on macOS (the UserNotifications framework): the camera's name, what happened, the event's picture
//! (unless text only is chosen), grouped per camera, with a Live button. A click brings the window back and opens what
//! it's about ([`crate::notify::parse_link`]).
//!
//! They need the app bundle (its identity is the bundle's): a run outside it (`cargo run`) shows none and says so.
//! Permission is asked for once, by macOS, the first time; System Settings → Notifications changes it later.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread};
use objc2_foundation::{NSArray, NSBundle, NSError, NSSet, NSString, NSURL};
use objc2_user_notifications::*;

use crate::UserEvent;

const CATEGORY: &str = "camera";
const LIVE: &str = "live";

define_class!(
    // Hears clicks (and lets notifications show while eufyX is in front).
    #[unsafe(super(NSObject))]
    #[name = "EufyxNotificationDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(&self, _center: &UNUserNotificationCenter, response: &UNNotificationResponse, handler: &block2::DynBlock<dyn Fn()>) {
            // The request's identifier carries what to open: "<n>#<launch>#<live link>".
            let id = response.notification().request().identifier().to_string();
            let mut parts = id.splitn(3, '#').skip(1);
            let (launch, live) = (parts.next().unwrap_or("show"), parts.next().unwrap_or(""));
            let action = response.actionIdentifier().to_string();
            let link = if action == LIVE && !live.is_empty() { live } else { launch };
            crate::tray::post(UserEvent::Open(link.to_string()));
            handler.call(());
        }

        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(&self, _center: &UNUserNotificationCenter, _n: &UNNotification, handler: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>) {
            handler.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List | UNNotificationPresentationOptions::Sound,));
        }
    }
);

impl Delegate {
    fn new() -> Retained<Self> { unsafe { msg_send![Self::alloc(), init] } }
}

/// The notification centre, set up once (delegate, the Live button, permission); None outside the app bundle.
fn center() -> Option<Retained<UNUserNotificationCenter>> {
    static READY: OnceLock<bool> = OnceLock::new();
    let bundled = *READY.get_or_init(|| {
        if NSBundle::mainBundle().bundleIdentifier().is_none() {
            return false;
        }
        let c = UNUserNotificationCenter::currentNotificationCenter();
        // (The centre holds its delegate weakly: this one lives as long as the app.)
        let d = Box::leak(Box::new(Delegate::new()));
        c.setDelegate(Some(ProtocolObject::from_ref(&**d)));
        let live = UNNotificationAction::actionWithIdentifier_title_options(&NSString::from_str(LIVE), &NSString::from_str("Live"), UNNotificationActionOptions::Foreground);
        let cat = UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
            &NSString::from_str(CATEGORY),
            &NSArray::from_retained_slice(&[live]),
            &NSArray::new(),
            UNNotificationCategoryOptions::empty(),
        );
        c.setNotificationCategories(&NSSet::from_retained_slice(&[cat]));
        let asked = RcBlock::new(|_granted: Bool, _err: *mut NSError| {});
        c.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound, &asked);
        true
    });
    bundled.then(UNUserNotificationCenter::currentNotificationCenter)
}

/// Ask for permission now (at start, while notifications are on), so the first event isn't the one that asks.
pub fn prepare() { let _ = center(); }

/// Show a notification. `group`: the camera (its notifications stack together); `launch`: what a click opens; `live`:
/// offer the Live button (for the camera in `group`). macOS shows its own delivery time, not `_at_ms`.
pub fn show(title: &str, text: &str, _at_ms: i64, picture: Option<&Path>, group: Option<&str>, launch: &str, live: bool) -> Result<(), String> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let c = center().ok_or("notifications need eufyX.app (this copy runs outside it)")?;
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(text));
    content.setSound(Some(&UNNotificationSound::defaultSound()));
    if let Some(g) = group {
        content.setThreadIdentifier(&NSString::from_str(g));
    }
    let live_link = match (live, group) {
        (true, Some(sn)) => {
            content.setCategoryIdentifier(&NSString::from_str(CATEGORY));
            format!("live|{sn}")
        }
        _ => String::new(),
    };
    if let Some(p) = picture {
        // (macOS moves the file into its own store.)
        let url = NSURL::fileURLWithPath(&NSString::from_str(&p.display().to_string()));
        if let Ok(a) = unsafe { UNNotificationAttachment::attachmentWithIdentifier_URL_options_error(&NSString::from_str("picture"), &url, None) } {
            content.setAttachments(&NSArray::from_retained_slice(&[a]));
        }
    }
    let id = format!("{}#{launch}#{live_link}", SEQ.fetch_add(1, Ordering::Relaxed));
    let req = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(&id), &content, None);
    c.addNotificationRequest_withCompletionHandler(&req, None);
    Ok(())
}
