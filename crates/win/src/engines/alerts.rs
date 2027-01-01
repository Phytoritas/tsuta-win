use super::*;
use tsuta_shell::system::alerts::{Banner, BannerSource, Change, Key, Problem, Wish};

pub(super) const SETTINGS_ID: &str = "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel";

/// Parts of Windows sign their notifications with names that no app has. These are the apps they belong to.
fn shown_as(app: &str) -> &str {
    if app.starts_with("Windows.Defender") {
        "Microsoft.SecHealthUI_8wekyb3d8bbwe!SecHealthUI"
    } else if app.starts_with("Windows.SystemToast") || app.starts_with("Windows.ActionCenter") {
        SETTINGS_ID
    } else {
        app
    }
}

impl Engines {
    pub(super) fn open_banner(&self, state: &State, alert: Banner, reply: &mut Reply) {
        if state.tidying.sharing || state.quiet != tsuta_shell::system::quiet::Quiet::Off {
            return;
        }
        match alert.source {
            BannerSource::Toast { app, .. } => {
                let id = shown_as(&app);
                if id.is_empty() || id.contains(['/', '\\', ':', '\0']) {
                    reply.commands.push(Command::Open(Screen::Alerts, Part::Usual));
                } else if !self.bring_app(id) {
                    self.launch(Start::from(Target::App(id.to_owned())));
                }
            }
            BannerSource::Balloon(callback) => {
                if !callback.open() {
                    reply.commands.push(Command::Open(Screen::Tray, Part::Usual));
                }
            }
        }
    }

    pub(super) fn request_alert_access(&self, state: &mut State, reply: &mut Reply) {
        if !state.is_open(Screen::Alerts) || state.tidying.sharing || state.alerts.pending.is_some() {
            return;
        }
        let inbox = &mut state.alerts;
        match inbox.problem {
            Some(Problem::Unspecified) => {
                let visit = inbox.visit;
                let post = self.post.clone();
                let requested = tsuta_shell::system::alerts::request_access(move |status| {
                    post.put(News::AlertAccess(visit, status));
                });
                if requested.is_ok() {
                    inbox.pending = Some(Wish::Read);
                    inbox.problem = None;
                } else {
                    inbox.problem = Some(Problem::Access);
                }
                reply.change(What::Alerts);
            }
            Some(Problem::Access) => reply.commands.push(Command::System(crate::session::Action::Page("privacy-notifications"))),
            _ => {}
        }
    }

    pub(super) fn alert_access_answer(&self, state: &mut State, visit: u64, status: Result<(), Problem>, reply: &mut Reply) {
        if !state.is_open(Screen::Alerts) || state.tidying.sharing || state.alerts.visit != visit {
            return;
        }
        state.alerts.pending = None;
        state.alerts.again = false;
        match status {
            Ok(()) => self.ask_alerts(state, Wish::Read, reply),
            Err(problem) => state.alerts.finish(Wish::Read, Err(problem), reply),
        }
    }

    pub(super) fn visit_alerts(&self, state: &mut State, open: bool, reply: &mut Reply) {
        self.forget_alerts(state);
        let inbox = &mut state.alerts;
        *inbox = crate::alerts::Inbox {
            visit: inbox.visit.wrapping_add(1),
            unread: inbox.unread,
            gone: std::mem::take(&mut inbox.gone),
            ..Default::default()
        };
        if open && !state.tidying.sharing {
            self.ask_alerts(state, Wish::Read, reply);
        }
    }

    pub(super) fn dismiss_alerts(&self, state: &mut State, keys: &[Key], reply: &mut Reply) {
        if state.is_open(Screen::Alerts) && !state.tidying.sharing && state.alerts.dismiss(keys) {
            reply.change(What::Alerts);
        }
    }

    pub(super) fn restore_alerts(&self, state: &mut State, reply: &mut Reply) {
        if state.is_open(Screen::Alerts) && !state.tidying.sharing && state.alerts.restore() {
            reply.change(What::Alerts);
        }
    }

    /// Now Windows forgets what was cleared.
    pub(super) fn forget_alerts(&self, state: &mut State) {
        let keys = state.alerts.settle();
        if let Some(service) = self.shell.alerts().filter(|_| !keys.is_empty()) {
            service.dismiss(keys);
        }
    }

    pub(super) fn ask_alerts(&self, state: &mut State, mut wish: Wish, reply: &mut Reply) {
        if !state.is_open(Screen::Alerts) || state.tidying.sharing {
            return;
        }
        let inbox = &mut state.alerts;
        match inbox.pending {
            // A click counts at once. The list is read again if the app does not open.
            Some(Wish::Read) if matches!(wish, Wish::Open(..)) => inbox.again = true,
            Some(_) => {
                inbox.again |= wish == Wish::Read;
                return;
            }
            None => {}
        }
        if let Wish::Open(key, _) = wish {
            let Some(row) = inbox.rows.iter().find(|n| n.key == key) else { return };
            let window =
                state.apps.iter().find(|a| a.key == row.app).and_then(|a| a.windows.iter().find(|w| w.here)).map(|w| w.id);
            wish = Wish::Open(key, window);
        }
        if let Some(service) = self.shell.alerts() {
            inbox.pending = Some(wish);
            inbox.problem = None;
            service.ask(inbox.visit, wish);
        } else {
            inbox.problem = Some(Problem::Read);
        }
        reply.change(What::Alerts);
    }

    pub(super) fn alert_news(&self, state: &mut State, change: Change, reply: &mut Reply) {
        let visible = state.is_open(Screen::Alerts) && !state.tidying.sharing;
        match change {
            Change::Banner(alert)
                if (!visible || matches!(alert.source, BannerSource::Balloon(_)))
                    && !state.tidying.sharing
                    && state.quiet == tsuta_shell::system::quiet::Quiet::Off =>
            {
                reply.commands.push(Command::Banner(alert));
            }
            Change::Added if visible => self.ask_alerts(state, Wish::Read, reply),
            Change::Added => {
                if !state.alerts.unread {
                    state.alerts.unread = true;
                    reply.change(What::Alerts);
                }
            }
            Change::Removed(id) => {
                if matches!(state.banner.as_ref().map(|b| &b.source),
                    Some(BannerSource::Toast { key: Some(key), .. }) if key.id == id)
                {
                    reply.commands.push(Command::Close(Screen::Banner));
                }
                if visible {
                    state.alerts.lost(id);
                    reply.change(What::Alerts);
                }
            }
            Change::Dismissed(keys, refused) => {
                state.alerts.dismissed(&keys, &refused, reply);
                if visible && !refused.is_empty() {
                    self.ask_alerts(state, Wish::Read, reply);
                }
            }
            Change::Answer(visit, wish, result)
                if visible && visit == state.alerts.visit && state.alerts.pending == Some(wish) =>
            {
                let inbox = &mut state.alerts;
                let leaves = matches!(wish, Wish::Open(..)) && result.is_ok();
                inbox.finish(wish, result, reply);
                if wish == Wish::Read
                    && let Some(windows) = self.shell.windows()
                {
                    for row in &inbox.rows {
                        if row.app.is_empty() || state.icons.contains_key(&row.app) || inbox.icons.contains_key(&row.app) {
                            continue;
                        }
                        let app = row.app.clone();
                        inbox.icons.insert(app.clone(), None);
                        let program = Program::new(None, Some(shown_as(&app).to_owned()));
                        let post = self.post.clone();
                        windows.look(Arc::new(program), None, self.side, move |look| {
                            post.put(News::AlertIcon(visit, app, look.icon.as_ref().map(shared)));
                        });
                    }
                }
                if std::mem::take(&mut inbox.again) && !leaves {
                    self.ask_alerts(state, Wish::Read, reply)
                }
            }
            _ => {}
        }
    }
}
