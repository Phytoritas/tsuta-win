//! Never poll notification history. WpnUserService may write to disk on each enumeration.
mod published;
#[cfg(test)]
mod tests;

use crate::counts::Woke;
use crate::courier::{Courier, Reader, Teller};
use crate::windows::{self as apps, Program, Target};
use crate::{Event, Sink, Trouble, WindowId};
use std::time::Duration;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::Management::{
    UserNotificationListener as Listener, UserNotificationListenerAccessStatus as Access,
};
use windows::UI::Notifications::{
    KnownNotificationBindings, NotificationKinds, UserNotification, UserNotificationChangedKind,
};
use windows::core::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub id: u32,
    /// Windows ticks. A new toast can reuse an old id.
    pub stamp: i64,
}

#[derive(Clone)]
pub struct Alert {
    pub key: Key,
    pub app: String,
    pub name: String,
    pub title: String,
    pub body: String,
}

impl Alert {
    pub fn seconds(&self) -> u64 {
        (self.key.stamp / 10_000_000 - 11_644_473_600).max(0) as u64
    }
}

// Even a debug dump of a shell event must never include the sender or message.
impl std::fmt::Debug for Alert {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Alert")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    Read,
    Open(Key, Option<WindowId>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    Unspecified,
    Access,
    Read,
    Open,
    Remove,
}

#[derive(Clone)]
pub struct Banner {
    pub name: String,
    pub source: BannerSource,
}

#[derive(Clone)]
pub enum BannerSource {
    Toast {
        app: String,
        key: Option<Key>,
    },
    /// A tray balloon has a callback instead of an entry in notification history.
    Balloon(super::tray::Balloon),
}

impl std::fmt::Debug for Banner {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Banner")
    }
}

#[derive(Clone, Debug)]
pub enum Change {
    Added,
    Banner(Banner),
    Removed(u32),
    Answer(u64, Wish, std::result::Result<Vec<Alert>, Problem>),
    /// Windows was asked to forget these. The second list holds the ones it still has.
    Dismissed(Vec<Key>, Vec<Key>),
}

enum News {
    Request(u64, Wish),
    Dismiss(Vec<Key>),
    Added,
    Delivered(String),
    Removed(u32),
}

pub struct Alerts {
    courier: Courier<News>,
}

fn permission(status: Result<Access>) -> std::result::Result<(), Problem> {
    match status {
        Ok(Access::Allowed) => Ok(()),
        Ok(Access::Unspecified) => Err(Problem::Unspecified),
        _ => Err(Problem::Access),
    }
}

/// Windows must start the consent prompt on the UI thread. Never block it waiting for the answer.
pub fn request_access(
    done: impl FnOnce(std::result::Result<(), Problem>) + Send + 'static,
) -> Result<()> {
    Listener::Current()?
        .RequestAccessAsync()?
        .when(move |status| done(permission(status)))
}

impl Alerts {
    pub(crate) fn start(sink: Sink, trouble: Trouble) -> std::io::Result<Self> {
        let courier = Courier::start(
            "notifications",
            move |teller| {
                let mut watch = Watch {
                    sink,
                    _delivery: crate::desktop::active()
                        .then(|| published::Delivery::watch(teller.clone()))
                        .flatten(),
                    last: (now_ticks(), u32::MAX),
                    teller,
                    subscription: None,
                };
                // Permission can change while the bar runs. Try again on the next visit.
                let _ = watch.connect();
                Ok(watch)
            },
            trouble,
        )?;
        Ok(Self { courier })
    }
    pub fn ask(&self, visit: u64, wish: Wish) {
        self.courier.tell(News::Request(visit, wish))
    }
    /// Names each one, because clearing the whole list would take newer ones along that nobody has seen.
    pub fn dismiss(&self, keys: Vec<Key>) {
        self.courier.tell(News::Dismiss(keys))
    }
}

struct Subscription {
    listener: Listener,
    token: Option<i64>,
    _published: Option<published::Signal>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(token) = self.token {
            let _ = self.listener.RemoveNotificationChanged(token);
        }
    }
}

struct Watch {
    sink: Sink,
    teller: Teller<News>,
    subscription: Option<Subscription>,
    _delivery: Option<published::Delivery>,
    last: (i64, u32),
}

fn now_ticks() -> i64 {
    let time = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
    (i64::from(time.dwHighDateTime) << 32) | i64::from(time.dwLowDateTime)
}

fn enabled(path: &str, name: &str) -> bool {
    use windows::Win32::System::Registry::*;
    use windows::core::HSTRING;
    let mut value = 0u32;
    let mut size = size_of_val(&value) as u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(path),
            &HSTRING::from(name),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    }
    .is_err()
        || value != 0
}

pub(super) fn notifications_enabled() -> bool {
    enabled(
        r"Software\Microsoft\Windows\CurrentVersion\PushNotifications",
        "ToastEnabled",
    )
}

fn wants_banner(app: &str) -> bool {
    let path = format!(r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings\{app}");
    notifications_enabled() && enabled(&path, "Enabled") && enabled(&path, "ShowBanner")
}

fn toast(
    app: String,
    key: Option<Key>,
    info: Option<windows::ApplicationModel::AppInfo>,
) -> Option<Banner> {
    if !wants_banner(&app) {
        return None;
    }
    let name = info
        .and_then(|i| i.DisplayInfo().and_then(|d| d.DisplayName()).ok())
        .unwrap_or_default()
        .to_string_lossy();
    Some(Banner {
        name,
        source: BannerSource::Toast { app, key },
    })
}

fn fresh(last: &mut (i64, u32), position: (i64, u32), now: i64) -> bool {
    if position <= *last || now.abs_diff(position.0) > 150_000_000 {
        return false;
    }
    *last = position;
    true
}

impl Watch {
    // Never poll history. Only inspect keys after an arrival and read the
    // newest item once, even if WinRT and the delivery signal both fire.
    fn banner(&mut self, delivered: Option<String>) -> Option<Banner> {
        let items = self.connect().ok().and_then(|listener| {
            listener
                .GetNotificationsAsync(NotificationKinds::Toast)
                .ok()?
                .join()
                .ok()
        });
        let newest = items
            .into_iter()
            .flatten()
            .filter_map(|item| {
                let k = key(&item).ok()?;
                Some(((k.stamp, k.id), item))
            })
            .max_by_key(|entry| entry.0);
        let Some((position, item)) = newest else {
            // Delivery identifies the app, never the contents. Only use a real
            // delivery in this session, not a submission or an anonymous wakeup.
            let app = delivered?;
            let info = windows::ApplicationModel::AppInfo::GetFromAppUserModelId(
                &windows::core::HSTRING::from(&app),
            )
            .ok();
            return toast(app, None, info);
        };
        if !fresh(&mut self.last, position, now_ticks()) {
            return None;
        }
        let info = item.AppInfo().ok()?;
        let app = info.AppUserModelId().ok()?.to_string_lossy();
        toast(
            app,
            Some(Key {
                stamp: position.0,
                id: position.1,
            }),
            Some(info),
        )
    }

    fn connect(&mut self) -> std::result::Result<&Listener, Problem> {
        let listener = match self.subscription.as_ref() {
            Some(sub) => sub.listener.clone(),
            None => Listener::Current().map_err(|_| Problem::Access)?,
        };
        if let Err(problem) = permission(listener.GetAccessStatus()) {
            self.subscription = None;
            return Err(problem);
        }
        let sub = self.subscription.get_or_insert_with(|| {
            let own = self.teller.clone();
            let token = listener
                .NotificationChanged(&TypedEventHandler::<
                    Listener,
                    windows::UI::Notifications::UserNotificationChangedEventArgs,
                >::new(move |_, args| {
                    if let Some(args) = args.as_ref() {
                        match args.ChangeKind()? {
                            UserNotificationChangedKind::Added => own.tell(News::Added),
                            UserNotificationChangedKind::Removed => {
                                own.tell(News::Removed(args.UserNotificationId()?))
                            }
                            _ => {}
                        }
                    }
                    Ok(())
                }))
                .ok();
            // Unpackaged Windows 11 apps can read the list but get 0x80070490 registering the event.
            // A successful registration can also be silent without Explorer.
            // Duplicate wakeups are coalesced and never replay the last key.
            let fallback = if token.is_none() || crate::desktop::active() {
                published::Signal::new(self.teller.clone())
            } else {
                None
            };
            Subscription {
                listener,
                token,
                _published: fallback,
            }
        });
        Ok(&sub.listener)
    }

    fn answer(&mut self, visit: u64, wish: Wish) {
        let mut result = self.connect().and_then(|listener| apply(listener, wish));
        if let Err(Problem::Read) = result {
            self.subscription = None;
            if let Err(problem) = self.connect() {
                result = Err(problem)
            }
        }
        (self.sink)(Event::Alerts(Change::Answer(visit, wish, result)));
    }

    fn dismiss(&mut self, keys: Vec<Key>) {
        let refused = match self.connect() {
            Ok(listener) => refused(listener, &keys),
            Err(_) => keys.clone(),
        };
        (self.sink)(Event::Alerts(Change::Dismissed(keys, refused)));
    }
}

impl Reader for Watch {
    type News = News;
    const KIND: Woke = Woke::Alerts;
    fn pause(news: &News) -> Duration {
        if matches!(news, News::Added | News::Delivered(_)) {
            Duration::from_millis(100)
        } else {
            Duration::ZERO
        }
    }
    fn read(&mut self, news: Vec<News>) {
        let mut added = false;
        let mut delivered = None;
        for n in news {
            match n {
                News::Added => added = true,
                News::Delivered(app) => {
                    delivered = Some(app);
                    added = true;
                }
                News::Removed(id) => (self.sink)(Event::Alerts(Change::Removed(id))),
                News::Dismiss(keys) => self.dismiss(keys),
                News::Request(visit, wish) => {
                    if wish == Wish::Read {
                        added = false;
                    }
                    self.answer(visit, wish)
                }
            }
        }
        if added {
            (self.sink)(Event::Alerts(Change::Added));
            if crate::desktop::active()
                && let Some(alert) = self.banner(delivered)
            {
                (self.sink)(Event::Alerts(Change::Banner(alert)));
            }
        }
    }
}

fn key(n: &UserNotification) -> Result<Key> {
    Ok(Key {
        id: n.Id()?,
        stamp: n.CreationTime()?.universal_time,
    })
}

fn words(n: &UserNotification) -> Result<(String, String)> {
    let binding = n
        .Notification()?
        .Visual()?
        .GetBinding(&KnownNotificationBindings::ToastGeneric()?)?;
    let mut lines = binding
        .GetTextElements()?
        .into_iter()
        .filter_map(|text| text.Text().ok())
        .map(|text| {
            text.to_string_lossy()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|text| !text.is_empty());
    Ok((
        lines.next().unwrap_or_default(),
        lines.collect::<Vec<_>>().join(" "),
    ))
}

fn read(n: UserNotification) -> Result<Alert> {
    let key = key(&n)?;
    let app = n
        .AppInfo()
        .and_then(|a| a.AppUserModelId())
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    let name = n
        .AppInfo()
        .and_then(|a| a.DisplayInfo())
        .and_then(|d| d.DisplayName())
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    let (title, body) = words(&n).unwrap_or_default();
    Ok(Alert {
        key,
        app,
        name,
        title,
        body,
    })
}

/// The newest first, and all of one program together.
pub fn grouped(mut rows: Vec<Alert>) -> Vec<Alert> {
    rows.sort_by_key(|a| std::cmp::Reverse((a.key.stamp, a.key.id)));
    let mut groups = std::collections::HashMap::new();
    let mut ordered: Vec<Vec<Alert>> = Vec::new();
    for a in rows {
        let group = if a.app.is_empty() {
            a.name.clone()
        } else {
            a.app.clone()
        };
        let index = *groups.entry(group).or_insert_with(|| {
            ordered.push(Vec::new());
            ordered.len() - 1
        });
        ordered[index].push(a);
    }
    ordered.into_iter().flatten().collect()
}

trait Source {
    fn list(&self) -> Result<Vec<Alert>>;
    fn launch(&self, key: Key, window: Option<WindowId>) -> Result<()>;
    fn remove(&self, key: Key) -> Result<()>;
}

impl Source for Listener {
    fn list(&self) -> Result<Vec<Alert>> {
        let all = self
            .GetNotificationsAsync(NotificationKinds::Toast)?
            .join()?;
        Ok(grouped(
            all.into_iter().filter_map(|n| read(n).ok()).collect(),
        ))
    }
    fn launch(&self, expected: Key, window: Option<WindowId>) -> Result<()> {
        let n = self.GetNotification(expected.id)?;
        let id = n.AppInfo()?.AppUserModelId()?.to_string_lossy();
        if key(&n)? != expected || id.is_empty() {
            return Err(windows::Win32::Foundation::E_FAIL.into());
        }
        if let Some(window) = window
            && Program::of(window.handle()).app_id.as_deref() == Some(&id)
        {
            return apps::bring_now(window);
        }
        apps::start_now(&Target::app(&id).into())
    }
    fn remove(&self, expected: Key) -> Result<()> {
        // The program may have taken it back already, and a newer one may carry its id.
        match self.GetNotification(expected.id).and_then(|n| key(&n)) {
            Ok(found) if found == expected => self.RemoveNotification(expected.id),
            _ => Ok(()),
        }
    }
}

fn refused(source: &impl Source, keys: &[Key]) -> Vec<Key> {
    keys.iter()
        .copied()
        .filter(|key| source.remove(*key).is_err())
        .collect()
}

fn apply(source: &impl Source, wish: Wish) -> std::result::Result<Vec<Alert>, Problem> {
    match wish {
        Wish::Read => return source.list().map_err(|_| Problem::Read),
        Wish::Open(key, window) => {
            source.launch(key, window).map_err(|_| Problem::Open)?;
            source.remove(key).map_err(|_| Problem::Remove)?
        }
    }
    Ok(Vec::new())
}
