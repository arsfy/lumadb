//! Background liveness probes never replay SQL or borrow the editor's database.
use super::*;
use std::time::Duration;

#[derive(Default)]
pub(super) struct Health {
    checking: AtomicBool,
    offline: AtomicBool,
}

impl Health {
    fn status(&self) -> Option<&'static str> {
        self.offline.load(Ordering::Relaxed).then(|| {
            if self.checking.load(Ordering::Relaxed) {
                "Reconnecting…"
            } else {
                "Offline · Retrying soon"
            }
        })
    }
}

impl Workspace {
    pub(super) fn link_status(&self) -> Option<&'static str> {
        match self
            .tab()
            .private_db
            .as_ref()
            .or_else(|| self.session()?.db.as_ref())?
        {
            Database::Local(_) => None,
            Database::Remote(server) => server.health.status(),
        }
    }

    pub(super) fn monitor_connections(&self, cx: &mut Cx) {
        cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(30))
                    .await;
                if view
                    .update(cx, |s, cx| {
                        s.check_connections(None, cx);
                        // A restored tab may have started offline with no socket to probe.
                        if s.tab().resume_connection && s.profile().kind != "SQLite" {
                            s.load_active(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn check_connections(&self, only: Option<&Target>, cx: &mut Cx) {
        let shared = self.sessions.iter().map(|(t, s)| (t, None, &s.db));
        let private = self
            .tabs
            .iter()
            .map(|t| (&t.target, Some(t.id), &t.private_db));
        for (t, id, db) in shared.chain(private) {
            let Some(Database::Remote(server)) = db else {
                continue;
            };
            if only.is_some_and(|only| only != t)
                || server.health.checking.swap(true, Ordering::Relaxed)
            {
                continue;
            }
            let health = server.health.clone();
            let ping = server.ping_task();
            let target = t.clone();
            cx.spawn(async move |view, cx| {
                let ok = cx.background_executor().spawn(async move { ping() }).await;
                if ok {
                    health.checking.store(false, Ordering::Relaxed);
                    if health.offline.swap(false, Ordering::Relaxed) {
                        let _ = view.update(cx, |_, cx| cx.notify());
                    }
                    return;
                }
                health.offline.store(true, Ordering::Relaxed);
                let Ok(Some(profile)) = view.update(cx, |s, cx| {
                    cx.notify();
                    s.owns_link(&target, id, &health)
                        .then(|| s.settings.profiles[target.profile].clone())
                }) else {
                    health.checking.store(false, Ordering::Relaxed);
                    return;
                };
                let t = target.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { Session::connect(&profile, &t, false) })
                    .await;
                let _ = view.update(cx, |s, cx| {
                    health.checking.store(false, Ordering::Relaxed);
                    cx.notify();
                    // A manual disconnect, retarget, or in-flight loan wins the race.
                    if !s.owns_link(&target, id, &health) {
                        return;
                    }
                    if let Ok(new) = result {
                        s.install_reconnection(&target, id, new, cx);
                    }
                });
            })
            .detach();
        }
    }

    fn owns_link(&self, t: &Target, id: Option<usize>, health: &Arc<Health>) -> bool {
        let db = match id {
            Some(id) => self
                .tabs
                .iter()
                .find(|tab| tab.id == id && tab.target == *t)
                .and_then(|t| t.private_db.as_ref()),
            None => self.sessions.get(t).and_then(|s| s.db.as_ref()),
        };
        matches!(db,Some(Database::Remote(server)) if Arc::ptr_eq(&server.health,health))
    }

    pub(super) fn install_reconnection(
        &mut self,
        t: &Target,
        id: Option<usize>,
        mut new: Session,
        cx: &mut Cx,
    ) {
        let (lost, owner) = if let Some(id) = id {
            let Some(tab) = self
                .tabs
                .iter_mut()
                .find(|tab| tab.id == id && tab.target == *t)
            else {
                return;
            };
            tab.private_db = new.db.take();
            (std::mem::take(&mut tab.private_transaction), Some(id))
        } else {
            let Some(current) = self.sessions.get_mut(t) else {
                return;
            };
            let lost = current.transaction;
            let owner = current.transaction_owner;
            new.history = std::mem::take(&mut current.history);
            new.history_revision = current.history_revision;
            *current = new;
            (lost, owner)
        };
        self.reveal_connection_group(t.profile, cx);
        if lost {
            let warning = "Connection lost during a transaction. Verify its outcome before continuing. No statements were replayed.";
            for tab in &mut self.tabs {
                if tab.target == *t && owner.is_none_or(|id| id == tab.id) && !tab.history {
                    tab.error = warning.into();
                    tab.error_sql.clear();
                    tab.messages = true;
                }
            }
            self.toast(warning, cx);
        } else {
            self.toast(format!("Reconnected to {}", t.db), cx);
        }
    }
}
