//! Windows toasts for [`crate::notify`]: from an unpackaged app (the AppUserModelID registered by
//! `tray::register_app_id`); clicks arrive via each toast's Activated event while the app runs (it keeps running in
//! the tray), so no COM activator is needed.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use windows::core::{Interface, HSTRING};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{ToastActivatedEventArgs, ToastNotification, ToastNotificationManager};

use crate::UserEvent;

fn xml_escape(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;") }

/// The toasts shown lately, kept alive: a toast's Activated event only fires while its object lives.
fn shown() -> &'static Mutex<VecDeque<ToastNotification>> {
    static S: std::sync::OnceLock<Mutex<VecDeque<ToastNotification>>> = std::sync::OnceLock::new();
    S.get_or_init(Default::default)
}

fn toast_xml(title: &str, text: &str, at_ms: i64, picture: Option<&Path>, launch: &str, live: Option<&str>) -> String {
    let ts = chrono::DateTime::from_timestamp_millis(at_ms).map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string()).unwrap_or_default();
    let img = picture.map(|p| format!(r#"<image src="{}"/>"#, xml_escape(&format!("file:///{}", p.display().to_string().replace('\\', "/"))))).unwrap_or_default();
    let actions = live.map(|sn| format!(r#"<actions><action content="Live" arguments="{}" activationType="foreground"/></actions>"#, xml_escape(&format!("live|{sn}")))).unwrap_or_default();
    format!(
        r#"<toast launch="{}" activationType="foreground" displayTimestamp="{ts}"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text>{img}</binding></visual>{actions}</toast>"#,
        xml_escape(launch),
        xml_escape(title),
        xml_escape(text)
    )
}

pub fn show(title: &str, text: &str, at_ms: i64, picture: Option<&Path>, group: Option<&str>, launch: &str, live: bool) -> Result<(), String> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let xml = toast_xml(title, text, at_ms, picture, launch, if live { group } else { None });
    let doc = XmlDocument::new().map_err(|e| e.to_string())?;
    doc.LoadXml(&HSTRING::from(xml)).map_err(|e| e.to_string())?;
    let toast = ToastNotification::CreateToastNotification(&doc).map_err(|e| e.to_string())?;
    // One group per camera (Windows replaces / clears them together); a tag per toast.
    if let Some(g) = group {
        let _ = toast.SetGroup(&HSTRING::from(g.chars().take(64).collect::<String>()));
    }
    let _ = toast.SetTag(&HSTRING::from(format!("e{}", SEQ.fetch_add(1, Ordering::Relaxed))));
    let _ = toast.Activated(&TypedEventHandler::<ToastNotification, windows::core::IInspectable>::new(|_, args| {
        // The button's arguments, or the toast's launch string.
        let a = args.ok().ok().and_then(|i| i.cast::<ToastActivatedEventArgs>().ok()).and_then(|a| a.Arguments().ok()).map(|h| h.to_string()).unwrap_or_default();
        crate::tray::post(UserEvent::Open(a));
        Ok(())
    }));
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(crate::tray::AUMID)).map_err(|e| e.to_string())?;
    notifier.Show(&toast).map_err(|e| e.to_string())?;
    let mut s = shown().lock().unwrap();
    s.push_back(toast);
    while s.len() > 50 {
        s.pop_front();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_is_escaped() {
        let x = toast_xml("Front <door>", "Tom & \"Jerry\"", 0, None, "ev|T1|5", Some("T1"));
        assert!(x.contains("Front &lt;door&gt;"));
        assert!(x.contains("Tom &amp; &quot;Jerry&quot;"));
        assert!(x.contains(r#"arguments="live|T1""#));
        assert!(x.contains("1970-01-01T00:00:00Z"));
    }

    /// The XML is one Windows takes (built, not shown).
    #[test]
    fn toast_builds() {
        let pic = std::env::temp_dir().join("x y.jpg");
        let doc = XmlDocument::new().unwrap();
        doc.LoadXml(&HSTRING::from(toast_xml("Front & back", "Someone has been spotted", 1_796_744_912_000, Some(pic.as_path()), "ev|T1|5", Some("T1")))).unwrap();
        ToastNotification::CreateToastNotification(&doc).unwrap();
    }
}
