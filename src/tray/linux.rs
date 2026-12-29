//! Native StatusNotifierItem and DBusMenu, including Ubuntu AppIndicators.
use super::{Action, SIDE, icon, title};
use anyhow::{Context, Result};
use async_channel::Sender;
use ksni::{MenuItem, blocking::TrayMethods, menu::StandardItem};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub struct Tray {
    handle: ksni::blocking::Handle<Item>,
    online: Arc<AtomicBool>,
}

impl Tray {
    pub fn new(events: Sender<Action>) -> Result<Self> {
        // spawn() requires a watcher with a registered host. Never assume a
        // desktop supports indicators simply because a session bus exists.
        let online = Arc::new(AtomicBool::new(true));
        let item = Item {
            events,
            running: false,
            online: online.clone(),
        };
        let handle = item.spawn().context("桌面未提供可用的系统托盘")?;
        Ok(Self { handle, online })
    }

    pub fn set_running(&self, running: bool) {
        let _ = self.handle.update(|item| item.running = running);
    }

    pub fn available(&self) -> bool {
        self.online.load(Ordering::Acquire) && !self.handle.is_closed()
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.handle.shutdown().wait();
    }
}

struct Item {
    events: Sender<Action>,
    running: bool,
    online: Arc<AtomicBool>,
}

impl Item {
    fn entry(action: Action, label: &str, enabled: bool) -> MenuItem<Self> {
        StandardItem {
            label: label.to_owned(),
            enabled,
            activate: Box::new(move |item: &mut Self| {
                let _ = item.events.try_send(action);
            }),
            ..Default::default()
        }
        .into()
    }
}

impl ksni::Tray for Item {
    fn id(&self) -> String {
        "raykoi".into()
    }

    fn title(&self) -> String {
        title(self.running).into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![ksni::Icon {
            width: SIDE as i32,
            height: SIDE as i32,
            data: icon(self.running),
        }]
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.events.try_send(Action::Show);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            Self::entry(Action::Show, super::tr("打开 RayKoi", "Show RayKoi"), true),
            MenuItem::Separator,
            Self::entry(
                Action::Start,
                super::tr("启动代理", "Start proxy"),
                !self.running,
            ),
            Self::entry(
                Action::Stop,
                super::tr("停止代理", "Stop proxy"),
                self.running,
            ),
            MenuItem::Separator,
            Self::entry(Action::Quit, super::tr("退出 RayKoi", "Quit RayKoi"), true),
        ]
    }

    fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
        // Disabling the shell extension while hidden must not strand the user.
        self.online.store(false, Ordering::Release);
        let _ = self.events.try_send(Action::Show);
        true
    }

    fn watcher_online(&self) {
        self.online.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ksni::Tray as _;

    #[test]
    fn menu_and_visibility_follow_proxy_and_watcher() {
        let (events, rx) = async_channel::unbounded();
        let mut item = Item {
            events,
            running: false,
            online: Arc::new(AtomicBool::new(true)),
        };
        let idle_icon = item.icon_pixmap();
        assert_eq!(idle_icon[0].data.len(), SIDE * SIDE * 4);
        for running in [false, true] {
            item.running = running;
            for (index, command, enabled) in [
                (0, Action::Show, true),
                (2, Action::Start, !running),
                (3, Action::Stop, running),
                (5, Action::Quit, true),
            ] {
                let MenuItem::Standard(entry) = &item.menu()[index] else {
                    panic!("expected a tray command");
                };
                assert_eq!(entry.enabled, enabled);
                if enabled {
                    (entry.activate)(&mut item);
                    assert_eq!(rx.try_recv(), Ok(command));
                }
            }
        }
        assert_ne!(idle_icon[0].data, item.icon_pixmap()[0].data);
        item.activate(0, 0);
        assert_eq!(rx.try_recv(), Ok(Action::Show));
        assert!(item.watcher_offline(ksni::OfflineReason::No));
        assert!(!item.online.load(Ordering::Acquire));
        assert_eq!(rx.try_recv(), Ok(Action::Show));
        item.watcher_online();
        assert!(item.online.load(Ordering::Acquire));
    }
}
